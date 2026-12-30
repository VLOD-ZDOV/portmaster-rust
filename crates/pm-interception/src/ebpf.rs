//! Pure-Rust Linux cgroup v2 eBPF pre-handshake interception and accounting.
//!
//! Attaches lightweight UAPI-stable BPF programs to `/sys/fs/cgroup`:
//! - `cgroup/connect4`, `cgroup/connect6`: intercepts `connect()` before a TCP
//!   SYN packet or conntrack entry is created, aborting blocked attempts with
//!   `-EPERM` (~200 ns in-kernel) and counting every handshake attempt per PID.
//! - `cgroup/sendmsg4`, `cgroup/sendmsg6`: intercepts connectionless UDP/QUIC
//!   sends before IP stack transmission.
//! - `cgroup_skb/egress`: tracks exact outbound packet/byte counts (both real
//!   and blocked) via socket cookie attribution.
//!
//! Requires `CAP_BPF` + `CAP_NET_ADMIN` (or root) and cgroup v2; callers
//! gracefully fall back to NFQUEUE + conntrack when unavailable.

#![allow(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use crate::marks::Mark;

// Linux UAPI constants verified against <linux/bpf.h>.
const BPF_MAP_CREATE: libc::c_long = 0;
const BPF_MAP_LOOKUP_ELEM: libc::c_long = 1;
const BPF_MAP_UPDATE_ELEM: libc::c_long = 2;
const BPF_MAP_DELETE_ELEM: libc::c_long = 3;
const BPF_MAP_GET_NEXT_KEY: libc::c_long = 4;
const BPF_PROG_LOAD: libc::c_long = 5;
const BPF_PROG_ATTACH: libc::c_long = 8;
const BPF_PROG_DETACH: libc::c_long = 9;

const BPF_MAP_TYPE_HASH: u32 = 1;
const BPF_MAP_TYPE_ARRAY: u32 = 2;
const BPF_MAP_TYPE_LRU_HASH: u32 = 9;

const BPF_PROG_TYPE_CGROUP_SKB: u32 = 8;
const BPF_PROG_TYPE_CGROUP_SOCK_ADDR: u32 = 18;

const BPF_CGROUP_INET_EGRESS: u32 = 1;
const BPF_CGROUP_INET4_CONNECT: u32 = 10;
const BPF_CGROUP_INET6_CONNECT: u32 = 11;
const BPF_CGROUP_UDP4_SENDMSG: u32 = 14;
const BPF_CGROUP_UDP6_SENDMSG: u32 = 15;

const BPF_F_ALLOW_MULTI: u32 = 2;
const BPF_ANY: u64 = 0;
const BPF_NOEXIST: u64 = 1;

// BPF helper IDs (UAPI stable).
const BPF_FUNC_MAP_LOOKUP_ELEM: i32 = 1;
const BPF_FUNC_MAP_UPDATE_ELEM: i32 = 2;
const BPF_FUNC_GET_CURRENT_PID_TGID: i32 = 14;
const BPF_FUNC_GET_CURRENT_COMM: i32 = 16;
const BPF_FUNC_GET_SOCKET_COOKIE: i32 = 46;

// struct bpf_sock_addr UAPI offsets.
const SOCK_ADDR_USER_IP4_OFF: i16 = 4;
const SOCK_ADDR_USER_IP6_OFF: i16 = 8;
const SOCK_ADDR_USER_PORT_OFF: i16 = 24;

// struct __sk_buff UAPI offsets.
const SKB_LEN_OFF: i16 = 0;
const SKB_MARK_OFF: i16 = 8;

// Per-PID statistics layout (80 bytes: 8 x u64 + 16-byte task comm).
const STAT_CONNECT_ATTEMPTS_OFF: i16 = 0;
const STAT_CONNECT_BLOCKED_OFF: i16 = 8;
const STAT_SENDMSG_ATTEMPTS_OFF: i16 = 16;
const STAT_SENDMSG_BLOCKED_OFF: i16 = 24;
const STAT_EGRESS_PACKETS_OFF: i16 = 32;
const STAT_EGRESS_BYTES_OFF: i16 = 40;
const STAT_EGRESS_BLOCKED_PACKETS_OFF: i16 = 48;
const STAT_EGRESS_BLOCKED_BYTES_OFF: i16 = 56;
const STAT_COMM_OFF: i16 = 64;

const BPF_ATTR_SIZE: usize = 168;

/// Per-PID network attempt and egress statistics collected inside the Linux kernel.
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

/// Diagnostic snapshot of the eBPF kernel engine state.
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
            mode: "NFQUEUE + conntrack".to_string(),
            hooks: Vec::new(),
            reason: None,
            rules_synced: 0,
        }
    }
}

/// Raw 8-byte eBPF instruction (`struct bpf_insn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
struct BpfInsn {
    code: u8,
    regs: u8,
    off: i16,
    imm: i32,
}

impl BpfInsn {
    const fn new(code: u8, dst: u8, src: u8, off: i16, imm: i32) -> Self {
        Self {
            code,
            regs: (dst & 0x0f) | ((src & 0x0f) << 4),
            off,
            imm,
        }
    }
}

// BPF registers.
const R0: u8 = 0;
const R1: u8 = 1;
const R2: u8 = 2;
const R3: u8 = 3;
const R4: u8 = 4;
const R6: u8 = 6;
const R7: u8 = 7;
const R8: u8 = 8;
const R9: u8 = 9;
const R10: u8 = 10;

// BPF instruction opcodes.
const BPF_LD: u8 = 0x00;
const BPF_LDX: u8 = 0x01;
const BPF_ST: u8 = 0x02;
const BPF_STX: u8 = 0x03;
const BPF_ALU: u8 = 0x04;
const BPF_JMP: u8 = 0x05;
const BPF_ALU64: u8 = 0x07;

const BPF_W: u8 = 0x00;
const BPF_DW: u8 = 0x18;
const BPF_IMM: u8 = 0x00;
const BPF_MEM: u8 = 0x60;
const BPF_ATOMIC: u8 = 0xc0;

const BPF_K: u8 = 0x00;
const BPF_X: u8 = 0x08;

const BPF_ADD: u8 = 0x00;
const BPF_AND: u8 = 0x50;
const BPF_RSH: u8 = 0x70;
const BPF_MOV: u8 = 0xb0;

const BPF_JA: u8 = 0x00;
const BPF_JEQ: u8 = 0x10;
const BPF_JNE: u8 = 0x50;
const BPF_CALL: u8 = 0x80;
const BPF_EXIT: u8 = 0x90;

const BPF_PSEUDO_MAP_FD: u8 = 1;

/// Minimal label-resolving eBPF bytecode assembler.
struct BpfAsm {
    insns: Vec<BpfInsn>,
    labels: Vec<Option<usize>>,
    fixups: Vec<(usize, usize)>,
}

impl BpfAsm {
    fn new() -> Self {
        Self {
            insns: Vec::with_capacity(128),
            labels: Vec::new(),
            fixups: Vec::new(),
        }
    }

    fn new_label(&mut self) -> usize {
        let id = self.labels.len();
        self.labels.push(None);
        id
    }

    fn bind(&mut self, label: usize) {
        self.labels[label] = Some(self.insns.len());
    }

