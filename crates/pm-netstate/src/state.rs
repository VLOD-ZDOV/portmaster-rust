//! Port of Go `service/network/state`: cached socket tables and lookups.
//!
//! The tables are refreshed from [`ProcFs`] at most every 10ms and are used to
//! map a packet to the owning process.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};

use crate::packet::{IpProtocol, IpVersion, PacketInfo};
use crate::proc::{ProcFs, Stack};
use crate::scope::is_local_multicast;
use crate::socket::{Address, BindInfo, ConnectionInfo, SocketInfo};
#[cfg(not(windows))]
use crate::socket::UNDEFINED_PROCESS_ID;

/// Duration after which an unseen UDP connection counts as ended.
pub const UDP_CONNECTION_TTL: Duration = Duration::from_secs(10 * 60);
/// Maximum time a UDP connection state is kept.
pub const UDP_CONN_STATE_TTL: Duration = Duration::from_secs(72 * 3600);
/// Shortened maximum time when a socket has many states.
pub const UDP_CONN_STATE_SHORTENED_TTL: Duration = Duration::from_secs(3 * 3600);
/// Soft limit of UDP connection states per socket.
pub const AGGRESSIVE_CLEANING_THRESHOLD: usize = 256;
/// Hard limit of UDP connection states per socket to prevent memory exhaustion DoS.
pub const MAX_UDP_CONN_STATES_PER_SOCKET: usize = 512;
/// Maximum number of local UDP sockets tracked in `UdpTable::states`.
const MAX_UDP_LOCAL_SOCKETS: usize = 4096;
/// Periodic clean interval for UDP connection states.
pub const UDP_STATES_CLEAN_INTERVAL: Duration = Duration::from_secs(30);

const MIN_DURATION_BETWEEN_TABLE_UPDATES: Duration = Duration::from_millis(10);
const LOOKUP_TRIES: usize = 5;
const FAST_LOOKUP_TRIES: usize = 2;
#[cfg(not(windows))]
const CHECK_PID_TRIES: usize = 5;
#[cfg(not(windows))]
const CHECK_PID_BASE_WAIT: Duration = Duration::from_millis(5);
const ERROR_LOG_RATE_LIMIT: Duration = Duration::from_secs(10);

fn log_table_error(limiter: &Mutex<Option<Instant>>, stack: Stack, error: &dyn std::fmt::Display) {
    let mut last = limiter.lock().unwrap_or_else(|error| error.into_inner());
    let should_log = match *last {
        Some(instant) => instant.elapsed() >= ERROR_LOG_RATE_LIMIT,
        None => true,
    };
    if should_log {
        *last = Some(Instant::now());
        tracing::warn!(?stack, %error, "state: failed to get socket table");
    }
}

#[cfg(windows)]
fn query_tcp_table(stack: Stack) -> std::result::Result<(Vec<ConnectionInfo>, Vec<BindInfo>), String> {
    let data = match stack {
        Stack::Tcp4 => pm_winplatform::iphelper::get_tcp4_table().map_err(|e| e.to_string())?,
        Stack::Tcp6 => pm_winplatform::iphelper::get_tcp6_table().map_err(|e| e.to_string())?,
        _ => return Err("invalid stack for TCP".to_string()),
    };
    let mut connections = Vec::with_capacity(data.connections.len());
    for entry in data.connections {
        let info = ConnectionInfo::new(
            Address::new(entry.local.ip, entry.local.port),
            Address::new(entry.remote.ip, entry.remote.port),
            0,
            0,
        );
        info.set_pid(entry.pid);
        connections.push(info);
    }
    let mut listeners = Vec::with_capacity(data.binds.len());
    for entry in data.binds {
        let info = BindInfo::new(Address::new(entry.local.ip, entry.local.port), 0, 0);
        info.set_pid(entry.pid);
        listeners.push(info);
    }
    Ok((connections, listeners))
}

#[cfg(windows)]
fn query_udp_table(stack: Stack) -> std::result::Result<Vec<BindInfo>, String> {
    let data = match stack {
        Stack::Udp4 => pm_winplatform::iphelper::get_udp4_table().map_err(|e| e.to_string())?,
        Stack::Udp6 => pm_winplatform::iphelper::get_udp6_table().map_err(|e| e.to_string())?,
        _ => return Err("invalid stack for UDP".to_string()),
    };
    let mut binds = Vec::with_capacity(data.binds.len());
    for entry in data.binds {
        let info = BindInfo::new(Address::new(entry.local.ip, entry.local.port), 0, 0);
        info.set_pid(entry.pid);
        binds.push(info);
    }
    Ok(binds)
}

