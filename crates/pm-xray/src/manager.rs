//! Child-process lifecycle management for `xray-rust`.
//!
//! The binary is launched as `xray-rust run -config <config.json>`. Process
//! output is forwarded to `tracing`; the child is killed on disconnect, on
//! shutdown and when a different node is selected.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use crate::config::{write_config_with_extras, InboundProtocol};
use crate::model::{ProcessState, XrayNode, XrayStatus};
use crate::{Error, Result};

/// Minimal handle over a spawned child, so tests can use a fake process.
pub trait ChildHandle: Send {
    fn id(&self) -> u32;
    fn try_wait(&mut self) -> std::result::Result<Option<i32>, String>;
    fn kill(&mut self) -> std::result::Result<(), String>;
    fn wait(&mut self) -> std::result::Result<i32, String>;
}

/// Injectable process spawner.
pub trait ProcessAdapter: Send + Sync {
    fn spawn(&self, binary: &str, config: &Path) -> std::result::Result<Box<dyn ChildHandle>, String>;
}

/// Adapter that actually starts the Xray binary after validating its path and permissions.
pub struct SystemProcessAdapter {
    bin_dir: PathBuf,
}

impl SystemProcessAdapter {
    pub fn new(bin_dir: PathBuf) -> Self {
        Self { bin_dir }
    }
}

struct SystemChild {
    child: Child,
    id: u32,
}

impl ChildHandle for SystemChild {
    fn id(&self) -> u32 {
        self.id
    }

    fn try_wait(&mut self) -> std::result::Result<Option<i32>, String> {
        self.child
            .try_wait()
            .map(|status| status.map(|status| status.code().unwrap_or(-1)))
            .map_err(|error| error.to_string())
    }

    fn kill(&mut self) -> std::result::Result<(), String> {
        let res = self.child.kill().map_err(|error| error.to_string());
        #[cfg(windows)]
        {
            if matches!(self.child.try_wait(), Ok(None)) {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                // Forcefully terminate the process and any child processes on Windows to prevent zombies
                let pid = self.id;
                if let Err(error) = Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &pid.to_string()])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                {
                    tracing::debug!(pid, %error, "xray: taskkill failed");
                }
            }
        }
        res
    }

    fn wait(&mut self) -> std::result::Result<i32, String> {
        self.child
            .wait()
            .map(|status| status.code().unwrap_or(-1))
            .map_err(|error| error.to_string())
    }
}

impl ProcessAdapter for SystemProcessAdapter {
    fn spawn(&self, binary: &str, config: &Path) -> std::result::Result<Box<dyn ChildHandle>, String> {
        let asset_dir = config.parent().unwrap_or_else(|| Path::new("."));
        let mut candidate = PathBuf::from(binary);
        #[cfg(windows)]
        {
            if !candidate.is_file() && !binary.to_ascii_lowercase().ends_with(".exe") {
                let with_exe = PathBuf::from(format!("{binary}.exe"));
                if with_exe.is_file() {
                    candidate = with_exe;
                }
            }
        }
        if !candidate.is_file()
            && !binary.contains('/')
            && !binary.contains('\\')
        {
            if let Some(resolved) = crate::find_in_path(binary) {
                candidate = resolved;
            }
        }
        let validated = crate::validate_xray_binary_path(&candidate, &self.bin_dir)?;
        let cmd_binary = validated.to_string_lossy().into_owned();
        let mut cmd = Command::new(&validated);
        cmd.arg("run")
            .arg("-config")
            .arg(config)
            .env("XRAY_LOCATION_ASSET", asset_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|error| format!("failed to start {cmd_binary}: {error}"))?;
        let id = child.id();
        if let Some(stdout) = child.stdout.take() {
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                    tracing::info!(target: "xray", pid = id, "{line}");
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
                    tracing::warn!(target: "xray", pid = id, "{line}");
                }
            });
        }
        Ok(Box::new(SystemChild { child, id }))
    }
}

/// Kills the child if the manager is dropped without an explicit disconnect.
struct ChildGuard {
    child: Option<Box<dyn ChildHandle>>,
    active_pid: Arc<AtomicU32>,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if let Err(error) = child.kill() {
                tracing::debug!(pid = child.id(), %error, "xray: failed to kill child on guard drop");
            }
            if let Err(error) = child.wait() {
                tracing::debug!(pid = child.id(), %error, "xray: failed to wait for child on guard drop");
            }
        }
        self.active_pid.store(0, Ordering::Release);
    }
}

