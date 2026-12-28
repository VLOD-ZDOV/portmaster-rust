//! Built-in 100% safe-Rust userspace DPI bypass engine (SOCKS5 TCP + UDP).
//!
//! Zero external binaries, zero WinDivert / firewall driver conflicts on Windows
//! or Linux, full per-app slot isolation via Portmaster's local redirect proxy.
//!
//! Supported techniques (composable into `--next` auto-fallback chains):
//! - `--tls-pad=<bytes>`: RFC 7685 TLS Padding (`0x0015`) inserted BEFORE SNI
//!   (deduplicating any existing `0x0015`) to push SNI past the first TCP packet.
//! - `--tlsrec=<pos>` / `--tlsrec=chunk=<N>` / `--tlsrec=rand`: splits TLS ClientHello
//!   into valid TLS records (with optional `--tlsrec-ver=0301|0303|rand`).
//! - `--split=<pos1,pos2,...>`: TCP segmentation with `TCP_NODELAY` around SNI / `midsld`.
//! - `--delay=<ms>`: optional micro-delay between TCP segments to defeat DPI reassembly.
//! - `--disorder-ttl=<ttl>` (alias `--fake-ttl=<ttl>`): real TCP disorder — sends the
//!   first real segment with low TTL so later segments arrive first, then OS TCP
//!   retransmits the first segment with normal TTL for clean server reassembly.
//! - `--oob=<pos>` (optional `--oob-byte=<char|hex>`): sends 1 TCP Out-Of-Band urgent byte
//!   (`MSG_OOB`) inside SNI/ClientHello (works in userspace on both Linux and Windows).
//! - `--mss=<bytes>` / `--sndbuf=<bytes>`: clamps `TCP_MAXSEG` (Linux) and shrinks `SO_SNDBUF`
//!   (Linux & Windows) before `connect()`, with automatic chunked split fallback on Windows.
//! - `--http-mod`: HTTP Host header casing/spacing tweaks + method split.
//! - `--udp-fake=<repeats>` + `--udp-ttl=<ttl>`: TTL-limited fake UDP packets for
//!   QUIC Initial and Discord Voice / STUN discovery.
//! - Per-domain sticky cache: once a fallback chain succeeds for a domain, subsequent
//!   connections to that domain immediately start with the winning chain.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::Rng;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{oneshot, watch, Semaphore};

const FIRST_REPLY_TIMEOUT: Duration = Duration::from_millis(2400);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(3000);
const UDP_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_CONCURRENT_CONNS: usize = 2048;
const STICKY_TTL: Duration = Duration::from_secs(30 * 60);
const STICKY_DISK_TTL_SECS: u64 = 6 * 3600;
const STICKY_SAVE_DEBOUNCE: Duration = Duration::from_secs(5);
const DEFAULT_NORMAL_TTL: u32 = 64;

/// A single DPI desync step/group inside a fallback chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesyncGroup {
    pub tlsrec_positions: Vec<String>,
    pub tlsrec_chunk: Option<usize>,
    pub tlsrec_rand: bool,
    pub tlsrec_ver: Option<[u8; 2]>,
    pub tlsrec_ver_rand: bool,
    pub tls_pad_bytes: usize,
    pub split_positions: Vec<String>,
    pub delay_ms: u64,
    /// Low TTL applied to the first real TCP segment for true TCP disorder
    /// (`--disorder-ttl=<ttl>`, also accepts legacy `--fake-ttl=<ttl>`).
    pub fake_ttl: Option<u32>,
    pub fake_repeats: usize,
    pub fake_sni: String,
    /// Optional split point for true userspace fake ClientHello (`--fake=midsld|1`).
    pub fake_pos: Option<String>,
    /// Enable Linux `TCP_MD5SIG` on fake packets so the real server drops the decoy.
    pub md5sig: bool,
    /// Combined disorder (low TTL) + TCP OOB urgent byte on the same chunk (`--disoob=midsld`).
    pub disoob_pos: Option<String>,
    /// Optional position to inject 1 TCP Out-Of-Band urgent byte (`--oob=1|midsld|host+1`).
    pub oob_pos: Option<String>,
    /// Byte value sent via `MSG_OOB` (default `b'a'`).
    pub oob_byte: u8,
    /// Optional TCP MSS clamp applied before `connect()` (`--mss=88..1460`).
    pub mss: Option<u32>,
    /// Optional small TCP send buffer (`SO_SNDBUF`) applied before `connect()` (`--sndbuf=512`).
    pub sndbuf: Option<usize>,
    pub http_mod: bool,
    pub http_mod_domain: bool,
    pub http_mod_nospace: bool,
    pub udp_fake_repeats: usize,
    pub udp_fake_ttl: u32,
}

impl Default for DesyncGroup {
    fn default() -> Self {
        Self {
            tlsrec_positions: Vec::new(),
            tlsrec_chunk: None,
            tlsrec_rand: false,
            tlsrec_ver: None,
            tlsrec_ver_rand: false,
            tls_pad_bytes: 0,
            split_positions: Vec::new(),
            delay_ms: 0,
            fake_ttl: None,
            fake_repeats: 1,
            fake_sni: "www.google.com".to_string(),
            fake_pos: None,
            md5sig: false,
            disoob_pos: None,
            oob_pos: None,
            oob_byte: b'a',
            mss: None,
            sndbuf: None,
            http_mod: false,
            http_mod_domain: false,
            http_mod_nospace: false,
            udp_fake_repeats: 0,
            udp_fake_ttl: 7,
        }
    }
}

/// Parsed configuration for a running [`NativeDpiHandle`].
#[derive(Debug, Clone)]
pub struct NativeDpiConfig {
    pub groups: Vec<DesyncGroup>,
    pub hostlist: Vec<String>,
    pub exclude_hostlist: Vec<String>,
    pub strategy_key: String,
    pub sticky_cache_path: Option<PathBuf>,
}

impl NativeDpiConfig {
    pub fn from_args(args: &[String], hostlist: Vec<String>, exclude_hostlist: Vec<String>) -> Self {
        let mut groups = Vec::new();
        for chunk in args.split(|a| a == "--next") {
            let mut g = DesyncGroup::default();
            let mut has_any = false;
            for tok in chunk {
                if let Some(val) = tok.strip_prefix("--tlsrec=") {
                    has_any = true;
                    if val.eq_ignore_ascii_case("rand") {
                        g.tlsrec_rand = true;
                    } else if let Some(ch) = val.strip_prefix("chunk=") {
                        if let Ok(n) = ch.parse::<usize>() {
                            g.tlsrec_chunk = Some(n.clamp(5, 256));
                        }
                    } else {
                        for p in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                            g.tlsrec_positions.push(p.to_string());
                        }
                    }
                } else if let Some(val) = tok.strip_prefix("--tlsrec-ver=") {
                    has_any = true;
                    match val.trim().to_ascii_lowercase().as_str() {
                        "0301" | "1.0" => g.tlsrec_ver = Some([0x03, 0x01]),
                        "0303" | "1.2" => g.tlsrec_ver = Some([0x03, 0x03]),
                        "rand" => g.tlsrec_ver_rand = true,
                        _ => {}
                    }
                } else if let Some(val) = tok.strip_prefix("--tls-pad=") {
                    if let Ok(n) = val.parse::<usize>() {
                        g.tls_pad_bytes = n.clamp(64, 4096);
                        has_any = true;
                    }
                } else if let Some(val) = tok.strip_prefix("--split=") {
                    has_any = true;
                    for p in val.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        g.split_positions.push(p.to_string());
                    }
                } else if let Some(val) = tok.strip_prefix("--delay=") {
                    if let Ok(ms) = val.parse::<u64>() {
                        g.delay_ms = ms.min(50);
                    }
                } else if let Some(val) = tok
                    .strip_prefix("--disorder-ttl=")
                    .or_else(|| tok.strip_prefix("--fake-ttl="))
                {
                    if let Ok(ttl) = val.parse::<u32>() {
                        g.fake_ttl = Some(ttl.clamp(1, 32));
                        has_any = true;
                    }
                } else if let Some(val) = tok.strip_prefix("--fake-repeats=") {
                    if let Ok(n) = val.parse::<usize>() {
                        g.fake_repeats = n.clamp(1, 8);
                    }
                } else if let Some(val) = tok.strip_prefix("--fake-sni=") {
                    if !val.trim().is_empty() {
                        g.fake_sni = val.trim().to_string();
                        has_any = true;
                    }
                } else if let Some(val) = tok.strip_prefix("--fake=") {
                    let pos = val.trim();
                    if !pos.is_empty() {
                        g.fake_pos = Some(pos.to_string());
                        has_any = true;
                    }
                } else if tok == "--md5sig" {
                    g.md5sig = true;
                    if g.fake_pos.is_none() {
                        g.fake_pos = Some("midsld".to_string());
                    }
                    has_any = true;
                } else if let Some(val) = tok.strip_prefix("--disoob=") {
                    let pos = val.trim();
                    if !pos.is_empty() {
                        g.disoob_pos = Some(pos.to_string());
                        has_any = true;
                    }
                } else if let Some(val) = tok.strip_prefix("--oob=") {
                    let pos = val.trim();
                    if !pos.is_empty() {
                        g.oob_pos = Some(pos.to_string());
                        has_any = true;
                    }
                } else if let Some(val) = tok.strip_prefix("--oob-byte=") {
                    let v = val.trim();
                    if let Some(hex_str) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
                        if let Ok(b) = u8::from_str_radix(hex_str, 16) {
                            g.oob_byte = b;
                        }
                    } else if let Some(b) = v.as_bytes().first() {
                        g.oob_byte = *b;
                    }
                } else if let Some(val) = tok.strip_prefix("--mss=") {
                    if let Ok(m) = val.parse::<u32>() {
                        g.mss = Some(m.clamp(64, 1460));
                        has_any = true;
                    }
                } else if let Some(val) = tok.strip_prefix("--sndbuf=") {
                    if let Ok(sz) = val.parse::<usize>() {
                        g.sndbuf = Some(sz.clamp(256, 65_536));
                        has_any = true;
                    }
                } else if tok == "--http-mod" {
                    g.http_mod = true;
                    g.http_mod_domain = true;
                    g.http_mod_nospace = true;
                    has_any = true;
                } else if let Some(val) = tok.strip_prefix("--http-mod=") {
                    has_any = true;
                    for mode in val.split(',').map(|s| s.trim().to_ascii_lowercase()) {
                        match mode.as_str() {
                            "h" | "host" => g.http_mod = true,
                            "d" | "domain" => g.http_mod_domain = true,
                            "r" | "nospace" => g.http_mod_nospace = true,
                            "all" => {
                                g.http_mod = true;
                                g.http_mod_domain = true;
                                g.http_mod_nospace = true;
                            }
                            _ => {}
                        }
                    }
                } else if let Some(val) = tok.strip_prefix("--udp-fake=") {
                    if let Ok(n) = val.parse::<usize>() {
                        g.udp_fake_repeats = n.min(12);
                        has_any = true;
                    }
                } else if let Some(val) = tok.strip_prefix("--udp-ttl=") {
                    if let Ok(ttl) = val.parse::<u32>() {
                        g.udp_fake_ttl = ttl.clamp(1, 32);
                    }
                }
            }
            if has_any {
                groups.push(g);
            }
        }
        if groups.is_empty() {
            // Safe high-compatibility default chain.
            groups.push(DesyncGroup {
                tlsrec_positions: vec!["1".into(), "midsld".into()],
                split_positions: vec!["1".into(), "midsld".into()],
                delay_ms: 2,
                http_mod: true,
                udp_fake_repeats: 4,
                udp_fake_ttl: 7,
                ..DesyncGroup::default()
            });
        }
        let norm = |list: Vec<String>| -> Vec<String> {
            list.into_iter()
                .map(|s| s.trim().trim_end_matches('.').to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        };
        let mut hasher = Sha256::new();
        for a in args {
            hasher.update(a.as_bytes());
            hasher.update(b"\0");
        }
        let strategy_key = hex::encode(&hasher.finalize()[..8]);
        Self {
            groups,
            hostlist: norm(hostlist),
            exclude_hostlist: norm(exclude_hostlist),
            strategy_key,
            sticky_cache_path: None,
        }
    }

    pub fn with_sticky_cache(mut self, path: PathBuf) -> Self {
        self.sticky_cache_path = Some(path);
        self
    }

    fn should_desync_host(&self, host: &str) -> bool {
        let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
        if !h.is_empty() && self.exclude_hostlist.iter().any(|e| domain_matches(&h, e)) {
            return false;
        }
        if self.hostlist.is_empty() {
            return true;
        }
        if h.is_empty() {
            return false;
        }
        self.hostlist.iter().any(|e| domain_matches(&h, e))
    }

    fn udp_group(&self) -> Option<&DesyncGroup> {
        self.groups.iter().find(|g| g.udp_fake_repeats > 0)
    }
}