/// Errors returned by the state lookups.
#[derive(Debug, thiserror::Error)]
pub enum LookupError {
    #[error("could not find connection in system state tables")]
    ConnectionNotFound,
    #[error("unsupported protocol for finding process")]
    UnsupportedProtocol,
}

/// Result type of the state lookups.
pub type Result<T> = std::result::Result<T, LookupError>;

/// The result of a successful lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LookupResult {
    /// PID of the owning process, or [`UNDEFINED_PROCESS_ID`].
    pub pid: i32,
    /// Whether the packet belongs to an inbound connection.
    pub inbound: bool,
}

/// All system state tables, like Go `state.Info`.
#[derive(Debug, Default)]
pub struct Info {
    pub tcp4_connections: Vec<Arc<ConnectionInfo>>,
    pub tcp4_listeners: Vec<Arc<BindInfo>>,
    pub tcp6_connections: Vec<Arc<ConnectionInfo>>,
    pub tcp6_listeners: Vec<Arc<BindInfo>>,
    pub udp4_binds: Vec<Arc<BindInfo>>,
    pub udp6_binds: Vec<Arc<BindInfo>>,
}

type TcpSnapshot = (Vec<Arc<ConnectionInfo>>, Vec<Arc<BindInfo>>);

struct TcpTable {
    stack: Stack,
    snapshot: RwLock<TcpSnapshot>,
    last_update: Mutex<Option<SystemTime>>,
    limiter: Mutex<Option<Instant>>,
    last_error_log: Mutex<Option<Instant>>,
}

impl TcpTable {
    fn new(stack: Stack) -> TcpTable {
        TcpTable {
            stack,
            snapshot: RwLock::new((Vec::new(), Vec::new())),
            last_update: Mutex::new(None),
            limiter: Mutex::new(None),
            last_error_log: Mutex::new(None),
        }
    }

    fn current(&self) -> (Vec<Arc<ConnectionInfo>>, Vec<Arc<BindInfo>>) {
        self.snapshot
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn up_to_date(&self, packet: &PacketInfo) -> bool {
        self.last_update
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some_and(|updated| updated >= packet.seen_at)
    }

    /// Returns whether the current tables can be checked before updating,
    /// like Go `lookup`: use them if the packet was seen after the last update.
    fn lookup_current(&self, packet: &PacketInfo) -> bool {
        self.last_update
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some_and(|updated| packet.seen_at >= updated)
    }

    fn update(&self, procfs: &ProcFs) -> (Vec<Arc<ConnectionInfo>>, Vec<Arc<BindInfo>>) {
        {
            let mut limiter = self.limiter.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(last) = *limiter {
                let elapsed = last.elapsed();
                if elapsed < MIN_DURATION_BETWEEN_TABLE_UPDATES {
                    std::thread::sleep(MIN_DURATION_BETWEEN_TABLE_UPDATES - elapsed);
                }
            }
            *limiter = Some(Instant::now());

            #[cfg(windows)]
            let res = {
                let _ = procfs;
                query_tcp_table(self.stack)
            };
            #[cfg(not(windows))]
            let res = procfs.table(self.stack).map_err(|e| e.to_string());

            match res {
                Ok((connections, listeners)) => {
                    *self
                        .snapshot
                        .write()
                        .unwrap_or_else(|error| error.into_inner()) = (
                        connections.into_iter().map(Arc::new).collect(),
                        listeners.into_iter().map(Arc::new).collect(),
                    );
                    *self.last_update.lock().unwrap_or_else(|error| error.into_inner()) = Some(SystemTime::now());
                }
                Err(error) => {
                    log_table_error(&self.last_error_log, self.stack, &error);
                }
            }
        }
        self.current()
    }
}

#[derive(Debug, Clone, Copy)]
struct UdpState {
    inbound: bool,
    last_seen: SystemTime,
}

/// Connection states of one local bind: remote address to state.
type UdpStates = HashMap<(IpAddr, u16), HashMap<(IpAddr, u16), UdpState>>;

struct UdpTable {
    stack: Stack,
    binds: RwLock<Vec<Arc<BindInfo>>>,
    last_update: Mutex<Option<SystemTime>>,
    limiter: Mutex<Option<Instant>>,
    last_clean: Mutex<Option<Instant>>,
    last_error_log: Mutex<Option<Instant>>,
    states: Mutex<UdpStates>,
}

impl UdpTable {
    fn new(stack: Stack) -> UdpTable {
        UdpTable {
            stack,
            binds: RwLock::new(Vec::new()),
            last_update: Mutex::new(None),
            limiter: Mutex::new(None),
            last_clean: Mutex::new(None),
            last_error_log: Mutex::new(None),
            states: Mutex::new(HashMap::new()),
        }
    }