struct ManagerState {
    state: ProcessState,
    node: Option<XrayNode>,
    child: Option<ChildGuard>,
    active_pid: Arc<AtomicU32>,
    error: Option<String>,
    inbound_port: u16,
    inbound: InboundProtocol,
    inbound_address: Option<String>,
    exit_ip: Option<String>,
    exit_country: Option<String>,
    exit_latitude: Option<f64>,
    exit_longitude: Option<f64>,
    connect_generation: u64,
}

impl ManagerState {
    fn stop_child(&mut self) {
        if let Some(mut guard) = self.child.take() {
            if let Some(child) = guard.child.as_mut() {
                if let Err(error) = child.kill() {
                    tracing::debug!(pid = child.id(), %error, "xray: failed to kill child on stop");
                }
                if let Err(error) = child.wait() {
                    tracing::debug!(pid = child.id(), %error, "xray: failed to wait for child on stop");
                }
            }
        }
        self.active_pid.store(0, Ordering::Release);
    }
}

/// Marker keys in the shared node port map (port `0`) flagging nodes that route
/// LAN addresses through the VPN; `"lan:"` alone stands for the primary node.
pub const LAN_VIA_VPN_PREFIX: &str = "lan:";

/// Manages one Xray child at a time.
pub struct XrayManager {
    binary: RwLock<String>,
    data_dir: PathBuf,
    /// Port of the gRPC API inbound added to generated configs; 0 disables it.
    stats_port: u16,
    active_pid: Arc<AtomicU32>,
    /// Shared per-app node inbound port allocation map (`node_id -> port`).
    extra_node_ports: Arc<RwLock<HashMap<String, u16>>>,
    inner: Mutex<ManagerState>,
    /// Serializes process replacement; connect fields and the child must not
    /// be written by two callers at once.
    connect_lock: Mutex<()>,
    adapter: Box<dyn ProcessAdapter>,
}

impl XrayManager {
    pub fn new(binary: String, data_dir: PathBuf, adapter: Box<dyn ProcessAdapter>) -> XrayManager {
        Self::with_stats_port(binary, data_dir, adapter, 0)
    }

    pub fn with_stats_port(
        binary: String,
        data_dir: PathBuf,
        adapter: Box<dyn ProcessAdapter>,
        stats_port: u16,
    ) -> XrayManager {
        Self::with_stats_port_and_pid(
            binary,
            data_dir,
            adapter,
            stats_port,
            Arc::new(AtomicU32::new(0)),
        )
    }

    pub fn with_stats_port_and_pid(
        binary: String,
        data_dir: PathBuf,
        adapter: Box<dyn ProcessAdapter>,
        stats_port: u16,
        active_pid: Arc<AtomicU32>,
    ) -> XrayManager {
        Self::with_stats_port_pid_and_ports(
            binary,
            data_dir,
            adapter,
            stats_port,
            active_pid,
            Arc::new(RwLock::new(HashMap::new())),
        )
    }

    pub fn with_stats_port_pid_and_ports(
        binary: String,
        data_dir: PathBuf,
        adapter: Box<dyn ProcessAdapter>,
        stats_port: u16,
        active_pid: Arc<AtomicU32>,
        extra_node_ports: Arc<RwLock<HashMap<String, u16>>>,
    ) -> XrayManager {
        XrayManager {
            binary: RwLock::new(binary),
            data_dir,
            stats_port,
            active_pid: Arc::clone(&active_pid),
            extra_node_ports,
            inner: Mutex::new(ManagerState {
                state: ProcessState::Stopped,
                node: None,
                child: None,
                active_pid,
                error: None,
                inbound_port: 1080,
                inbound: InboundProtocol::Socks,
                inbound_address: None,
                exit_ip: None,
                exit_country: None,
                exit_latitude: None,
                exit_longitude: None,
                connect_generation: 0,
            }),
            connect_lock: Mutex::new(()),
            adapter,
        }
    }

    /// Creates a manager using the real process adapter.
    pub fn system(binary: String, data_dir: PathBuf) -> XrayManager {
        Self::system_with_stats_port(binary, data_dir, 0)
    }

    pub fn system_with_stats_port(
        binary: String,
        data_dir: PathBuf,
        stats_port: u16,
    ) -> XrayManager {
        let bin_dir = data_dir.join("bin");
        Self::system_in_bin_dir(
            binary,
            data_dir,
            bin_dir,
            stats_port,
            Arc::new(AtomicU32::new(0)),
        )
    }