    fn emit(&mut self, insn: BpfInsn) {
        self.insns.push(insn);
    }

    fn mov64_reg(&mut self, dst: u8, src: u8) {
        self.emit(BpfInsn::new(BPF_ALU64 | BPF_MOV | BPF_X, dst, src, 0, 0));
    }

    fn mov64_imm(&mut self, dst: u8, imm: i32) {
        self.emit(BpfInsn::new(BPF_ALU64 | BPF_MOV | BPF_K, dst, 0, 0, imm));
    }

    fn add64_imm(&mut self, dst: u8, imm: i32) {
        self.emit(BpfInsn::new(BPF_ALU64 | BPF_ADD | BPF_K, dst, 0, 0, imm));
    }

    fn and32_imm(&mut self, dst: u8, imm: i32) {
        self.emit(BpfInsn::new(BPF_ALU | BPF_AND | BPF_K, dst, 0, 0, imm));
    }

    fn rsh64_imm(&mut self, dst: u8, imm: i32) {
        self.emit(BpfInsn::new(BPF_ALU64 | BPF_RSH | BPF_K, dst, 0, 0, imm));
    }

    fn ldx_w(&mut self, dst: u8, src: u8, off: i16) {
        self.emit(BpfInsn::new(BPF_LDX | BPF_W | BPF_MEM, dst, src, off, 0));
    }

    fn ldx_dw(&mut self, dst: u8, src: u8, off: i16) {
        self.emit(BpfInsn::new(BPF_LDX | BPF_DW | BPF_MEM, dst, src, off, 0));
    }

    fn stx_w(&mut self, dst: u8, off: i16, src: u8) {
        self.emit(BpfInsn::new(BPF_STX | BPF_W | BPF_MEM, dst, src, off, 0));
    }

    fn stx_dw(&mut self, dst: u8, off: i16, src: u8) {
        self.emit(BpfInsn::new(BPF_STX | BPF_DW | BPF_MEM, dst, src, off, 0));
    }

    fn st_w(&mut self, dst: u8, off: i16, imm: i32) {
        self.emit(BpfInsn::new(BPF_ST | BPF_W | BPF_MEM, dst, 0, off, imm));
    }

    fn st_dw(&mut self, dst: u8, off: i16, imm: i32) {
        self.emit(BpfInsn::new(BPF_ST | BPF_DW | BPF_MEM, dst, 0, off, imm));
    }

    /// `lock *(u64 *)(dst + off) += src` (BPF_XADD / BPF_ATOMIC_ADD).
    fn atomic_add64(&mut self, dst: u8, off: i16, src: u8) {
        self.emit(BpfInsn::new(
            BPF_STX | BPF_DW | BPF_ATOMIC,
            dst,
            src,
            off,
            BPF_ADD as i32,
        ));
    }

    /// Loads a map file descriptor into `dst` (2-instruction `LD_IMM64`).
    fn ld_map_fd(&mut self, dst: u8, fd: i32) {
        self.emit(BpfInsn::new(
            BPF_LD | BPF_DW | BPF_IMM,
            dst,
            BPF_PSEUDO_MAP_FD,
            0,
            fd,
        ));
        self.emit(BpfInsn::new(0, 0, 0, 0, 0));
    }

    fn call(&mut self, helper: i32) {
        self.emit(BpfInsn::new(BPF_JMP | BPF_CALL, 0, 0, 0, helper));
    }

    fn exit(&mut self) {
        self.emit(BpfInsn::new(BPF_JMP | BPF_EXIT, 0, 0, 0, 0));
    }

    fn ja(&mut self, label: usize) {
        let idx = self.insns.len();
        self.emit(BpfInsn::new(BPF_JMP | BPF_JA, 0, 0, 0, 0));
        self.fixups.push((idx, label));
    }

    fn jeq_imm(&mut self, dst: u8, imm: i32, label: usize) {
        let idx = self.insns.len();
        self.emit(BpfInsn::new(BPF_JMP | BPF_JEQ | BPF_K, dst, 0, 0, imm));
        self.fixups.push((idx, label));
    }

    fn jne_imm(&mut self, dst: u8, imm: i32, label: usize) {
        let idx = self.insns.len();
        self.emit(BpfInsn::new(BPF_JMP | BPF_JNE | BPF_K, dst, 0, 0, imm));
        self.fixups.push((idx, label));
    }

    fn jeq_reg(&mut self, dst: u8, src: u8, label: usize) {
        let idx = self.insns.len();
        self.emit(BpfInsn::new(BPF_JMP | BPF_JEQ | BPF_X, dst, src, 0, 0));
        self.fixups.push((idx, label));
    }

    fn finish(mut self) -> Vec<BpfInsn> {
        for (idx, label) in self.fixups {
            let target = self.labels[label].expect("unbound eBPF label");
            let rel = (target as isize) - (idx as isize) - 1;
            self.insns[idx].off = i16::try_from(rel).expect("eBPF jump offset overflow");
        }
        self.insns
    }
}

/// Emits code to look up `global_cfg[index]`; result value ptr in `R0`.
fn emit_global_cfg_lookup(asm: &mut BpfAsm, global_cfg_fd: i32, index: i32) {
    asm.st_w(R10, -8, index);
    asm.ld_map_fd(R1, global_cfg_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -8);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
}

/// Emits lookup-or-create of `pid_stats[*(u32*)(fp - 4)]`, returning pointer in `R8` (or 0).
/// Uses stack slots `fp - 144 .. fp - 64` for 80-byte zero initialization.
fn emit_lookup_or_create_pid_stats(asm: &mut BpfAsm, pid_stats_fd: i32) {
    let have_stats = asm.new_label();

    asm.ld_map_fd(R1, pid_stats_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -4);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.mov64_reg(R8, R0);
    asm.jne_imm(R8, 0, have_stats);

    // Zero-initialize 80 bytes at fp - 144 .. fp - 64.
    for i in 0..10 {
        asm.st_dw(R10, -144 + (i * 8), 0);
    }
    asm.ld_map_fd(R1, pid_stats_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -4);
    asm.mov64_reg(R3, R10);
    asm.add64_imm(R3, -144);
    asm.mov64_imm(R4, BPF_NOEXIST as i32);
    asm.call(BPF_FUNC_MAP_UPDATE_ELEM);

    asm.ld_map_fd(R1, pid_stats_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -4);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.mov64_reg(R8, R0);

    asm.bind(have_stats);
}

/// Captures 16-byte current task comm into `fp - 64 .. fp - 48` and copies it into `R8 + STAT_COMM_OFF` when `R8 != 0`.
fn emit_capture_comm(asm: &mut BpfAsm) {
    let skip_store = asm.new_label();
    asm.st_dw(R10, -64, 0);
    asm.st_dw(R10, -56, 0);
    asm.mov64_reg(R1, R10);
    asm.add64_imm(R1, -64);
    asm.mov64_imm(R2, 16);
    asm.call(BPF_FUNC_GET_CURRENT_COMM);
    asm.jeq_imm(R8, 0, skip_store);
    asm.ldx_dw(R1, R10, -64);
    asm.stx_dw(R8, STAT_COMM_OFF, R1);
    asm.ldx_dw(R1, R10, -56);
    asm.stx_dw(R8, STAT_COMM_OFF + 8, R1);
    asm.bind(skip_store);
}