    fn current(&self) -> Vec<Arc<BindInfo>> {
        self.binds.read().unwrap_or_else(|error| error.into_inner()).clone()
    }

    fn up_to_date(&self, packet: &PacketInfo) -> bool {
        self.last_update
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some_and(|updated| updated >= packet.seen_at)
    }

    /// Returns whether the current binds can be checked before updating,
    /// like Go `lookup`: use them if the packet was seen after the last update.
    fn lookup_current(&self, packet: &PacketInfo) -> bool {
        self.last_update
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some_and(|updated| packet.seen_at >= updated)
    }

    fn update(&self, procfs: &ProcFs) -> Vec<Arc<BindInfo>> {
        {
            let mut limiter = self.limiter.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(last) = *limiter {
                let elapsed = last.elapsed();
                if elapsed < MIN_DURATION_BETWEEN_TABLE_UPDATES {
                    std::thread::sleep(MIN_DURATION_BETWEEN_TABLE_UPDATES - elapsed);
                }
            }
            *limiter = Some(Instant::now());

            #[cfg(windows)]
            let res = {
                let _ = procfs;
                query_udp_table(self.stack)
            };
            #[cfg(not(windows))]
            let res = procfs
                .table(self.stack)
                .map(|(_, binds)| binds)
                .map_err(|e| e.to_string());

            match res {
                Ok(binds) => {
                    *self.binds.write().unwrap_or_else(|error| error.into_inner()) =
                        binds.into_iter().map(Arc::new).collect();
                    *self.last_update.lock().unwrap_or_else(|error| error.into_inner()) = Some(SystemTime::now());
                }
                Err(error) => {
                    log_table_error(&self.last_error_log, self.stack, &error);
                }
            }
        }
        self.current()
    }

    fn get_conn_state(&self, bind: &BindInfo, remote: Address) -> Option<UdpState> {
        self.states
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&(bind.local.ip.to_canonical(), bind.local.port))
            .and_then(|remotes| remotes.get(&(remote.ip.to_canonical(), remote.port)))
            .copied()
    }

    fn get_direction(&self, bind: &BindInfo, packet: &PacketInfo) -> bool {
        let should_clean = {
            let mut lc = self.last_clean.lock().unwrap_or_else(|error| error.into_inner());
            match *lc {
                Some(last) if last.elapsed() >= UDP_STATES_CLEAN_INTERVAL => {
                    *lc = Some(Instant::now());
                    true
                }
                None => {
                    *lc = Some(Instant::now());
                    false
                }
                _ => false,
            }
        };
        if should_clean {
            self.clean_states(SystemTime::now());
        }

        let mut states = self.states.lock().unwrap_or_else(|error| error.into_inner());
        let local_key = (bind.local.ip.to_canonical(), bind.local.port);
        if !states.contains_key(&local_key) && states.len() >= MAX_UDP_LOCAL_SOCKETS {
            if let Some(evict_key) = states
                .iter()
                .min_by_key(|(_, remotes)| {
                    remotes
                        .values()
                        .map(|s| s.last_seen)
                        .max()
                        .unwrap_or(SystemTime::UNIX_EPOCH)
                })
                .map(|(k, _)| *k)
            {
                states.remove(&evict_key);
            }
        }
        let remotes = states.entry(local_key).or_default();
        let remote = (packet.remote_ip().to_canonical(), packet.remote_port());
        match remotes.get_mut(&remote) {
            Some(state) => {
                state.last_seen = SystemTime::now();
                state.inbound
            }
            None => {
                if remotes.len() >= MAX_UDP_CONN_STATES_PER_SOCKET {
                    // Try to prune states past shortened TTL first
                    let now = SystemTime::now();
                    let threshold = now - UDP_CONN_STATE_SHORTENED_TTL;
                    remotes.retain(|_, state| state.last_seen >= threshold);

                    // If still at or over capacity, evict the oldest entry
                    if remotes.len() >= MAX_UDP_CONN_STATES_PER_SOCKET {
                        if let Some((&oldest, _)) = remotes.iter().min_by_key(|(_, state)| state.last_seen) {
                            remotes.remove(&oldest);
                        }
                    }
                }
                remotes.insert(
                    remote,
                    UdpState {
                        inbound: packet.inbound,
                        last_seen: SystemTime::now(),
                    },
                );
                packet.inbound
            }
        }
    }