fn domain_matches(host: &str, entry: &str) -> bool {
    host == entry
        || (host.len() > entry.len()
            && host.ends_with(entry)
            && host.as_bytes()[host.len() - entry.len() - 1] == b'.')
}

/// Handle to a running in-process Native DPI SOCKS5 proxy.
/// Dropping the handle cleanly shuts down the listener and worker tasks.
pub struct NativeDpiHandle {
    pub port: u16,
    cancel: watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl NativeDpiHandle {
    pub fn start(config: NativeDpiConfig, bind_port: u16) -> crate::Result<Self> {
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        let (tx, rx) = oneshot::channel::<std::result::Result<u16, String>>();
        let thread = std::thread::Builder::new()
            .name(format!("pm-native-dpi-{bind_port}"))
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = tx.send(Err("failed to create tokio runtime".into()));
                    return;
                };
                rt.block_on(async move {
                    let listener = match TcpListener::bind(("127.0.0.1", bind_port)).await {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = tx.send(Err(format!("bind 127.0.0.1:{bind_port}: {e}")));
                            return;
                        }
                    };
                    let actual_port = match listener.local_addr() {
                        Ok(a) => a.port(),
                        Err(e) => {
                            let _ = tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let _ = tx.send(Ok(actual_port));

                    let initial_sticky = load_sticky_cache(&config);
                    let shared = Arc::new(SharedState {
                        config,
                        sticky: RwLock::new(initial_sticky),
                        last_saved: Mutex::new(None),
                    });
                    let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNS));

                    loop {
                        tokio::select! {
                            _ = cancel_rx.changed() => {
                                if *cancel_rx.borrow() {
                                    break;
                                }
                            }
                            accepted = listener.accept() => {
                                let (stream, _peer) = match accepted {
                                    Ok(pair) => pair,
                                    Err(_) => {
                                        // Back off briefly on EMFILE/ENFILE to avoid a 100% CPU spin.
                                        tokio::time::sleep(Duration::from_millis(50)).await;
                                        continue;
                                    }
                                };
                                let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                                    drop(stream);
                                    continue;
                                };
                                let st = Arc::clone(&shared);
                                let tok = cancel_rx.clone();
                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let _ = handle_socks5_client(stream, st, tok).await;
                                });
                            }
                        }
                    }
                });
            })
            .map_err(|e| crate::Error::Process(format!("spawn native dpi thread: {e}")))?;

        let port = rx
            .blocking_recv()
            .map_err(|_| crate::Error::Process("native dpi thread exited early".into()))?
            .map_err(crate::Error::Process)?;

        Ok(Self {
            port,
            cancel: cancel_tx,
            thread: Some(thread),
        })
    }

    pub fn stop(&mut self) {
        let _ = self.cancel.send(true);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for NativeDpiHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

struct SharedState {
    config: NativeDpiConfig,
    sticky: RwLock<HashMap<String, (usize, Instant)>>,
    last_saved: Mutex<Option<Instant>>,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct DiskStickyEntry {
    group: usize,
    updated_at: u64,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct DiskStickyFile {
    strategy_key: String,
    entries: HashMap<String, DiskStickyEntry>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn load_sticky_cache(config: &NativeDpiConfig) -> HashMap<String, (usize, Instant)> {
    let mut out = HashMap::new();
    let Some(ref path) = config.sticky_cache_path else {
        return out;
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return out;
    };
    let Ok(parsed) = serde_json::from_str::<DiskStickyFile>(&raw) else {
        return out;
    };
    if parsed.strategy_key != config.strategy_key {
        return out;
    }
    let now = now_unix_secs();
    let base = Instant::now();
    for (domain, entry) in parsed.entries {
        if entry.group < config.groups.len() && now.saturating_sub(entry.updated_at) <= STICKY_DISK_TTL_SECS {
            out.insert(domain, (entry.group, base));
        }
    }
    out
}

impl SharedState {
    fn preferred_group(&self, domain: &str) -> usize {
        if domain.is_empty() {
            return 0;
        }
        let Ok(guard) = self.sticky.read() else {
            return 0;
        };
        if let Some(&(idx, ts)) = guard.get(domain) {
            if ts.elapsed() < STICKY_TTL && idx < self.config.groups.len() {
                return idx;
            }
        }
        0
    }

    fn record_winner(&self, domain: &str, idx: usize) {
        if domain.is_empty() || self.config.groups.len() <= 1 {
            return;
        }
        let mut changed = false;
        let snapshot: Option<(PathBuf, DiskStickyFile)> = {
            let Ok(mut guard) = self.sticky.write() else {
                return;
            };
            if guard.len() > 2048 {
                guard.retain(|_, (_, ts)| ts.elapsed() < STICKY_TTL);
            }
            if guard.get(domain).map(|(g, _)| *g) != Some(idx) {
                changed = true;
            }
            guard.insert(domain.to_string(), (idx, Instant::now()));

            if let Some(ref path) = self.config.sticky_cache_path {
                let should_flush = changed
                    || self
                        .last_saved
                        .lock()
                        .ok()
                        .is_none_or(|g| g.is_none_or(|t| t.elapsed() >= STICKY_SAVE_DEBOUNCE));
                if should_flush {
                    if let Ok(mut ls) = self.last_saved.lock() {
                        *ls = Some(Instant::now());
                    }
                    let now = now_unix_secs();
                    let entries = guard
                        .iter()
                        .filter(|(_, (_, ts))| ts.elapsed() < STICKY_TTL)
                        .map(|(k, (g, _))| {
                            (
                                k.clone(),
                                DiskStickyEntry {
                                    group: *g,
                                    updated_at: now,
                                },
                            )
                        })
                        .collect();
                    Some((
                        path.clone(),
                        DiskStickyFile {
                            strategy_key: self.config.strategy_key.clone(),
                            entries,
                        },
                    ))
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some((path, file)) = snapshot {
            tokio::task::spawn_blocking(move || {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if let Ok(bytes) = serde_json::to_vec(&file) {
                    let tmp = path.with_extension("json.tmp");
                    if std::fs::write(&tmp, bytes).is_ok() {
                        let _ = std::fs::rename(&tmp, &path);
                    }
                }
            });
        }
    }
}

#[derive(Debug, Clone)]
enum TargetAddr {
    Socket(SocketAddr),
    Domain(String, u16),
}

impl TargetAddr {
    fn host_hint(&self) -> String {
        match self {
            Self::Domain(d, _) => d.clone(),
            Self::Socket(_) => String::new(),
        }
    }

    async fn resolve(&self) -> std::io::Result<Vec<SocketAddr>> {
        match self {
            Self::Socket(a) => Ok(vec![*a]),
            Self::Domain(host, port) => {
                let mut addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), *port))
                    .await?
                    .collect();
                // Prefer IPv4 first for predictable TTL behavior.
                addrs.sort_by_key(|a| a.is_ipv6());
                Ok(addrs)
            }
        }
    }
}

async fn handle_socks5_client(
    mut client: TcpStream,
    state: Arc<SharedState>,
    cancel: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let _ = client.set_nodelay(true);

    // 1. SOCKS5 Greeting: [VER=5, NMETHODS, METHODS...]
    let mut hdr = [0u8; 2];
    client.read_exact(&mut hdr).await?;
    if hdr[0] != 0x05 {
        return Ok(());
    }
    let mut methods = vec![0u8; hdr[1] as usize];
    client.read_exact(&mut methods).await?;
    // Reply: no authentication required (0x00).
    client.write_all(&[0x05, 0x00]).await?;

    // 2. SOCKS5 Request: [VER=5, CMD, RSV=0, ATYP, DST.ADDR, DST.PORT]
    let mut req = [0u8; 4];
    client.read_exact(&mut req).await?;
    if req[0] != 0x05 {
        return Ok(());
    }
    let cmd = req[1];
    let target = read_socks5_addr(&mut client, req[3]).await?;

    match cmd {
        0x01 => handle_tcp_connect(client, target, state, cancel).await,
        0x03 => handle_udp_associate(client, state, cancel).await,
        _ => {
            let _ = client
                .write_all(&[0x05, 0x07, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await;
            Ok(())
        }
    }
}

async fn read_socks5_addr(stream: &mut TcpStream, atyp: u8) -> std::io::Result<TargetAddr> {
    match atyp {
        0x01 => {
            let mut buf = [0u8; 6];
            stream.read_exact(&mut buf).await?;
            let ip = Ipv4Addr::new(buf[0], buf[1], buf[2], buf[3]);
            let port = u16::from_be_bytes([buf[4], buf[5]]);
            Ok(TargetAddr::Socket(SocketAddr::new(IpAddr::V4(ip), port)))
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await?;
            let mut buf = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut buf).await?;
            let port = u16::from_be_bytes([buf[buf.len() - 2], buf[buf.len() - 1]]);
            let host = String::from_utf8_lossy(&buf[..buf.len() - 2]).into_owned();
            Ok(TargetAddr::Domain(host, port))
        }
        0x04 => {
            let mut buf = [0u8; 18];
            stream.read_exact(&mut buf).await?;
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&buf[..16]);
            let ip = Ipv6Addr::from(octets);
            let port = u16::from_be_bytes([buf[16], buf[17]]);
            Ok(TargetAddr::Socket(SocketAddr::new(IpAddr::V6(ip), port)))
        }
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unsupported SOCKS5 ATYP",
        )),
    }
}

async fn handle_tcp_connect(
    mut client: TcpStream,
    target: TargetAddr,
    state: Arc<SharedState>,
    cancel: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let addrs = match target.resolve().await {
        Ok(a) if !a.is_empty() => a,
        _ => {
            let _ = client
                .write_all(&[0x05, 0x04, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                .await;
            return Ok(());
        }
    };

    // Reply SOCKS5 success immediately so the client sends its first payload (TLS ClientHello / HTTP).
    // This allows transparent fallback across desync groups if the first attempt hits RST/timeout!
    client
        .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
        .await?;

    // Read the initial client packet (TLS ClientHello or HTTP request).
    let mut first_buf = vec![0u8; 16384];
    let first_len = match tokio::time::timeout(Duration::from_secs(5), client.read(&mut first_buf))
        .await
    {
        Ok(Ok(n)) if n > 0 => n,
        _ => return Ok(()),
    };
    first_buf.truncate(first_len);

    // Extract SNI or HTTP Host to make accurate hostlist decisions even for IP-routed connections.
    let tls_info = parse_tls_client_hello(&first_buf);
    let http_host = if tls_info.is_none() {
        extract_http_host(&first_buf)
    } else {
        None
    };
    let effective_host = tls_info
        .as_ref()
        .map(|i| i.sni.clone())
        .or(http_host)
        .unwrap_or_else(|| target.host_hint());

    let should_desync = state.config.should_desync_host(&effective_host);

    if !should_desync {
        let mut upstream = connect_any(&addrs, None).await?;
        upstream.write_all(&first_buf).await?;
        return relay_bidirectional(client, upstream, cancel).await;
    }

    // Build ordered group attempt sequence starting with the sticky winner for this domain.
    let n_groups = state.config.groups.len();
    let start_idx = state.preferred_group(&effective_host);
    let mut order = Vec::with_capacity(n_groups);
    order.push(start_idx);
    for i in 0..n_groups {
        if i != start_idx {
            order.push(i);
        }
    }

    let mut reply_buf = vec![0u8; 16384];
    for (attempt_num, &group_idx) in order.iter().enumerate() {
        let group = &state.config.groups[group_idx];
        let Ok(mut upstream) = connect_any(&addrs, Some(group)).await else {
            continue;
        };
        if send_desynced_payload(&mut upstream, &first_buf, tls_info.as_ref(), group)
            .await
            .is_err()
        {
            continue;
        }

        // If this is the last group, skip waiting for the first reply and relay immediately.
        if attempt_num + 1 == order.len() {
            return relay_bidirectional(client, upstream, cancel).await;
        }

        // Wait for the first server bytes (TLS ServerHello / HTTP status) to detect DPI RST/block pages.
        let is_tls = tls_info.is_some();
        let is_http = !is_tls && is_http_request(&first_buf);
        match tokio::time::timeout(FIRST_REPLY_TIMEOUT, upstream.read(&mut reply_buf)).await {
            Ok(Ok(n)) if n > 0 => {
                if !is_valid_first_reply(&reply_buf[..n], is_tls, is_http, &effective_host) {
                    continue;
                }
                state.record_winner(&effective_host, group_idx);
                client.write_all(&reply_buf[..n]).await?;
                return relay_bidirectional(client, upstream, cancel).await;
            }
            _ => {
                // RST, EOF, or timeout: transparently retry with the next strategy group!
                continue;
            }
        }
    }
    Ok(())
}

async fn connect_any(
    addrs: &[SocketAddr],
    group: Option<&DesyncGroup>,
) -> std::io::Result<TcpStream> {
    let mss = group.and_then(|g| g.mss);
    let sndbuf = group.and_then(|g| g.sndbuf);
    let need_socket2 = mss.is_some() || sndbuf.is_some();

    let mut last_err = std::io::Error::new(std::io::ErrorKind::NotConnected, "no addresses");
    for &addr in addrs.iter().take(4) {
        if need_socket2 {
            let connect_res = tokio::task::spawn_blocking(move || -> std::io::Result<std::net::TcpStream> {
                let domain = if addr.is_ipv6() {
                    socket2::Domain::IPV6
                } else {
                    socket2::Domain::IPV4
                };
                let sock = socket2::Socket::new(
                    domain,
                    socket2::Type::STREAM,
                    Some(socket2::Protocol::TCP),
                )?;
                #[cfg(any(
                    target_os = "linux",
                    target_os = "android",
                    target_os = "freebsd",
                    target_os = "macos"
                ))]
                if let Some(m) = mss {
                    let _ = sock.set_tcp_mss(m);
                }
                let eff_sndbuf = sndbuf.or_else(|| {
                    if cfg!(windows) {
                        mss.map(|m| ((m as usize) * 4).clamp(512, 4096))
                    } else {
                        None
                    }
                });
                if let Some(sz) = eff_sndbuf {
                    let _ = sock.set_send_buffer_size(sz);
                }
                let _ = sock.set_tcp_nodelay(true);
                sock.connect_timeout(&addr.into(), CONNECT_TIMEOUT)?;
                sock.set_nonblocking(true)?;
                Ok(sock.into())
            })
            .await;

            match connect_res {
                Ok(Ok(std_stream)) => match TcpStream::from_std(std_stream) {
                    Ok(stream) => return Ok(stream),
                    Err(e) => last_err = e,
                },
                Ok(Err(e)) => last_err = e,
                Err(e) => last_err = std::io::Error::other(e.to_string()),
            }
            continue;
        }

        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Ok(Err(e)) => last_err = e,
            Err(_) => {
                last_err = std::io::Error::new(std::io::ErrorKind::TimedOut, "connect timeout");
            }
        }
    }
    Err(last_err)
}