/// Builds `cgroup/connect4` or `cgroup/sendmsg4`.
#[allow(clippy::too_many_arguments)]
fn build_sock_addr_v4_prog(
    global_cfg_fd: i32,
    blocked_pids_fd: i32,
    blocked_comms_fd: i32,
    blocked_v4_fd: i32,
    sock_pid_fd: i32,
    pid_stats_fd: i32,
    attempt_off: i16,
    blocked_off: i16,
    with_cookie: bool,
) -> Vec<BpfInsn> {
    let mut asm = BpfAsm::new();
    let allow = asm.new_label();
    let block = asm.new_label();
    let skip_inc_attempt = asm.new_label();
    let skip_inc_block = asm.new_label();
    let check_own = asm.new_label();
    let check_xray = asm.new_label();
    let check_rules = asm.new_label();

    // R6 = ctx
    asm.mov64_reg(R6, R1);

    // Let port 53 (DNS) pass through to Portmaster's nameserver / rogue-DNS redirect
    // so domain-level filtering and DNS-stage analytics stay intact.
    let dns_port_be = u32::from_ne_bytes([0, 53, 0, 0]) as i32;
    asm.ldx_w(R2, R6, SOCK_ADDR_USER_PORT_OFF);
    asm.jeq_imm(R2, dns_port_be, allow);

    // Skip unspecified & Portmaster DNS sink (0.0.0.0/8, incl. 0.0.0.17),
    // loopback (127.0.0.0/8), RFC1918/link-local LAN, multicast (224.0.0.0/4),
    // and broadcast (255.255.255.255) so local/LAN/DNS-sink traffic uses NFQUEUE.
    asm.ldx_w(R2, R6, SOCK_ADDR_USER_IP4_OFF);
    asm.jeq_imm(R2, 0, allow);
    asm.jeq_imm(R2, -1, allow); // 255.255.255.255
    let mask4 = u32::from_ne_bytes([0xf0, 0, 0, 0]) as i32;
    let mask8 = u32::from_ne_bytes([0xff, 0, 0, 0]) as i32;
    let mask12 = u32::from_ne_bytes([0xff, 0xf0, 0, 0]) as i32;
    let mask16 = u32::from_ne_bytes([0xff, 0xff, 0, 0]) as i32;
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, mask8);
    asm.jeq_imm(R3, 0, allow); // 0.0.0.0/8 (incl. 0.0.0.17 blocked DNS sink)
    asm.jeq_imm(R3, u32::from_ne_bytes([127, 0, 0, 0]) as i32, allow);
    asm.jeq_imm(R3, u32::from_ne_bytes([10, 0, 0, 0]) as i32, allow);
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, mask4);
    asm.jeq_imm(R3, u32::from_ne_bytes([224, 0, 0, 0]) as i32, allow); // 224.0.0.0/4 multicast
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, mask12);
    asm.jeq_imm(R3, u32::from_ne_bytes([172, 16, 0, 0]) as i32, allow);
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, mask16);
    asm.jeq_imm(R3, u32::from_ne_bytes([192, 168, 0, 0]) as i32, allow);
    asm.jeq_imm(R3, u32::from_ne_bytes([169, 254, 0, 0]) as i32, allow);

    // R7 = current tgid (PID), stored at fp - 4.
    asm.call(BPF_FUNC_GET_CURRENT_PID_TGID);
    asm.rsh64_imm(R0, 32);
    asm.mov64_reg(R7, R0);
    asm.jeq_imm(R7, 0, allow);
    asm.stx_w(R10, -4, R7);

    // global_cfg[0] == enabled
    emit_global_cfg_lookup(&mut asm, global_cfg_fd, 0);
    asm.jeq_imm(R0, 0, allow);
    asm.ldx_w(R1, R0, 0);
    asm.jeq_imm(R1, 0, allow);

    // Exempt own_pid (global_cfg[2]) and xray_pid (global_cfg[3]).
    asm.bind(check_own);
    emit_global_cfg_lookup(&mut asm, global_cfg_fd, 2);
    asm.jeq_imm(R0, 0, check_xray);
    asm.ldx_w(R1, R0, 0);
    asm.jeq_reg(R1, R7, allow);

    asm.bind(check_xray);
    emit_global_cfg_lookup(&mut asm, global_cfg_fd, 3);
    asm.jeq_imm(R0, 0, check_rules);
    asm.ldx_w(R1, R0, 0);
    asm.jeq_imm(R1, 0, check_rules);
    asm.jeq_reg(R1, R7, allow);

    asm.bind(check_rules);

    // Attribute socket cookie -> PID for cgroup_skb/egress.
    if with_cookie {
        asm.mov64_reg(R1, R6);
        asm.call(BPF_FUNC_GET_SOCKET_COOKIE);
        asm.stx_dw(R10, -16, R0);
        asm.ld_map_fd(R1, sock_pid_fd);
        asm.mov64_reg(R2, R10);
        asm.add64_imm(R2, -16);
        asm.mov64_reg(R3, R10);
        asm.add64_imm(R3, -4);
        asm.mov64_imm(R4, BPF_ANY as i32);
        asm.call(BPF_FUNC_MAP_UPDATE_ELEM);
    }

    // Lookup/create pid_stats[pid] -> R8; capture comm; increment attempt counter.
    emit_lookup_or_create_pid_stats(&mut asm, pid_stats_fd);
    emit_capture_comm(&mut asm);
    asm.jeq_imm(R8, 0, skip_inc_attempt);
    asm.mov64_imm(R9, 1);
    asm.atomic_add64(R8, attempt_off, R9);
    asm.bind(skip_inc_attempt);

    // 1. Global kill-switch: global_cfg[1] != 0 -> BLOCK.
    let check_pid_block = asm.new_label();
    emit_global_cfg_lookup(&mut asm, global_cfg_fd, 1);
    asm.jeq_imm(R0, 0, check_pid_block);
    asm.ldx_w(R1, R0, 0);
    asm.jne_imm(R1, 0, block);

    // 2. Per-PID block: blocked_pids[pid] -> BLOCK.
    asm.bind(check_pid_block);
    asm.ld_map_fd(R1, blocked_pids_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -4);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.jne_imm(R0, 0, block);

    // 3. Per-comm block (catches short-lived blocked CLI/background binaries immediately).
    asm.ld_map_fd(R1, blocked_comms_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -64);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.jne_imm(R0, 0, block);

    // 4. Per-(PID, IPv4) block: blocked_v4[(pid, user_ip4)] -> BLOCK.
    asm.ldx_w(R2, R6, SOCK_ADDR_USER_IP4_OFF);
    asm.stx_w(R10, -24, R7);
    asm.stx_w(R10, -20, R2);
    asm.ld_map_fd(R1, blocked_v4_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -24);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.jne_imm(R0, 0, block);

    asm.ja(allow);

    asm.bind(block);
    asm.jeq_imm(R8, 0, skip_inc_block);
    asm.mov64_imm(R9, 1);
    asm.atomic_add64(R8, blocked_off, R9);
    asm.bind(skip_inc_block);
    asm.mov64_imm(R0, 0);
    asm.exit();

    asm.bind(allow);
    asm.mov64_imm(R0, 1);
    asm.exit();

    asm.finish()
}