    fn clean_states(&self, now: SystemTime) {
        let threshold = now - UDP_CONN_STATE_TTL;
        let short_threshold = now - UDP_CONN_STATE_SHORTENED_TTL;
        let has_binds_snapshot = self
            .last_update
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some();

        let active_binds: Vec<(IpAddr, u16)> = self
            .binds
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|bind| (bind.local.ip.to_canonical(), bind.local.port))
            .collect();

        let mut states = self.states.lock().unwrap_or_else(|error| error.into_inner());
        states.retain(|local, remotes| {
            if (has_binds_snapshot || !active_binds.is_empty()) && !active_binds.contains(local) {
                return false;
            }
            remotes.retain(|_, state| state.last_seen >= threshold);
            if remotes.len() > AGGRESSIVE_CLEANING_THRESHOLD {
                remotes.retain(|_, state| state.last_seen >= short_threshold);
            }
            while remotes.len() > MAX_UDP_CONN_STATES_PER_SOCKET {
                if let Some((&oldest, _)) = remotes.iter().min_by_key(|(_, state)| state.last_seen) {
                    remotes.remove(&oldest);
                } else {
                    break;
                }
            }
            !remotes.is_empty()
        });
    }
}

/// The cached system state tables and the lookup API.
pub struct NetState {
    procfs: ProcFs,
    tcp4: TcpTable,
    tcp6: TcpTable,
    udp4: UdpTable,
    udp6: UdpTable,
    tcp_dual_stack: bool,
    udp_dual_stack: bool,
    #[cfg(target_os = "linux")]
    sockdiag: Mutex<Option<crate::sockdiag::SockDiagLookup>>,
}

impl NetState {
    /// Creates a state cache for the given proc file system.
    pub fn new(procfs: ProcFs) -> NetState {
        #[cfg(target_os = "linux")]
        let sockdiag = if procfs.root() == std::path::Path::new("/proc") {
            crate::sockdiag::SockDiagLookup::open().ok()
        } else {
            None
        };
        NetState {
            procfs,
            tcp4: TcpTable::new(Stack::Tcp4),
            tcp6: TcpTable::new(Stack::Tcp6),
            udp4: UdpTable::new(Stack::Udp4),
            udp6: UdpTable::new(Stack::Udp6),
            tcp_dual_stack: false,
            udp_dual_stack: false,
            #[cfg(target_os = "linux")]
            sockdiag: Mutex::new(sockdiag),
        }
    }

    /// State for the live system. Dual-stack lookups are enabled when the kernel
    /// has IPv6: an IPv6 socket bound to `::` (e.g. `*:4422`) also receives IPv4
    /// traffic but is only listed in the IPv6 tables.
    pub fn system() -> NetState {
        let mut state = NetState::new(ProcFs::default());
        if ipv6_stack_present() {
            state.enable_tcp_dual_stack();
            state.enable_udp_dual_stack();
        }
        state
    }

    /// Adds the IPv6 tables to the IPv4 lookups as a dual stack.
    pub fn enable_tcp_dual_stack(&mut self) {
        self.tcp_dual_stack = true;
    }

    /// Adds the IPv6 UDP table to the IPv4 lookups as a dual stack.
    pub fn enable_udp_dual_stack(&mut self) {
        self.udp_dual_stack = true;
    }

    pub fn procfs(&self) -> &ProcFs {
        &self.procfs
    }