async fn send_oob_byte(upstream: &TcpStream, byte: u8) -> std::io::Result<()> {
    let buf = [byte];
    let sock = socket2::SockRef::from(upstream);
    for _ in 0..8 {
        upstream.writable().await?;
        match sock.send_out_of_band(&buf) {
            Ok(n) if n > 0 => return Ok(()),
            Ok(_) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

async fn send_desynced_payload(
    upstream: &mut TcpStream,
    payload: &[u8],
    tls_info: Option<&TlsClientHelloInfo>,
    group: &DesyncGroup,
) -> std::io::Result<()> {
    // 1. Optional RFC 7685 TLS Padding (0x0015) inserted BEFORE SNI to push SNI
    //    past the first TCP packet (1500+ bytes) while remaining 100% valid TLS.
    let padded_buf: Vec<u8>;
    let (work_payload, work_tls_info) = if group.tls_pad_bytes > 0 && tls_info.is_some() {
        padded_buf = pad_tls_client_hello_before_sni(payload, group.tls_pad_bytes);
        let reparsed = parse_tls_client_hello(&padded_buf);
        (padded_buf.as_slice(), reparsed)
    } else {
        (payload, tls_info.cloned())
    };

    // 2. Transform payload (TLS record splitting or HTTP Host modification).
    let rec_ver: Option<[u8; 2]> = if group.tlsrec_ver_rand {
        if rand::rng().random_bool(0.5) {
            Some([0x03, 0x01])
        } else {
            Some([0x03, 0x03])
        }
    } else {
        group.tlsrec_ver
    };

    let transformed: Vec<u8> = if let Some(ref info) = work_tls_info {
        if group.tlsrec_rand {
            let mut rng = rand::rng();
            let c1 = rng.random_range(1..=4usize);
            let sni_span = info.sni_end.saturating_sub(info.sni_start).max(2);
            let c2 = info.sni_start + rng.random_range(1..sni_span);
            let mut cuts = vec![c1, c2];
            if info.sni_end + 12 < work_payload.len() && rng.random_bool(0.5) {
                cuts.push(info.sni_end + rng.random_range(2..12));
            }
            split_tls_records_with_ver(work_payload, &cuts, rec_ver)
        } else if let Some(chunk_sz) = group.tlsrec_chunk {
            split_tls_records_chunks_with_ver(work_payload, chunk_sz, rec_ver)
        } else if !group.tlsrec_positions.is_empty() {
            let offsets = resolve_tls_positions(&group.tlsrec_positions, info, work_payload.len());
            split_tls_records_with_ver(work_payload, &offsets, rec_ver)
        } else {
            work_payload.to_vec()
        }
    } else if (group.http_mod || group.http_mod_domain || group.http_mod_nospace)
        && is_http_request(work_payload)
    {
        modify_http_request_with(
            work_payload,
            group.http_mod,
            group.http_mod_domain,
            group.http_mod_nospace,
        )
    } else {
        work_payload.to_vec()
    };

    // 3. TCP segmentation (`--split=...`), optional true fake (`--fake=...`),
    //    optional DisOOB (`--disoob=...`), optional TCP OOB (`--oob=...`),
    //    optional micro-delay, and optional true TCP Disorder (`--disorder-ttl`).
    let is_v6 = upstream.peer_addr().is_ok_and(|a| a.is_ipv6());
    let resolve_single = |spec: &str, data: &[u8]| -> Option<usize> {
        let single = vec![spec.to_string()];
        let resolved = if let Some(info) = parse_tls_client_hello(data) {
            resolve_tls_positions(&single, &info, data.len())
        } else if is_http_request(data) {
            resolve_http_positions(&single, data)
        } else {
            resolve_numeric_positions(&single, data.len())
        };
        resolved.into_iter().next()
    };

    let mut split_offsets: Vec<usize> = if !group.split_positions.is_empty() {
        if let Some(info) = parse_tls_client_hello(&transformed) {
            resolve_tls_positions(&group.split_positions, &info, transformed.len())
        } else if is_http_request(&transformed) {
            resolve_http_positions(&group.split_positions, &transformed)
        } else {
            resolve_numeric_positions(&group.split_positions, transformed.len())
        }
    } else {
        Vec::new()
    };

    let fake_offset: Option<usize> = group
        .fake_pos
        .as_deref()
        .and_then(|s| resolve_single(s, &transformed));
    let disoob_offset: Option<usize> = group
        .disoob_pos
        .as_deref()
        .and_then(|s| resolve_single(s, &transformed));
    let oob_offset: Option<usize> = disoob_offset.or_else(|| {
        group
            .oob_pos
            .as_deref()
            .and_then(|s| resolve_single(s, &transformed))
    });

    for extra in [fake_offset, oob_offset].into_iter().flatten() {
        if !split_offsets.contains(&extra) {
            split_offsets.push(extra);
        }
    }
    split_offsets.sort_unstable();

    // On Windows Winsock enforces a 536B TCP_MAXSEG floor, so when `--mss` is set
    // we also slice the ClientHello into mss-sized chunks with TCP_NODELAY.
    if cfg!(windows) && group.mss.is_some() && split_offsets.is_empty() && transformed.len() > 4 {
        let step = (group.mss.unwrap_or(88) as usize).clamp(32, 256);
        let mut off = step;
        while off < transformed.len() && off <= 512 {
            split_offsets.push(off);
            off += step;
        }
    }

    // Disorder / DisOOB requires at least 2 segments so segment 0 can be TTL-dropped
    // and retransmitted by the OS after segment 1 arrives at the server.
    let eff_disorder_ttl: Option<u32> = if disoob_offset.is_some() {
        Some(group.fake_ttl.unwrap_or(2))
    } else if fake_offset.is_none() {
        group.fake_ttl
    } else {
        None
    };
    if eff_disorder_ttl.is_some() && split_offsets.is_empty() && transformed.len() > 2 {
        let cut = work_tls_info
            .as_ref()
            .map(|i| i.midsld.clamp(1, transformed.len() - 1))
            .unwrap_or_else(|| (transformed.len() / 2).max(1));
        split_offsets.push(cut);
    }

    if split_offsets.is_empty() {
        upstream.write_all(&transformed).await?;
        upstream.flush().await?;
        return Ok(());
    }

    let orig_ttl = crate::native_fake::get_socket_ttl(
        &socket2::SockRef::from(&*upstream),
        is_v6,
        DEFAULT_NORMAL_TTL,
    );
    let mut prev = 0usize;
    let mut seg_idx = 0usize;
    let eff_delay = if group.delay_ms > 0 {
        group.delay_ms
    } else if cfg!(windows) && group.mss.is_some() {
        1
    } else {
        0
    };

    // Build fake decoy payload once if `--fake` or `--md5sig` is active.
    let fake_payload: Option<Vec<u8>> = if fake_offset.is_some() {
        if work_tls_info.is_some() {
            Some(build_fake_tls_client_hello(&group.fake_sni))
        } else {
            Some(format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", group.fake_sni).into_bytes())
        }
    } else {
        None
    };

    for pos in split_offsets {
        if pos > prev && pos < transformed.len() {
            if seg_idx == 0 && fake_offset.is_some() {
                let fake_src = fake_payload.as_deref().unwrap_or(&transformed[prev..pos]);
                let ttl_opt = if group.md5sig {
                    group.fake_ttl
                } else {
                    Some(group.fake_ttl.unwrap_or(6))
                };
                crate::native_fake::send_fake_prefix(
                    upstream,
                    &transformed[prev..pos],
                    fake_src,
                    ttl_opt,
                    group.md5sig,
                    orig_ttl,
                    is_v6,
                )
                .await?;
            } else {
                let apply_disorder = seg_idx == 0 && eff_disorder_ttl.is_some();
                if let Some(ttl) = eff_disorder_ttl.filter(|_| apply_disorder) {
                    let _ = crate::native_fake::set_socket_ttl(
                        &socket2::SockRef::from(&*upstream),
                        is_v6,
                        ttl,
                    );
                }
                upstream.write_all(&transformed[prev..pos]).await?;
                upstream.flush().await?;
                // DisOOB sends the OOB byte BEFORE restoring TTL so DPI sees both
                // out-of-band urgent pointer and low-TTL segment drop on the same chunk.
                if disoob_offset == Some(pos) {
                    let _ = send_oob_byte(upstream, group.oob_byte).await;
                }
                if apply_disorder {
                    let _ = crate::native_fake::set_socket_ttl(
                        &socket2::SockRef::from(&*upstream),
                        is_v6,
                        orig_ttl,
                    );
                }
            }
            if oob_offset == Some(pos) && disoob_offset != Some(pos) {
                let _ = send_oob_byte(upstream, group.oob_byte).await;
            }
            if eff_delay > 0 {
                tokio::time::sleep(Duration::from_millis(eff_delay)).await;
            }
            prev = pos;
            seg_idx += 1;
        }
    }
    if prev < transformed.len() {
        upstream.write_all(&transformed[prev..]).await?;
        upstream.flush().await?;
    }
    Ok(())
}

async fn relay_bidirectional(
    mut client: TcpStream,
    mut upstream: TcpStream,
    mut cancel: watch::Receiver<bool>,
) -> std::io::Result<()> {
    tokio::select! {
        _ = cancel.changed() => Ok(()),
        res = tokio::io::copy_bidirectional(&mut client, &mut upstream) => {
            let _ = res;
            Ok(())
        }
    }
}

/// Handles SOCKS5 `UDP ASSOCIATE` with IPv4 + IPv6 support and TTL/hop-limit
/// UDP fakes for QUIC Initial and Discord Voice/STUN.
async fn handle_udp_associate(
    mut client: TcpStream,
    state: Arc<SharedState>,
    mut cancel: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let client_udp = UdpSocket::bind("127.0.0.1:0").await?;
    let relay_port = client_udp.local_addr()?.port();
    let remote_udp4 = UdpSocket::bind("0.0.0.0:0").await?;
    let remote_udp6: Option<UdpSocket> = (|| -> std::io::Result<UdpSocket> {
        let s = socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )?;
        let _ = s.set_only_v6(true);
        s.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)).into())?;
        s.set_nonblocking(true)?;
        UdpSocket::from_std(s.into())
    })()
    .ok();

    let mut reply = [0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0];
    reply[8..10].copy_from_slice(&relay_port.to_be_bytes());
    client.write_all(&reply).await?;

    let mut client_peer: Option<SocketAddr> = None;
    let mut c_buf = vec![0u8; 65535];
    let mut r4_buf = vec![0u8; 65535];
    let mut r6_buf = vec![0u8; 65535];
    let mut tcp_eof = [0u8; 16];

    loop {
        tokio::select! {
            _ = cancel.changed() => break,
            _ = tokio::time::sleep(UDP_IDLE_TIMEOUT) => break,
            res = client.read(&mut tcp_eof) => {
                if matches!(res, Ok(0) | Err(_)) {
                    break;
                }
            }
            res = client_udp.recv_from(&mut c_buf) => {
                let Ok((n, from)) = res else { continue };
                client_peer = Some(from);
                let Some((dst, payload)) = parse_socks5_udp_packet(&c_buf[..n]).await else {
                    continue;
                };
                let is_v6 = dst.is_ipv6();
                let target_sock = if is_v6 {
                    let Some(ref s6) = remote_udp6 else { continue };
                    s6
                } else {
                    &remote_udp4
                };
                if let Some(group) = state.config.udp_group() {
                    if looks_like_quic_or_discord_udp(payload) {
                        let sock_ref = socket2::SockRef::from(target_sock);
                        let orig_ttl = crate::native_fake::get_socket_ttl(&sock_ref, is_v6, DEFAULT_NORMAL_TTL);
                        if crate::native_fake::set_socket_ttl(&sock_ref, is_v6, group.udp_fake_ttl).is_ok() {
                            let fake = build_fake_udp_packet(payload);
                            for _ in 0..group.udp_fake_repeats {
                                let _ = target_sock.send_to(&fake, dst).await;
                            }
                            let _ = crate::native_fake::set_socket_ttl(&sock_ref, is_v6, orig_ttl);
                        }
                    }
                }
                let _ = target_sock.send_to(payload, dst).await;
            }
            res = remote_udp4.recv_from(&mut r4_buf) => {
                let Ok((n, from)) = res else { continue };
                let Some(peer) = client_peer else { continue };
                let pkt = encode_socks5_udp_packet(from, &r4_buf[..n]);
                let _ = client_udp.send_to(&pkt, peer).await;
            }
            res = async {
                match remote_udp6.as_ref() {
                    Some(s6) => s6.recv_from(&mut r6_buf).await,
                    None => std::future::pending().await,
                }
            } => {
                let Ok((n, from)) = res else { continue };
                let Some(peer) = client_peer else { continue };
                let pkt = encode_socks5_udp_packet(from, &r6_buf[..n]);
                let _ = client_udp.send_to(&pkt, peer).await;
            }
        }
    }
    Ok(())
}