/// Builds `cgroup/connect6` or `cgroup/sendmsg6`.
#[allow(clippy::too_many_arguments)]
fn build_sock_addr_v6_prog(
    global_cfg_fd: i32,
    blocked_pids_fd: i32,
    blocked_comms_fd: i32,
    blocked_v6_fd: i32,
    sock_pid_fd: i32,
    pid_stats_fd: i32,
    attempt_off: i16,
    blocked_off: i16,
    with_cookie: bool,
) -> Vec<BpfInsn> {
    let mut asm = BpfAsm::new();
    let allow = asm.new_label();
    let block = asm.new_label();
    let not_loopback = asm.new_label();
    let check_v4mapped = asm.new_label();
    let skip_inc_attempt = asm.new_label();
    let skip_inc_block = asm.new_label();
    let check_xray = asm.new_label();
    let check_rules = asm.new_label();

    // R6 = ctx
    asm.mov64_reg(R6, R1);

    // Let port 53 (DNS) pass through to Portmaster's nameserver / rogue-DNS redirect.
    let dns_port_be = u32::from_ne_bytes([0, 53, 0, 0]) as i32;
    asm.ldx_w(R2, R6, SOCK_ADDR_USER_PORT_OFF);
    asm.jeq_imm(R2, dns_port_be, allow);

    // Check IPv6 link-local (fe80::/10), ULA (fc00::/7), multicast (ff00::/8),
    // unspecified (::), loopback (::1), Portmaster DNS sink (::17),
    // and v4-mapped loopback/LAN/multicast/sink (::ffff:*).
    asm.ldx_w(R2, R6, SOCK_ADDR_USER_IP6_OFF);
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, u32::from_ne_bytes([0xff, 0xc0, 0, 0]) as i32);
    asm.jeq_imm(R3, u32::from_ne_bytes([0xfe, 0x80, 0, 0]) as i32, allow);
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, u32::from_ne_bytes([0xfe, 0, 0, 0]) as i32);
    asm.jeq_imm(R3, u32::from_ne_bytes([0xfc, 0, 0, 0]) as i32, allow);
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, u32::from_ne_bytes([0xff, 0, 0, 0]) as i32);
    asm.jeq_imm(R3, u32::from_ne_bytes([0xff, 0, 0, 0]) as i32, allow); // ff00::/8 multicast
    asm.jne_imm(R2, 0, not_loopback);
    asm.ldx_w(R2, R6, SOCK_ADDR_USER_IP6_OFF + 4);
    asm.jne_imm(R2, 0, not_loopback);
    asm.ldx_w(R2, R6, SOCK_ADDR_USER_IP6_OFF + 8);
    asm.jne_imm(R2, 0, check_v4mapped);
    asm.ldx_w(R3, R6, SOCK_ADDR_USER_IP6_OFF + 12);
    asm.jeq_imm(R3, 0, allow);
    let v6_lo_last = u32::from_ne_bytes([0, 0, 0, 1]) as i32;
    let v6_sink_last = u32::from_ne_bytes([0, 0, 0, 0x17]) as i32;
    asm.jeq_imm(R3, v6_lo_last, allow);
    asm.jeq_imm(R3, v6_sink_last, allow);
    asm.ja(not_loopback);

    asm.bind(check_v4mapped);
    let v4_mapped_prefix = u32::from_ne_bytes([0, 0, 0xff, 0xff]) as i32;
    asm.jne_imm(R2, v4_mapped_prefix, not_loopback);
    asm.ldx_w(R2, R6, SOCK_ADDR_USER_IP6_OFF + 12);
    asm.jeq_imm(R2, -1, allow);
    let mask4 = u32::from_ne_bytes([0xf0, 0, 0, 0]) as i32;
    let mask8 = u32::from_ne_bytes([0xff, 0, 0, 0]) as i32;
    let mask12 = u32::from_ne_bytes([0xff, 0xf0, 0, 0]) as i32;
    let mask16 = u32::from_ne_bytes([0xff, 0xff, 0, 0]) as i32;
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, mask8);
    asm.jeq_imm(R3, 0, allow); // ::ffff:0.0.0.0/8 (incl. 0.0.0.17)
    asm.jeq_imm(R3, u32::from_ne_bytes([127, 0, 0, 0]) as i32, allow);
    asm.jeq_imm(R3, u32::from_ne_bytes([10, 0, 0, 0]) as i32, allow);
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, mask4);
    asm.jeq_imm(R3, u32::from_ne_bytes([224, 0, 0, 0]) as i32, allow);
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, mask12);
    asm.jeq_imm(R3, u32::from_ne_bytes([172, 16, 0, 0]) as i32, allow);
    asm.mov64_reg(R3, R2);
    asm.and32_imm(R3, mask16);
    asm.jeq_imm(R3, u32::from_ne_bytes([192, 168, 0, 0]) as i32, allow);
    asm.jeq_imm(R3, u32::from_ne_bytes([169, 254, 0, 0]) as i32, allow);

    asm.bind(not_loopback);

    // R7 = current tgid (PID), stored at fp - 4.
    asm.call(BPF_FUNC_GET_CURRENT_PID_TGID);
    asm.rsh64_imm(R0, 32);
    asm.mov64_reg(R7, R0);
    asm.jeq_imm(R7, 0, allow);
    asm.stx_w(R10, -4, R7);

    // global_cfg[0] == enabled
    emit_global_cfg_lookup(&mut asm, global_cfg_fd, 0);
    asm.jeq_imm(R0, 0, allow);
    asm.ldx_w(R1, R0, 0);
    asm.jeq_imm(R1, 0, allow);

    // Exempt own_pid (global_cfg[2]) and xray_pid (global_cfg[3]).
    emit_global_cfg_lookup(&mut asm, global_cfg_fd, 2);
    asm.jeq_imm(R0, 0, check_xray);
    asm.ldx_w(R1, R0, 0);
    asm.jeq_reg(R1, R7, allow);

    asm.bind(check_xray);
    emit_global_cfg_lookup(&mut asm, global_cfg_fd, 3);
    asm.jeq_imm(R0, 0, check_rules);
    asm.ldx_w(R1, R0, 0);
    asm.jeq_imm(R1, 0, check_rules);
    asm.jeq_reg(R1, R7, allow);

    asm.bind(check_rules);

    if with_cookie {
        asm.mov64_reg(R1, R6);
        asm.call(BPF_FUNC_GET_SOCKET_COOKIE);
        asm.stx_dw(R10, -16, R0);
        asm.ld_map_fd(R1, sock_pid_fd);
        asm.mov64_reg(R2, R10);
        asm.add64_imm(R2, -16);
        asm.mov64_reg(R3, R10);
        asm.add64_imm(R3, -4);
        asm.mov64_imm(R4, BPF_ANY as i32);
        asm.call(BPF_FUNC_MAP_UPDATE_ELEM);
    }

    emit_lookup_or_create_pid_stats(&mut asm, pid_stats_fd);
    emit_capture_comm(&mut asm);
    asm.jeq_imm(R8, 0, skip_inc_attempt);
    asm.mov64_imm(R9, 1);
    asm.atomic_add64(R8, attempt_off, R9);
    asm.bind(skip_inc_attempt);

    // 1. Global kill-switch.
    let check_pid_block = asm.new_label();
    emit_global_cfg_lookup(&mut asm, global_cfg_fd, 1);
    asm.jeq_imm(R0, 0, check_pid_block);
    asm.ldx_w(R1, R0, 0);
    asm.jne_imm(R1, 0, block);

    // 2. Per-PID block.
    asm.bind(check_pid_block);
    asm.ld_map_fd(R1, blocked_pids_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -4);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.jne_imm(R0, 0, block);

    // 3. Per-comm block.
    asm.ld_map_fd(R1, blocked_comms_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -64);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.jne_imm(R0, 0, block);

    // 4. Per-(PID, IPv6) block: key = [pid, ip6[0..4]] at fp - 40..fp - 20.
    asm.stx_w(R10, -40, R7);
    for i in 0..4 {
        asm.ldx_w(R2, R6, SOCK_ADDR_USER_IP6_OFF + (i * 4));
        asm.stx_w(R10, -36 + (i * 4), R2);
    }
    asm.ld_map_fd(R1, blocked_v6_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -40);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.jne_imm(R0, 0, block);

    asm.ja(allow);

    asm.bind(block);
    asm.jeq_imm(R8, 0, skip_inc_block);
    asm.mov64_imm(R9, 1);
    asm.atomic_add64(R8, blocked_off, R9);
    asm.bind(skip_inc_block);
    asm.mov64_imm(R0, 0);
    asm.exit();

    asm.bind(allow);
    asm.mov64_imm(R0, 1);
    asm.exit();

    asm.finish()
}