    /// Returns the current tables, like Go `state.GetInfo`.
    pub fn info(&self, ipv6: bool) -> Info {
        let (tcp4_connections, tcp4_listeners) = self.tcp4.update(&self.procfs);
        let udp4_binds = self.udp4.update(&self.procfs);
        let mut info = Info {
            tcp4_connections,
            tcp4_listeners,
            udp4_binds,
            ..Info::default()
        };
        if ipv6 {
            let (tcp6_connections, tcp6_listeners) = self.tcp6.update(&self.procfs);
            info.tcp6_connections = tcp6_connections;
            info.tcp6_listeners = tcp6_listeners;
            info.udp6_binds = self.udp6.update(&self.procfs);
        }
        info
    }

    /// Looks up the owning process of the connection a packet belongs to.
    pub fn lookup(&self, packet: &PacketInfo, fast: bool) -> Result<LookupResult> {
        match (packet.version, packet.protocol) {
            (IpVersion::V4, IpProtocol::TCP) => {
                self.lookup_tcp(&self.tcp4, &self.tcp6, packet, fast)
            }
            (IpVersion::V6, IpProtocol::TCP) => self.lookup_tcp_v6(packet, fast),
            (IpVersion::V4, IpProtocol::UDP) => {
                self.lookup_udp(&self.udp4, &self.udp6, packet, fast)
            }
            (IpVersion::V6, IpProtocol::UDP) => self.lookup_udp_v6(packet, fast),
            _ => Err(LookupError::UnsupportedProtocol),
        }
    }

    /// Checks whether the connection is present in the system state tables.
    pub fn exists(&self, packet: &PacketInfo, now: SystemTime) -> bool {
        match (packet.version, packet.protocol) {
            (IpVersion::V4, IpProtocol::TCP) => self.tcp_exists(&self.tcp4, packet),
            (IpVersion::V6, IpProtocol::TCP) => self.tcp_exists(&self.tcp6, packet),
            (IpVersion::V4, IpProtocol::UDP) => self.udp_exists(&self.udp4, packet, now),
            (IpVersion::V6, IpProtocol::UDP) => self.udp_exists(&self.udp6, packet, now),
            _ => false,
        }
    }

    /// Cleans old UDP connection states.
    pub fn clean_udp_states(&self) {
        let now = SystemTime::now();
        self.udp4.update(&self.procfs);
        self.udp4.clean_states(now);
        self.udp6.update(&self.procfs);
        self.udp6.clean_states(now);
    }

    #[cfg(target_os = "linux")]
    fn lookup_tcp_sockdiag(
        &self,
        packet: &PacketInfo,
        dual_stack: bool,
    ) -> Option<LookupResult> {
        let exact = {
            let mut guard = self
                .sockdiag
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let diag = guard.as_mut()?;
            diag.lookup_tcp_with_dual_stack(
                packet.local_ip().to_canonical(),
                packet.local_port(),
                packet.remote_ip().to_canonical(),
                packet.remote_port(),
                dual_stack,
            )?
        };
        let pid = self.procfs.find_pid(exact.uid, exact.inode);
        if pid == UNDEFINED_PROCESS_ID {
            return None;
        }
        Some(LookupResult {
            pid,
            inbound: exact.listening,
        })
    }

    // Go only chains the IPv6 table to the IPv4 one, never the other way round.
    fn lookup_tcp_v6(&self, packet: &PacketInfo, fast: bool) -> Result<LookupResult> {
        #[cfg(target_os = "linux")]
        {
            // Preserve listener-first semantics from cached listeners, then try O(1) SOCK_DIAG
            // before falling back to the 10ms-throttled /proc/net/tcp6 table dump.
            let (_, listeners) = self.tcp6.current();
            if let Some((socket, inbound)) = find_tcp_socket(packet, &[], &listeners) {
                return Ok(LookupResult {
                    pid: self.check_pid(socket.as_ref()),
                    inbound,
                });
            }
            if !packet.inbound {
                if let Some(res) = self.lookup_tcp_sockdiag(packet, false) {
                    return Ok(res);
                }
            }
        }
        for attempt in 1..=LOOKUP_TRIES {
            let (connections, listeners) = if attempt == 1 && self.tcp6.lookup_current(packet) {
                self.tcp6.current()
            } else {
                self.tcp6.update(&self.procfs)
            };
            if let Some((socket, inbound)) = find_tcp_socket(packet, &connections, &listeners) {
                return Ok(LookupResult {
                    pid: self.check_pid(socket.as_ref()),
                    inbound,
                });
            }
            if fast && attempt >= FAST_LOOKUP_TRIES {
                break;
            }
        }
        Err(LookupError::ConnectionNotFound)
    }