async fn parse_socks5_udp_packet(pkt: &[u8]) -> Option<(SocketAddr, &[u8])> {
    if pkt.len() < 7 || pkt[2] != 0x00 {
        return None;
    }
    match pkt[3] {
        0x01 if pkt.len() >= 10 => {
            let ip = Ipv4Addr::new(pkt[4], pkt[5], pkt[6], pkt[7]);
            let port = u16::from_be_bytes([pkt[8], pkt[9]]);
            Some((SocketAddr::new(IpAddr::V4(ip), port), &pkt[10..]))
        }
        0x04 if pkt.len() >= 22 => {
            let mut oct = [0u8; 16];
            oct.copy_from_slice(&pkt[4..20]);
            let port = u16::from_be_bytes([pkt[20], pkt[21]]);
            Some((SocketAddr::new(IpAddr::V6(Ipv6Addr::from(oct)), port), &pkt[22..]))
        }
        0x03 => {
            let len = pkt[4] as usize;
            if pkt.len() < 7 + len {
                return None;
            }
            let host = std::str::from_utf8(&pkt[5..5 + len]).ok()?;
            let port = u16::from_be_bytes([pkt[5 + len], pkt[6 + len]]);
            let addr = tokio::net::lookup_host((host, port))
                .await
                .ok()?
                .min_by_key(|a| a.is_ipv6())?;
            Some((addr, &pkt[7 + len..]))
        }
        _ => None,
    }
}