/// Builds `cgroup_skb/egress` for exact byte accounting of outbound packets
/// (both allowed egress and kernel-dropped/marked blocked egress).
fn build_egress_skb_prog(
    blocked_pids_fd: i32,
    sock_pid_fd: i32,
    pid_stats_fd: i32,
) -> Vec<BpfInsn> {
    let mut asm = BpfAsm::new();
    let allow = asm.new_label();
    let record_blocked_drop = asm.new_label();
    let record_blocked_observe = asm.new_label();

    // R6 = skb, R7 = skb->len, R9 = skb->mark.
    asm.mov64_reg(R6, R1);
    asm.ldx_w(R7, R6, SKB_LEN_OFF);
    asm.ldx_w(R9, R6, SKB_MARK_OFF);

    // Lookup PID from socket cookie recorded during connect/sendmsg.
    asm.mov64_reg(R1, R6);
    asm.call(BPF_FUNC_GET_SOCKET_COOKIE);
    asm.stx_dw(R10, -16, R0);
    asm.ld_map_fd(R1, sock_pid_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -16);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.jeq_imm(R0, 0, allow);

    // Store PID at fp - 4 and lookup pid_stats[pid] -> R8.
    asm.ldx_w(R1, R0, 0);
    asm.stx_w(R10, -4, R1);
    asm.ld_map_fd(R1, pid_stats_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -4);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.mov64_reg(R8, R0);
    asm.jeq_imm(R8, 0, allow);

    // If PID is actively blocked in BPF map, account blocked bytes and drop immediately.
    asm.ld_map_fd(R1, blocked_pids_fd);
    asm.mov64_reg(R2, R10);
    asm.add64_imm(R2, -4);
    asm.call(BPF_FUNC_MAP_LOOKUP_ELEM);
    asm.jne_imm(R0, 0, record_blocked_drop);

    // If Portmaster iptables mark already marked this flow as Block/Drop, observe blocked bytes.
    asm.jeq_imm(R9, Mark::Block as i32, record_blocked_observe);
    asm.jeq_imm(R9, Mark::Drop as i32, record_blocked_observe);
    asm.jeq_imm(R9, Mark::BlockAlways as i32, record_blocked_observe);
    asm.jeq_imm(R9, Mark::DropAlways as i32, record_blocked_observe);

    // Normal outbound packet.
    asm.mov64_imm(R1, 1);
    asm.atomic_add64(R8, STAT_EGRESS_PACKETS_OFF, R1);
    asm.atomic_add64(R8, STAT_EGRESS_BYTES_OFF, R7);
    asm.ja(allow);

    asm.bind(record_blocked_observe);
    asm.mov64_imm(R1, 1);
    asm.atomic_add64(R8, STAT_EGRESS_BLOCKED_PACKETS_OFF, R1);
    asm.atomic_add64(R8, STAT_EGRESS_BLOCKED_BYTES_OFF, R7);
    asm.ja(allow);

    asm.bind(record_blocked_drop);
    asm.mov64_imm(R1, 1);
    asm.atomic_add64(R8, STAT_EGRESS_BLOCKED_PACKETS_OFF, R1);
    asm.atomic_add64(R8, STAT_EGRESS_BLOCKED_BYTES_OFF, R7);
    asm.mov64_imm(R0, 0);
    asm.exit();

    asm.bind(allow);
    asm.mov64_imm(R0, 1);
    asm.exit();

    asm.finish()
}

fn sys_bpf(cmd: libc::c_long, attr: &[u8; BPF_ATTR_SIZE]) -> io::Result<i32> {
    let rc = unsafe {
        libc::syscall(
            libc::SYS_bpf,
            cmd,
            attr.as_ptr() as *const libc::c_void,
            attr.len() as libc::c_uint,
        )
    };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc as i32)
    }
}

fn put_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_ne_bytes());
}

fn put_u64(buf: &mut [u8], off: usize, val: u64) {
    buf[off..off + 8].copy_from_slice(&val.to_ne_bytes());
}