    fn lookup_udp_v6(&self, packet: &PacketInfo, fast: bool) -> Result<LookupResult> {
        let inbound_multicast = packet.inbound && is_local_multicast(packet.local_ip());
        for attempt in 1..=LOOKUP_TRIES {
            let binds = if attempt == 1 && self.udp6.lookup_current(packet) {
                self.udp6.current()
            } else {
                self.udp6.update(&self.procfs)
            };
            if let Some(bind) = find_udp_socket(packet, &binds, inbound_multicast) {
                return Ok(self.udp_result(&self.udp6, bind, packet));
            }
            if fast && attempt >= FAST_LOOKUP_TRIES {
                break;
            }
        }
        Err(LookupError::ConnectionNotFound)
    }

    fn lookup_tcp(
        &self,
        table: &TcpTable,
        dual_table: &TcpTable,
        packet: &PacketInfo,
        fast: bool,
    ) -> Result<LookupResult> {
        #[cfg(target_os = "linux")]
        {
            // Check cached listeners first (preserves listener-first inbound detection),
            // then query kernel inet_hashinfo in O(1) via NETLINK_SOCK_DIAG to avoid
            // the 10ms /proc/net/tcp table-update sleep on new connections.
            let (_, listeners) = table.current();
            if let Some((socket, inbound)) = find_tcp_socket(packet, &[], &listeners) {
                return Ok(LookupResult {
                    pid: self.check_pid(socket.as_ref()),
                    inbound,
                });
            }
            if self.tcp_dual_stack {
                let (_, dual_listeners) = dual_table.current();
                if let Some((socket, inbound)) = find_tcp_socket(packet, &[], &dual_listeners) {
                    return Ok(LookupResult {
                        pid: self.check_pid(socket.as_ref()),
                        inbound,
                    });
                }
            }
            if !packet.inbound {
                if let Some(res) = self.lookup_tcp_sockdiag(packet, self.tcp_dual_stack) {
                    return Ok(res);
                }
            }
        }
        for attempt in 1..=LOOKUP_TRIES {
            let (connections, listeners) = if attempt == 1 && table.lookup_current(packet) {
                table.current()
            } else {
                table.update(&self.procfs)
            };
            if let Some((socket, inbound)) = find_tcp_socket(packet, &connections, &listeners) {
                return Ok(LookupResult {
                    pid: self.check_pid(socket.as_ref()),
                    inbound,
                });
            }

            if self.tcp_dual_stack {
                let (connections, listeners) = if attempt == 1 && dual_table.lookup_current(packet) {
                    dual_table.current()
                } else {
                    dual_table.update(&self.procfs)
                };
                if let Some((socket, inbound)) = find_tcp_socket(packet, &connections, &listeners) {
                    return Ok(LookupResult {
                        pid: self.check_pid(socket.as_ref()),
                        inbound,
                    });
                }
            }

            if fast && attempt >= FAST_LOOKUP_TRIES {
                break;
            }
        }

        Err(LookupError::ConnectionNotFound)
    }

    fn lookup_udp(
        &self,
        table: &UdpTable,
        dual_table: &UdpTable,
        packet: &PacketInfo,
        fast: bool,
    ) -> Result<LookupResult> {
        let inbound_multicast = packet.inbound && is_local_multicast(packet.local_ip());

        for attempt in 1..=LOOKUP_TRIES {
            let binds = if attempt == 1 && table.lookup_current(packet) {
                table.current()
            } else {
                table.update(&self.procfs)
            };
            if let Some(bind) = find_udp_socket(packet, &binds, inbound_multicast) {
                return Ok(self.udp_result(table, bind, packet));
            }

            if self.udp_dual_stack {
                let binds = if attempt == 1 && dual_table.lookup_current(packet) {
                    dual_table.current()
                } else {
                    dual_table.update(&self.procfs)
                };
                if let Some(bind) = find_udp_socket(packet, &binds, inbound_multicast) {
                    return Ok(self.udp_result(dual_table, bind, packet));
                }
            }

            if fast && attempt >= FAST_LOOKUP_TRIES {
                break;
            }
        }

        Err(LookupError::ConnectionNotFound)
    }