fn encode_socks5_udp_packet(from: SocketAddr, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + payload.len());
    out.extend_from_slice(&[0x00, 0x00, 0x00]);
    match from {
        SocketAddr::V4(v4) => {
            out.push(0x01);
            out.extend_from_slice(&v4.ip().octets());
            out.extend_from_slice(&v4.port().to_be_bytes());
        }
        SocketAddr::V6(v6) => {
            out.push(0x04);
            out.extend_from_slice(&v6.ip().octets());
            out.extend_from_slice(&v6.port().to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    out
}

fn looks_like_quic_or_discord_udp(data: &[u8]) -> bool {
    if data.len() >= 1200 && (data[0] & 0xC0) == 0xC0 {
        return true; // QUIC Initial
    }
    if data.len() == 74 && data[0] == 0x00 && data[1] == 0x01 && data[2] == 0x00 && data[3] == 0x46 {
        return true; // Discord IP Discovery
    }
    if data.len() >= 20 && data[4..8] == [0x21, 0x12, 0xA4, 0x42] {
        return true; // STUN
    }
    false
}

fn build_fake_udp_packet(orig: &[u8]) -> Vec<u8> {
    if orig.len() == 74 && orig[0] == 0x00 && orig[1] == 0x01 {
        let mut pkt = vec![0u8; 74];
        pkt[0] = 0x00;
        pkt[1] = 0x01;
        pkt[2] = 0x00;
        pkt[3] = 0x46;
        pkt[7] = 0x01;
        return pkt;
    }
    let mut pkt = vec![0u8; orig.len().clamp(64, 1200)];
    rand::rng().fill(&mut pkt[..]);
    pkt[0] = 0xC3; // QUIC long header lookalike
    pkt
}

// ---------------------------------------------------------------------------
// TLS ClientHello parsing & TLS record splitting
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsClientHelloInfo {
    pub sni: String,
    pub sni_start: usize,
    pub sni_end: usize,
    pub midsld: usize,
}

/// Parses a TLS ClientHello record and returns exact SNI and `midsld` byte offsets.
pub fn parse_tls_client_hello(data: &[u8]) -> Option<TlsClientHelloInfo> {
    if data.len() < 44 || data[0] != 0x16 || data[1] != 0x03 || data[5] != 0x01 {
        return None;
    }
    let mut pos = 5 + 4 + 2 + 32; // record(5) + handshake(4) + version(2) + random(32)
    if pos >= data.len() {
        return None;
    }
    let sid_len = data[pos] as usize;
    pos += 1 + sid_len;
    if pos + 2 > data.len() {
        return None;
    }
    let cs_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
    pos += 2 + cs_len;
    if pos >= data.len() {
        return None;
    }
    let comp_len = data[pos] as usize;
    pos += 1 + comp_len;
    if pos + 2 > data.len() {
        return None;
    }
    let ext_total = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
    pos += 2;
    let ext_end = (pos + ext_total).min(data.len());
    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([data[pos], data[pos + 1]]);
        let ext_len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + ext_len > ext_end {
            break;
        }
        if ext_type == 0x0000 && ext_len >= 5 {
            // server_name list: 2-byte list len, 1-byte type (0 = host_name), 2-byte name len
            let name_type = data[pos + 2];
            let name_len = u16::from_be_bytes([data[pos + 3], data[pos + 4]]) as usize;
            let name_start = pos + 5;
            if name_type == 0x00 && name_start + name_len <= pos + ext_len {
                let sni = String::from_utf8_lossy(&data[name_start..name_start + name_len])
                    .to_ascii_lowercase();
                let midsld = compute_midsld_offset(&sni, name_start);
                return Some(TlsClientHelloInfo {
                    sni,
                    sni_start: name_start,
                    sni_end: name_start + name_len,
                    midsld,
                });
            }
        }
        pos += ext_len;
    }
    None
}

fn compute_midsld_offset(host: &str, start: usize) -> usize {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() >= 2 {
        let sld_idx = labels.len() - 2;
        let prefix_len: usize = labels[..sld_idx].iter().map(|l| l.len() + 1).sum();
        let sld_len = labels[sld_idx].len();
        start + prefix_len + (sld_len / 2).max(1)
    } else {
        start + (host.len() / 2).max(1)
    }
}

fn resolve_tls_positions(tokens: &[String], info: &TlsClientHelloInfo, total_len: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for raw in tokens {
        let tok = raw.trim().to_ascii_lowercase();
        let pos = if tok == "midsld" {
            Some(info.midsld)
        } else if tok == "host" || tok == "sni" {
            Some(info.sni_start)
        } else if tok == "host+1" || tok == "1+s" {
            Some(info.sni_start + 1)
        } else if tok == "host+2" || tok == "2+s" {
            Some(info.sni_start + 2)
        } else if tok == "endhost-1" {
            Some(info.sni_end.saturating_sub(1))
        } else if let Some(n) = tok.strip_prefix("midsld+").and_then(|s| s.parse::<usize>().ok()) {
            Some(info.midsld + n)
        } else if let Some(n) = tok.strip_prefix("midsld-").and_then(|s| s.parse::<usize>().ok()) {
            Some(info.midsld.saturating_sub(n))
        } else if let Ok(n) = tok.parse::<usize>() {
            Some(n)
        } else {
            None
        };
        if let Some(p) = pos {
            if p >= 1 && p < total_len {
                out.push(p);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn resolve_numeric_positions(tokens: &[String], total_len: usize) -> Vec<usize> {
    let mut out: Vec<usize> = tokens
        .iter()
        .filter_map(|t| t.parse::<usize>().ok())
        .filter(|&p| p >= 1 && p < total_len)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Inserts an RFC 7685 TLS Padding extension (`0x0015`) at the front of the
/// ClientHello extensions list (BEFORE SNI), stripping any pre-existing `0x0015`
/// extension first so strict TLS servers never see duplicate extension types.
pub fn pad_tls_client_hello_before_sni(data: &[u8], pad_bytes: usize) -> Vec<u8> {
    if pad_bytes == 0 || data.len() < 46 || data[0] != 0x16 || data[1] != 0x03 || data[5] != 0x01 {
        return data.to_vec();
    }
    let rec_len = u16::from_be_bytes([data[3], data[4]]) as usize;
    if 5 + rec_len > data.len() || rec_len < 41 {
        return data.to_vec();
    }
    let hs_len = ((data[6] as usize) << 16) | ((data[7] as usize) << 8) | (data[8] as usize);
    // Only rewrite single-record ClientHello handshakes where record holds the full ClientHello.
    if hs_len + 4 != rec_len {
        return data.to_vec();
    }
    let mut pos = 5 + 4 + 2 + 32;
    if pos >= 5 + rec_len {
        return data.to_vec();
    }
    let sid_len = data[pos] as usize;
    pos += 1 + sid_len;
    if pos + 2 > 5 + rec_len {
        return data.to_vec();
    }
    let cs_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
    pos += 2 + cs_len;
    if pos >= 5 + rec_len {
        return data.to_vec();
    }
    let comp_len = data[pos] as usize;
    pos += 1 + comp_len;
    if pos + 2 > 5 + rec_len {
        return data.to_vec();
    }
    let ext_len_pos = pos;
    let ext_total = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
    pos += 2;
    let ext_end = pos + ext_total;
    if ext_end != 5 + rec_len {
        return data.to_vec();
    }

    // Collect existing extensions, stripping any pre-existing Padding (0x0015).
    let mut kept_exts = Vec::with_capacity(ext_total);
    let mut cur = pos;
    while cur + 4 <= ext_end {
        let etype = u16::from_be_bytes([data[cur], data[cur + 1]]);
        let elen = u16::from_be_bytes([data[cur + 2], data[cur + 3]]) as usize;
        if cur + 4 + elen > ext_end {
            return data.to_vec();
        }
        if etype != 0x0015 {
            kept_exts.extend_from_slice(&data[cur..cur + 4 + elen]);
        }
        cur += 4 + elen;
    }

    let base_rec_len = (pos - 5) + kept_exts.len();
    let max_pad = 16000usize.saturating_sub(base_rec_len + 4);
    let actual_pad = pad_bytes.min(max_pad);
    if actual_pad < 16 {
        return data.to_vec();
    }

    let new_ext_total = 4 + actual_pad + kept_exts.len();
    let new_rec_len = (pos - 5) + new_ext_total;
    let new_hs_len = new_rec_len - 4;
    if new_ext_total > u16::MAX as usize || new_rec_len > 16384 {
        return data.to_vec();
    }

    let mut out = Vec::with_capacity(5 + new_rec_len + (data.len() - (5 + rec_len)));
    out.extend_from_slice(&data[..ext_len_pos]);
    out[3..5].copy_from_slice(&(new_rec_len as u16).to_be_bytes());
    out[6] = ((new_hs_len >> 16) & 0xff) as u8;
    out[7] = ((new_hs_len >> 8) & 0xff) as u8;
    out[8] = (new_hs_len & 0xff) as u8;
    out.extend_from_slice(&(new_ext_total as u16).to_be_bytes());
    // RFC 7685 Padding extension (0x0015) of zero bytes BEFORE SNI
    out.extend_from_slice(&[0x00, 0x15]);
    out.extend_from_slice(&(actual_pad as u16).to_be_bytes());
    out.resize(out.len() + actual_pad, 0x00);
    out.extend_from_slice(&kept_exts);
    out.extend_from_slice(&data[5 + rec_len..]);
    out
}

/// Splits a single TLS record (0x16 0x03 0x0X <u16 len> <body...>) into multiple
/// valid TLS records at the given byte offsets (relative to the original buffer).
pub fn split_tls_records(data: &[u8], split_offsets: &[usize]) -> Vec<u8> {
    split_tls_records_with_ver(data, split_offsets, None)
}

pub fn split_tls_records_with_ver(
    data: &[u8],
    split_offsets: &[usize],
    ver_override: Option<[u8; 2]>,
) -> Vec<u8> {
    if data.len() < 6 || data[0] != 0x16 || data[1] != 0x03 {
        return data.to_vec();
    }
    let rec_len = u16::from_be_bytes([data[3], data[4]]) as usize;
    if 5 + rec_len > data.len() {
        return data.to_vec();
    }
    let body = &data[5..5 + rec_len];
    let tail = &data[5 + rec_len..];
    let (ver_major, ver_minor) = ver_override
        .map(|v| (v[0], v[1]))
        .unwrap_or((data[1], data[2]));

    let mut body_cuts: Vec<usize> = split_offsets
        .iter()
        .filter_map(|&off| {
            if off > 5 && off < 5 + rec_len {
                Some(off - 5)
            } else if off >= 1 && off < 5 && off < body.len() {
                Some(off)
            } else {
                None
            }
        })
        .collect();
    body_cuts.sort_unstable();
    body_cuts.dedup();
    if body_cuts.is_empty() {
        return data.to_vec();
    }

    let mut out = Vec::with_capacity(data.len() + body_cuts.len() * 5);
    let mut prev = 0usize;
    for cut in body_cuts {
        if cut > prev && cut < body.len() {
            let slice = &body[prev..cut];
            out.extend_from_slice(&[0x16, ver_major, ver_minor]);
            out.extend_from_slice(&(slice.len() as u16).to_be_bytes());
            out.extend_from_slice(slice);
            prev = cut;
        }
    }
    if prev < body.len() {
        let slice = &body[prev..];
        out.extend_from_slice(&[0x16, ver_major, ver_minor]);
        out.extend_from_slice(&(slice.len() as u16).to_be_bytes());
        out.extend_from_slice(slice);
    }
    out.extend_from_slice(tail);
    out
}

/// Splits a TLS ClientHello record into uniform small TLS records of `chunk_size` bytes.
pub fn split_tls_records_chunks(data: &[u8], chunk_size: usize) -> Vec<u8> {
    split_tls_records_chunks_with_ver(data, chunk_size, None)
}

pub fn split_tls_records_chunks_with_ver(
    data: &[u8],
    chunk_size: usize,
    ver_override: Option<[u8; 2]>,
) -> Vec<u8> {
    if data.len() < 6 || data[0] != 0x16 || data[1] != 0x03 || chunk_size < 5 {
        return data.to_vec();
    }
    let rec_len = u16::from_be_bytes([data[3], data[4]]) as usize;
    if 5 + rec_len > data.len() {
        return data.to_vec();
    }
    let mut cuts = Vec::new();
    let mut off = 5 + chunk_size;
    while off < 5 + rec_len {
        cuts.push(off);
        off += chunk_size;
    }
    split_tls_records_with_ver(data, &cuts, ver_override)
}

/// Builds a syntactically valid TLS 1.2/1.3 ClientHello packet with a decoy SNI
/// and randomized client random/session ID for TTL-limited fake injection.
pub fn build_fake_tls_client_hello(sni: &str) -> Vec<u8> {
    let host = sni.as_bytes();
    let sni_ext_body_len = 2 + 1 + 2 + host.len();
    let sni_ext_len = 4 + sni_ext_body_len;

    let mut body = Vec::with_capacity(128 + host.len());
    // Client Version TLS 1.2 (0x0303)
    body.extend_from_slice(&[0x03, 0x03]);
    // 32 bytes Random
    let mut rnd = [0u8; 32];
    rand::rng().fill(&mut rnd);
    body.extend_from_slice(&rnd);
    // 32 bytes Session ID
    body.push(32);
    let mut sid = [0u8; 32];
    rand::rng().fill(&mut sid);
    body.extend_from_slice(&sid);
    // Cipher Suites (TLS_AES_128_GCM_SHA256, TLS_CHACHA20_POLY1305_SHA256, ECDHE_RSA_AES_128_GCM)
    let ciphers: [u8; 6] = [0x13, 0x01, 0x13, 0x03, 0xc0, 0x2f];
    body.extend_from_slice(&(ciphers.len() as u16).to_be_bytes());
    body.extend_from_slice(&ciphers);
    // Compression methods: null
    body.extend_from_slice(&[0x01, 0x00]);
    // Extensions length
    body.extend_from_slice(&(sni_ext_len as u16).to_be_bytes());
    // SNI Extension (0x0000)
    body.extend_from_slice(&[0x00, 0x00]);
    body.extend_from_slice(&(sni_ext_body_len as u16).to_be_bytes());
    body.extend_from_slice(&((1 + 2 + host.len()) as u16).to_be_bytes());
    body.push(0x00); // host_name
    body.extend_from_slice(&(host.len() as u16).to_be_bytes());
    body.extend_from_slice(host);

    // Handshake header: ClientHello (0x01) + 3-byte len
    let hs_len = body.len();
    let mut record = Vec::with_capacity(9 + hs_len);
    record.extend_from_slice(&[0x16, 0x03, 0x01]);
    record.extend_from_slice(&((hs_len + 4) as u16).to_be_bytes());
    record.push(0x01);
    record.push(((hs_len >> 16) & 0xff) as u8);
    record.push(((hs_len >> 8) & 0xff) as u8);
    record.push((hs_len & 0xff) as u8);
    record.extend_from_slice(&body);
    record
}

// ---------------------------------------------------------------------------
// HTTP helpers
// ---------------------------------------------------------------------------

fn is_http_request(data: &[u8]) -> bool {
    const METHODS: &[&[u8]] = &[b"GET ", b"POST ", b"HEAD ", b"PUT ", b"DELETE ", b"OPTIONS ", b"PATCH "];
    METHODS.iter().any(|m| data.starts_with(m))
}

fn extract_http_host(data: &[u8]) -> Option<String> {
    if !is_http_request(data) {
        return None;
    }
    let text = std::str::from_utf8(data).ok()?;
    for line in text.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") {
                let host = v.trim().split(':').next().unwrap_or("").trim();
                if !host.is_empty() {
                    return Some(host.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

/// Validates the first reply bytes from the server to catch DPI interference
/// before caching a strategy as the sticky winner for a domain.
fn is_valid_first_reply(reply: &[u8], is_tls: bool, is_http: bool, req_host: &str) -> bool {
    if reply.is_empty() {
        return false;
    }
    if is_tls {
        // Must be a TLS Handshake record (0x16 0x03 ...); reject TLS alerts (0x15)
        // and non-TLS HTTP/HTML block pages injected by middleboxes.
        if reply.len() < 6 || reply[0] != 0x16 || reply[1] != 0x03 {
            return false;
        }
        // Byte 5 is HandshakeType: 0x02 = ServerHello (accept ServerHello or HelloRetryRequest).
        return reply[5] == 0x02;
    }
    if is_http {
        let Ok(text) = std::str::from_utf8(reply) else {
            return false;
        };
        let Some(first_line) = text.lines().next() else {
            return false;
        };
        let mut parts = first_line.split_whitespace();
        let proto = parts.next().unwrap_or("");
        let code: u16 = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
        if !proto.starts_with("HTTP/") || code == 0 {
            return false;
        }
        if matches!(code, 301 | 302 | 303 | 307 | 308) {
            let loc = text
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("location").then(|| v.trim())
                })
                .unwrap_or("");
            if let Some(loc_host) = extract_url_host(loc) {
                let req_norm = req_host.trim_start_matches("www.").to_ascii_lowercase();
                let loc_norm = loc_host.trim_start_matches("www.").to_ascii_lowercase();
                // Cross-host redirect on a plain HTTP probe usually indicates an ISP block stub.
                if !req_norm.is_empty() && loc_norm != req_norm && !loc_norm.ends_with(&format!(".{req_norm}")) {
                    return false;
                }
            }
        }
        return true;
    }
    true
}

fn extract_url_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = host.split(':').next()?;
    (!host.is_empty()).then_some(host)
}

fn modify_http_request_with(
    data: &[u8],
    mod_header_case: bool,
    mod_domain_case: bool,
    remove_space: bool,
) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(data) else {
        return data.to_vec();
    };
    let lower = text.to_ascii_lowercase();
    let Some(idx) = lower.find("\r\nhost:") else {
        return data.to_vec();
    };
    let header_start = idx + 2;
    let line_end = text[header_start..]
        .find("\r\n")
        .map(|off| header_start + off)
        .unwrap_or(data.len());
    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(&data[..header_start]);
    if mod_header_case {
        out.extend_from_slice(b"hOsT:");
    } else {
        out.extend_from_slice(&data[header_start..header_start + 5]);
    }
    let val_slice = &data[header_start + 5..line_end];
    let trimmed_start = val_slice
        .iter()
        .position(|&b| b != b' ' && b != b'\t')
        .unwrap_or(val_slice.len());
    if !remove_space {
        out.extend_from_slice(&val_slice[..trimmed_start]);
    }
    let domain_bytes = &val_slice[trimmed_start..];
    if mod_domain_case {
        for (i, &b) in domain_bytes.iter().enumerate() {
            let c = if i % 2 == 1 {
                b.to_ascii_uppercase()
            } else {
                b.to_ascii_lowercase()
            };
            out.push(c);
        }
    } else {
        out.extend_from_slice(domain_bytes);
    }
    out.extend_from_slice(&data[line_end..]);
    out
}

fn resolve_http_positions(tokens: &[String], data: &[u8]) -> Vec<usize> {
    let mut out = resolve_numeric_positions(tokens, data.len());
    if let Ok(text) = std::str::from_utf8(data) {
        if let Some(idx) = text.to_ascii_lowercase().find("\r\nhost:") {
            let host_val = idx + 8;
            if host_val + 2 < data.len() {
                out.push(host_val + 2);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fake_tls_client_hello_and_splits_into_valid_records() {
        let hello = build_fake_tls_client_hello("www.youtube.com");
        let info = parse_tls_client_hello(&hello).expect("valid ClientHello");
        assert_eq!(info.sni, "www.youtube.com");
        assert_eq!(&hello[info.sni_start..info.sni_end], b"www.youtube.com");
        assert!(info.midsld > info.sni_start && info.midsld < info.sni_end);

        let split = split_tls_records(&hello, &[info.sni_start + 1, info.midsld]);
        assert_eq!(split.len(), hello.len() + 10); // 2 extra 5-byte TLS headers

        // Reassemble all TLS record payloads and verify byte-exact equality with original body.
        let mut reassembled = Vec::new();
        let mut pos = 0;
        let mut count = 0;
        while pos < split.len() {
            assert_eq!(split[pos], 0x16);
            assert_eq!(split[pos + 1], 0x03);
            let len = u16::from_be_bytes([split[pos + 3], split[pos + 4]]) as usize;
            reassembled.extend_from_slice(&split[pos + 5..pos + 5 + len]);
            pos += 5 + len;
            count += 1;
        }
        assert_eq!(count, 3);
        assert_eq!(reassembled, &hello[5..]);
    }

    #[test]
    fn parses_fallback_chain_args_and_hostlist_matching() {
        let args: Vec<String> = [
            "--tlsrec=1,midsld",
            "--split=1,midsld",
            "--delay=2",
            "--udp-fake=6",
            "--udp-ttl=7",
            "--next",
            "--fake-ttl=6",
            "--fake-sni=www.google.com",
            "--tlsrec=chunk=24",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let cfg = NativeDpiConfig::from_args(
            &args,
            vec!["youtube.com".into(), "discord.com".into()],
            vec!["music.youtube.com".into()],
        );
        assert_eq!(cfg.groups.len(), 2);
        assert_eq!(cfg.groups[0].delay_ms, 2);
        assert_eq!(cfg.groups[0].udp_fake_repeats, 6);
        assert_eq!(cfg.groups[1].fake_ttl, Some(6));
        assert_eq!(cfg.groups[1].tlsrec_chunk, Some(24));

        assert!(cfg.should_desync_host("www.youtube.com"));
        assert!(!cfg.should_desync_host("music.youtube.com"));
        assert!(!cfg.should_desync_host("sberbank.ru"));
    }

    #[test]
    fn socks5_end_to_end_tls_record_split_and_relay() {
        use std::io::{Read, Write};
        use std::net::TcpListener as StdListener;

        let echo = StdListener::bind("127.0.0.1:0").unwrap();
        let echo_port = echo.local_addr().unwrap().port();
        let hello = build_fake_tls_client_hello("www.youtube.com");
        let expected_split_len = hello.len() + 5;

        let server_thread = std::thread::spawn(move || {
            let (mut conn, _) = echo.accept().unwrap();
            let mut buf = vec![0u8; 4096];
            let mut total = 0;
            while total < expected_split_len {
                let n = conn.read(&mut buf[total..]).unwrap();
                if n == 0 {
                    break;
                }
                total += n;
            }
            // Reply with a synthetic ServerHello header so fallback detects success.
            conn.write_all(&[0x16, 0x03, 0x03, 0x00, 0x02, 0x02, 0x00])
                .unwrap();
            total
        });

        let cfg = NativeDpiConfig::from_args(
            &["--tlsrec=midsld".into(), "--split=1,midsld".into()],
            vec![],
            vec![],
        );
        let mut handle = NativeDpiHandle::start(cfg, 0).unwrap();

        let mut client = std::net::TcpStream::connect(("127.0.0.1", handle.port)).unwrap();
        client.write_all(&[0x05, 0x01, 0x00]).unwrap();
        let mut g = [0u8; 2];
        client.read_exact(&mut g).unwrap();
        assert_eq!(g, [0x05, 0x00]);

        let mut req = vec![0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1];
        req.extend_from_slice(&echo_port.to_be_bytes());
        client.write_all(&req).unwrap();
        let mut rep = [0u8; 10];
        client.read_exact(&mut rep).unwrap();
        assert_eq!(rep[1], 0x00);

        client.write_all(&hello).unwrap();
        let mut srv_rep = [0u8; 7];
        client.read_exact(&mut srv_rep).unwrap();
        assert_eq!(srv_rep[0], 0x16);

        let received_bytes = server_thread.join().unwrap();
        assert_eq!(received_bytes, expected_split_len);
        handle.stop();
    }

    #[test]
    fn tls_padding_pushes_sni_past_1500_bytes_and_deduplicates_existing_padding() {
        let orig = build_fake_tls_client_hello("www.youtube.com");
        let padded = pad_tls_client_hello_before_sni(&orig, 1600);
        assert_eq!(padded.len(), orig.len() + 4 + 1600);

        // Verify TLS record & handshake lengths are internally consistent.
        let rec_len = u16::from_be_bytes([padded[3], padded[4]]) as usize;
        assert_eq!(rec_len + 5, padded.len());
        let hs_len = ((padded[6] as usize) << 16) | ((padded[7] as usize) << 8) | (padded[8] as usize);
        assert_eq!(hs_len + 4, rec_len);

        // SNI must still parse identically and now sit past byte 1600.
        let info = parse_tls_client_hello(&padded).expect("padded ClientHello must stay valid");
        assert_eq!(info.sni, "www.youtube.com");
        assert!(info.sni_start > 1600, "SNI should be pushed past 1600B, got {}", info.sni_start);

        // Padding a ClientHello that already has 0x0015 must replace (not duplicate) it.
        let repadded = pad_tls_client_hello_before_sni(&padded, 1500);
        assert_eq!(repadded.len(), orig.len() + 4 + 1500);
        let info2 = parse_tls_client_hello(&repadded).expect("re-padded ClientHello must stay valid");
        assert_eq!(info2.sni, "www.youtube.com");
        assert!(info2.sni_start > 1500);
    }

    #[test]
    fn parses_new_disorder_padding_and_rand_flags() {
        let args: Vec<String> = vec![
            "--tls-pad=1600",
            "--tlsrec=rand",
            "--tlsrec-ver=0303",
            "--disorder-ttl=2",
            "--split=1,midsld",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let cfg = NativeDpiConfig::from_args(&args, vec![], vec![]);
        assert_eq!(cfg.groups.len(), 1);
        assert_eq!(cfg.groups[0].tls_pad_bytes, 1600);
        assert!(cfg.groups[0].tlsrec_rand);
        assert_eq!(cfg.groups[0].tlsrec_ver, Some([0x03, 0x03]));
        assert_eq!(cfg.groups[0].fake_ttl, Some(2));
    }

    #[test]
    #[ignore = "live network smoke test against real HTTPS endpoints"]
    fn live_network_smoke_test_all_native_techniques() {
        let profiles: &[(&str, &[&str])] = &[
            ("tlsrec+split", &["--tlsrec=1,midsld", "--split=1,midsld", "--delay=2"]),
            ("tls-pad-1600+tlsrec", &["--tls-pad=1600", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2"]),
            ("tlsrec=rand+ver=rand", &["--tlsrec=rand", "--tlsrec-ver=rand", "--split=1,host+1,midsld", "--delay=2"]),
            ("disorder-ttl=2+tlsrec", &["--disorder-ttl=2", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2"]),
            ("auto-cascade", &[
                "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2",
                "--next",
                "--tls-pad=1600", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2",
                "--next",
                "--disorder-ttl=2", "--tlsrec=1,midsld", "--split=1,midsld", "--delay=2",
            ]),
        ];
        let urls = [
            ("google", "https://www.google.com/generate_204"),
            ("youtube", "https://www.youtube.com/generate_204"),
            ("yt-16kb", "https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"),
            ("discord", "https://discord.com/api/v10/gateway"),
        ];

        // 0. Direct baseline (no proxy) to check if the test binary has internet access.
        let direct_agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(5)))
                .http_status_as_error(false)
                .build(),
        );
        eprintln!("=== Direct baseline (no proxy) ===");
        for (name, url) in urls {
            let t0 = Instant::now();
            match direct_agent.get(url).call() {
                Ok(mut resp) => {
                    let status = resp.status().as_u16();
                    let bytes = resp.body_mut().read_to_vec().map(|b| b.len()).unwrap_or(0);
                    eprintln!("  [{name:8}] OK   HTTP {status}  {bytes:6} B  ({} ms)", t0.elapsed().as_millis());
                }
                Err(err) => {
                    eprintln!("  [{name:8}] FAIL {err} ({} ms)", t0.elapsed().as_millis());
                }
            }
        }

        for (label, raw_args) in profiles {
            let args: Vec<String> = raw_args.iter().map(|s| s.to_string()).collect();
            let cfg = NativeDpiConfig::from_args(&args, vec![], vec![]);
            let mut handle = NativeDpiHandle::start(cfg, 0).expect("start native dpi");
            let proxy_url = format!("socks5h://127.0.0.1:{}", handle.port);
            eprintln!("=== Strategy: {} (port {}) ===", label, handle.port);
            for (name, url) in urls {
                let t0 = Instant::now();
                let out = std::process::Command::new("curl")
                    .args([
                        "-sS",
                        "--socks5-hostname",
                        &format!("127.0.0.1:{}", handle.port),
                        "--max-time",
                        "6",
                        "-o",
                        "/dev/null",
                        "-w",
                        "HTTP %{http_code} %{size_download}B",
                        url,
                    ])
                    .output();
                match out {
                    Ok(o) if o.status.success() => {
                        let s = String::from_utf8_lossy(&o.stdout);
                        eprintln!("  [{name:8}] OK   {s} ({} ms) [curl]", t0.elapsed().as_millis());
                    }
                    Ok(o) => {
                        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                        eprintln!("  [{name:8}] FAIL {err} ({} ms) [curl]", t0.elapsed().as_millis());
                    }
                    Err(err) => {
                        eprintln!("  [{name:8}] FAIL spawn curl: {err} (proxy={proxy_url})");
                    }
                }
            }
            handle.stop();
        }
    }

    #[test]
    fn validates_tls_server_hello_and_rejects_http_block_redirects() {
        // Valid TLS ServerHello header
        assert!(is_valid_first_reply(&[0x16, 0x03, 0x03, 0x00, 0x02, 0x02, 0x00], true, false, "youtube.com"));
        // TLS Alert rejected
        assert!(!is_valid_first_reply(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x28], true, false, "youtube.com"));
        // Plain HTTP block page on TLS port rejected
        assert!(!is_valid_first_reply(b"HTTP/1.1 302 Found\r\nLocation: http://warning.rt.ru/\r\n\r\n", true, false, "youtube.com"));
        // Same-host HTTP->HTTPS redirect allowed
        assert!(is_valid_first_reply(b"HTTP/1.1 301 Moved\r\nLocation: https://www.youtube.com/\r\n\r\n", false, true, "youtube.com"));
        // Cross-host ISP block stub redirect rejected
        assert!(!is_valid_first_reply(b"HTTP/1.1 302 Found\r\nLocation: http://warning.rt.ru/?id=123\r\n\r\n", false, true, "youtube.com"));
    }

    #[test]
    fn http_mod_transforms_header_domain_and_spacing() {
        let req = b"GET / HTTP/1.1\r\nHost: youtube.com\r\nConnection: close\r\n\r\n";
        let out = modify_http_request_with(req, true, true, true);
        let text = std::str::from_utf8(&out).unwrap();
        assert!(text.contains("\r\nhOsT:yOuTuBe.cOm\r\n"), "got: {text}");
    }

    #[test]
    fn parses_fake_md5sig_disoob_and_persists_sticky_cache() {
        let args: Vec<String> = [
            "--fake=midsld",
            "--fake-ttl=6",
            "--fake-sni=example.org",
            "--md5sig",
            "--next",
            "--disoob=midsld",
            "--disorder-ttl=2",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let tmp = std::env::temp_dir().join(format!("pm-ndpi-sticky-test-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&tmp);

        let cfg = NativeDpiConfig::from_args(&args, vec![], vec![]).with_sticky_cache(tmp.clone());
        assert_eq!(cfg.groups[0].fake_pos.as_deref(), Some("midsld"));
        assert!(cfg.groups[0].md5sig);
        assert_eq!(cfg.groups[0].fake_sni, "example.org");
        assert_eq!(cfg.groups[1].disoob_pos.as_deref(), Some("midsld"));

        let disk = DiskStickyFile {
            strategy_key: cfg.strategy_key.clone(),
            entries: HashMap::from([(
                "youtube.com".to_string(),
                DiskStickyEntry {
                    group: 1,
                    updated_at: now_unix_secs(),
                },
            )]),
        };
        std::fs::write(&tmp, serde_json::to_vec(&disk).unwrap()).unwrap();
        let loaded = load_sticky_cache(&cfg);
        assert_eq!(loaded.get("youtube.com").map(|(g, _)| *g), Some(1));

        // Different strategy args must not reuse stale group indices.
        let other_cfg = NativeDpiConfig::from_args(&["--tlsrec=1".into()], vec![], vec![])
            .with_sticky_cache(tmp.clone());
        assert!(load_sticky_cache(&other_cfg).is_empty());
        let _ = std::fs::remove_file(&tmp);
    }
}
