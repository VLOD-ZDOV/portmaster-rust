//! Fast 2-stage strategy benchmarking (fail-fast screening + confirmation),
//! parallel ByeDPI testing, live health probes, and persistent check results.

use crate::udp_probe::{Probe, VoiceTarget};
use std::collections::HashSet;
use std::io::Read;
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use crate::iptables_linux::set_autotune_probe_rules;
use crate::model::{
    AutoTuneCandidateResult, AutoTuneStatus, DpiDiagnosticReport, StrategyCheckResult,
    ZapretFlavor, ZapretProfile,
};
use crate::Zapret;

pub(crate) const YOUTUBE: &str = "www.youtube.com";
pub(crate) const YOUTUBE_VIDEO: &str = "redirector.googlevideo.com";
#[cfg(target_os = "linux")]
const YOUTUBE_16K_HOST: &str = "i.ytimg.com";
const YOUTUBE_16K_URL: &str = "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg";
const CAP16K_MIN_BYTES: usize = 18_000;
const CAP16K_READ_LIMIT: u64 = 48 * 1024;
pub(crate) const DISCORD: &str = "discord.com";
/// Public WebRTC STUN endpoints on UDP port 19302 (inside Discord's 19294-19344 voice range)
/// used to automatically verify Discord/WebRTC UDP reachability without joining a voice channel.
const STUN_VOICE_HOSTS: &[(&str, u16)] = &[
    ("stun.l.google.com", 19302),
    ("stun1.l.google.com", 19302),
    ("stun2.l.google.com", 19302),
];
const ROUNDS: usize = 3;
const BODY_LIMIT: u64 = 8192;
const BYEDPI_PARALLELISM: usize = 4;
const FAST_BANK_LIMIT: usize = 12;

/// Battle-tested ByeDPI strategies adapted from `romanvht/ByeByeDPI`'s
/// `proxytest_strategies.list`. `{sni}` is replaced with `www.google.com`,
/// unsupported `-At,r,s,c` is normalized to `-At,r,s`, and Linux-only `-S`
/// (`--md5sig`) is omitted on Windows.
const BYEBYEDPI_RAW_STRATEGIES: &[&str] = &[
    "-d1 -d3:5:3+s -r1+s -a1",
    "-o1 -r1+s -s1+s -d3+s -a1",
    "-o1 -r-5+se -a1",
    "-s1 -d3+s -a1 -At,r,s,c -r1+s -a1",
    "-d1 -s1+s -r1+s -f-1 -t8 -a1",
    "-f-1 -t8 -n {sni} -a1",
    "-q1 -r25+s -a1",
    "-o1+s -d3+s -a1",
    "-d1 -s1+s -d3+s -s6+s -d9+s -s12+s -d15+s -s20+s -d25+s -s30+s -d35+s -a1",
    "-d1 -s1+s -d2+s -s3+s -d6+s -s12+s -d14+s -s20+s -d24+s -s30+s -a1",
    "-d1 -s1+s -s3+s -s6+s -s9+s -s12+s -s15+s -s20+s -s30+s -a1",
    "-o1 -a1 -At,r,s,c -f-1 -a1 -At,r,s,c -d1+sm -a1 -At,r,s,c -n {sni} -Qr -f1 -d1+sm -s2+sm -S -a1",
    "-o1 -a1 -At,r,s,c -f-1 -a1 -At,r,s,c -o1 -a1 -At,r,s,c -r1+s -f-1 -t6 -a1",
    "-f-1 -Qr -a1 -At,r,s,c -r1+s -d8+s -a1",
    "-n {sni} -Qr -f-1 -r1+s -a1",
    "-n {sni} -Qr -d1 -f-1 -a1",
    "-n {sni} -Qr -s1+sm -f-204 -a1 -At,r,s,c -d1 -s3+s -s5+s -a1 -At,r,s,c -o2 -f-43 -a1 -At,r,s,c -r6 -Mh -s1+s -s3+sm -a1",
    "-n {sni} -Qr -f-205 -a1 -At,r,s,c -s1:3:2+sm -a1 -At,r,s,c -s5:8:2+sm -a1 -At,r,s,c -d3 -q7 -r6 -Mh -f-43 -a1",
    "-s3:5:2+sm -f-200 -Qr -a1 -At,r,s,c -d1 -s4+sm -s8+sm -d10:3:4+sm -a1 -At,r,s,c -o2 -f-30 -At,r,s,c -Mh -r6+s -s2:7:2+sm -s16:6:3+sm -f-250 -a1 -At,r,s,c -s3+sm -s6+sm -s7+sm -q30+sm -a1",
    "-q2 -s4 -s3+s -r3+s -s5+s -s6+s -s7+s -s9+s -Mh,d,r -a1 -At,r,s,c -s2+s -r2+s -d4+s -d5+s -s6+s -s7+s -d8+s -a1",
    "-o1 -a1 -At,r,s,c -s1 -s5+s -s10+s -s15+s -s20+s -r1+s -a1 -At,r,s,c -s1 -s5+s -s10+s -s15+s -s20+s -a1",
    "-d1+s -s50+s -a1 -At,r,s,c -f20 -r2+s -a1 -At,r,s,c -d2 -s1+s -s5+s -s10+s -s15+s -s25+s -s35+s -s50+s -s60+s -a1",
    "-d1 -q2 -a1 -At,r,s,c -s5 -o1+s -d3+s -s6+s -d9+s -s12+s -d15+s -s20+s -d25+s -s30+s -d35+s -a1",
    "-f1+nm -t6 -a1 -At,r,s,c -s1+sm -a1 -At,r,s,c -s5+sm -a1 -At,r,s,c -d3 -q7 -r6 -Mh -a1",
    "-d1 -d3+s -s5+s -d6+s -s7+s -d8+s -s10+s -a1 -t12 -At,r,s,c -r6",
    "-o1 -r-5+se -a1 -At,r,s,c -d1 -n {sni} -Qr -f-1 -a1",
    "-d1 -s1+s -o2+s -r1+s -e1 -m1 -f-1 -t2 -a1",
    "-d1 -o2 -a1 -At,r,s,c -o1 -a1 -At,r,s,c -f-1 -r1+s -a1",
    "-f-1 -n {sni} -Qr -r6 -t4 -a1",
    "-s4+s -r9+s -a1",
    "-o1 -a1 -At,r,s,c -f1+nm -t6 -a1",
    "-o1 -a1 -At,r,s,c -d1 -a1",
];

fn normalize_byebyedpi_args(raw: &str) -> Vec<String> {
    let replaced = raw
        .replace("{sni}", "www.google.com")
        .replace("-At,r,s,c", "-At,r,s");
    let mut tokens: Vec<String> = replaced.split_whitespace().map(str::to_string).collect();
    if cfg!(windows) {
        let had_s = tokens.iter().any(|t| t == "-S" || t == "--md5sig");
        tokens.retain(|t| t != "-S" && t != "--md5sig");
        if had_s
            && !tokens
                .iter()
                .any(|t| t == "-t" || t.starts_with("-t") || t.starts_with("--ttl"))
        {
            tokens.insert(0, "-t8".to_string());
        }
    }
    tokens
}

/// Returns the curated ByeByeDPI strategy bank sanitized for `ciadpi` v0.17.3.
pub fn byedpi_strategy_bank() -> Vec<ZapretProfile> {
    BYEBYEDPI_RAW_STRATEGIES
        .iter()
        .enumerate()
        .map(|(idx, raw)| {
            let args = normalize_byebyedpi_args(raw);
            let label = args.iter().take(6).cloned().collect::<Vec<_>>().join(" ");
            ZapretProfile {
                id: format!("byedpi-tune-{:02}", idx + 1),
                name: format!("ByeByeDPI #{:02} ({label})", idx + 1),
                flavor: ZapretFlavor::ByeDpi,
                description: raw.replace("{sni}", "www.google.com"),
                args,
                tcp_ports: "80,443,2053,2083,2087,2096,8443".to_string(),
                udp_ports: "443,19294-19344,50000-65535".to_string(),
                hostlist: Vec::new(),
                game_filter: false,
                builtin: false,
                source_file: None,
                last_check: None,
            }
        })
        .collect()
}

/// Snapshot of an accepted, still active Discord UDP connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceFlow {
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub started: i64,
    pub received: u64,
    pub direct: bool,
}

type VoiceSource = Box<dyn Fn() -> Option<VoiceFlow> + Send + Sync>;

/// Coordinates background strategy benchmarking and cancellation.
pub struct AutoTuneController {
    pub status: Mutex<AutoTuneStatus>,
    pub cancel: AtomicBool,
    listening: AtomicBool,
    voice: Mutex<Option<VoiceTarget>>,
    source: std::sync::OnceLock<VoiceSource>,
}

