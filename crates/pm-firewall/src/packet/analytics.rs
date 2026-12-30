//! Network attempt, interception-stage, and kernel-abort analytics.
//!
//! Tracks what traditional firewalls miss:
//! - Blocked connection attempts & pre-handshake kernel aborts (`eBPF cgroup/connect`,
//!   `cgroup/sendmsg`, TCP `SYN` drops, Windows WFP `ALE_AUTH_CONNECT`)
//! - Attempted outbound bytes/packets that never left the host vs real RX/TX
//! - Interception funnel breakdown (DNS -> Kernel Pre-Handshake -> SYN/UDP -> DPI/SNI -> Allowed)
//! - Per-app chatter rate, retry-storm alerts, and periodic beacon cadence detection
//! - TCP retransmit telemetry to separate firewall blocks from network/DPI drops

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;
use pm_interception::ebpf::EbpfStatus;
use serde::Serialize;

const BUCKETS_10S_CAP: usize = 60; // 10 minutes
const BUCKETS_1M_CAP: usize = 60; // 60 minutes
const MAX_PROFILES: usize = 512;
const MAX_TARGETS_PER_PROFILE: usize = 64;
const RETRY_STORM_PER_MIN: u64 = 15;

/// Stage of the network stack where an attempt was intercepted or stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BlockStage {
    /// Stopped at DNS resolution before any IP packet was sent.
    Dns,
    /// Aborted inside the OS kernel before TCP SYN / UDP packet (Linux eBPF cgroup or Windows WFP ALE).
    KernelPreHandshake,
    /// Stopped on the first TCP SYN packet before the 3-way handshake completed.
    HandshakeSyn,
    /// Stopped on the initial UDP/QUIC datagram before session establishment.
    UdpFirstPacket,
    /// Stopped during TLS SNI / protocol inspection.
    TlsInspect,
    /// Stopped or dropped on an existing/conntrack flow.
    ActiveFlow,
}