    fn udp_result(
        &self,
        table: &UdpTable,
        bind: Arc<BindInfo>,
        packet: &PacketInfo,
    ) -> LookupResult {
        // Without a remote port the caller only checks, so the direction of the
        // connection is not changed.
        let inbound = if packet.remote_port() == 0 {
            packet.inbound
        } else {
            table.get_direction(&bind, packet)
        };
        LookupResult {
            pid: self.check_pid(bind.as_ref()),
            inbound,
        }
    }

    fn tcp_exists(&self, table: &TcpTable, packet: &PacketInfo) -> bool {
        let (connections, _) = if table.up_to_date(packet) {
            table.current()
        } else {
            table.update(&self.procfs)
        };

        connections.iter().any(|connection| {
            packet.local_port() == connection.local.port
                && packet.remote_port() == connection.remote.port
                && packet.remote_ip().to_canonical() == connection.remote.ip.to_canonical()
                && packet.local_ip().to_canonical() == connection.local.ip.to_canonical()
        })
    }

    fn udp_exists(&self, table: &UdpTable, packet: &PacketInfo, now: SystemTime) -> bool {
        let binds = if table.up_to_date(packet) {
            table.current()
        } else {
            table.update(&self.procfs)
        };

        let threshold = now - UDP_CONNECTION_TTL;
        for bind in &binds {
            if packet.local_port() == bind.local.port
                && (bind.listens_any
                    || packet.local_ip().to_canonical() == bind.local.ip.to_canonical())
            {
                let remote = Address::new(packet.remote_ip(), packet.remote_port());
                return match table.get_conn_state(bind, remote) {
                    Some(state) => state.last_seen > threshold,
                    None => false,
                };
            }
        }

        false
    }

    fn check_pid(&self, socket: &dyn SocketInfo) -> i32 {
        #[cfg(windows)]
        {
            socket.pid()
        }
        #[cfg(not(windows))]
        {
            let mut pid = socket.pid();
            for attempt in 1..=CHECK_PID_TRIES {
                pid = self.procfs.pid_for(socket);
                if pid != UNDEFINED_PROCESS_ID {
                    break;
                }
                if attempt < CHECK_PID_TRIES {
                    // The kernel may not have created the fd yet; back off.
                    std::thread::sleep(CHECK_PID_BASE_WAIT * attempt as u32);
                }
            }
            pid
        }
    }
}

#[cfg(not(windows))]
fn ipv6_stack_present() -> bool {
    std::path::Path::new("/proc/net/if_inet6").exists()
}

#[cfg(windows)]
fn ipv6_stack_present() -> bool {
    true
}

fn find_tcp_socket(
    packet: &PacketInfo,
    connections: &[Arc<ConnectionInfo>],
    listeners: &[Arc<BindInfo>],
) -> Option<(Arc<dyn SocketInfo>, bool)> {
    // Always search listeners first.
    let local_ip = packet.local_ip().to_canonical();
    let remote_ip = packet.remote_ip().to_canonical();
    for listener in listeners {
        if packet.local_port() == listener.local.port
            && (listener.listens_any || local_ip == listener.local.ip.to_canonical())
        {
            return Some((Arc::clone(listener) as Arc<dyn SocketInfo>, true));
        }
    }

    for connection in connections {
        if packet.local_port() == connection.local.port
            && packet.remote_port() == connection.remote.port
            && remote_ip == connection.remote.ip.to_canonical()
            && local_ip == connection.local.ip.to_canonical()
        {
            return Some((Arc::clone(connection) as Arc<dyn SocketInfo>, false));
        }
    }

    None
}

fn find_udp_socket(
    packet: &PacketInfo,
    binds: &[Arc<BindInfo>],
    inbound_multicast: bool,
) -> Option<Arc<BindInfo>> {
    let local_ip = packet.local_ip().to_canonical();
    binds
        .iter()
        .find(|bind| {
            packet.local_port() == bind.local.port
                && (bind.listens_any
                    || inbound_multicast
                    || local_ip == bind.local.ip.to_canonical())
        })
        .cloned()
}
