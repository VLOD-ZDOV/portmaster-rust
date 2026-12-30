//! Inert eBPF stub for non-Linux targets (Windows uses WFP ALE pre-handshake hooks).

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub struct EbpfPidStats {
    pub connect_attempts: u64,
    pub connect_blocked: u64,
    pub sendmsg_attempts: u64,
    pub sendmsg_blocked: u64,
    pub egress_packets: u64,
    pub egress_bytes: u64,
    pub egress_blocked_packets: u64,
    pub egress_blocked_bytes: u64,
    pub comm: [u8; 16],
}

impl EbpfPidStats {
    pub fn comm_str(&self) -> String {
        let nul = self.comm.iter().position(|&b| b == 0).unwrap_or(self.comm.len());
        String::from_utf8_lossy(&self.comm[..nul]).into_owned()
    }
}

#[derive(Debug, Clone)]
pub struct EbpfStatus {
    pub active: bool,
    pub mode: String,
    pub hooks: Vec<String>,
    pub reason: Option<String>,
    pub rules_synced: usize,
}

impl Default for EbpfStatus {
    fn default() -> Self {
        Self {
            active: false,
            mode: if cfg!(windows) {
                "Windows WFP ALE".to_string()
            } else {
                "Unsupported".to_string()
            },
            hooks: Vec::new(),
            reason: Some("Linux cgroup eBPF is not available on this OS".to_string()),
            rules_synced: 0,
        }
    }
}

pub struct EbpfGuard {
    status: EbpfStatus,
}

impl EbpfGuard {
    pub fn try_attach(_cgroup_path: &str, _own_pid: u32) -> Result<Self, String> {
        Err("Linux cgroup eBPF is not available on this OS".to_string())
    }

    pub fn status(&self) -> EbpfStatus {
        self.status.clone()
    }

    pub fn set_global_config(
        &self,
        _enabled: bool,
        _block_internet: bool,
        _own_pid: u32,
        _xray_pid: u32,
    ) {
    }

    pub fn sync_blocked_pids(&mut self, _pids: &[u32]) {}
    pub fn sync_blocked_comms(&mut self, _comms: &[[u8; 16]]) {}
    pub fn sync_blocked_v4(&mut self, _rules: &[(u32, Ipv4Addr)]) {}
    pub fn sync_blocked_v6(&mut self, _rules: &[(u32, Ipv6Addr)]) {}

    pub fn snapshot_stats(&self) -> HashMap<u32, EbpfPidStats> {
        HashMap::new()
    }

    pub fn reset_stats(&self) {}
}