fn create_map(map_type: u32, key_size: u32, value_size: u32, max_entries: u32) -> io::Result<OwnedFd> {
    let mut attr = [0u8; BPF_ATTR_SIZE];
    put_u32(&mut attr, 0, map_type);
    put_u32(&mut attr, 4, key_size);
    put_u32(&mut attr, 8, value_size);
    put_u32(&mut attr, 12, max_entries);
    let fd = sys_bpf(BPF_MAP_CREATE, &attr)?;
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn map_update(map_fd: i32, key: &[u8], value: &[u8], flags: u64) -> io::Result<()> {
    let mut attr = [0u8; BPF_ATTR_SIZE];
    put_u32(&mut attr, 0, map_fd as u32);
    put_u64(&mut attr, 8, key.as_ptr() as u64);
    put_u64(&mut attr, 16, value.as_ptr() as u64);
    put_u64(&mut attr, 24, flags);
    sys_bpf(BPF_MAP_UPDATE_ELEM, &attr)?;
    Ok(())
}

fn map_delete(map_fd: i32, key: &[u8]) -> io::Result<()> {
    let mut attr = [0u8; BPF_ATTR_SIZE];
    put_u32(&mut attr, 0, map_fd as u32);
    put_u64(&mut attr, 8, key.as_ptr() as u64);
    sys_bpf(BPF_MAP_DELETE_ELEM, &attr)?;
    Ok(())
}

fn map_lookup(map_fd: i32, key: &[u8], value: &mut [u8]) -> io::Result<bool> {
    let mut attr = [0u8; BPF_ATTR_SIZE];
    put_u32(&mut attr, 0, map_fd as u32);
    put_u64(&mut attr, 8, key.as_ptr() as u64);
    put_u64(&mut attr, 16, value.as_mut_ptr() as u64);
    match sys_bpf(BPF_MAP_LOOKUP_ELEM, &attr) {
        Ok(_) => Ok(true),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(false),
        Err(e) => Err(e),
    }
}

fn map_get_next_key(map_fd: i32, key: Option<&[u8]>, next_key: &mut [u8]) -> io::Result<bool> {
    let mut attr = [0u8; BPF_ATTR_SIZE];
    put_u32(&mut attr, 0, map_fd as u32);
    put_u64(&mut attr, 8, key.map_or(0, |k| k.as_ptr() as u64));
    put_u64(&mut attr, 16, next_key.as_mut_ptr() as u64);
    match sys_bpf(BPF_MAP_GET_NEXT_KEY, &attr) {
        Ok(_) => Ok(true),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(false),
        Err(e) => Err(e),
    }
}

fn load_prog(
    prog_type: u32,
    expected_attach_type: u32,
    insns: &[BpfInsn],
) -> Result<OwnedFd, String> {
    let license = CString::new("GPL").unwrap();
    let mut log_buf = vec![0u8; 32 * 1024];
    let mut attr = [0u8; BPF_ATTR_SIZE];
    put_u32(&mut attr, 0, prog_type);
    put_u32(&mut attr, 4, insns.len() as u32);
    put_u64(&mut attr, 8, insns.as_ptr() as u64);
    put_u64(&mut attr, 16, license.as_ptr() as u64);
    put_u32(&mut attr, 24, 1); // log_level = 1
    put_u32(&mut attr, 28, log_buf.len() as u32);
    put_u64(&mut attr, 32, log_buf.as_mut_ptr() as u64);
    put_u32(&mut attr, 68, expected_attach_type);

    match sys_bpf(BPF_PROG_LOAD, &attr) {
        Ok(fd) => Ok(unsafe { OwnedFd::from_raw_fd(fd) }),
        Err(err) => {
            let nul = log_buf.iter().position(|&b| b == 0).unwrap_or(log_buf.len());
            let verifier = String::from_utf8_lossy(&log_buf[..nul]).trim().to_string();
            if verifier.is_empty() {
                Err(format!("BPF_PROG_LOAD failed: {err}"))
            } else {
                Err(format!("BPF_PROG_LOAD failed ({err}): {verifier}"))
            }
        }
    }
}

fn attach_prog(cgroup_fd: i32, prog_fd: i32, attach_type: u32) -> io::Result<()> {
    let mut attr = [0u8; BPF_ATTR_SIZE];
    put_u32(&mut attr, 0, cgroup_fd as u32);
    put_u32(&mut attr, 4, prog_fd as u32);
    put_u32(&mut attr, 8, attach_type);
    put_u32(&mut attr, 12, BPF_F_ALLOW_MULTI);
    sys_bpf(BPF_PROG_ATTACH, &attr)?;
    Ok(())
}

fn detach_prog(cgroup_fd: i32, prog_fd: i32, attach_type: u32) -> io::Result<()> {
    let mut attr = [0u8; BPF_ATTR_SIZE];
    put_u32(&mut attr, 0, cgroup_fd as u32);
    put_u32(&mut attr, 4, prog_fd as u32);
    put_u32(&mut attr, 8, attach_type);
    sys_bpf(BPF_PROG_DETACH, &attr)?;
    Ok(())
}

struct AttachedProg {
    name: &'static str,
    attach_type: u32,
    fd: OwnedFd,
}

/// Live cgroup v2 eBPF pre-handshake firewall & accounting engine.
pub struct EbpfGuard {
    cgroup_file: File,
    global_cfg: OwnedFd,
    blocked_pids: OwnedFd,
    blocked_comms: OwnedFd,
    blocked_v4: OwnedFd,
    blocked_v6: OwnedFd,
    _sock_pid_map: OwnedFd,
    pid_stats: OwnedFd,
    progs: Vec<AttachedProg>,
    active_pids: HashSet<u32>,
    active_comms: HashSet<[u8; 16]>,
    active_v4: HashSet<(u32, [u8; 4])>,
    active_v6: HashSet<(u32, [u8; 16])>,
}

impl EbpfGuard {
    /// Loads and attaches the cgroup v2 eBPF programs to `cgroup_path` (usually `/sys/fs/cgroup`).
    pub fn try_attach(cgroup_path: &str, own_pid: u32) -> Result<Self, String> {
        let cgroup_file = File::open(cgroup_path)
            .map_err(|e| format!("open cgroup2 {cgroup_path}: {e}"))?;

        let global_cfg = create_map(BPF_MAP_TYPE_ARRAY, 4, 4, 4)
            .map_err(|e| format!("create global_cfg map: {e}"))?;
        let blocked_pids = create_map(BPF_MAP_TYPE_HASH, 4, 4, 4096)
            .map_err(|e| format!("create blocked_pids map: {e}"))?;
        let blocked_comms = create_map(BPF_MAP_TYPE_HASH, 16, 4, 1024)
            .map_err(|e| format!("create blocked_comms map: {e}"))?;
        let blocked_v4 = create_map(BPF_MAP_TYPE_HASH, 8, 4, 8192)
            .map_err(|e| format!("create blocked_v4 map: {e}"))?;
        let blocked_v6 = create_map(BPF_MAP_TYPE_HASH, 20, 4, 8192)
            .map_err(|e| format!("create blocked_v6 map: {e}"))?;
        let sock_pid_map = create_map(BPF_MAP_TYPE_LRU_HASH, 8, 4, 32768)
            .or_else(|_| create_map(BPF_MAP_TYPE_HASH, 8, 4, 32768))
            .map_err(|e| format!("create sock_pid_map: {e}"))?;
        let pid_stats = create_map(
            BPF_MAP_TYPE_LRU_HASH,
            4,
            std::mem::size_of::<EbpfPidStats>() as u32,
            16384,
        )
        .or_else(|_| {
            create_map(
                BPF_MAP_TYPE_HASH,
                4,
                std::mem::size_of::<EbpfPidStats>() as u32,
                16384,
            )
        })
        .map_err(|e| format!("create pid_stats map: {e}"))?;

        let g_fd = global_cfg.as_raw_fd();
        let bp_fd = blocked_pids.as_raw_fd();
        let bc_fd = blocked_comms.as_raw_fd();
        let bv4_fd = blocked_v4.as_raw_fd();
        let bv6_fd = blocked_v6.as_raw_fd();
        let sp_fd = sock_pid_map.as_raw_fd();
        let st_fd = pid_stats.as_raw_fd();
        let cg_fd = cgroup_file.as_raw_fd();

        // Initialize global config: enabled=1, block_internet=0, own_pid, xray_pid=0.
        let _ = map_update(g_fd, &0u32.to_ne_bytes(), &1u32.to_ne_bytes(), BPF_ANY);
        let _ = map_update(g_fd, &1u32.to_ne_bytes(), &0u32.to_ne_bytes(), BPF_ANY);
        let _ = map_update(g_fd, &2u32.to_ne_bytes(), &own_pid.to_ne_bytes(), BPF_ANY);
        let _ = map_update(g_fd, &3u32.to_ne_bytes(), &0u32.to_ne_bytes(), BPF_ANY);

        let mut progs = Vec::new();
        let mut load_and_attach_sock_addr =
            |name: &'static str, attach_type: u32, is_v6: bool, att_off: i16, blk_off: i16| -> Result<bool, String> {
                let build = |with_cookie: bool| {
                    if is_v6 {
                        build_sock_addr_v6_prog(
                            g_fd, bp_fd, bc_fd, bv6_fd, sp_fd, st_fd, att_off, blk_off, with_cookie,
                        )
                    } else {
                        build_sock_addr_v4_prog(
                            g_fd, bp_fd, bc_fd, bv4_fd, sp_fd, st_fd, att_off, blk_off, with_cookie,
                        )
                    }
                };
                let (fd, used_cookie) = match load_prog(BPF_PROG_TYPE_CGROUP_SOCK_ADDR, attach_type, &build(true)) {
                    Ok(fd) => (fd, true),
                    Err(first_err) => {
                        tracing::debug!(hook = name, error = %first_err, "ebpf: retrying hook without socket_cookie helper");
                        let fd = load_prog(BPF_PROG_TYPE_CGROUP_SOCK_ADDR, attach_type, &build(false))?;
                        (fd, false)
                    }
                };
                attach_prog(cg_fd, fd.as_raw_fd(), attach_type)
                    .map_err(|e| format!("attach {name}: {e}"))?;
                progs.push(AttachedProg {
                    name,
                    attach_type,
                    fd,
                });
                Ok(used_cookie)
            };

        let c4_cookie = load_and_attach_sock_addr(
            "cgroup/connect4",
            BPF_CGROUP_INET4_CONNECT,
            false,
            STAT_CONNECT_ATTEMPTS_OFF,
            STAT_CONNECT_BLOCKED_OFF,
        )?;
        let _ = load_and_attach_sock_addr(
            "cgroup/connect6",
            BPF_CGROUP_INET6_CONNECT,
            true,
            STAT_CONNECT_ATTEMPTS_OFF,
            STAT_CONNECT_BLOCKED_OFF,
        );
        let _ = load_and_attach_sock_addr(
            "cgroup/sendmsg4",
            BPF_CGROUP_UDP4_SENDMSG,
            false,
            STAT_SENDMSG_ATTEMPTS_OFF,
            STAT_SENDMSG_BLOCKED_OFF,
        );
        let _ = load_and_attach_sock_addr(
            "cgroup/sendmsg6",
            BPF_CGROUP_UDP6_SENDMSG,
            true,
            STAT_SENDMSG_ATTEMPTS_OFF,
            STAT_SENDMSG_BLOCKED_OFF,
        );

        // Attach cgroup_skb/egress only if socket_cookie attribution succeeded on connect4.
        if c4_cookie {
            let egress_insns = build_egress_skb_prog(bp_fd, sp_fd, st_fd);
            match load_prog(BPF_PROG_TYPE_CGROUP_SKB, BPF_CGROUP_INET_EGRESS, &egress_insns) {
                Ok(fd) => {
                    if let Err(err) = attach_prog(cg_fd, fd.as_raw_fd(), BPF_CGROUP_INET_EGRESS) {
                        tracing::debug!(error = %err, "ebpf: cgroup_skb/egress attach skipped");
                    } else {
                        progs.push(AttachedProg {
                            name: "cgroup_skb/egress",
                            attach_type: BPF_CGROUP_INET_EGRESS,
                            fd,
                        });
                    }
                }
                Err(err) => {
                    tracing::debug!(error = %err, "ebpf: cgroup_skb/egress load skipped");
                }
            }
        }

        Ok(Self {
            cgroup_file,
            global_cfg,
            blocked_pids,
            blocked_comms,
            blocked_v4,
            blocked_v6,
            _sock_pid_map: sock_pid_map,
            pid_stats,
            progs,
            active_pids: HashSet::new(),
            active_comms: HashSet::new(),
            active_v4: HashSet::new(),
            active_v6: HashSet::new(),
        })
    }

    pub fn status(&self) -> EbpfStatus {
        EbpfStatus {
            active: !self.progs.is_empty(),
            mode: "eBPF cgroup (pre-handshake)".to_string(),
            hooks: self.progs.iter().map(|p| p.name.to_string()).collect(),
            reason: None,
            rules_synced: self.active_pids.len()
                + self.active_comms.len()
                + self.active_v4.len()
                + self.active_v6.len(),
        }
    }

    pub fn set_global_config(
        &self,
        enabled: bool,
        block_internet: bool,
        own_pid: u32,
        xray_pid: u32,
    ) {
        let fd = self.global_cfg.as_raw_fd();
        let _ = map_update(fd, &0u32.to_ne_bytes(), &(enabled as u32).to_ne_bytes(), BPF_ANY);
        let _ = map_update(
            fd,
            &1u32.to_ne_bytes(),
            &(block_internet as u32).to_ne_bytes(),
            BPF_ANY,
        );
        let _ = map_update(fd, &2u32.to_ne_bytes(), &own_pid.to_ne_bytes(), BPF_ANY);
        let _ = map_update(fd, &3u32.to_ne_bytes(), &xray_pid.to_ne_bytes(), BPF_ANY);
    }

    /// Synchronizes the exact set of fully-blocked PIDs into the kernel map.
    pub fn sync_blocked_pids(&mut self, pids: &[u32]) {
        let next: HashSet<u32> = pids.iter().copied().filter(|&p| p > 0).collect();
        let fd = self.blocked_pids.as_raw_fd();
        for &old in self.active_pids.difference(&next) {
            let _ = map_delete(fd, &old.to_ne_bytes());
        }
        let one = 1u32.to_ne_bytes();
        for &add in next.difference(&self.active_pids) {
            let _ = map_update(fd, &add.to_ne_bytes(), &one, BPF_ANY);
        }
        self.active_pids = next;
    }

    /// Synchronizes the exact set of blocked 16-byte Linux task `comm` names
    /// so short-lived blocked binaries (e.g. CLI tools) are aborted before TCP SYN.
    pub fn sync_blocked_comms(&mut self, comms: &[[u8; 16]]) {
        let next: HashSet<[u8; 16]> = comms.iter().copied().filter(|c| c[0] != 0).collect();
        let fd = self.blocked_comms.as_raw_fd();
        for old in self.active_comms.difference(&next) {
            let _ = map_delete(fd, old);
        }
        let one = 1u32.to_ne_bytes();
        for add in next.difference(&self.active_comms) {
            let _ = map_update(fd, add, &one, BPF_ANY);
        }
        self.active_comms = next;
    }

    /// Synchronizes per-(PID, IPv4) kernel block entries.
    pub fn sync_blocked_v4(&mut self, rules: &[(u32, Ipv4Addr)]) {
        let next: HashSet<(u32, [u8; 4])> = rules
            .iter()
            .filter(|(p, ip)| *p > 0 && !ip.is_loopback() && !ip.is_unspecified())
            .map(|(p, ip)| (*p, ip.octets()))
            .collect();
        let fd = self.blocked_v4.as_raw_fd();
        for &(pid, octets) in self.active_v4.difference(&next) {
            let mut key = [0u8; 8];
            key[0..4].copy_from_slice(&pid.to_ne_bytes());
            key[4..8].copy_from_slice(&octets);
            let _ = map_delete(fd, &key);
        }
        let one = 1u32.to_ne_bytes();
        for &(pid, octets) in next.difference(&self.active_v4) {
            let mut key = [0u8; 8];
            key[0..4].copy_from_slice(&pid.to_ne_bytes());
            key[4..8].copy_from_slice(&octets);
            let _ = map_update(fd, &key, &one, BPF_ANY);
        }
        self.active_v4 = next;
    }

    /// Synchronizes per-(PID, IPv6) kernel block entries.
    pub fn sync_blocked_v6(&mut self, rules: &[(u32, Ipv6Addr)]) {
        let next: HashSet<(u32, [u8; 16])> = rules
            .iter()
            .filter(|(p, ip)| *p > 0 && !ip.is_loopback() && !ip.is_unspecified())
            .map(|(p, ip)| (*p, ip.octets()))
            .collect();
        let fd = self.blocked_v6.as_raw_fd();
        for &(pid, octets) in self.active_v6.difference(&next) {
            let mut key = [0u8; 20];
            key[0..4].copy_from_slice(&pid.to_ne_bytes());
            key[4..20].copy_from_slice(&octets);
            let _ = map_delete(fd, &key);
        }
        let one = 1u32.to_ne_bytes();
        for &(pid, octets) in next.difference(&self.active_v6) {
            let mut key = [0u8; 20];
            key[0..4].copy_from_slice(&pid.to_ne_bytes());
            key[4..20].copy_from_slice(&octets);
            let _ = map_update(fd, &key, &one, BPF_ANY);
        }
        self.active_v6 = next;
    }

    /// Reads the current monotonic per-PID counters from the kernel BPF map.
    pub fn snapshot_stats(&self) -> HashMap<u32, EbpfPidStats> {
        let mut out = HashMap::new();
        let fd = self.pid_stats.as_raw_fd();
        let mut cur_key: Option<[u8; 4]> = None;
        let mut next_key = [0u8; 4];
        let mut val_buf = [0u8; std::mem::size_of::<EbpfPidStats>()];

        // Cap iterations defensively against concurrent hash churn.
        for _ in 0..32_768 {
            let key_ref = cur_key.as_ref().map(|k| &k[..]);
            match map_get_next_key(fd, key_ref, &mut next_key) {
                Ok(true) => {
                    let pid = u32::from_ne_bytes(next_key);
                    if let Ok(true) = map_lookup(fd, &next_key, &mut val_buf) {
                        let stats = unsafe { std::ptr::read_unaligned(val_buf.as_ptr().cast::<EbpfPidStats>()) };
                        out.insert(pid, stats);
                    }
                    cur_key = Some(next_key);
                }
                _ => break,
            }
        }
        out
    }

    /// Clears all accumulated per-PID entries from the kernel BPF stats map.
    pub fn reset_stats(&self) {
        let keys: Vec<u32> = self.snapshot_stats().into_keys().collect();
        let fd = self.pid_stats.as_raw_fd();
        for pid in keys {
            let _ = map_delete(fd, &pid.to_ne_bytes());
        }
    }
}