impl Default for AutoTuneController {
    fn default() -> Self {
        Self {
            status: Mutex::new(AutoTuneStatus::default()),
            cancel: AtomicBool::new(false),
            listening: AtomicBool::new(false),
            voice: Mutex::new(None),
            source: std::sync::OnceLock::new(),
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Options {
    pub seed: Option<u32>,
    pub quic: bool,
    pub voice: bool,
}

impl AutoTuneController {
    pub fn waiting_for_voice(&self) -> bool {
        self.listening.load(Ordering::Acquire)
    }

    pub fn observe_voice(&self, addr: SocketAddr, data: &[u8]) {
        if let Some(target) = VoiceTarget::from_request(addr, data) {
            let mut voice = self.voice.lock().unwrap_or_else(|e| e.into_inner());
            if self.listening.swap(false, Ordering::AcqRel) {
                *voice = Some(target);
            }
        }
    }

    pub fn set_voice_source(&self, source: VoiceSource) {
        let _ = self.source.set(source);
    }

    fn flow(&self) -> Option<VoiceFlow> {
        self.source.get().and_then(|source| source())
    }

    pub(crate) fn snapshot(&self) -> AutoTuneStatus {
        let mut st = self
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if st.running
            && matches!(st.voice_state.as_str(), "looking" | "missing")
            && (self.flow().is_some()
                || self
                    .voice
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some())
        {
            st.voice_state = "found".to_owned();
        }
        st
    }

    fn voice_state(&self, state: &str) {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .voice_state = state.into();
    }

    fn clear_voice(&self) {
        self.listening.store(false, Ordering::Release);
        self.voice.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

#[derive(Default, Copy, Clone)]
struct DatagramTests {
    quic: bool,
    voice: bool,
}

impl DatagramTests {
    fn count(self) -> usize {
        usize::from(self.quic) + usize::from(self.voice)
    }
}

#[cfg(target_os = "linux")]
static PROBE_LOCK: Mutex<()> = Mutex::new(());

struct ProbeRoute {
    #[cfg(target_os = "linux")]
    udp: Option<u16>,
    #[cfg(target_os = "linux")]
    live: Option<SocketAddr>,
    #[cfg(target_os = "linux")]
    rules: Option<(std::sync::MutexGuard<'static, ()>, bool, Vec<String>)>,
}

impl ProbeRoute {
    fn new(
        proxy: Option<u16>,
        watchdog: bool,
        youtube: bool,
        discord: bool,
        include_video: bool,
    ) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        if proxy.is_none() {
            let lock = PROBE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let mut ips = Vec::new();
            let hosts = [
                (YOUTUBE, youtube),
                (YOUTUBE_VIDEO, youtube && include_video),
                (YOUTUBE_16K_HOST, youtube),
                (DISCORD, discord),
            ];
            for (host, enabled) in hosts {
                if !enabled {
                    continue;
                }
                let Ok(addresses) = (host, 443).to_socket_addrs() else {
                    if host == YOUTUBE_VIDEO || host == YOUTUBE_16K_HOST {
                        continue;
                    }
                    return Err(format!("{host}: DNS resolution failed"));
                };
                let mut found = false;
                for address in addresses {
                    found = true;
                    let ip = address.ip().to_string();
                    if !ips.contains(&ip) {
                        ips.push(ip);
                    }
                }
                if !found && host != YOUTUBE_VIDEO && host != YOUTUBE_16K_HOST {
                    return Err(format!("{host}: DNS returned no addresses"));
                }
            }
            let route = Self {
                rules: Some((lock, watchdog, ips)),
                udp: None,
                live: None,
            };
            if !route.install(true) {
                return Err("failed to install NFQUEUE probe rules".into());
            }
            return Ok(route);
        }
        let _ = (proxy, watchdog, youtube, discord, include_video);
        Ok(Self {
            #[cfg(target_os = "linux")]
            udp: None,
            #[cfg(target_os = "linux")]
            live: None,
            #[cfg(target_os = "linux")]
            rules: None,
        })
    }

    #[cfg(target_os = "linux")]
    fn install(&self, enable: bool) -> bool {
        if let (Some(port), Some((_, watchdog, ips))) = (self.udp, &self.rules) {
            if let Some(local) = self.live {
                return crate::iptables_linux::set_voice_rules(ips, local, port, *watchdog, enable);
            }
            return crate::iptables_linux::set_udp_probe_rules(ips, port, *watchdog, enable);
        }
        match &self.rules {
            Some((_, true, ips)) => crate::iptables_linux::set_watchdog_probe_rules(ips, enable),
            Some((_, false, ips)) => set_autotune_probe_rules(ips, enable),
            None => true,
        }
    }

    fn packets(&self) -> Result<Option<u64>, String> {
        #[cfg(target_os = "linux")]
        if let Some((_, watchdog, ips)) = &self.rules {
            return crate::iptables_linux::probe_packets(*watchdog, ips)
                .map(Some)
                .ok_or_else(|| "cannot verify NFQUEUE counters".into());
        }
        Ok(None)
    }
}

impl Drop for ProbeRoute {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        self.install(false);
    }
}

fn udp_check(proxy: Option<u16>, watchdog: bool, probe: Probe) -> Result<u64, String> {
    let addr = match probe {
        Probe::Voice(target) => target.addr,
        Probe::Quic(host) => (host, 443)
            .to_socket_addrs()
            .map_err(|e| e.to_string())?
            .min_by_key(|a| a.is_ipv6())
            .ok_or("no QUIC destination")?,
    };
    #[cfg(target_os = "linux")]
    let route = if proxy.is_none() {
        let lock = PROBE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let route = ProbeRoute {
            rules: Some((lock, watchdog, vec![addr.ip().to_string()])),
            udp: Some(addr.port()),
            live: None,
        };
        if !route.install(true) {
            return Err("failed to route UDP probe".into());
        }
        Some(route)
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let route: Option<ProbeRoute> = {
        let _ = watchdog;
        None
    };
    let packets = || {
        route
            .as_ref()
            .map(ProbeRoute::packets)
            .transpose()
            .map(Option::flatten)
    };
    let before = packets()?;
    let ms = crate::udp_probe::run(proxy, addr, probe)?;
    if before.is_some() && packets()? <= before {
        return Err("no UDP traffic through NFQUEUE".into());
    }
    Ok(ms)
}

#[cfg(target_os = "linux")]
fn same_socket(a: VoiceFlow, b: VoiceFlow) -> bool {
    a.started == b.started && a.local == b.local && a.remote == b.remote && b.direct
}

#[cfg(target_os = "linux")]
fn observe_exchange(
    ctrl: &AutoTuneController,
    flow: VoiceFlow,
    mut packets: impl FnMut() -> Result<u64, String>,
    timeout: Duration,
) -> Result<u64, String> {
    let start = Instant::now();
    let mut baseline = None;
    while start.elapsed() < timeout {
        if ctrl.cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        if let Some(now) = ctrl.flow() {
            if !same_socket(flow, now) {
                return Err("voice socket changed".into());
            }
            if let Some(rx) = baseline {
                if now.received > rx {
                    return Ok(start.elapsed().as_millis().max(1) as u64);
                }
            } else if packets()? > 0 {
                baseline = Some(now.received);
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(if baseline.is_some() {
        "voice UDP sent but no new reply"
    } else {
        "no voice traffic through candidate queue"
    }
    .into())
}

#[cfg(target_os = "linux")]
fn live_voice(ctrl: &AutoTuneController, flow: VoiceFlow, watchdog: bool) -> Result<u64, String> {
    let lock = PROBE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let route = ProbeRoute {
        rules: Some((lock, watchdog, vec![flow.remote.ip().to_string()])),
        udp: Some(flow.remote.port()),
        live: Some(flow.local),
    };
    if !route.install(true) {
        return Err("failed to route voice socket".into());
    }
    observe_exchange(
        ctrl,
        flow,
        || {
            route
                .packets()?
                .ok_or_else(|| "missing voice queue counter".into())
        },
        Duration::from_secs(6),
    )
}

fn resolve_stun_voice_addr() -> Option<SocketAddr> {
    for &(host, port) in STUN_VOICE_HOSTS {
        if let Ok(mut addrs) = (host, port).to_socket_addrs() {
            // Prefer IPv4 for broad ISP/SOCKS5 compatibility.
            let mut v6_fallback = None;
            for addr in addrs.by_ref() {
                if addr.is_ipv4() {
                    return Some(addr);
                }
                if v6_fallback.is_none() {
                    v6_fallback = Some(addr);
                }
            }
            if let Some(addr) = v6_fallback {
                return Some(addr);
            }
        }
    }
    None
}

fn voice_check(
    ctrl: &AutoTuneController,
    proxy: Option<u16>,
    watchdog: bool,
    ports: &str,
) -> Result<(u64, bool), String> {
    let in_scope = |addr: SocketAddr| {
        crate::port_matches_ranges(&crate::parse_port_ranges(ports), addr.port())
    };
    if ctrl.cancel.load(Ordering::Acquire) {
        return Err("cancelled".into());
    }
    let flow = ctrl.flow();
    let target = *ctrl.voice.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(native) = target.filter(|t| flow.is_none_or(|f| f.remote == t.addr)) {
        if in_scope(native.addr) {
            ctrl.voice_state("discovery");
            return udp_check(proxy, watchdog, Probe::Voice(native)).map(|ms| (ms, false));
        }
    }
    if let Some(socket) = flow {
        if in_scope(socket.remote) {
            #[cfg(target_os = "linux")]
            if proxy.is_none() && socket.direct {
                ctrl.voice_state("live");
                let sample = live_voice(ctrl, socket, watchdog);
                return sample.map(|ms| (ms, true));
            }
            ctrl.voice_state("stun");
            return udp_check(
                proxy,
                watchdog,
                Probe::Voice(VoiceTarget::stun(socket.remote)),
            )
            .map(|ms| (ms, false));
        }
    }
    // No active voice channel required: probe WebRTC STUN on Discord UDP port 19302 automatically.
    let stun_addr = resolve_stun_voice_addr()
        .ok_or_else(|| "STUN DNS resolution failed".to_string())?;
    if !in_scope(stun_addr) {
        return Err("UDP voice port 19302 outside strategy scope".into());
    }
    ctrl.voice_state("stun");
    udp_check(proxy, watchdog, Probe::Voice(VoiceTarget::stun(stun_addr))).map(|ms| (ms, false))
}

pub(crate) fn quic_host(
    profile: &ZapretProfile,
    includes: &[String],
    excludes: &[String],
) -> Option<&'static str> {
    [YOUTUBE, YOUTUBE_VIDEO]
        .into_iter()
        .find(|host| covers_service(profile, host, includes, excludes, true))
}

pub(crate) fn verify_udp(
    ctrl: &AutoTuneController,
    proxy: Option<u16>,
    profile: &ZapretProfile,
    desired: &crate::AppliedState,
) -> Result<(), String> {
    let (quic, voice) = {
        let st = ctrl.status.lock().unwrap_or_else(|e| e.into_inner());
        (
            st.targets.iter().any(|s| s == "quic"),
            st.targets.iter().any(|s| s == "voice"),
        )
    };
    if quic {
        let host = quic_host(profile, &desired.custom_hostlist, &desired.exclude_hostlist)
            .ok_or("QUIC target no longer covered")?;
        udp_check(proxy, true, Probe::Quic(host))?;
    }
    if voice {
        // Voice STUN is merged into Discord verification; report status cleanly without
        // rolling back a working HTTPS strategy when public STUN is blocked or out of scope.
        let result = voice_check(ctrl, proxy, true, &profile.udp_ports);
        ctrl.voice_state(match &result {
            Ok(_) => "ok",
            Err(e) if e.contains("outside strategy") => "scope",
            Err(_) => "failed",
        });
    }
    Ok(())
}

fn host_matches(host: &str, entry: &str) -> bool {
    let domain = entry.trim().trim_end_matches('.').to_ascii_lowercase();
    host == domain || host.strip_suffix(&domain).is_some_and(|s| s.ends_with('.'))
}

pub(crate) fn covers(
    profile: &ZapretProfile,
    host: &str,
    includes: &[String],
    excludes: &[String],
) -> bool {
    covers_service(profile, host, includes, excludes, false)
}

fn covers_service(
    profile: &ZapretProfile,
    host: &str,
    includes: &[String],
    excludes: &[String],
    udp: bool,
) -> bool {
    let ports = crate::parse_port_ranges(if udp {
        &profile.udp_ports
    } else {
        &profile.tcp_ports
    });
    if !crate::port_matches_ranges(&ports, 443) || excludes.iter().any(|s| host_matches(host, s)) {
        return false;
    }
    let listed = |s: &String| host_matches(host, s);
    let in_file = |path: &str| -> Option<bool> {
        let info = std::fs::metadata(path).ok()?;
        if !info.is_file() || info.len() > 8 * 1024 * 1024 {
            return None;
        }
        Some(
            std::fs::read_to_string(path)
                .ok()?
                .lines()
                .any(|s| host_matches(host, s)),
        )
    };
    if !profile.hostlist.is_empty() && !profile.hostlist.iter().chain(includes).any(listed) {
        return false;
    }
    if profile.flavor.uses_local_proxy() {
        return includes.is_empty() || profile.hostlist.iter().chain(includes).any(listed);
    }
    profile
        .args
        .split(|a| a == "--new" || a.starts_with("--new="))
        .any(|section| {
            let (tcp, datagram) = crate::extract_ports_from_args(section);
            if !crate::port_matches_ranges(
                &crate::parse_port_ranges(if udp { &datagram } else { &tcp }),
                443,
            ) {
                return false;
            }
            if !section.iter().any(|a| a.starts_with("--lua-desync=")) {
                return false;
            }
            let mut restricted = !includes.is_empty() || !profile.hostlist.is_empty();
            let mut matched = includes.iter().chain(&profile.hostlist).any(listed);
            for arg in section {
                if let Some(domains) = arg.strip_prefix("--hostlist-domains=") {
                    restricted = true;
                    matched |= domains.split(',').any(|s| host_matches(host, s));
                } else if let Some(file) = arg.strip_prefix("--hostlist=") {
                    restricted = true;
                    matched |= in_file(file).unwrap_or(false);
                } else if let Some(file) = arg.strip_prefix("--hostlist-exclude=") {
                    if in_file(file).unwrap_or(true) {
                        return false;
                    }
                } else if let Some(domains) = arg.strip_prefix("--hostlist-exclude-domains=") {
                    if domains.split(',').any(|d| host_matches(host, d)) {
                        return false;
                    }
                } else if arg.starts_with("--ipset=") {
                    return false;
                }
            }
            !restricted || matched
        })
}

fn compute_median(mut values: Vec<u64>) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some((values[mid - 1] + values[mid]) / 2)
    }
}

fn validate_response(
    host: &str,
    status: u16,
    length: Option<u64>,
    body: &[u8],
) -> Result<(), String> {
    if body.len() as u64 > BODY_LIMIT || length.is_some_and(|len| len != body.len() as u64) {
        return Err("truncated or oversized response".into());
    }
    if host == YOUTUBE && status == 204 && body.is_empty() {
        return Ok(());
    }
    if host == YOUTUBE_VIDEO && status == 200 && !body.is_empty() {
        return Ok(());
    }
    if host == DISCORD && status == 200 {
        let value: serde_json::Value =
            serde_json::from_slice(body).map_err(|_| "invalid gateway JSON")?;
        if matches!(
            value.get("url").and_then(|v| v.as_str()),
            Some("wss://gateway.discord.gg" | "wss://gateway.discord.gg/")
        ) {
            return Ok(());
        }
    }
    Err(format!("{host}: unexpected HTTP {status} or payload"))
}

fn probe(agent: &ureq::Agent, route: &ProbeRoute, host: &str) -> Result<u64, String> {
    let url = match host {
        YOUTUBE => "https://www.youtube.com/generate_204",
        YOUTUBE_VIDEO => "https://redirector.googlevideo.com/report_mapping",
        _ => "https://discord.com/api/v10/gateway",
    };
    let before = route.packets()?;
    let start = Instant::now();
    let mut resp = agent
        .get(url)
        .header("Connection", "close")
        .header("Accept-Encoding", "identity")
        .header("User-Agent", "Portmaster-DPI-Probe")
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let length = resp
        .headers()
        .get("content-length")
        .map(|v| {
            v.to_str()
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or("invalid Content-Length")
        })
        .transpose()?;
    let mut body = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(BODY_LIMIT + 1)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    let latency = start.elapsed().as_millis().max(1) as u64;
    validate_response(host, status, length, &body)?;
    if let Some(before) = before {
        if route.packets()?.is_none_or(|after| after <= before) {
            return Err(format!("{host}: no traffic observed through NFQUEUE"));
        }
    }
    Ok(latency)
}

/// Verifies that the connection is not truncated at the common 16 KiB DPI cap.
fn probe_16kb_cap(agent: &ureq::Agent) -> Result<u64, String> {
    let start = Instant::now();
    let mut resp = agent
        .get(YOUTUBE_16K_URL)
        .header("Connection", "close")
        .header("User-Agent", "Portmaster-DPI-Probe")
        .call()
        .map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("16KB check: HTTP {status}"));
    }
    let mut body = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(CAP16K_READ_LIMIT)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() < CAP16K_MIN_BYTES {
        return Err(format!(
            "16KB DPI cap detected (only {} bytes received)",
            body.len()
        ));
    }
    Ok(start.elapsed().as_millis().max(1) as u64)
}

/// Runs a quick direct diagnostic (without bypass) to identify ISP blocking type.
pub fn diagnose_network() -> DpiDiagnosticReport {
    let checked_at = crate::now_unix();
    let internet_ok = check_internet_online();
    if !internet_ok {
        return DpiDiagnosticReport {
            checked_at,
            internet_ok: false,
            youtube_tls_ok: false,
            youtube_error: Some("offline".into()),
            cap16k_ok: false,
            cap16k_error: Some("offline".into()),
            discord_tls_ok: false,
            discord_error: Some("offline".into()),
            summary_en: "No internet connectivity detected.".into(),
            summary_ru: "Нет подключения к интернету.".into(),
        };
    }
    let Some(agent) = build_quick_agent(None, Duration::from_millis(2600)) else {
        return DpiDiagnosticReport {
            checked_at,
            internet_ok: true,
            youtube_tls_ok: false,
            youtube_error: Some("probe error".into()),
            cap16k_ok: false,
            cap16k_error: None,
            discord_tls_ok: false,
            discord_error: None,
            summary_en: "Diagnostic probe failed to initialize.".into(),
            summary_ru: "Не удалось инициализировать диагностику.".into(),
        };
    };
    let noop_route = ProbeRoute {
        #[cfg(target_os = "linux")]
        udp: None,
        #[cfg(target_os = "linux")]
        live: None,
        #[cfg(target_os = "linux")]
        rules: None,
    };
    let yt_res = probe(&agent, &noop_route, YOUTUBE);
    let cap_res = probe_16kb_cap(&agent);
    let dc_res = probe(&agent, &noop_route, DISCORD);

    let yt_ok = yt_res.is_ok();
    let cap_ok = cap_res.is_ok();
    let dc_ok = dc_res.is_ok();

    let (summary_ru, summary_en) = if yt_ok && cap_ok && dc_ok {
        (
            "Блокировок YouTube и Discord напрямую не обнаружено (или обход уже активен).".into(),
            "No direct blocking detected for YouTube or Discord (or bypass is already active).".into(),
        )
    } else if yt_ok && !cap_ok {
        (
            "Обнаружено замедление / обрыв после 16 КБ (ТСПУ 16KB cap). Рекомендуется Portmaster DPI (Rust) с TLS Record Split или Zapret v2.".into(),
            "16 KiB DPI throttling/cap detected. Portmaster DPI (Rust) with TLS Record Split or Zapret v2 recommended.".into(),
        )
    } else {
        (
            format!(
                "Обнаружена блокировка DPI: YouTube {}, 16KB {}, Discord {}. Запустите автоподбор стратегий.",
                if yt_ok { "ОК" } else { "заблокирован" },
                if cap_ok { "ОК" } else { "режется" },
                if dc_ok { "ОК" } else { "заблокирован" },
            ),
            format!(
                "ISP DPI blocking detected: YouTube {}, 16KB {}, Discord {}. Run Strategy Auto-Tune.",
                if yt_ok { "OK" } else { "blocked" },
                if cap_ok { "OK" } else { "capped" },
                if dc_ok { "OK" } else { "blocked" },
            ),
        )
    };

    DpiDiagnosticReport {
        checked_at,
        internet_ok: true,
        youtube_tls_ok: yt_ok,
        youtube_error: yt_res.err(),
        cap16k_ok: cap_ok,
        cap16k_error: cap_res.err(),
        discord_tls_ok: dc_ok,
        discord_error: dc_res.err(),
        summary_en,
        summary_ru,
    }
}

/// Quick connectivity check against neutral endpoints so Watchdog does not
/// thrash strategies when the user's internet connection is simply down.
pub(crate) fn check_internet_online() -> bool {
    let Some(agent) = build_quick_agent(None, Duration::from_millis(1800)) else {
        return true;
    };
    for url in [
        "https://cp.cloudflare.com/generate_204",
        "https://connectivitycheck.gstatic.com/generate_204",
    ] {
        if let Ok(resp) = agent
            .get(url)
            .header("Connection", "close")
            .header("User-Agent", "Portmaster-Connectivity")
            .call()
        {
            if matches!(resp.status().as_u16(), 200 | 204) {
                return true;
            }
        }
    }
    false
}

/// Live reachability report for YouTube and Discord.
#[derive(Debug, Clone, Default)]
pub struct LiveHealthReport {
    pub youtube_ok: bool,
    pub youtube_ms: Option<u64>,
    pub youtube_error: Option<String>,
    pub discord_ok: bool,
    pub discord_ms: Option<u64>,
    pub discord_error: Option<String>,
}

fn build_quick_agent(proxy_port: Option<u16>, timeout: Duration) -> Option<ureq::Agent> {
    let mut cfg = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false);
    if let Some(port) = proxy_port {
        let proxy_url = format!("socks5://127.0.0.1:{port}");
        let proxy = ureq::Proxy::new(&proxy_url).ok()?;
        cfg = cfg.proxy(Some(proxy));
    }
    Some(cfg.build().into())
}

impl LiveHealthReport {
    pub(crate) fn unavailable(reason: String) -> Self {
        Self {
            youtube_error: Some(reason.clone()),
            discord_error: Some(reason),
            ..Self::default()
        }
    }

    pub(crate) fn meets(&self, yt: bool, dc: bool) -> bool {
        (yt || dc) && (!yt || self.youtube_ok) && (!dc || self.discord_ok)
    }
}

pub(crate) fn probe_live_health(
    proxy_port: Option<u16>,
    yt: bool,
    dc: bool,
) -> Option<LiveHealthReport> {
    let agent = build_quick_agent(proxy_port, Duration::from_millis(2800))?;
    let route = ProbeRoute::new(proxy_port, true, yt, dc, false).ok()?;
    let mut report = LiveHealthReport::default();
    if yt {
        match probe(&agent, &route, YOUTUBE) {
            Ok(ms) => {
                report.youtube_ok = true;
                report.youtube_ms = Some(ms);
            }
            Err(e) => report.youtube_error = Some(e),
        }
    }
    if dc {
        match probe(&agent, &route, DISCORD) {
            Ok(ms) => {
                report.discord_ok = true;
                report.discord_ms = Some(ms);
            }
            Err(e) => report.discord_error = Some(e),
        }
    }
    Some(report)
}

/// Queries an external IP echo service directly or through a local SOCKS5 port.
pub fn probe_external_ip(proxy_port: Option<u16>) -> Option<String> {
    let agent = build_quick_agent(proxy_port, Duration::from_millis(2500))?;
    let mut resp = agent
        .get("https://api.ipify.org?format=json")
        .header("User-Agent", "Portmaster-SelfTest")
        .call()
        .ok()?;
    let body = resp.body_mut().read_to_string().ok()?;
    let val: serde_json::Value = serde_json::from_str(&body).ok()?;
    val.get("ip")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn failed_candidate(
    prof: &ZapretProfile,
    flavor: ZapretFlavor,
    err_msg: String,
    total_checks: usize,
) -> AutoTuneCandidateResult {
    AutoTuneCandidateResult {
        profile_id: prof.id.clone(),
        name: prof.name.clone(),
        flavor: flavor.as_str().to_string(),
        youtube_ok: false,
        youtube_ms: None,
        youtube_error: Some(err_msg.clone()),
        video_ok: false,
        video_ms: None,
        video_error: None,
        cap16k_ok: false,
        cap16k_ms: None,
        discord_ok: false,
        discord_ms: None,
        discord_error: Some(err_msg),
        quic_ms: None,
        quic_host: None,
        quic_error: None,
        voice_ms: None,
        voice_live: false,
        voice_error: None,
        passed_checks: 0,
        total_checks,
        success_percent: 0,
        median_ms: None,
        p95_ms: None,
        generation: 0,
        profile: Some(prof.clone()),
        args: prof.args.clone(),
        score: -1000,
    }
}

pub fn start_autotune(
    zapret: Arc<Zapret>,
    flavor: ZapretFlavor,
    test_youtube: bool,
    test_discord: bool,
    auto_apply: bool,
) -> crate::Result<AutoTuneStatus> {
    start_autotune_with_mode(zapret, flavor, "fast", test_youtube, test_discord, auto_apply)
}

pub fn start_autotune_with_mode(
    zapret: Arc<Zapret>,
    flavor: ZapretFlavor,
    mode: &str,
    test_youtube: bool,
    test_discord: bool,
    auto_apply: bool,
) -> crate::Result<AutoTuneStatus> {
    start_seeded(
        zapret,
        flavor,
        mode,
        test_youtube,
        test_discord,
        auto_apply,
        Options::default(),
    )
}

// Round robin keeps the first results useful even with a large Flowseal pack.
fn preset_pool(profiles: Vec<ZapretProfile>, byedpi: bool, native: bool) -> Vec<ZapretProfile> {
    let mut groups: [Vec<_>; 4] = Default::default();
    for profile in profiles {
        let index = match profile.flavor {
            ZapretFlavor::Native => 0,
            ZapretFlavor::ByeDpi if byedpi => 1,
            ZapretFlavor::Zapret2 if native => 2,
            ZapretFlavor::Flowseal if native => 3,
            _ => continue,
        };
        groups[index].push(profile);
    }
    let mut groups = groups.map(Vec::into_iter);
    let mut out = Vec::new();
    while groups.iter().any(|g| g.len() > 0) {
        out.extend(groups.iter_mut().filter_map(Iterator::next));
    }
    out
}

/// Benchmarks a single strategy on demand and persists its result in `ZapretStore`.
pub fn check_single_profile(
    zapret: &Arc<Zapret>,
    profile_id: &str,
    flavor_opt: Option<ZapretFlavor>,
    youtube: bool,
    discord: bool,
    quic: bool,
) -> crate::Result<StrategyCheckResult> {
    if !youtube && !discord {
        return Err(crate::Error::InvalidRequest(
            "select YouTube or Discord".into(),
        ));
    }
    {
        let st = zapret
            .autotune
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if st.running {
            return Err(crate::Error::InvalidRequest(
                "auto-tune is currently running".into(),
            ));
        }
    }
    let profile = zapret
        .list_profiles()
        .into_iter()
        .find(|p| p.id == profile_id && flavor_opt.is_none_or(|f| f == p.flavor))
        .ok_or_else(|| crate::Error::ProfileNotFound(profile_id.to_string()))?;

    let desired = zapret.current_desired_state(zapret.is_enabled());
    let was_running = zapret.manager.is_running();
    let suspend = cfg!(windows) && was_running && !profile.flavor.uses_local_proxy();
    if suspend {
        zapret.suspend_for_autotune();
    }

    let udp = DatagramTests { quic, voice: false };
    let total_checks = ROUNDS * (usize::from(youtube) + usize::from(discord))
        + usize::from(youtube)
        + udp.count();
    let result = benchmark(zapret, &profile, &desired, youtube, discord, udp)
        .unwrap_or_else(|err| failed_candidate(&profile, profile.flavor, err, total_checks));

    if suspend && zapret.should_run() {
        let _ = zapret.reconcile_from_config();
    }

    let persisted = StrategyCheckResult::from_candidate(&result, crate::now_unix());
    let _ = zapret.store.upsert_check(persisted.clone());
    Ok(persisted)
}

type CandidateSeenKey = (ZapretFlavor, Vec<String>, String, String, Vec<String>);

fn filter_eligible_candidates(
    list: &mut Vec<ZapretProfile>,
    seen: &mut HashSet<CandidateSeenKey>,
    desired: &crate::AppliedState,
    test_youtube: bool,
    test_discord: bool,
    quic: bool,
) {
    list.retain(|p| {
        let eligible = |host| covers(p, host, &desired.custom_hostlist, &desired.exclude_hostlist);
        (!test_youtube || eligible(YOUTUBE))
            && (!test_discord || eligible(DISCORD))
            && (!quic
                || quic_host(p, &desired.custom_hostlist, &desired.exclude_hostlist).is_some())
            && seen.insert((
                p.flavor,
                p.args.clone(),
                p.tcp_ports.clone(),
                p.udp_ports.clone(),
                p.hostlist.clone(),
            ))
    });
}

pub(crate) fn start_seeded(
    zapret: Arc<Zapret>,
    flavor: ZapretFlavor,
    mode: &str,
    test_youtube: bool,
    test_discord: bool,
    auto_apply: bool,
    options: Options,
) -> crate::Result<AutoTuneStatus> {
    let Options { seed, quic, voice: voice_opt } = options;
    if quic && !test_youtube {
        return Err(crate::Error::InvalidRequest(
            "QUIC requires YouTube".into(),
        ));
    }
    if !test_youtube && !test_discord {
        return Err(crate::Error::InvalidRequest(
            "select YouTube or Discord".into(),
        ));
    }
    // Discord voice/WebRTC STUN is merged directly into Discord verification without
    // requiring the user to manually join a voice channel.
    let voice = test_discord && (voice_opt || test_discord);
    struct RunningGuard<'a> {
        status: &'a std::sync::Mutex<AutoTuneStatus>,
        armed: bool,
    }
    impl Drop for RunningGuard<'_> {
        fn drop(&mut self) {
            if self.armed {
                self.status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .running = false;
            }
        }
    }

    {
        let mut st = zapret
            .autotune
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if st.running {
            return Err(crate::Error::InvalidRequest(
                "auto-tune is already running".into(),
            ));
        }
        zapret.autotune.cancel.store(false, Ordering::Release);
        st.running = true;
    }
    let mut guard = RunningGuard {
        status: &zapret.autotune.status,
        armed: true,
    };

    let normalized_mode = match mode.trim().to_ascii_lowercase().as_str() {
        "smart" | "auto" | "ultimate" => "smart",
        "generate" | "adaptive" | "gen" => "generate",
        "full" | "byebyedpi" | "all" => "full",
        _ => "fast",
    };
    let effective_seed = if matches!(normalized_mode, "generate" | "smart") {
        Some(seed.unwrap_or_else(rand::random))
    } else {
        seed
    };
    let has_byedpi = crate::byedpi_binary_path(&zapret.bin_dir).is_some();
    let has_zapret2 = crate::zapret2_binary_path(&zapret.bin_dir).is_some();
    let all_engines = normalized_mode == "smart" || (cfg!(target_os = "linux") && normalized_mode == "full");

    let mut candidates: Vec<ZapretProfile> = if normalized_mode == "smart" {
        // Phase 1: curated cross-engine screening (userspace Native + ByeDPI first, then Zapret2/Flowseal).
        let mut list = Vec::new();
        let all = zapret.list_profiles();
        let native_list: Vec<_> = all
            .iter()
            .filter(|p| p.flavor == ZapretFlavor::Native)
            .take(6)
            .cloned()
            .collect();
        let byedpi_list: Vec<_> = if has_byedpi {
            all.iter()
                .filter(|p| p.flavor == ZapretFlavor::ByeDpi)
                .take(4)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let z2_list: Vec<_> = if has_zapret2 {
            all.iter()
                .filter(|p| matches!(p.flavor, ZapretFlavor::Zapret2 | ZapretFlavor::Flowseal))
                .take(8)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        list.extend(native_list);
        if has_byedpi {
            list.extend(byedpi_list);
            add_bank_candidates(&mut list, test_youtube, test_discord, Some(8));
        }
        list.extend(z2_list);
        list
    } else if all_engines {
        preset_pool(zapret.list_profiles(), has_byedpi, has_zapret2)
    } else if flavor == ZapretFlavor::Zapret2 {
        // Include Flowseal presets alongside Zapret v2 since they share the nfqws2/winws2 engine.
        let mut list: Vec<ZapretProfile> = zapret
            .list_profiles()
            .into_iter()
            .filter(|p| matches!(p.flavor, ZapretFlavor::Zapret2 | ZapretFlavor::Flowseal))
            .collect();
        if normalized_mode == "fast" && list.len() > 14 {
            list.truncate(14);
        }
        list
    } else {
        zapret
            .list_profiles()
            .into_iter()
            .filter(|p| p.flavor == flavor)
            .collect()
    };

    if flavor == ZapretFlavor::ByeDpi && normalized_mode != "smart" {
        let first = candidates.len();
        let limit = if normalized_mode == "fast" {
            Some(FAST_BANK_LIMIT)
        } else {
            None
        };
        add_bank_candidates(&mut candidates, test_youtube, test_discord, limit);
        if quic {
            for p in &mut candidates[first..] {
                p.id.push_str("-quic");
                p.udp_ports = if p.udp_ports.is_empty() {
                    "443".into()
                } else {
                    format!("443,{}", p.udp_ports)
                };
                crate::ensure_byedpi_discord_udp_group(&mut p.args);
            }
        }
    }

    let desired = zapret.current_desired_state(zapret.is_enabled());
    let smart_hosts = if desired.smart_scope {
        crate::presets::default_smart_hostlist()
    } else {
        Vec::new()
    };
    if normalized_mode == "generate" {
        let gen_batch = crate::generator::generate_strategies(
            flavor,
            &candidates,
            effective_seed.unwrap_or(1),
            crate::generator::GENERATED_BATCH_SIZE,
            smart_hosts.clone(),
        );
        candidates.extend(gen_batch);
    }
    let mut seen: HashSet<CandidateSeenKey> = HashSet::new();
    filter_eligible_candidates(
        &mut candidates,
        &mut seen,
        &desired,
        test_youtube,
        test_discord,
        quic,
    );
    if candidates.is_empty() {
        return Err(crate::Error::InvalidRequest(format!(
            "no {} strategies cover the selected targets",
            if all_engines {
                "installed"
            } else {
                flavor.as_str()
            }
        )));
    }

    let mut targets = Vec::new();
    if test_youtube {
        targets.push("youtube".to_string());
    }
    if test_discord {
        targets.push("discord".to_string());
    }
    let http_count = targets.len();
    if quic {
        targets.push("quic".into());
    }
    if voice {
        targets.push("voice".into());
        zapret.autotune.clear_voice();
    }
    let initial = AutoTuneStatus {
        running: true,
        flavor: if all_engines { "all" } else { flavor.as_str() }.to_string(),
        mode: normalized_mode.to_string(),
        seed: effective_seed,
        generation: usize::from(matches!(normalized_mode, "generate" | "smart")),
        targets: targets.clone(),
        current_index: 0,
        total: candidates.len(),
        current_profile: candidates[0].name.clone(),
        voice_state: String::new(),
        best_profile_id: None,
        best_youtube_id: None,
        best_discord_id: None,
        results: Vec::new(),
        error: None,
    };
    {
        let mut st = zapret
            .autotune
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *st = initial.clone();
    }
    guard.armed = false;
    drop(guard);

    let smart_mode = normalized_mode == "smart";
    let seed_val = effective_seed.unwrap_or(1);

    std::thread::spawn(move || {
        let _guard = RunningGuard {
            status: &zapret.autotune.status,
            armed: true,
        };
        let udp = DatagramTests { quic, voice };
        let was_running = zapret.manager.is_running();
        let mut suspended = false;
        let total_checks = ROUNDS * http_count + usize::from(test_youtube) + udp.count();
        let cancel = &zapret.autotune.cancel;
        let status = || {
            zapret
                .autotune
                .status
                .lock()
                .unwrap_or_else(|e| e.into_inner())
        };

        let record_result = |mut result: AutoTuneCandidateResult, generation: usize| {
            result.generation = generation;
            let persisted = StrategyCheckResult::from_candidate(&result, crate::now_unix());
            let _ = zapret.store.upsert_check(persisted);
            let mut st = status();
            st.results.push(result);
            st.results.sort_by_key(|r| std::cmp::Reverse(r.score));
            st.best_profile_id = st
                .results
                .iter()
                .find(|r| r.meets_targets(test_youtube, test_discord))
                .map(|r| r.profile_id.clone());
            st.best_youtube_id = if test_youtube {
                st.results
                    .iter()
                    .find(|r| r.youtube_ok)
                    .map(|r| r.profile_id.clone())
            } else {
                None
            };
            st.best_discord_id = if test_discord {
                st.results
                    .iter()
                    .find(|r| r.discord_ok)
                    .map(|r| r.profile_id.clone())
            } else {
                None
            };
        };

        let is_strong_winner = |r: &AutoTuneCandidateResult| -> bool {
            r.meets_targets(test_youtube, test_discord)
                && (!test_youtube || (r.video_ok && r.cap16k_ok))
                && (!test_discord || r.voice_ms.is_some())
        };

        let has_any_winner = || -> bool {
            status()
                .results
                .iter()
                .any(|r| r.meets_targets(test_youtube, test_discord))
        };

        let has_strong_winner = || -> bool { status().results.iter().any(is_strong_winner) };

        let mut tested_all: Vec<ZapretProfile> = Vec::new();
        let completed_counter = AtomicUsize::new(0);

        let mut run_batch = |batch: Vec<ZapretProfile>,
                             tested_all: &mut Vec<ZapretProfile>,
                             generation: usize,
                             stop_on_strong: bool,
                             min_before_stop: usize| {
            if batch.is_empty() || cancel.load(Ordering::Acquire) {
                return;
            }
            {
                let mut st = status();
                st.generation = generation;
                st.total = completed_counter.load(Ordering::Relaxed) + batch.len();
            }
            tested_all.extend(batch.iter().cloned());

            // Split userspace (Native/ByeDPI, can run in parallel and needs no Windows firewall suspend)
            // from kernel NFQUEUE/WinDivert candidates (Zapret2/Flowseal, sequential).
            let (proxy_batch, kernel_batch): (Vec<_>, Vec<_>) =
                batch.into_iter().partition(|p| p.flavor.uses_local_proxy());

            if !proxy_batch.is_empty() && !cancel.load(Ordering::Acquire) {
                let next_idx = AtomicUsize::new(0);
                let workers = BYEDPI_PARALLELISM.min(proxy_batch.len());
                std::thread::scope(|scope| {
                    for _ in 0..workers {
                        scope.spawn(|| loop {
                            if cancel.load(Ordering::Acquire) {
                                break;
                            }
                            if stop_on_strong
                                && completed_counter.load(Ordering::Acquire) >= min_before_stop
                                && has_strong_winner()
                            {
                                break;
                            }
                            let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                            let Some(prof) = proxy_batch.get(idx) else {
                                break;
                            };
                            {
                                let mut st = status();
                                st.current_profile = format!(
                                    "[G{generation}] {} · {}",
                                    prof.flavor.as_str(),
                                    prof.name
                                );
                            }
                            let result =
                                benchmark(&zapret, prof, &desired, test_youtube, test_discord, udp)
                                    .unwrap_or_else(|error| {
                                        failed_candidate(prof, prof.flavor, error, total_checks)
                                    });
                            if cancel.load(Ordering::Acquire) {
                                break;
                            }
                            let done = completed_counter.fetch_add(1, Ordering::AcqRel) + 1;
                            record_result(result, generation);
                            status().current_index = done;
                        });
                    }
                });
            }

            // Skip WinDivert/NFQUEUE batch if smart mode already found a 100% strong winner in userspace.
            if !kernel_batch.is_empty()
                && !cancel.load(Ordering::Acquire)
                && !(stop_on_strong
                    && completed_counter.load(Ordering::Acquire) >= min_before_stop
                    && has_strong_winner())
            {
                if cfg!(windows) && was_running && !suspended {
                    zapret.suspend_for_autotune();
                    suspended = true;
                }
                for prof in &kernel_batch {
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    if stop_on_strong
                        && completed_counter.load(Ordering::Acquire) >= min_before_stop
                        && has_strong_winner()
                    {
                        break;
                    }
                    let done = completed_counter.fetch_add(1, Ordering::AcqRel) + 1;
                    {
                        let mut st = status();
                        st.current_index = done;
                        st.current_profile =
                            format!("[G{generation}] {} · {}", prof.flavor.as_str(), prof.name);
                    }
                    let result =
                        benchmark(&zapret, prof, &desired, test_youtube, test_discord, udp)
                            .unwrap_or_else(|error| {
                                failed_candidate(prof, prof.flavor, error, total_checks)
                            });
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    record_result(result, generation);
                }
            }
        };

        // Phase 1: Initial screening wave.
        run_batch(
            candidates,
            &mut tested_all,
            usize::from(matches!(normalized_mode, "generate" | "smart")),
            smart_mode,
            6,
        );

        // Phase 2 (Smart mode escalation): Heavy-artillery TTL sweep + mutations of partial winners.
        if smart_mode && !cancel.load(Ordering::Acquire) && !has_strong_winner() {
            let partials: Vec<(ZapretProfile, bool, bool, bool)> = {
                let st = status();
                st.results
                    .iter()
                    .filter(|r| r.passed_checks > 0)
                    .filter_map(|r| {
                        r.profile
                            .clone()
                            .map(|p| (p, r.youtube_ok, r.discord_ok, r.cap16k_ok))
                    })
                    .take(4)
                    .collect()
            };
            let mut phase2 = crate::generator::mutate_partial_winners(
                &partials,
                &tested_all,
                2,
                seed_val,
                smart_hosts.clone(),
            );
            phase2.extend(crate::generator::generate_heavy_artillery(
                ZapretFlavor::Native,
                &tested_all,
                smart_hosts.clone(),
            ));
            if has_byedpi {
                phase2.extend(crate::generator::generate_heavy_artillery(
                    ZapretFlavor::ByeDpi,
                    &tested_all,
                    smart_hosts.clone(),
                ));
            }
            if has_zapret2 {
                phase2.extend(crate::generator::generate_heavy_artillery(
                    ZapretFlavor::Zapret2,
                    &tested_all,
                    smart_hosts.clone(),
                ));
            }
            filter_eligible_candidates(
                &mut phase2,
                &mut seen,
                &desired,
                test_youtube,
                test_discord,
                quic,
            );
            run_batch(phase2, &mut tested_all, 2, true, 1);
        }

        // Phase 3 (Smart mode): Split-winner hybrid synthesis (best YT + best DC) + final evolutionary wave.
        if smart_mode && !cancel.load(Ordering::Acquire) && !has_any_winner() {
            let mut phase3 = Vec::new();
            if test_youtube && test_discord {
                let (yt_profs, dc_profs): (Vec<ZapretProfile>, Vec<ZapretProfile>) = {
                    let st = status();
                    let yts = st
                        .results
                        .iter()
                        .filter(|r| r.youtube_ok)
                        .filter_map(|r| r.profile.clone())
                        .take(3)
                        .collect();
                    let dcs = st
                        .results
                        .iter()
                        .filter(|r| r.discord_ok)
                        .filter_map(|r| r.profile.clone())
                        .take(3)
                        .collect();
                    (yts, dcs)
                };
                for yt in &yt_profs {
                    for dc in &dc_profs {
                        if let Some(hyb) =
                            crate::generator::synthesize_hybrid(yt, dc, smart_hosts.clone())
                        {
                            phase3.push(hyb);
                            break;
                        }
                    }
                }
            }
            // Add a fresh random evolutionary wave across available engines.
            phase3.extend(crate::generator::generate_strategies(
                ZapretFlavor::Native,
                &tested_all,
                seed_val.wrapping_add(303),
                8,
                smart_hosts.clone(),
            ));
            if has_byedpi {
                phase3.extend(crate::generator::generate_strategies(
                    ZapretFlavor::ByeDpi,
                    &tested_all,
                    seed_val.wrapping_add(404),
                    8,
                    smart_hosts.clone(),
                ));
            }
            if has_zapret2 {
                phase3.extend(crate::generator::generate_strategies(
                    ZapretFlavor::Zapret2,
                    &tested_all,
                    seed_val.wrapping_add(505),
                    6,
                    smart_hosts.clone(),
                ));
            }
            filter_eligible_candidates(
                &mut phase3,
                &mut seen,
                &desired,
                test_youtube,
                test_discord,
                quic,
            );
            run_batch(phase3, &mut tested_all, 3, true, 1);
        }

        let winner = {
            let st = status();
            st.results
                .iter()
                .find(|r| r.meets_targets(test_youtube, test_discord))
                .map(|r| (r.profile_id.clone(), ZapretFlavor::parse(&r.flavor)))
        };

        let mut applied = false;
        let mut error = if cancel.load(Ordering::Acquire) {
            Some("auto-tune cancelled".into())
        } else if let Some((id, winning_engine)) = winner {
            if !auto_apply {
                None
            } else if desired != zapret.current_desired_state(zapret.is_enabled()) {
                Some("settings changed during test; winner was not applied".into())
            } else {
                match zapret.apply_tested(
                    &id,
                    winning_engine,
                    test_youtube,
                    test_discord,
                    Some(&desired),
                ) {
                    Ok(()) => {
                        applied = true;
                        None
                    }
                    Err(e) => Some(e.to_string()),
                }
            }
        } else if !check_internet_online() {
            Some("no internet connectivity detected".into())
        } else {
            Some("no strategy passed every required check".into())
        };

        if suspended && !applied && zapret.should_run() {
            if let Err(err) = zapret.reconcile_from_config() {
                error = Some(format!("failed to restore strategy: {err}"));
            }
        }
        let mut st = status();
        if voice && st.results.iter().any(|r| r.voice_ms.is_some()) && error.is_none() {
            st.voice_state = "ok".into();
        }
        if cancel.load(Ordering::Acquire) {
            st.best_profile_id = None;
        }
        zapret.autotune.clear_voice();
        st.error = error;
        st.current_profile.clear();
    });
    Ok(initial)
}

fn add_bank_candidates(
    profiles: &mut Vec<ZapretProfile>,
    youtube: bool,
    discord: bool,
    limit: Option<usize>,
) {
    let presets = crate::presets::builtin_byedpi_profiles();
    let bank = byedpi_strategy_bank();
    let iter = bank.into_iter().take(limit.unwrap_or(usize::MAX));
    for mut p in iter {
        p.tcp_ports = "443".into();
        p.udp_ports.clear();
        for base in &presets {
            if youtube && base.id == "byedpi-youtube-only" {
                p.hostlist.extend(base.hostlist.clone());
            }
            if discord && base.id == "byedpi-discord-only" {
                p.hostlist.extend(base.hostlist.clone());
                p.tcp_ports.clone_from(&base.tcp_ports);
                p.udp_ports.clone_from(&base.udp_ports);
                crate::ensure_byedpi_discord_udp_group(&mut p.args);
            }
        }
        let scope = match (youtube, discord) {
            (true, true) => "yt-dc",
            (true, false) => "yt",
            _ => "dc",
        };
        let stem = format!("{}-{scope}", p.id);
        p.id.clone_from(&stem);
        let mut suffix = 1;
        while profiles.iter().any(|old| old.id == p.id) {
            p.id = format!("{stem}-{suffix}");
            suffix += 1;
        }
        profiles.push(p);
    }
}

#[derive(Default)]
struct Samples {
    times: Vec<u64>,
    error: Option<String>,
}

impl Samples {
    fn record(&mut self, sample: Result<u64, String>) {
        match sample {
            Ok(ms) => self.times.push(ms),
            Err(err) => self.error = Some(err),
        }
    }
}

fn summarize(
    prof: &ZapretProfile,
    yt: Samples,
    dc: Samples,
    video: Option<Result<u64, String>>,
    total: usize,
) -> AutoTuneCandidateResult {
    let mut r = failed_candidate(prof, prof.flavor, String::new(), total);
    // Require at least 2 of 3 successful rounds so a single network jitter blip
    // does not falsely reject a working strategy.
    let min_ok = ROUNDS.saturating_sub(1).max(1);
    r.youtube_ok = yt.times.len() >= min_ok;
    r.discord_ok = dc.times.len() >= min_ok;
    r.youtube_error = if r.youtube_ok { None } else { yt.error };
    r.discord_error = if r.discord_ok { None } else { dc.error };
    r.youtube_ms = compute_median(yt.times.clone());
    r.discord_ms = compute_median(dc.times.clone());

    let mut passed = yt.times.len() + dc.times.len();
    let mut times = yt.times;
    times.extend(dc.times);

    if let Some(vid) = video {
        match vid {
            Ok(ms) => {
                r.video_ok = true;
                r.video_ms = Some(ms);
                passed += 1;
                times.push(ms);
            }
            Err(err) => {
                r.video_ok = false;
                r.video_error = Some(err);
            }
        }
    }

    times.sort_unstable();
    r.passed_checks = passed;
    r.success_percent = if total > 0 {
        ((passed * 100) / total).min(100) as u8
    } else {
        0
    };
    if !times.is_empty() {
        let p95 = times[(times.len() * 95).div_ceil(100) - 1];
        let median = compute_median(times).unwrap_or(p95);
        r.median_ms = Some(median);
        r.p95_ms = Some(p95);
        let video_bonus = if r.video_ok { 15_000 } else { 0 };
        r.score = i64::from(r.success_percent) * 100_000 + video_bonus
            - (2 * p95 + p95.saturating_sub(median) / 2 + median) as i64;
    }
    r
}

fn benchmark(
    zapret: &Zapret,
    prof: &ZapretProfile,
    desired: &crate::AppliedState,
    youtube: bool,
    discord: bool,
    udp: DatagramTests,
) -> Result<AutoTuneCandidateResult, String> {
    let includes = &desired.custom_hostlist;
    let excludes = &desired.exclude_hostlist;
    let mut scratch = prof.clone();
    scratch.id = format!("pm-autotune-{}", crate::manager::sanitize_id(&prof.id));
    let mut _native_handle: Option<crate::native_dpi::NativeDpiHandle> = None;
    let mut child_opt = None;
    let proxy = if prof.flavor == ZapretFlavor::Native {
        let handle = zapret
            .manager
            .spawn_native_autotune_candidate(&scratch, includes, excludes)
            .map_err(|e| e.to_string())?;
        let port = handle.port;
        _native_handle = Some(handle);
        Some(port)
    } else if prof.flavor.uses_local_proxy() {
        let (child, port) = zapret
            .manager
            .spawn_byedpi_autotune_candidate(&scratch, false, includes, excludes)
            .map_err(|e| e.to_string())?;
        child_opt = Some(child);
        Some(port)
    } else {
        let child = zapret
            .manager
            .spawn_autotune_candidate(prof.flavor, &scratch, includes, excludes)
            .map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(if cfg!(windows) { 300 } else { 180 }));
        child_opt = Some(child);
        None
    };
    if let Some(err) = child_opt.as_mut().and_then(|c| c.try_wait_error()) {
        return Err(err);
    }

    let check_video = youtube && covers(prof, YOUTUBE_VIDEO, includes, excludes);
    let route = ProbeRoute::new(proxy, false, youtube, discord, check_video)?;
    let fast_agent =
        build_quick_agent(proxy, Duration::from_millis(2000)).ok_or("probe configuration error")?;
    let confirm_agent =
        build_quick_agent(proxy, Duration::from_millis(3200)).ok_or("probe configuration error")?;

    let mut yt = Samples::default();
    let mut dc = Samples::default();

    for round in 0..ROUNDS {
        let agent = if round == 0 {
            &fast_agent
        } else {
            &confirm_agent
        };
        let check = |host| {
            if zapret.autotune.cancel.load(Ordering::Acquire) {
                return Err("cancelled".into());
            }
            probe(agent, &route, host)
        };
        if proxy.is_some() && youtube && discord {
            std::thread::scope(|scope| {
                let a = scope.spawn(|| check(YOUTUBE));
                dc.record(check(DISCORD));
                yt.record(a.join().unwrap_or_else(|_| Err("probe failed".into())));
            });
        } else {
            if youtube {
                yt.record(check(YOUTUBE));
            }
            if discord {
                dc.record(check(DISCORD));
            }
        }
        if let Some(err) = child_opt.as_mut().and_then(|c| c.try_wait_error()) {
            return Err(err);
        }
        // Stage-1 fail-fast: if every target failed on the first quick probe, skip confirmation rounds.
        if round == 0 && yt.times.is_empty() && dc.times.is_empty() {
            break;
        }
    }

    // Check YouTube video CDN only if YouTube itself responded at least once.
    let video_sample = if check_video && !yt.times.is_empty() && !zapret.autotune.cancel.load(Ordering::Acquire) {
        Some(probe(&confirm_agent, &route, YOUTUBE_VIDEO))
    } else if youtube {
        Some(Err(if yt.times.is_empty() {
            "skipped (YouTube unreachable)".into()
        } else {
            "googlevideo.com outside profile scope".into()
        }))
    } else {
        None
    };

    let cap16k_sample = if youtube
        && !yt.times.is_empty()
        && !zapret.autotune.cancel.load(Ordering::Acquire)
    {
        Some(probe_16kb_cap(&confirm_agent))
    } else {
        None
    };

    drop(route);
    let total = ROUNDS * (usize::from(youtube) + usize::from(discord))
        + usize::from(youtube)
        + udp.count();
    let mut result = summarize(prof, yt, dc, video_sample, total);
    if let Some(cap) = cap16k_sample {
        if let Ok(ms) = cap {
            result.cap16k_ok = true;
            result.cap16k_ms = Some(ms);
            result.score += 10_000;
        }
    }

    let mut add_sample = |sample: Result<u64, String>| match sample {
        Ok(ms) => {
            result.passed_checks += 1;
            result.score -= ms as i64;
            (Some(ms), None)
        }
        Err(error) => (None, Some(error)),
    };
    if udp.quic && result.youtube_ok && !zapret.autotune.cancel.load(Ordering::Acquire) {
        if let Some(host) = quic_host(prof, includes, excludes) {
            result.quic_host = Some(host.into());
            (result.quic_ms, result.quic_error) =
                add_sample(udp_check(proxy, false, Probe::Quic(host)));
        } else {
            result.quic_error = Some("no covered QUIC host".into());
        }
    }
    if udp.voice && result.discord_ok {
        let sample = voice_check(&zapret.autotune, proxy, false, &prof.udp_ports);
        result.voice_live = matches!(sample, Ok((_, true)));
        zapret.autotune.voice_state(match &sample {
            Ok(_) => "ok",
            Err(e) if e.contains("outside strategy") => "scope",
            Err(_) => "failed",
        });
        (result.voice_ms, result.voice_error) = add_sample(sample.map(|(ms, _)| ms));
        if result.voice_ms.is_some() {
            result.score += 12_000;
        }
    }
    if let Some(err) = child_opt.as_mut().and_then(|c| c.try_wait_error()) {
        return Err(err);
    }
    let percent = if total > 0 {
        ((result.passed_checks * 100) / total).min(100) as u8
    } else {
        0
    };
    result.score += i64::from(percent as i16 - result.success_percent as i16) * 100_000;
    result.success_percent = percent;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quic_uses_covered_video_host_and_respects_exclusions() {
        let mut p = crate::builtin_zapret2_profiles().remove(0);
        p.args = vec![
            "--filter-udp=443".into(),
            "--hostlist-domains=googlevideo.com".into(),
            "--lua-desync=fake".into(),
        ];
        assert_eq!(quic_host(&p, &[], &[]), Some(YOUTUBE_VIDEO));
        assert_eq!(quic_host(&p, &[], &["googlevideo.com".into()]), None);
        p.args[1] = "--hostlist-domains=discord.com".into();
        assert!(quic_host(&p, &[], &[]).is_none());
    }

    #[test]
    fn presets_interleave_available_engines() {
        let mut pool = crate::builtin_native_profiles();
        pool.extend(crate::builtin_byedpi_profiles());
        let mut flow = crate::builtin_zapret2_profiles().remove(0);
        flow.flavor = ZapretFlavor::Flowseal;
        pool.extend(crate::builtin_zapret2_profiles());
        pool.push(flow);
        let all = preset_pool(pool.clone(), true, true);
        assert_eq!(all.len(), pool.len());
        assert_eq!(
            all[..4].iter().map(|p| p.flavor).collect::<Vec<_>>(),
            [
                ZapretFlavor::Native,
                ZapretFlavor::ByeDpi,
                ZapretFlavor::Zapret2,
                ZapretFlavor::Flowseal
            ]
        );
        assert!(preset_pool(pool.clone(), true, false)
            .iter()
            .all(|p| p.flavor.uses_local_proxy()));
        assert!(preset_pool(pool, false, true)
            .iter()
            .all(|p| p.flavor != ZapretFlavor::ByeDpi));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn live_voice_requires_fresh_replies_on_the_queued_socket() {
        let flow = VoiceFlow {
            local: "192.0.2.11:38737".parse().unwrap(),
            remote: "203.0.113.4:19296".parse().unwrap(),
            started: 1,
            received: 1234,
            direct: true,
        };
        let ctrl = AutoTuneController::default();
        let count = std::sync::atomic::AtomicU64::new(1234);
        ctrl.set_voice_source(Box::new(move || {
            Some(VoiceFlow {
                received: count.fetch_add(1, Ordering::Relaxed),
                ..flow
            })
        }));
        let timeout = Duration::from_millis(390);
        assert!(observe_exchange(&ctrl, flow, || Ok(0), timeout).is_err());
        assert!(observe_exchange(&ctrl, flow, || Ok(1), Duration::from_secs(2)).is_ok());
        assert!(
            observe_exchange(&ctrl, VoiceFlow { started: 0, ..flow }, || Ok(1), timeout).is_err()
        );
        let silent = AutoTuneController::default();
        silent.set_voice_source(Box::new(move || Some(flow)));
        assert!(observe_exchange(&silent, flow, || Ok(1), timeout)
            .unwrap_err()
            .contains("no new reply"));
        silent.cancel.store(true, Ordering::Release);
        assert_eq!(
            observe_exchange(&silent, flow, || Ok(1), timeout).unwrap_err(),
            "cancelled"
        );
    }

    #[test]
    fn discovery_is_opt_in_and_only_consumed_once() {
        let ctrl = AutoTuneController::default();
        let mut data = [0; 74];
        data[..8].copy_from_slice(&[0, 1, 0, 70, 1, 2, 3, 4]);
        let addr = "192.0.2.1:50111".parse().unwrap();
        ctrl.observe_voice(addr, &data);
        assert!(ctrl.voice.lock().unwrap().is_none());
        ctrl.listening.store(true, Ordering::Release);
        ctrl.observe_voice("192.0.2.1:443".parse().unwrap(), &data);
        ctrl.observe_voice(addr, &data[..73]);
        assert!(ctrl.waiting_for_voice());
        ctrl.observe_voice(addr, &data);
        ctrl.observe_voice("192.0.2.1:50112".parse().unwrap(), &data);
        assert_eq!(ctrl.voice.lock().unwrap().unwrap().addr, addr);
        ctrl.clear_voice();
        assert!(ctrl.voice.lock().unwrap().is_none());
        assert!(!ctrl.waiting_for_voice());
    }

    #[test]
    fn checks_reject_http_errors_redirects_and_truncation() {
        let gateway = br#"{"url":"wss://gateway.discord.gg"}"#;
        assert!(validate_response(DISCORD, 200, Some(gateway.len() as u64), gateway).is_ok());
        assert!(validate_response(YOUTUBE, 204, None, b"").is_ok());
        assert!(validate_response(YOUTUBE_VIDEO, 200, Some(4), b"ok\r\n").is_ok());
        for status in [301, 403, 404, 429, 503] {
            assert!(validate_response(DISCORD, status, None, gateway).is_err());
            assert!(validate_response(YOUTUBE, status, None, b"").is_err());
            assert!(validate_response(YOUTUBE_VIDEO, status, None, b"err").is_err());
        }
        assert!(validate_response(DISCORD, 200, None, b"{}").is_err());
        assert!(validate_response(DISCORD, 200, Some(123), gateway).is_err());
        assert!(validate_response(YOUTUBE_VIDEO, 200, None, b"").is_err());
    }

    #[test]
    fn ranking_prioritizes_consistency_and_tolerates_single_blip() {
        let p = byedpi_strategy_bank().remove(0);
        let run = |times| {
            summarize(
                &p,
                Samples { times, error: None },
                Samples::default(),
                Some(Ok(50)),
                4,
            )
        };
        let reliable = run(vec![75, 72, 74]);
        let spiky = run(vec![10, 9, 800]);
        let one_fail = run(vec![40, 42]);
        let mostly_dead = run(vec![20]);
        assert!(reliable.score > spiky.score);
        assert!(reliable.meets_targets(true, false));
        assert!(one_fail.meets_targets(true, false));
        assert!(!mostly_dead.meets_targets(true, false));
        assert!(!reliable.meets_targets(true, true));
    }

    #[test]
    fn bank_scope_and_eligibility_are_fixed_before_launch() {
        let mut bank = Vec::new();
        add_bank_candidates(&mut bank, true, false, None);
        assert!(bank.iter().all(|p| p.udp_ports.is_empty()
            && p.tcp_ports == "443"
            && covers(p, YOUTUBE, &[], &[])
            && !covers(p, DISCORD, &[], &[])));
        let first = bank[0].clone();
        bank[0].args = vec!["-d9".into()];
        add_bank_candidates(&mut bank, true, false, None);
        assert!(bank
            .iter()
            .any(|p| p.id != first.id && first.args == p.args));
        bank.clear();
        add_bank_candidates(&mut bank, false, true, None);
        assert!(bank
            .iter()
            .all(|p| p.args.iter().any(|a| a == "{DISCORD_UDP_FAKE}")
                && covers(p, DISCORD, &[], &[])
                && !covers(p, YOUTUBE, &[], &[])));
        let youtube = crate::presets::builtin_zapret2_profiles()
            .into_iter()
            .find(|p| p.id == "zapret2-youtube-only")
            .unwrap();
        assert!(!covers(&youtube, DISCORD, &[], &[]));
        assert!(!covers(&youtube, YOUTUBE, &[], &["youtube.com".into()]));
    }

    #[test]
    fn byebyedpi_strategy_bank_is_sanitized_and_substantial() {
        let bank = byedpi_strategy_bank();
        assert!(bank.len() >= 25);
        for prof in &bank {
            assert_eq!(prof.flavor, ZapretFlavor::ByeDpi);
            assert!(!prof.args.is_empty());
            assert!(
                !prof.args.iter().any(|a| a.contains("-At,r,s,c")),
                "unsupported -At,r,s,c found in {}",
                prof.id
            );
            assert!(
                !prof.args.iter().any(|a| a.contains("{sni}")),
                "unexpanded {{sni}} found in {}",
                prof.id
            );
            #[cfg(windows)]
            assert!(
                !prof.args.iter().any(|a| a == "-S" || a == "--md5sig"),
                "Linux-only -S found on Windows in {}",
                prof.id
            );
        }
    }

    #[test]
    fn median_computation_handles_odd_even_and_empty() {
        assert_eq!(compute_median(vec![]), None);
        assert_eq!(compute_median(vec![42]), Some(42));
        assert_eq!(compute_median(vec![30, 10, 20]), Some(20));
        assert_eq!(compute_median(vec![40, 10, 30, 20]), Some(25));
    }
}