/// One observed connection or packet attempt.
#[derive(Debug, Clone)]
pub struct AttemptEvent {
    pub profile_key: String,
    pub profile_name: String,
    pub binary_path: String,
    pub target: String,
    pub allowed: bool,
    pub stage: Option<BlockStage>,
    pub packets: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsBucket {
    pub ts: i64,
    pub allowed_attempts: u64,
    pub blocked_attempts: u64,
    pub kernel_aborts: u64,
    pub dns_blocked: u64,
    pub handshake_blocked: u64,
    pub udp_blocked: u64,
    pub inspect_blocked: u64,
    pub blocked_packets: u64,
    pub blocked_bytes: u64,
    pub allowed_rx_bytes: u64,
    pub allowed_tx_bytes: u64,
    pub tcp_retransmits: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedTargetStat {
    pub target: String,
    pub attempts: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppAttemptSummary {
    pub profile_key: String,
    pub profile_name: String,
    pub binary_path: String,
    pub allowed_attempts: u64,
    pub blocked_attempts: u64,
    pub dns_blocked: u64,
    pub kernel_pre_handshake_blocked: u64,
    pub handshake_syn_blocked: u64,
    pub udp_blocked: u64,
    pub inspect_blocked: u64,
    pub active_blocked: u64,
    pub allowed_rx_bytes: u64,
    pub allowed_tx_bytes: u64,
    pub blocked_bytes: u64,
    pub blocked_packets: u64,
    pub tcp_retransmits: u64,
    pub blocked_per_min: u64,
    pub retry_storm: bool,
    pub beacon_interval_sec: Option<u32>,
    pub last_attempt_ts: i64,
    pub top_blocked_targets: Vec<BlockedTargetStat>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FunnelSummary {
    pub dns_blocked: u64,
    pub kernel_pre_handshake_blocked: u64,
    pub handshake_syn_blocked: u64,
    pub udp_blocked: u64,
    pub inspect_blocked: u64,
    pub active_blocked: u64,
    pub allowed_attempts: u64,
    pub total_blocked: u64,
    pub total_attempts: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EbpfAnalyticsInfo {
    pub enabled_setting: bool,
    pub active: bool,
    pub mode: String,
    pub hooks: Vec<String>,
    pub reason: Option<String>,
    pub rules_synced: usize,
    pub connect_attempts: u64,
    pub connect_blocked: u64,
    pub sendmsg_attempts: u64,
    pub sendmsg_blocked: u64,
    pub egress_blocked_packets: u64,
    pub egress_blocked_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyticsTotals {
    pub allowed_attempts: u64,
    pub blocked_attempts: u64,
    pub blocked_bytes: u64,
    pub blocked_packets: u64,
    pub allowed_rx_bytes: u64,
    pub allowed_tx_bytes: u64,
    pub tcp_retransmits: u64,
    pub retry_storm_apps: usize,
    pub beacon_apps: usize,
    pub blocked_per_min: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkAnalyticsSnapshot {
    pub updated_at: i64,
    pub totals: AnalyticsTotals,
    pub funnel: FunnelSummary,
    pub ebpf: EbpfAnalyticsInfo,
    pub timeline_10s: Vec<AnalyticsBucket>,
    pub timeline_1m: Vec<AnalyticsBucket>,
    pub apps: Vec<AppAttemptSummary>,
}

#[derive(Debug, Default)]
struct ProfileAcc {
    profile_key: String,
    profile_name: String,
    binary_path: String,
    allowed_attempts: u64,
    blocked_attempts: u64,
    dns_blocked: u64,
    kernel_pre_handshake_blocked: u64,
    handshake_syn_blocked: u64,
    udp_blocked: u64,
    inspect_blocked: u64,
    active_blocked: u64,
    allowed_rx_bytes: u64,
    allowed_tx_bytes: u64,
    blocked_bytes: u64,
    blocked_packets: u64,
    tcp_retransmits: u64,
    recent_blocked_ts: VecDeque<i64>,
    beacon_ts: VecDeque<i64>,
    blocked_targets: HashMap<String, (u64, u64)>,
    last_attempt_ts: i64,
}

impl ProfileAcc {
    fn new(key: &str, name: &str, path: &str) -> Self {
        Self {
            profile_key: key.to_string(),
            profile_name: if name.is_empty() {
                key.rsplit('/').next().unwrap_or(key).to_string()
            } else {
                name.to_string()
            },
            binary_path: path.to_string(),
            ..Default::default()
        }
    }

    fn refresh_meta(&mut self, name: &str, path: &str) {
        if !name.is_empty() {
            self.profile_name = name.to_string();
        }
        if !path.is_empty() && self.binary_path.is_empty() {
            self.binary_path = path.to_string();
        }
    }

    fn push_blocked_timestamp(&mut self, now: i64, count: u64) {
        self.last_attempt_ts = self.last_attempt_ts.max(now);
        // Cap burst additions so a single 10k-delta spike does not blow up the deque.
        let pushes = count.min(64);
        for _ in 0..pushes {
            self.recent_blocked_ts.push_back(now);
        }
        while self
            .recent_blocked_ts
            .front()
            .is_some_and(|&ts| now.saturating_sub(ts) > 60)
        {
            self.recent_blocked_ts.pop_front();
        }
        if self.recent_blocked_ts.len() > 2048 {
            let excess = self.recent_blocked_ts.len() - 2048;
            self.recent_blocked_ts.drain(..excess);
        }

        // Record distinct-second timestamps for periodic beacon cadence detection.
        if self
            .beacon_ts
            .back()
            .is_none_or(|&last| now.saturating_sub(last) >= 1)
        {
            self.beacon_ts.push_back(now);
            if self.beacon_ts.len() > 12 {
                self.beacon_ts.pop_front();
            }
        }
    }

    fn add_stage(&mut self, stage: BlockStage, attempts: u64) {
        match stage {
            BlockStage::Dns => self.dns_blocked = self.dns_blocked.saturating_add(attempts),
            BlockStage::KernelPreHandshake => {
                self.kernel_pre_handshake_blocked =
                    self.kernel_pre_handshake_blocked.saturating_add(attempts);
            }
            BlockStage::HandshakeSyn => {
                self.handshake_syn_blocked = self.handshake_syn_blocked.saturating_add(attempts);
            }
            BlockStage::UdpFirstPacket => {
                self.udp_blocked = self.udp_blocked.saturating_add(attempts);
            }
            BlockStage::TlsInspect => {
                self.inspect_blocked = self.inspect_blocked.saturating_add(attempts);
            }
            BlockStage::ActiveFlow => {
                self.active_blocked = self.active_blocked.saturating_add(attempts);
            }
        }
    }

    fn add_target(&mut self, target: &str, attempts: u64, bytes: u64) {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return;
        }
        if let Some(slot) = self.blocked_targets.get_mut(trimmed) {
            slot.0 = slot.0.saturating_add(attempts);
            slot.1 = slot.1.saturating_add(bytes);
            return;
        }
        if self.blocked_targets.len() >= MAX_TARGETS_PER_PROFILE {
            if let Some(min_key) = self
                .blocked_targets
                .iter()
                .min_by_key(|(_, (c, _))| *c)
                .map(|(k, _)| k.clone())
            {
                self.blocked_targets.remove(&min_key);
            }
        }
        self.blocked_targets
            .insert(trimmed.to_string(), (attempts, bytes));
    }

    fn detect_beacon_interval(&self, now: i64) -> Option<u32> {
        if self.beacon_ts.len() < 5 {
            return None;
        }
        // Ignore stale beacons older than 15 minutes.
        if self
            .beacon_ts
            .back()
            .is_none_or(|&last| now.saturating_sub(last) > 900)
        {
            return None;
        }
        let mut diffs = Vec::with_capacity(self.beacon_ts.len() - 1);
        for pair in self.beacon_ts.iter().zip(self.beacon_ts.iter().skip(1)) {
            let d = pair.1.saturating_sub(*pair.0);
            diffs.push(d as f64);
        }
        // Check trailing contiguous windows (longest first, down to 4 intervals) so an
        // earlier burst or pause between sessions does not mask a current periodic beacon.
        for win_len in (4..=diffs.len()).rev() {
            let slice = &diffs[diffs.len() - win_len..];
            if slice.iter().any(|&d| !(2.0..=1800.0).contains(&d)) {
                continue;
            }
            let mean = slice.iter().sum::<f64>() / (slice.len() as f64);
            if mean < 2.0 {
                continue;
            }
            let variance = slice
                .iter()
                .map(|d| {
                    let delta = d - mean;
                    delta * delta
                })
                .sum::<f64>()
                / (slice.len() as f64);
            let stddev = variance.sqrt();
            if (stddev / mean) <= 0.25 {
                return Some(mean.round().clamp(2.0, 1800.0) as u32);
            }
        }
        None
    }

    fn to_summary(&self, now: i64) -> AppAttemptSummary {
        let blocked_per_min = self
            .recent_blocked_ts
            .iter()
            .filter(|&&ts| now.saturating_sub(ts) <= 60)
            .count() as u64;
        let beacon_interval_sec = self.detect_beacon_interval(now);
        let mut targets: Vec<BlockedTargetStat> = self
            .blocked_targets
            .iter()
            .map(|(target, &(attempts, bytes))| BlockedTargetStat {
                target: target.clone(),
                attempts,
                bytes,
            })
            .collect();
        targets.sort_by(|a, b| b.attempts.cmp(&a.attempts).then_with(|| b.bytes.cmp(&a.bytes)));
        targets.truncate(5);

        AppAttemptSummary {
            profile_key: self.profile_key.clone(),
            profile_name: self.profile_name.clone(),
            binary_path: self.binary_path.clone(),
            allowed_attempts: self.allowed_attempts,
            blocked_attempts: self.blocked_attempts,
            dns_blocked: self.dns_blocked,
            kernel_pre_handshake_blocked: self.kernel_pre_handshake_blocked,
            handshake_syn_blocked: self.handshake_syn_blocked,
            udp_blocked: self.udp_blocked,
            inspect_blocked: self.inspect_blocked,
            active_blocked: self.active_blocked,
            allowed_rx_bytes: self.allowed_rx_bytes,
            allowed_tx_bytes: self.allowed_tx_bytes,
            blocked_bytes: self.blocked_bytes,
            blocked_packets: self.blocked_packets,
            tcp_retransmits: self.tcp_retransmits,
            blocked_per_min,
            retry_storm: blocked_per_min >= RETRY_STORM_PER_MIN,
            beacon_interval_sec,
            last_attempt_ts: self.last_attempt_ts,
            top_blocked_targets: targets,
        }
    }
}

struct Inner {
    buckets_10s: VecDeque<AnalyticsBucket>,
    buckets_1m: VecDeque<AnalyticsBucket>,
    profiles: HashMap<String, ProfileAcc>,
    ebpf_enabled_setting: bool,
    ebpf_status: EbpfStatus,
    ebpf_connect_attempts: u64,
    ebpf_connect_blocked: u64,
    ebpf_sendmsg_attempts: u64,
    ebpf_sendmsg_blocked: u64,
    ebpf_egress_blocked_packets: u64,
    ebpf_egress_blocked_bytes: u64,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            buckets_10s: VecDeque::with_capacity(BUCKETS_10S_CAP),
            buckets_1m: VecDeque::with_capacity(BUCKETS_1M_CAP),
            profiles: HashMap::new(),
            ebpf_enabled_setting: cfg!(target_os = "linux"),
            ebpf_status: EbpfStatus::default(),
            ebpf_connect_attempts: 0,
            ebpf_connect_blocked: 0,
            ebpf_sendmsg_attempts: 0,
            ebpf_sendmsg_blocked: 0,
            ebpf_egress_blocked_packets: 0,
            ebpf_egress_blocked_bytes: 0,
        }
    }
}

impl Inner {
    fn bucket_mut(
        ring: &mut VecDeque<AnalyticsBucket>,
        now: i64,
        step: i64,
        cap: usize,
    ) -> &mut AnalyticsBucket {
        let slot = now - (now.rem_euclid(step));
        if ring.back().is_none_or(|b| b.ts < slot) {
            ring.push_back(AnalyticsBucket {
                ts: slot,
                ..Default::default()
            });
            while ring.len() > cap {
                ring.pop_front();
            }
        }
        ring.back_mut().expect("non-empty ring buffer")
    }

    fn profile_mut(&mut self, key: &str, name: &str, path: &str) -> &mut ProfileAcc {
        let norm_key = if key.is_empty() {
            "local/unidentified"
        } else {
            key
        };
        if !self.profiles.contains_key(norm_key) {
            if self.profiles.len() >= MAX_PROFILES {
                if let Some(evict) = self
                    .profiles
                    .iter()
                    .min_by_key(|(_, acc)| acc.last_attempt_ts)
                    .map(|(k, _)| k.clone())
                {
                    self.profiles.remove(&evict);
                }
            }
            self.profiles
                .insert(norm_key.to_string(), ProfileAcc::new(norm_key, name, path));
        }
        let acc = self.profiles.get_mut(norm_key).expect("profile inserted");
        acc.refresh_meta(name, path);
        acc
    }

    fn for_both_buckets(&mut self, now: i64, mut f: impl FnMut(&mut AnalyticsBucket)) {
        f(Self::bucket_mut(&mut self.buckets_10s, now, 10, BUCKETS_10S_CAP));
        f(Self::bucket_mut(&mut self.buckets_1m, now, 60, BUCKETS_1M_CAP));
    }

    fn apply_stage_to_buckets(&mut self, now: i64, stage: BlockStage, attempts: u64, packets: u64, bytes: u64) {
        self.for_both_buckets(now, |b| {
            b.blocked_attempts = b.blocked_attempts.saturating_add(attempts);
            b.blocked_packets = b.blocked_packets.saturating_add(packets);
            b.blocked_bytes = b.blocked_bytes.saturating_add(bytes);
            match stage {
                BlockStage::Dns => b.dns_blocked = b.dns_blocked.saturating_add(attempts),
                BlockStage::KernelPreHandshake => {
                    b.kernel_aborts = b.kernel_aborts.saturating_add(attempts);
                }
                BlockStage::HandshakeSyn => {
                    b.handshake_blocked = b.handshake_blocked.saturating_add(attempts);
                }
                BlockStage::UdpFirstPacket => {
                    b.udp_blocked = b.udp_blocked.saturating_add(attempts);
                }
                BlockStage::TlsInspect => {
                    b.inspect_blocked = b.inspect_blocked.saturating_add(attempts);
                }
                BlockStage::ActiveFlow => {}
            }
        });
    }
}

/// Shared, thread-safe in-memory store for network attempt and kernel interception analytics.
#[derive(Default)]
pub struct AttemptAnalytics {
    inner: Mutex<Inner>,
    reset_epoch: AtomicU64,
}

impl AttemptAnalytics {
    pub fn new() -> Self {
        Self::default()
    }

    /// Monotonic counter incremented on every [`Self::reset`] so background pollers
    /// can re-baseline kernel counters without replaying pre-reset history.
    pub fn reset_epoch(&self) -> u64 {
        self.reset_epoch.load(Ordering::Acquire)
    }

    /// Records a single allowed or blocked connection/DNS/packet attempt.
    pub fn record_attempt(&self, now: i64, ev: AttemptEvent) {
        let mut inner = self.inner.lock();
        if ev.allowed {
            inner.for_both_buckets(now, |b| {
                b.allowed_attempts = b.allowed_attempts.saturating_add(1);
            });
            let acc = inner.profile_mut(&ev.profile_key, &ev.profile_name, &ev.binary_path);
            acc.allowed_attempts = acc.allowed_attempts.saturating_add(1);
            acc.last_attempt_ts = acc.last_attempt_ts.max(now);
        } else {
            let stage = ev.stage.unwrap_or(BlockStage::ActiveFlow);
            inner.apply_stage_to_buckets(now, stage, 1, ev.packets, ev.bytes);
            let acc = inner.profile_mut(&ev.profile_key, &ev.profile_name, &ev.binary_path);
            acc.blocked_attempts = acc.blocked_attempts.saturating_add(1);
            acc.blocked_packets = acc.blocked_packets.saturating_add(ev.packets);
            acc.blocked_bytes = acc.blocked_bytes.saturating_add(ev.bytes);
            acc.add_stage(stage, 1);
            acc.push_blocked_timestamp(now, 1);
            acc.add_target(&ev.target, 1, ev.bytes);
        }
    }

    /// Records real allowed RX/TX bandwidth deltas for a profile.
    pub fn record_allowed_bandwidth(
        &self,
        now: i64,
        profile_key: &str,
        profile_name: &str,
        binary_path: &str,
        rx_delta: u64,
        tx_delta: u64,
    ) {
        if rx_delta == 0 && tx_delta == 0 {
            return;
        }
        let mut inner = self.inner.lock();
        inner.for_both_buckets(now, |b| {
            b.allowed_rx_bytes = b.allowed_rx_bytes.saturating_add(rx_delta);
            b.allowed_tx_bytes = b.allowed_tx_bytes.saturating_add(tx_delta);
        });
        let acc = inner.profile_mut(profile_key, profile_name, binary_path);
        acc.allowed_rx_bytes = acc.allowed_rx_bytes.saturating_add(rx_delta);
        acc.allowed_tx_bytes = acc.allowed_tx_bytes.saturating_add(tx_delta);
        acc.last_attempt_ts = acc.last_attempt_ts.max(now);
    }

    /// Records extra packets/bytes dropped on an already-marked blocked flow (e.g., conntrack DROP retries).
    #[allow(clippy::too_many_arguments)]
    pub fn record_blocked_flow_delta(
        &self,
        now: i64,
        profile_key: &str,
        profile_name: &str,
        binary_path: &str,
        target: &str,
        pkt_delta: u64,
        byte_delta: u64,
    ) {
        if pkt_delta == 0 && byte_delta == 0 {
            return;
        }
        let mut inner = self.inner.lock();
        inner.for_both_buckets(now, |b| {
            b.blocked_packets = b.blocked_packets.saturating_add(pkt_delta);
            b.blocked_bytes = b.blocked_bytes.saturating_add(byte_delta);
        });
        let acc = inner.profile_mut(profile_key, profile_name, binary_path);
        if acc.blocked_attempts == 0 {
            acc.blocked_attempts = 1;
            acc.active_blocked = acc.active_blocked.saturating_add(1);
        }
        acc.blocked_packets = acc.blocked_packets.saturating_add(pkt_delta);
        acc.blocked_bytes = acc.blocked_bytes.saturating_add(byte_delta);
        acc.add_target(target, 0, byte_delta);
        acc.last_attempt_ts = acc.last_attempt_ts.max(now);
    }

    /// Records TCP retransmit deltas from `NETLINK_SOCK_DIAG`.
    pub fn record_retransmits(
        &self,
        now: i64,
        profile_key: &str,
        profile_name: &str,
        binary_path: &str,
        retrans_delta: u64,
    ) {
        if retrans_delta == 0 {
            return;
        }
        let mut inner = self.inner.lock();
        inner.for_both_buckets(now, |b| {
            b.tcp_retransmits = b.tcp_retransmits.saturating_add(retrans_delta);
        });
        let acc = inner.profile_mut(profile_key, profile_name, binary_path);
        acc.tcp_retransmits = acc.tcp_retransmits.saturating_add(retrans_delta);
        acc.last_attempt_ts = acc.last_attempt_ts.max(now);
    }

    /// Records monotonic counter deltas polled from the Linux eBPF kernel maps.
    #[allow(clippy::too_many_arguments)]
    pub fn record_ebpf_delta(
        &self,
        now: i64,
        profile_key: &str,
        profile_name: &str,
        binary_path: &str,
        connect_att: u64,
        connect_blk: u64,
        sendmsg_att: u64,
        sendmsg_blk: u64,
        egress_blk_pkts: u64,
        egress_blk_bytes: u64,
    ) {
        if connect_att == 0
            && connect_blk == 0
            && sendmsg_att == 0
            && sendmsg_blk == 0
            && egress_blk_pkts == 0
            && egress_blk_bytes == 0
        {
            return;
        }
        let mut inner = self.inner.lock();
        inner.ebpf_connect_attempts = inner.ebpf_connect_attempts.saturating_add(connect_att);
        inner.ebpf_connect_blocked = inner.ebpf_connect_blocked.saturating_add(connect_blk);
        inner.ebpf_sendmsg_attempts = inner.ebpf_sendmsg_attempts.saturating_add(sendmsg_att);
        inner.ebpf_sendmsg_blocked = inner.ebpf_sendmsg_blocked.saturating_add(sendmsg_blk);
        inner.ebpf_egress_blocked_packets =
            inner.ebpf_egress_blocked_packets.saturating_add(egress_blk_pkts);
        inner.ebpf_egress_blocked_bytes =
            inner.ebpf_egress_blocked_bytes.saturating_add(egress_blk_bytes);

        let total_kernel_blk = connect_blk.saturating_add(sendmsg_blk);
        // Each aborted connect() avoids at least a 60-byte TCP SYN packet; egress_blk_bytes carries exact skb lengths.
        let est_syn_bytes = connect_blk.saturating_mul(60);
        let blk_bytes = egress_blk_bytes.saturating_add(est_syn_bytes);
        let blk_pkts = egress_blk_pkts.saturating_add(total_kernel_blk);

        if total_kernel_blk > 0 || blk_pkts > 0 || blk_bytes > 0 {
            let acc = inner.profile_mut(profile_key, profile_name, binary_path);
            let effective_attempts = if total_kernel_blk == 0 && egress_blk_pkts > 0 && acc.blocked_attempts == 0 {
                1
            } else {
                total_kernel_blk
            };
            acc.blocked_attempts = acc.blocked_attempts.saturating_add(effective_attempts);
            acc.blocked_packets = acc.blocked_packets.saturating_add(blk_pkts);
            acc.blocked_bytes = acc.blocked_bytes.saturating_add(blk_bytes);
            if effective_attempts > 0 {
                acc.add_stage(BlockStage::KernelPreHandshake, effective_attempts);
                acc.push_blocked_timestamp(now, effective_attempts);
                acc.add_target("kernel:pre-handshake", effective_attempts, blk_bytes);
            }
            inner.apply_stage_to_buckets(
                now,
                BlockStage::KernelPreHandshake,
                effective_attempts,
                blk_pkts,
                blk_bytes,
            );
        }
    }

    pub fn set_ebpf_status(&self, enabled_setting: bool, status: EbpfStatus) {
        let mut inner = self.inner.lock();
        inner.ebpf_enabled_setting = enabled_setting;
        inner.ebpf_status = status;
    }

    pub fn reset(&self) {
        self.reset_epoch.fetch_add(1, Ordering::AcqRel);
        let mut inner = self.inner.lock();
        inner.buckets_10s.clear();
        inner.buckets_1m.clear();
        inner.profiles.clear();
        inner.ebpf_connect_attempts = 0;
        inner.ebpf_connect_blocked = 0;
        inner.ebpf_sendmsg_attempts = 0;
        inner.ebpf_sendmsg_blocked = 0;
        inner.ebpf_egress_blocked_packets = 0;
        inner.ebpf_egress_blocked_bytes = 0;
    }

    /// Produces a UI-ready JSON snapshot, optionally filtered to a single profile key.
    pub fn snapshot(&self, now: i64, profile_filter: Option<&str>) -> NetworkAnalyticsSnapshot {
        let inner = self.inner.lock();

        let mut funnel = FunnelSummary::default();
        let mut totals = AnalyticsTotals::default();
        let mut apps = Vec::new();

        for acc in inner.profiles.values() {
            if let Some(filter) = profile_filter {
                if !filter.is_empty() && acc.profile_key != filter {
                    continue;
                }
            }
            let summary = acc.to_summary(now);
            funnel.dns_blocked = funnel.dns_blocked.saturating_add(summary.dns_blocked);
            funnel.kernel_pre_handshake_blocked = funnel
                .kernel_pre_handshake_blocked
                .saturating_add(summary.kernel_pre_handshake_blocked);
            funnel.handshake_syn_blocked = funnel
                .handshake_syn_blocked
                .saturating_add(summary.handshake_syn_blocked);
            funnel.udp_blocked = funnel.udp_blocked.saturating_add(summary.udp_blocked);
            funnel.inspect_blocked = funnel
                .inspect_blocked
                .saturating_add(summary.inspect_blocked);
            funnel.active_blocked = funnel.active_blocked.saturating_add(summary.active_blocked);
            funnel.allowed_attempts = funnel
                .allowed_attempts
                .saturating_add(summary.allowed_attempts);

            totals.allowed_attempts = totals
                .allowed_attempts
                .saturating_add(summary.allowed_attempts);
            totals.blocked_attempts = totals
                .blocked_attempts
                .saturating_add(summary.blocked_attempts);
            totals.blocked_bytes = totals.blocked_bytes.saturating_add(summary.blocked_bytes);
            totals.blocked_packets = totals
                .blocked_packets
                .saturating_add(summary.blocked_packets);
            totals.allowed_rx_bytes = totals
                .allowed_rx_bytes
                .saturating_add(summary.allowed_rx_bytes);
            totals.allowed_tx_bytes = totals
                .allowed_tx_bytes
                .saturating_add(summary.allowed_tx_bytes);
            totals.tcp_retransmits = totals
                .tcp_retransmits
                .saturating_add(summary.tcp_retransmits);
            totals.blocked_per_min = totals
                .blocked_per_min
                .saturating_add(summary.blocked_per_min);
            if summary.retry_storm {
                totals.retry_storm_apps += 1;
            }
            if summary.beacon_interval_sec.is_some() {
                totals.beacon_apps += 1;
            }
            apps.push(summary);
        }

        funnel.total_blocked = totals.blocked_attempts;
        funnel.total_attempts = totals
            .allowed_attempts
            .saturating_add(totals.blocked_attempts);

        // Sort apps by chatter/blocked activity first, then by blocked bytes, then total traffic.
        apps.sort_by(|a, b| {
            b.retry_storm
                .cmp(&a.retry_storm)
                .then_with(|| b.blocked_attempts.cmp(&a.blocked_attempts))
                .then_with(|| b.blocked_bytes.cmp(&a.blocked_bytes))
                .then_with(|| {
                    (b.allowed_rx_bytes + b.allowed_tx_bytes)
                        .cmp(&(a.allowed_rx_bytes + a.allowed_tx_bytes))
                })
        });
        apps.truncate(64);

        let timeline_10s = fill_timeline(&inner.buckets_10s, now, 10, 36); // last 6 minutes in 10s bars
        let timeline_1m = fill_timeline(&inner.buckets_1m, now, 60, 30); // last 30 minutes in 1m bars

        NetworkAnalyticsSnapshot {
            updated_at: now,
            totals,
            funnel,
            ebpf: EbpfAnalyticsInfo {
                enabled_setting: inner.ebpf_enabled_setting,
                active: inner.ebpf_status.active,
                mode: inner.ebpf_status.mode.clone(),
                hooks: inner.ebpf_status.hooks.clone(),
                reason: inner.ebpf_status.reason.clone(),
                rules_synced: inner.ebpf_status.rules_synced,
                connect_attempts: inner.ebpf_connect_attempts,
                connect_blocked: inner.ebpf_connect_blocked,
                sendmsg_attempts: inner.ebpf_sendmsg_attempts,
                sendmsg_blocked: inner.ebpf_sendmsg_blocked,
                egress_blocked_packets: inner.ebpf_egress_blocked_packets,
                egress_blocked_bytes: inner.ebpf_egress_blocked_bytes,
            },
            timeline_10s,
            timeline_1m,
            apps,
        }
    }
}

fn fill_timeline(
    ring: &VecDeque<AnalyticsBucket>,
    now: i64,
    step: i64,
    count: usize,
) -> Vec<AnalyticsBucket> {
    let latest = now - now.rem_euclid(step);
    let start = latest - ((count.saturating_sub(1)) as i64) * step;
    let by_ts: HashMap<i64, &AnalyticsBucket> = ring.iter().map(|b| (b.ts, b)).collect();
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let ts = start + (i as i64) * step;
        if let Some(existing) = by_ts.get(&ts) {
            out.push((*existing).clone());
        } else {
            out.push(AnalyticsBucket {
                ts,
                ..Default::default()
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_funnel_stages_blocked_bytes_and_retry_storm() {
        let analytics = AttemptAnalytics::new();
        let now = 1_700_000_000i64;

        for i in 0..16 {
            analytics.record_attempt(
                now - 10 + (i % 5),
                AttemptEvent {
                    profile_key: "local/telemetry-app".into(),
                    profile_name: "TelemetryApp".into(),
                    binary_path: "/usr/bin/telemetry".into(),
                    target: "metrics.example.com".into(),
                    allowed: false,
                    stage: Some(if i % 2 == 0 {
                        BlockStage::HandshakeSyn
                    } else {
                        BlockStage::Dns
                    }),
                    packets: 1,
                    bytes: 64,
                },
            );
        }
        analytics.record_allowed_bandwidth(now, "local/browser", "Browser", "/usr/bin/browser", 50_000, 12_000);
        analytics.record_ebpf_delta(now, "local/telemetry-app", "TelemetryApp", "/usr/bin/telemetry", 5, 4, 2, 2, 2, 1200);

        let snap = analytics.snapshot(now, None);
        assert_eq!(snap.funnel.dns_blocked, 8);
        assert_eq!(snap.funnel.handshake_syn_blocked, 8);
        assert_eq!(snap.funnel.kernel_pre_handshake_blocked, 6);
        assert_eq!(snap.totals.blocked_attempts, 22);
        assert_eq!(snap.totals.blocked_bytes, 16 * 64 + 1200 + 4 * 60);
        assert_eq!(snap.totals.allowed_rx_bytes, 50_000);
        assert_eq!(snap.totals.retry_storm_apps, 1);
        assert_eq!(snap.apps[0].profile_key, "local/telemetry-app");
        assert!(snap.apps[0].retry_storm);
        assert_eq!(snap.timeline_10s.len(), 36);
        assert_eq!(snap.timeline_1m.len(), 30);
    }

    #[test]
    fn detects_periodic_beacon_cadence() {
        let analytics = AttemptAnalytics::new();
        let base = 1_700_000_000i64;
        for step in 0..7 {
            analytics.record_attempt(
                base + step * 10,
                AttemptEvent {
                    profile_key: "local/beacon".into(),
                    profile_name: "BeaconApp".into(),
                    binary_path: "/opt/beacon".into(),
                    target: "c2.example.net".into(),
                    allowed: false,
                    stage: Some(BlockStage::HandshakeSyn),
                    packets: 1,
                    bytes: 60,
                },
            );
        }
        let snap = analytics.snapshot(base + 65, Some("local/beacon"));
        assert_eq!(snap.apps.len(), 1);
        assert_eq!(snap.apps[0].beacon_interval_sec, Some(10));
        assert_eq!(snap.totals.beacon_apps, 1);
    }

    #[test]
    fn detects_trailing_beacon_after_burst_and_pause() {
        let analytics = AttemptAnalytics::new();
        let base = 1_700_000_000i64;
        // Initial 1s retry burst
        for i in 0..8 {
            analytics.record_attempt(
                base + i,
                AttemptEvent {
                    profile_key: "local/curl".into(),
                    profile_name: "Curl".into(),
                    binary_path: "/usr/bin/curl".into(),
                    target: "1.1.1.1:443".into(),
                    allowed: false,
                    stage: Some(BlockStage::KernelPreHandshake),
                    packets: 1,
                    bytes: 60,
                },
            );
        }
        // 25s pause, then 6 periodic 5s DNS blocks
        let t2 = base + 33;
        for step in 0..6 {
            analytics.record_attempt(
                t2 + step * 5,
                AttemptEvent {
                    profile_key: "local/curl".into(),
                    profile_name: "Curl".into(),
                    binary_path: "/usr/bin/curl".into(),
                    target: "doubleclick.net".into(),
                    allowed: false,
                    stage: Some(BlockStage::Dns),
                    packets: 1,
                    bytes: 72,
                },
            );
        }
        let snap = analytics.snapshot(t2 + 30, Some("local/curl"));
        assert_eq!(snap.apps.len(), 1);
        assert_eq!(snap.apps[0].beacon_interval_sec, Some(5));
        assert_eq!(snap.apps[0].dns_blocked, 6);
    }
}