impl Drop for EbpfGuard {
    fn drop(&mut self) {
        let cg_fd = self.cgroup_file.as_raw_fd();
        for prog in &self.progs {
            let _ = detach_prog(cg_fd, prog.fd.as_raw_fd(), prog.attach_type);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembles_all_cgroup_bpf_programs_with_valid_exits_and_jumps() {
        let p_c4 = build_sock_addr_v4_prog(3, 4, 8, 5, 6, 7, STAT_CONNECT_ATTEMPTS_OFF, STAT_CONNECT_BLOCKED_OFF, true);
        let p_c4_nocookie = build_sock_addr_v4_prog(3, 4, 8, 5, 6, 7, STAT_CONNECT_ATTEMPTS_OFF, STAT_CONNECT_BLOCKED_OFF, false);
        let p_c6 = build_sock_addr_v6_prog(3, 4, 8, 5, 6, 7, STAT_CONNECT_ATTEMPTS_OFF, STAT_CONNECT_BLOCKED_OFF, true);
        let p_s4 = build_sock_addr_v4_prog(3, 4, 8, 5, 6, 7, STAT_SENDMSG_ATTEMPTS_OFF, STAT_SENDMSG_BLOCKED_OFF, true);
        let p_s6 = build_sock_addr_v6_prog(3, 4, 8, 5, 6, 7, STAT_SENDMSG_ATTEMPTS_OFF, STAT_SENDMSG_BLOCKED_OFF, true);
        let p_egress = build_egress_skb_prog(4, 6, 7);

        for (name, prog) in [
            ("connect4", &p_c4),
            ("connect4_nocookie", &p_c4_nocookie),
            ("connect6", &p_c6),
            ("sendmsg4", &p_s4),
            ("sendmsg6", &p_s6),
            ("egress", &p_egress),
        ] {
            assert!(!prog.is_empty(), "{name} should not be empty");
            assert_eq!(prog.last().unwrap().code, BPF_JMP | BPF_EXIT, "{name} must end in EXIT");
            // Verify every jump stays strictly within program bounds.
            let mut i = 0;
            while i < prog.len() {
                let insn = prog[i];
                let class = insn.code & 0x07;
                if insn.code == (BPF_LD | BPF_DW | BPF_IMM) {
                    i += 2;
                    continue;
                }
                if class == BPF_JMP && insn.code != (BPF_JMP | BPF_CALL) && insn.code != (BPF_JMP | BPF_EXIT) {
                    let target = (i as isize) + 1 + (insn.off as isize);
                    assert!(
                        target >= 0 && (target as usize) < prog.len(),
                        "{name} insn {i} jumps out of bounds to {target}"
                    );
                }
                i += 1;
            }
        }
        assert!(p_c4.len() > p_c4_nocookie.len());
    }

    #[test]
    fn stats_struct_layout_matches_bpf_offsets() {
        assert_eq!(std::mem::size_of::<EbpfPidStats>(), 80);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, connect_attempts), STAT_CONNECT_ATTEMPTS_OFF as usize);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, connect_blocked), STAT_CONNECT_BLOCKED_OFF as usize);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, sendmsg_attempts), STAT_SENDMSG_ATTEMPTS_OFF as usize);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, sendmsg_blocked), STAT_SENDMSG_BLOCKED_OFF as usize);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, egress_packets), STAT_EGRESS_PACKETS_OFF as usize);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, egress_bytes), STAT_EGRESS_BYTES_OFF as usize);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, egress_blocked_packets), STAT_EGRESS_BLOCKED_PACKETS_OFF as usize);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, egress_blocked_bytes), STAT_EGRESS_BLOCKED_BYTES_OFF as usize);
        assert_eq!(std::mem::offset_of!(EbpfPidStats, comm), STAT_COMM_OFF as usize);
    }
}