    pub fn system_in_bin_dir(
        binary: String,
        data_dir: PathBuf,
        bin_dir: PathBuf,
        stats_port: u16,
        active_pid: Arc<AtomicU32>,
    ) -> XrayManager {
        Self::system_in_bin_dir_with_ports(
            binary,
            data_dir,
            bin_dir,
            stats_port,
            active_pid,
            Arc::new(RwLock::new(HashMap::new())),
        )
    }

    pub fn system_in_bin_dir_with_ports(
        binary: String,
        data_dir: PathBuf,
        bin_dir: PathBuf,
        stats_port: u16,
        active_pid: Arc<AtomicU32>,
        extra_node_ports: Arc<RwLock<HashMap<String, u16>>>,
    ) -> XrayManager {
        Self::with_stats_port_pid_and_ports(
            binary,
            data_dir,
            Box::new(SystemProcessAdapter::new(bin_dir)),
            stats_port,
            active_pid,
            extra_node_ports,
        )
    }

    /// Shared lock-free atomic holding the active Xray child PID (`0` when stopped).
    pub fn active_pid_atomic(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.active_pid)
    }

    /// Returns the shared extra-node port map (`node_id -> local inbound port`).
    pub fn node_ports_map(&self) -> Arc<RwLock<HashMap<String, u16>>> {
        Arc::clone(&self.extra_node_ports)
    }

    /// Returns a snapshot of extra per-app node inbound ports.
    pub fn node_ports(&self) -> HashMap<String, u16> {
        self.extra_node_ports
            .read()
            .map(|m| {
                m.iter()
                    .filter(|(id, _)| !id.starts_with(LAN_VIA_VPN_PREFIX))
                    .map(|(id, port)| (id.clone(), *port))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn binary(&self) -> String {
        self.binary.read().map(|b| b.clone()).unwrap_or_default()
    }

    pub fn binary_available(&self) -> bool {
        self.binary.read().map(|b| !b.is_empty()).unwrap_or(false)
    }

    pub fn set_binary(&self, new_binary: String) {
        if let Ok(mut b) = self.binary.write() {
            *b = new_binary;
        }
    }

    /// Connects to `node`, replacing any running process (restart on change).
    pub fn connect(&self, node: &XrayNode, inbound_port: u16, inbound: InboundProtocol) -> Result<()> {
        self.connect_with_rules(node, inbound_port, inbound, None)
    }

    pub fn connect_with_rules(
        &self,
        node: &XrayNode,
        inbound_port: u16,
        inbound: InboundProtocol,
        rules: Option<&[String]>,
    ) -> Result<()> {
        self.connect_with_rules_and_extras(node, inbound_port, inbound, rules, &[])
    }

    pub fn connect_with_rules_and_extras(
        &self,
        node: &XrayNode,
        inbound_port: u16,
        inbound: InboundProtocol,
        rules: Option<&[String]>,
        extra_nodes: &[XrayNode],
    ) -> Result<()> {
        let _connect_guard = self.connect_lock.lock().unwrap_or_else(|error| error.into_inner());
        let binary_path = self.binary();
        if binary_path.is_empty() {
            return Err(Error::Process(
                "xray binary is not configured or was not found".into(),
            ));
        }

        let existing_ports = self.node_ports();
        let mut used_ports = HashSet::from([inbound_port]);
        if self.stats_port != 0 {
            used_ports.insert(self.stats_port);
        }
        let mut seen_ids = HashSet::new();
        if !node.id.is_empty() {
            seen_ids.insert(node.id.clone());
        }
        let mut resolved_extras: Vec<(&XrayNode, u16)> = Vec::new();
        let mut resolved_map: HashMap<String, u16> = HashMap::new();
        for extra in extra_nodes {
            if extra.id.is_empty() || !seen_ids.insert(extra.id.clone()) {
                continue;
            }
            let port = match existing_ports.get(&extra.id).copied() {
                Some(p) if p != 0 && used_ports.insert(p) => p,
                _ => {
                    let allocated = allocate_local_port(&used_ports)?;
                    used_ports.insert(allocated);
                    allocated
                }
            };
            resolved_map.insert(extra.id.clone(), port);
            if extra.ignore_lan {
                resolved_map.insert(format!("{LAN_VIA_VPN_PREFIX}{}", extra.id), 0);
            }
            resolved_extras.push((extra, port));
        }

        if node.ignore_lan {
            resolved_map.insert(LAN_VIA_VPN_PREFIX.to_string(), 0);
        }

        // Stop any existing child BEFORE re-binding/spawning so previously held extra ports are freed.
        {
            let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            state.stop_child();
            state.connect_generation = state.connect_generation.wrapping_add(1);
            state.state = ProcessState::Starting;
            state.node = Some(node.clone());
            state.error = None;
            state.inbound_port = inbound_port;
            state.inbound = inbound;
            state.inbound_address = None;
            state.exit_ip = None;
            state.exit_country = None;
            state.exit_latitude = None;
            state.exit_longitude = None;
        }
        if let Ok(mut ports) = self.extra_node_ports.write() {
            ports.clear();
        }

        let config = write_config_with_extras(
            &self.data_dir,
            node,
            inbound_port,
            inbound,
            self.stats_port,
            rules,
            &resolved_extras,
        )?;

        match self.adapter.spawn(&binary_path, &config) {
            Ok(mut child) => {
                // Record the child PID and per-app extra ports immediately before any
                // startup wait so firewall checks never miss an extra node port.
                self.active_pid.store(child.id(), Ordering::Release);
                if let Ok(mut ports) = self.extra_node_ports.write() {
                    *ports = resolved_map;
                }
                // If child process exits immediately (e.g. invalid config or port conflict), catch it early without holding the lock
                std::thread::sleep(std::time::Duration::from_millis(60));
                if let Ok(Some(exit_status)) = child.try_wait() {
                    self.active_pid.store(0, Ordering::Release);
                    if let Ok(mut ports) = self.extra_node_ports.write() {
                        ports.clear();
                    }
                    let err = format!("xray process exited immediately with status {exit_status}");
                    tracing::error!(%err, "xray: startup failed");
                    let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
                    state.state = ProcessState::Failed;
                    state.error = Some(err.clone());
                    return Err(Error::Process(err));
                }
                tracing::info!(pid = child.id(), config = %config.display(), "xray: process started");
                let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
                state.child = Some(ChildGuard {
                    child: Some(child),
                    active_pid: Arc::clone(&self.active_pid),
                });
                state.state = ProcessState::Running;
                state.inbound_address = Some(format!("127.0.0.1:{inbound_port}"));
                Ok(())
            }
            Err(error) => {
                if let Ok(mut ports) = self.extra_node_ports.write() {
                    ports.clear();
                }
                let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
                state.state = ProcessState::Failed;
                state.error = Some(error.clone());
                Err(Error::Process(error))
            }
        }
    }

    /// Stops the process and clears the selected node.
    pub fn disconnect(&self) -> Result<()> {
        let _connect_guard = self.connect_lock.lock().unwrap_or_else(|error| error.into_inner());
        let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        state.stop_child();
        state.connect_generation = state.connect_generation.wrapping_add(1);
        state.state = ProcessState::Stopped;
        state.node = None;
        state.error = None;
        state.inbound_address = None;
        state.exit_ip = None;
        state.exit_country = None;
        state.exit_latitude = None;
        state.exit_longitude = None;
        if let Ok(mut ports) = self.extra_node_ports.write() {
            ports.clear();
        }
        self.cleanup_temp_configs();
        Ok(())
    }

    /// Restarts the current node with its previous inbound settings.
    pub fn restart(&self) -> Result<()> {
        let (node, port, inbound) = {
            let state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            let node = state.node.clone().ok_or_else(|| Error::Process("no node selected".into()))?;
            (node, state.inbound_port, state.inbound)
        };
        self.connect(&node, port, inbound)
    }

    /// Returns the inbound port/protocol of the running child, if any.
    pub fn active_inbound(&self) -> Option<(u16, InboundProtocol)> {
        let state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if state.state == ProcessState::Running && state.child.is_some() {
            Some((state.inbound_port, state.inbound))
        } else {
            None
        }
    }

    /// Returns the current status, noticing when a child exited by itself.
    pub fn status(&self) -> XrayStatus {
        let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if state.state == ProcessState::Running {
            let mut exited = None;
            if let Some(guard) = state.child.as_mut() {
                if let Some(child) = guard.child.as_mut() {
                    match child.try_wait() {
                        Ok(Some(code)) => exited = Some(format!("process exited with status {code}")),
                        Ok(None) => {}
                        Err(error) => exited = Some(format!("process status check failed: {error}")),
                    }
                }
            }
            if let Some(error) = exited {
                self.active_pid.store(0, Ordering::Release);
                if let Ok(mut ports) = self.extra_node_ports.write() {
                    ports.clear();
                }
                state.state = ProcessState::Failed;
                state.error = Some(error);
                state.child = None;
                state.inbound_address = None;
            }
        }
        let connected = state.state == ProcessState::Running;
        let country = state
            .node
            .as_ref()
            .filter(|node| !node.country_code.is_empty())
            .map(|node| node.country_code.clone());
        let xray_dir = self.data_dir.join("xray");
        let geoip_available = xray_dir.join("geoip.dat").is_file();
        let geosite_available = xray_dir.join("geosite.dat").is_file();
        XrayStatus {
            enabled: self.binary_available(),
            binary: self.binary(),
            binary_available: self.binary_available(),
            geoip_available,
            geosite_available,
            state: state.state,
            node_id: state.node.as_ref().map(|node| node.id.clone()),
            node_name: state.node.as_ref().map(|node| node.name.clone()),
            inbound_address: state.inbound_address.clone(),
            error: state.error.clone(),
            connected,
            country,
            since: None,
            traffic: None,
            exit_ip: state.exit_ip.clone(),
            exit_country: state.exit_country.clone(),
            exit_latitude: state.exit_latitude,
            exit_longitude: state.exit_longitude,
            app_node_ports: self.node_ports(),
        }
    }

    /// Returns the PID of the running Xray child process, if any.
    pub fn active_pid(&self) -> Option<u32> {
        let state = self.inner.lock().ok()?;
        state.child.as_ref().and_then(|g| g.child.as_ref()).map(|c| c.id())
    }

    /// Probes the real external exit IP through Xray's local inbound proxy.
    /// Useful for cascading VPNs, Reality SNI masking, and CDN frontends where entry IP != exit IP.
    pub fn probe_exit_ip(&self, geoip: Option<&pm_geoip::GeoIp>) -> Option<String> {
        let (inbound_port, inbound_proto, generation) = {
            let state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
            if state.state != ProcessState::Running {
                return None;
            }
            (state.inbound_port, state.inbound, state.connect_generation)
        };
        if inbound_proto != InboundProtocol::Socks {
            return None;
        }

        let exit_ip = probe_ip_via_socks5(inbound_port)?;
        let mut exit_country = None;
        let mut exit_latitude = None;
        let mut exit_longitude = None;

        if let Some(geoip) = geoip {
            if let Ok(ip) = exit_ip.parse::<std::net::IpAddr>() {
                if let Ok(location) = geoip.get_location(ip) {
                    if !location.country.code.is_empty() {
                        exit_country = Some(location.country.code.clone());
                    }
                    if location.coordinates.latitude != 0.0 || location.coordinates.longitude != 0.0 {
                        exit_latitude = Some(location.coordinates.latitude);
                        exit_longitude = Some(location.coordinates.longitude);
                    }
                }
            }
        }

        if exit_latitude.is_none() {
            if let Some(ref code) = exit_country {
                if let Some(info) = pm_geoip::country_info(code) {
                    if info.center.latitude != 0.0 || info.center.longitude != 0.0 {
                        exit_latitude = Some(info.center.latitude);
                        exit_longitude = Some(info.center.longitude);
                    }
                }
            }
        }

        let mut state = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if state.connect_generation != generation || state.state != ProcessState::Running {
            return None;
        }
        state.exit_ip = Some(exit_ip.clone());
        state.exit_country = exit_country;
        state.exit_latitude = exit_latitude;
        state.exit_longitude = exit_longitude;
        Some(exit_ip)
    }

    /// Removes generated temporary configuration files from the Xray data directory.
    pub fn cleanup_temp_configs(&self) {
        let xray_dir = self.data_dir.join("xray");
        if let Ok(entries) = std::fs::read_dir(&xray_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name == "config.json"
                        || (name.starts_with("xray-") && name.ends_with(".json"))
                    {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
        }
    }

    /// Idempotent shutdown helper used by the core.
    pub fn stop(&self) {
        if let Err(error) = self.disconnect() {
            tracing::warn!(%error, "xray: failed to stop process");
        }
        self.cleanup_temp_configs();
    }
}

fn allocate_local_port(used: &HashSet<u16>) -> Result<u16> {
    let mut held = Vec::new();
    for _ in 0..32 {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| Error::Process(format!("failed to allocate local node port: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| Error::Process(format!("failed to inspect local node port: {e}")))?
            .port();
        if port != 0 && !used.contains(&port) {
            return Ok(port);
        }
        held.push(listener);
    }
    Err(Error::Process(
        "exhausted attempts to allocate non-colliding local node port".into(),
    ))
}

fn probe_ip_via_socks5(inbound_port: u16) -> Option<String> {
    use std::io::{Read, Write};
    use std::net::{IpAddr, SocketAddr, TcpStream};
    use std::time::Duration;

    let addr = SocketAddr::from(([127, 0, 0, 1], inbound_port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500)).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(2500))).ok()?;
    stream.set_write_timeout(Some(Duration::from_millis(1500))).ok()?;

    // 1. SOCKS5 greeting: [VER=5, NMETHODS=1, METHOD=0 (NO AUTH)]
    stream.write_all(&[0x05, 0x01, 0x00]).ok()?;
    let mut resp = [0u8; 2];
    stream.read_exact(&mut resp).ok()?;
    if resp != [0x05, 0x00] {
        return None;
    }

    // 2. SOCKS5 connect to "api.ipify.org:80"
    let domain = b"api.ipify.org";
    let mut req = Vec::with_capacity(7 + domain.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, domain.len() as u8]);
    req.extend_from_slice(domain);
    req.extend_from_slice(&80u16.to_be_bytes());
    stream.write_all(&req).ok()?;

    let mut reply_hdr = [0u8; 4];
    stream.read_exact(&mut reply_hdr).ok()?;
    if reply_hdr[1] != 0x00 {
        return None;
    }
    match reply_hdr[3] {
        0x01 => {
            let mut skip = [0u8; 4 + 2];
            stream.read_exact(&mut skip).ok()?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).ok()?;
            let mut skip = vec![0u8; len[0] as usize + 2];
            stream.read_exact(&mut skip).ok()?;
        }
        0x04 => {
            let mut skip = [0u8; 16 + 2];
            stream.read_exact(&mut skip).ok()?;
        }
        _ => return None,
    }

    // 3. HTTP GET to api.ipify.org
    let http_req = b"GET / HTTP/1.1\r\nHost: api.ipify.org\r\nUser-Agent: curl/8.0\r\nConnection: close\r\n\r\n";
    stream.write_all(http_req).ok()?;

    let mut buf = Vec::new();
    let _ = std::io::Read::take(stream, 64 * 1024).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let body = text.split("\r\n\r\n").nth(1)?;
    let ip_str = body.trim();
    if ip_str.parse::<IpAddr>().is_ok() {
        Some(ip_str.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;

    #[derive(Default)]
    struct FakeProcess {
        exited: Arc<AtomicBool>,
        killed: Arc<AtomicBool>,
    }

    impl ChildHandle for FakeProcess {
        fn id(&self) -> u32 {
            4242
        }
        fn try_wait(&mut self) -> std::result::Result<Option<i32>, String> {
            Ok(if self.exited.load(Ordering::SeqCst) { Some(0) } else { None })
        }
        fn kill(&mut self) -> std::result::Result<(), String> {
            self.killed.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn wait(&mut self) -> std::result::Result<i32, String> {
            Ok(0)
        }
    }

    struct FakeAdapter {
        spawns: Arc<Mutex<Vec<(String, PathBuf)>>>,
        fail: bool,
        exited: Arc<AtomicBool>,
        killed: Arc<AtomicBool>,
    }

    impl ProcessAdapter for FakeAdapter {
        fn spawn(&self, binary: &str, config: &Path) -> std::result::Result<Box<dyn ChildHandle>, String> {
            if self.fail {
                return Err("fake spawn failure".into());
            }
            self.spawns
                .lock()
                .unwrap()
                .push((binary.to_string(), config.to_path_buf()));
            Ok(Box::new(FakeProcess {
                exited: Arc::clone(&self.exited),
                killed: Arc::clone(&self.killed),
            }))
        }
    }

    fn node(id: &str) -> XrayNode {
        XrayNode {
            id: id.into(),
            subscription_id: "sub".into(),
            name: format!("Node {id}"),
            country_code: String::new(),
            country_name: String::new(),
            latitude: None,
            longitude: None,
            protocol: crate::model::Protocol::Vless,
            address: "example.com".into(),
            port: 443,
            raw_config: "vless://00010203-0405-0607-0809-0a0b0c0d0e0f@example.com:443".into(),
            ..Default::default()
        }
    }

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    type SpawnLog = Arc<Mutex<Vec<(String, PathBuf)>>>;

    struct Harness {
        manager: XrayManager,
        exited: Arc<AtomicBool>,
        killed: Arc<AtomicBool>,
        spawns: SpawnLog,
    }

    fn manager(adapter: FakeAdapter) -> Harness {
        let (exited, killed, spawns) = (Arc::clone(&adapter.exited), Arc::clone(&adapter.killed), Arc::clone(&adapter.spawns));
        let unique = NEXT_DIR.fetch_add(1, Ordering::SeqCst)
            ^ (std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos() as u64);
        let data_dir = std::env::temp_dir().join(format!("pm-xray-manager-test-{}-{unique}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data_dir);
        Harness {
            manager: XrayManager::new("/usr/bin/xray-rust".into(), data_dir, Box::new(adapter)),
            exited,
            killed,
            spawns,
        }
    }

    #[test]
    fn connects_disconnects_and_restarts() {
        let adapter = FakeAdapter {
            spawns: Arc::new(Mutex::new(Vec::new())),
            fail: false,
            exited: Arc::new(AtomicBool::new(false)),
            killed: Arc::new(AtomicBool::new(false)),
        };
        let Harness { manager, exited, killed, spawns } = manager(adapter);
        manager.connect(&node("one"), 1080, InboundProtocol::Socks).unwrap();
        assert_eq!(manager.status().state, ProcessState::Running);
        assert_eq!(manager.status().inbound_address.as_deref(), Some("127.0.0.1:1080"));
        // Selecting a different node restarts (kills old, spawns new).
        manager.connect(&node("two"), 1081, InboundProtocol::Http).unwrap();
        assert!(killed.load(Ordering::SeqCst));
        assert_eq!(spawns.lock().unwrap().len(), 2);
        assert_eq!(spawns.lock().unwrap()[1].0, "/usr/bin/xray-rust");
        assert!(spawns.lock().unwrap()[1].1.exists());
        exited.store(true, Ordering::SeqCst);
        assert_eq!(manager.status().state, ProcessState::Failed);
        manager.disconnect().unwrap();
        assert_eq!(manager.status().state, ProcessState::Stopped);
        assert!(manager.status().node_id.is_none());
    }

    #[test]
    fn reports_spawn_failure() {
        let adapter = FakeAdapter {
            spawns: Arc::new(Mutex::new(Vec::new())),
            fail: true,
            exited: Arc::new(AtomicBool::new(false)),
            killed: Arc::new(AtomicBool::new(false)),
        };
        let Harness { manager, .. } = manager(adapter);
        assert!(manager.connect(&node("one"), 1080, InboundProtocol::Socks).is_err());
        assert_eq!(manager.status().state, ProcessState::Failed);
        assert!(manager.status().error.is_some());
    }

    #[test]
    fn cleans_up_temp_configs_on_stop() {
        let adapter = FakeAdapter {
            spawns: Arc::new(Mutex::new(Vec::new())),
            fail: false,
            exited: Arc::new(AtomicBool::new(false)),
            killed: Arc::new(AtomicBool::new(false)),
        };
        let Harness { manager, .. } = manager(adapter);
        let xray_dir = manager.data_dir.join("xray");
        std::fs::create_dir_all(&xray_dir).unwrap();
        let dummy_config = xray_dir.join("config.json");
        let dummy_xray = xray_dir.join("xray-test.json");
        let persist_file = xray_dir.join("geoip.dat");
        std::fs::write(&dummy_config, "{}").unwrap();
        std::fs::write(&dummy_xray, "{}").unwrap();
        std::fs::write(&persist_file, "dat").unwrap();

        manager.stop();

        assert!(!dummy_config.exists());
        assert!(!dummy_xray.exists());
        assert!(persist_file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn signal_killed_child_is_reported_as_exited() {
        let raw = Command::new("sh")
            .args(["-c", "sleep 30"])
            .spawn()
            .expect("spawn sleep");
        let id = raw.id();
        let mut handle = SystemChild { child: raw, id };
        assert_eq!(handle.try_wait().unwrap(), None);
        handle.kill().unwrap();
        let code = handle.wait().unwrap();
        assert_eq!(code, -1);
    }
}
