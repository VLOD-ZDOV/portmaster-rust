//! Conntrack cleanup over ctnetlink, port of Go `interception/nfq/conntrack.go`.
//!
//! Entries are dumped with a kernel-side mark filter and then deleted one by
//! one by echoing their original tuple, like go-conntrack does.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::OwnedFd;

use rustix::net::{
    bind, netlink::SocketAddrNetlink, recv, sendto, socket, AddressFamily, RecvFlags, SendFlags,
    SocketType,
};

use crate::marks::Mark;

const NFNL_SUBSYS_CTNETLINK: u16 = 1;
const IPCTNL_MSG_CT_GET: u16 = 1;
const IPCTNL_MSG_CT_DELETE: u16 = 2;
pub(crate) const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_ACK: u16 = 0x4;
pub(crate) const NLM_F_DUMP: u16 = 0x300;
pub(crate) const NLMSG_ERROR: u16 = 2;
pub(crate) const NLMSG_DONE: u16 = 3;
const NLA_F_NESTED: u16 = 0x8000;
const NLA_TYPE_MASK: u16 = 0x3fff;

const CTA_TUPLE_ORIG: u16 = 1;
const CTA_TUPLE_REPLY: u16 = 2;
const CTA_MARK: u16 = 8;
const CTA_COUNTERS_ORIG: u16 = 9;
const CTA_COUNTERS_REPLY: u16 = 10;
const CTA_MARK_MASK: u16 = 21;
const CTA_TUPLE_IP: u16 = 1;
const CTA_TUPLE_PROTO: u16 = 2;
const CTA_COUNTERS_PACKETS: u16 = 1;
const CTA_COUNTERS_BYTES: u16 = 2;
const CTA_PROTO_NUM: u16 = 1;
const CTA_PROTO_SRC_PORT: u16 = 2;
const CTA_PROTO_DST_PORT: u16 = 3;
const CTA_IP_V4_SRC: u16 = 1;
const CTA_IP_V4_DST: u16 = 2;
const CTA_IP_V6_SRC: u16 = 3;
const CTA_IP_V6_DST: u16 = 4;

/// Marks of permanent verdicts that are reset on (de)activation.
pub const PERMANENT_MARKS: [Mark; 22] = [
    Mark::AcceptAlways,
    Mark::BlockAlways,
    Mark::DropAlways,
    Mark::RerouteNs,
    Mark::RerouteSpn,
    Mark::RerouteSplitTun,
    Mark::Zapret0,
    Mark::Zapret1,
    Mark::Zapret2,
    Mark::Zapret3,
    Mark::Zapret4,
    Mark::Zapret5,
    Mark::Zapret6,
    Mark::Zapret7,
    Mark::Zapret8,
    Mark::Zapret9,
    Mark::Zapret10,
    Mark::Zapret11,
    Mark::Zapret12,
    Mark::Zapret13,
    Mark::Zapret14,
    Mark::Zapret15,
];

/// Conntrack marks affected when Zapret routing or per-app slots change.
/// Intentionally excludes Xray (`RerouteSpn`) and split-tunnel (`RerouteSplitTun`)
/// marks so Zapret restarts do not tear down active VPN/tunnel flows.
pub const ZAPRET_ROUTING_MARKS: [Mark; 17] = [
    Mark::AcceptAlways,
    Mark::Zapret0,
    Mark::Zapret1,
    Mark::Zapret2,
    Mark::Zapret3,
    Mark::Zapret4,
    Mark::Zapret5,
    Mark::Zapret6,
    Mark::Zapret7,
    Mark::Zapret8,
    Mark::Zapret9,
    Mark::Zapret10,
    Mark::Zapret11,
    Mark::Zapret12,
    Mark::Zapret13,
    Mark::Zapret14,
    Mark::Zapret15,
];

/// IP family of conntrack entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    V4,
    V6,
}

impl Family {
    pub(crate) fn af(self) -> u8 {
        match self {
            Family::V4 => 2,
            Family::V6 => 10,
        }
    }
}

/// One conntrack entry as needed for deletion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The raw CTA_TUPLE_ORIG attribute (header included), echoed on delete.
    orig_tuple: Vec<u8>,
    pub addrs: Vec<IpAddr>,
    pub mark: u32,
}

impl Entry {
    /// Go `isLoopbackConnection`: any address of either tuple is loopback.
    pub fn is_loopback(&self) -> bool {
        self.addrs.iter().any(|ip| ip.to_canonical().is_loopback())
    }
}

/// Per-flow byte and packet counters returned by a conntrack table dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CounterEntry {
    pub orig: ConnTuple,
    pub reply: Option<ConnTuple>,
    pub mark: u32,
    pub orig_packets: u64,
    pub reply_packets: u64,
    pub orig_bytes: u64,
    pub reply_bytes: u64,
}

/// The original tuple of a connection, as Go `DeleteMarkedConnection` builds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnTuple {
    pub src: IpAddr,
    pub dst: IpAddr,
    pub protocol: u8,
    pub src_port: u16,
    pub dst_port: u16,
}

impl ConnTuple {
    pub fn family(&self) -> Family {
        if self.src.is_ipv6() || self.dst.is_ipv6() {
            Family::V6
        } else {
            Family::V4
        }
    }

    /// The `CTA_TUPLE_ORIG` attribute. Ports are only sent for TCP and UDP.
    fn attr(&self) -> Vec<u8> {
        let mut ip = Vec::new();
        match (self.src, self.dst) {
            (IpAddr::V4(src), IpAddr::V4(dst)) => {
                put_attr(&mut ip, CTA_IP_V4_SRC, &src.octets());
                put_attr(&mut ip, CTA_IP_V4_DST, &dst.octets());
            }
            (src, dst) => {
                let to_v6 = |ip: IpAddr| match ip {
                    IpAddr::V6(ip) => ip,
                    IpAddr::V4(ip) => ip.to_ipv6_mapped(),
                };
                put_attr(&mut ip, CTA_IP_V6_SRC, &to_v6(src).octets());
                put_attr(&mut ip, CTA_IP_V6_DST, &to_v6(dst).octets());
            }
        }
        let mut proto = Vec::new();
        put_attr(&mut proto, CTA_PROTO_NUM, &[self.protocol]);
        if self.protocol == 6 || self.protocol == 17 {
            put_attr(&mut proto, CTA_PROTO_SRC_PORT, &self.src_port.to_be_bytes());
            put_attr(&mut proto, CTA_PROTO_DST_PORT, &self.dst_port.to_be_bytes());
        }
        let mut inner = Vec::new();
        put_attr(&mut inner, CTA_TUPLE_IP | NLA_F_NESTED, &ip);
        put_attr(&mut inner, CTA_TUPLE_PROTO | NLA_F_NESTED, &proto);
        let mut out = Vec::new();
        put_attr(&mut out, CTA_TUPLE_ORIG | NLA_F_NESTED, &inner);
        out
    }
}

/// A ctnetlink socket.
pub struct Conntrack {
    fd: OwnedFd,
    seq: u32,
    rx_buf: Vec<u8>,
}

impl Conntrack {
    /// Opens a NETLINK_NETFILTER socket (needs CAP_NET_ADMIN).
    pub fn open() -> io::Result<Conntrack> {
        let fd = socket(
            AddressFamily::NETLINK,
            SocketType::RAW,
            Some(rustix::net::netlink::NETFILTER),
        )?;
        bind(&fd, &SocketAddrNetlink::new(0, 0))?;
        let _ = rustix::net::sockopt::set_socket_timeout(
            &fd,
            rustix::net::sockopt::Timeout::Recv,
            Some(std::time::Duration::from_secs(5)),
        );
        Ok(Conntrack {
            fd,
            seq: 0,
            rx_buf: vec![0u8; 1 << 16],
        })
    }

    /// Dumps entries whose mark equals `mark`.
    pub fn query_mark(&mut self, family: Family, mark: u32) -> io::Result<Vec<Entry>> {
        let mut attrs = Vec::new();
        put_attr(&mut attrs, CTA_MARK, &mark.to_be_bytes());
        put_attr(&mut attrs, CTA_MARK_MASK, &u32::MAX.to_be_bytes());

        let mut entries = Vec::new();
        self.dump_messages(family, &attrs, |payload| {
            if let Some(entry) = parse_entry(payload) {
                // Filter again in case the kernel ignored the mark filter.
                if entry.mark == mark {
                    entries.push(entry);
                }
            }
        })?;
        Ok(entries)
    }

    /// Dumps byte counters (`CTA_COUNTERS_ORIG` and `CTA_COUNTERS_REPLY`) for
    /// all active conntrack flows of the given address family.
    pub fn dump_counters(&mut self, family: Family) -> io::Result<Vec<CounterEntry>> {
        let mut entries = Vec::new();
        self.dump_counters_into(family, &mut entries)?;
        Ok(entries)
    }

    /// Appends active conntrack byte counters into a reusable caller buffer.
    pub fn dump_counters_into(
        &mut self,
        family: Family,
        entries: &mut Vec<CounterEntry>,
    ) -> io::Result<()> {
        self.dump_messages(family, &[], |payload| {
            if let Some(entry) = parse_counter_entry(payload) {
                if entry.orig_bytes > 0
                    || entry.reply_bytes > 0
                    || entry.orig_packets > 0
                    || entry.reply_packets > 0
                {
                    entries.push(entry);
                }
            }
        })
    }

    fn dump_messages(
        &mut self,
        family: Family,
        attrs: &[u8],
        mut on_payload: impl FnMut(&[u8]),
    ) -> io::Result<()> {
        let msg = self.message(
            IPCTNL_MSG_CT_GET,
            NLM_F_REQUEST | NLM_F_DUMP,
            family,
            attrs,
        );
        let expected_seq = self.seq;
        self.send(&msg)?;

        if self.rx_buf.len() < (1 << 16) {
            self.rx_buf.resize(1 << 16, 0);
        }
        loop {
            let (n, _) = recv(&self.fd, &mut self.rx_buf[..], RecvFlags::empty())?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "netlink socket closed",
                ));
            }
            let mut done = false;
            for (kind, seq, payload) in messages(&self.rx_buf[..n]) {
                if seq != expected_seq {
                    continue;
                }
                match kind {
                    NLMSG_DONE => done = true,
                    NLMSG_ERROR => check_error(payload)?,
                    _ => on_payload(payload),
                }
            }
            if done {
                return Ok(());
            }
        }
    }

    /// Deletes the entry with the given original tuple (Go
    /// `DeleteMarkedConnection`); a missing entry is an `ENOENT` error.
    pub fn delete_tuple(&mut self, tuple: &ConnTuple) -> io::Result<()> {
        let msg = self.message(
            IPCTNL_MSG_CT_DELETE,
            NLM_F_REQUEST | NLM_F_ACK,
            tuple.family(),
            &tuple.attr(),
        );
        self.send(&msg)?;
        self.wait_ack()
    }

    /// Deletes one entry by its original tuple.
    pub fn delete(&mut self, family: Family, entry: &Entry) -> io::Result<()> {
        let msg = self.message(
            IPCTNL_MSG_CT_DELETE,
            NLM_F_REQUEST | NLM_F_ACK,
            family,
            &entry.orig_tuple,
        );
        self.send(&msg)?;
        self.wait_ack()
    }

    /// Deletes all conntrack entries whose mark matches any entry in `marks`.
    pub fn delete_marks(&mut self, family: Family, marks: &[Mark]) -> (usize, Option<io::Error>) {
        let mut deleted = 0;
        let mut last_err = None;
        for mark in marks {
            match self.query_mark(family, *mark as u32) {
                Ok(entries) => {
                    for entry in entries {
                        match self.delete(family, &entry) {
                            Ok(()) => deleted += 1,
                            Err(e) => last_err = Some(e),
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, "nfq: error on conntrack query"),
            }
        }
        (deleted, last_err)
    }

    /// Go `deleteMarkedConnections`: removes entries with permanent verdict marks.
    pub fn delete_marked(&mut self, family: Family) -> (usize, Option<io::Error>) {
        self.delete_marks(family, &PERMANENT_MARKS)
    }

    /// Removes conntrack entries carrying Zapret or `AcceptAlways` marks.
    pub fn delete_zapret_marked(&mut self, family: Family) -> (usize, Option<io::Error>) {
        self.delete_marks(family, &ZAPRET_ROUTING_MARKS)
    }

    /// Go `deleteUnmarkedConnections`: removes non-loopback entries with mark 0
    /// so that existing flows are re-evaluated (this disconnects them).
    pub fn delete_unmarked(&mut self, family: Family) -> (usize, Option<io::Error>) {
        let entries = match self.query_mark(family, 0) {
            Ok(entries) => entries,
            Err(e) => {
                tracing::warn!(error = %e, "nfq: error querying unmarked conntrack entries");
                return (0, None);
            }
        };
        let mut deleted = 0;
        let mut last_err = None;
        for entry in entries.iter().filter(|e| !e.is_loopback()) {
            match self.delete(family, entry) {
                Ok(()) => deleted += 1,
                Err(e) => last_err = Some(e),
            }
        }
        (deleted, last_err)
    }

    fn message(&mut self, msg_type: u16, flags: u16, family: Family, attrs: &[u8]) -> Vec<u8> {
        self.seq = self.seq.wrapping_add(1);
        let len = 16 + 4 + attrs.len();
        let mut m = Vec::with_capacity(len);
        m.extend_from_slice(&(len as u32).to_ne_bytes());
        m.extend_from_slice(&((NFNL_SUBSYS_CTNETLINK << 8) | msg_type).to_ne_bytes());
        m.extend_from_slice(&flags.to_ne_bytes());
        m.extend_from_slice(&self.seq.to_ne_bytes());
        m.extend_from_slice(&0u32.to_ne_bytes());
        // nfgenmsg: family, version 0, res_id 0.
        m.extend_from_slice(&[family.af(), 0, 0, 0]);
        m.extend_from_slice(attrs);
        m
    }

    /// Waits for the ACK of the last sent message; replies to older requests
    /// (e.g. leftovers of an aborted dump) are skipped.
    fn wait_ack(&mut self) -> io::Result<()> {
        let mut buf = [0u8; 8192];
        loop {
            let (n, _) = recv(&self.fd, &mut buf[..], RecvFlags::empty())?;
            for (kind, seq, payload) in messages(&buf[..n]) {
                if kind == NLMSG_ERROR && seq == self.seq {
                    return check_error(payload);
                }
            }
        }
    }

    fn send(&self, msg: &[u8]) -> io::Result<()> {
        sendto(
            &self.fd,
            msg,
            SendFlags::empty(),
            &SocketAddrNetlink::new(0, 0),
        )?;
        Ok(())
    }
}

fn align4(n: usize) -> usize {
    (n + 3) & !3
}

fn put_attr(out: &mut Vec<u8>, kind: u16, value: &[u8]) {
    let len = 4 + value.len();
    out.extend_from_slice(&(len as u16).to_ne_bytes());
    out.extend_from_slice(&kind.to_ne_bytes());
    out.extend_from_slice(value);
    out.resize(out.len() + align4(len) - len, 0);
}

/// Iterates netlink messages: (type, sequence number, payload after the 16-byte header).
pub(crate) fn messages(mut buf: &[u8]) -> Vec<(u16, u32, &[u8])> {
    let mut out = Vec::new();
    while buf.len() >= 16 {
        let len = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        if len < 16 || len > buf.len() {
            break;
        }
        let kind = u16::from_ne_bytes([buf[4], buf[5]]);
        let seq = u32::from_ne_bytes([buf[8], buf[9], buf[10], buf[11]]);
        out.push((kind, seq, &buf[16..len]));
        buf = &buf[align4(len).min(buf.len())..];
    }
    out
}

/// Iterates attributes: (type without flags, value, raw attribute bytes).
pub(crate) fn attrs(mut buf: &[u8]) -> Vec<(u16, &[u8], &[u8])> {
    let mut out = Vec::new();
    while buf.len() >= 4 {
        let len = usize::from(u16::from_ne_bytes([buf[0], buf[1]]));
        if len < 4 || len > buf.len() {
            break;
        }
        let kind = u16::from_ne_bytes([buf[2], buf[3]]) & NLA_TYPE_MASK;
        out.push((kind, &buf[4..len], &buf[..len]));
        buf = &buf[align4(len).min(buf.len())..];
    }
    out
}

pub(crate) fn check_error(payload: &[u8]) -> io::Result<()> {
    let code = payload
        .get(..4)
        .map(|b| i32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| io::Error::other("short netlink error message"))?;
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(-code))
    }
}

fn parse_entry(payload: &[u8]) -> Option<Entry> {
    // Skip nfgenmsg.
    let body = payload.get(4..)?;
    let mut orig_tuple = None;
    let mut addrs = Vec::new();
    let mut mark = 0;
    for (kind, value, raw) in attrs(body) {
        match kind {
            CTA_TUPLE_ORIG | CTA_TUPLE_REPLY => {
                if kind == CTA_TUPLE_ORIG {
                    // Echo it as a nested attribute.
                    let mut tuple = raw.to_vec();
                    let t = (CTA_TUPLE_ORIG | NLA_F_NESTED).to_ne_bytes();
                    tuple[2..4].copy_from_slice(&t);
                    orig_tuple = Some(tuple);
                }
                tuple_addrs(value, &mut addrs);
            }
            CTA_MARK => {
                if let Ok(b) = <[u8; 4]>::try_from(value) {
                    mark = u32::from_be_bytes(b);
                }
            }
            _ => {}
        }
    }
    let mut orig_tuple = orig_tuple?;
    orig_tuple.resize(align4(orig_tuple.len()), 0);
    Some(Entry {
        orig_tuple,
        addrs,
        mark,
    })
}

fn tuple_addrs(tuple: &[u8], out: &mut Vec<IpAddr>) {
    for (kind, value, _) in attrs(tuple) {
        if kind != CTA_TUPLE_IP {
            continue;
        }
        for (ip_kind, ip, _) in attrs(value) {
            match ip_kind {
                CTA_IP_V4_SRC | CTA_IP_V4_DST => {
                    if let Ok(b) = <[u8; 4]>::try_from(ip) {
                        out.push(IpAddr::V4(Ipv4Addr::from(b)));
                    }
                }
                CTA_IP_V6_SRC | CTA_IP_V6_DST => {
                    if let Ok(b) = <[u8; 16]>::try_from(ip) {
                        out.push(IpAddr::V6(Ipv6Addr::from(b)));
                    }
                }
                _ => {}
            }
        }
    }
}

fn parse_tuple(tuple: &[u8]) -> Option<ConnTuple> {
    let mut src = None;
    let mut dst = None;
    let mut protocol = 0u8;
    let mut src_port = 0u16;
    let mut dst_port = 0u16;

    for (kind, value, _) in attrs(tuple) {
        match kind {
            CTA_TUPLE_IP => {
                for (ip_kind, ip, _) in attrs(value) {
                    match ip_kind {
                        CTA_IP_V4_SRC => {
                            if let Ok(b) = <[u8; 4]>::try_from(ip) {
                                src = Some(IpAddr::V4(Ipv4Addr::from(b)));
                            }
                        }
                        CTA_IP_V4_DST => {
                            if let Ok(b) = <[u8; 4]>::try_from(ip) {
                                dst = Some(IpAddr::V4(Ipv4Addr::from(b)));
                            }
                        }
                        CTA_IP_V6_SRC => {
                            if let Ok(b) = <[u8; 16]>::try_from(ip) {
                                src = Some(IpAddr::V6(Ipv6Addr::from(b)));
                            }
                        }
                        CTA_IP_V6_DST => {
                            if let Ok(b) = <[u8; 16]>::try_from(ip) {
                                dst = Some(IpAddr::V6(Ipv6Addr::from(b)));
                            }
                        }
                        _ => {}
                    }
                }
            }
            CTA_TUPLE_PROTO => {
                for (pk, pv, _) in attrs(value) {
                    match pk {
                        CTA_PROTO_NUM if !pv.is_empty() => protocol = pv[0],
                        CTA_PROTO_SRC_PORT => {
                            if let Ok(b) = <[u8; 2]>::try_from(pv) {
                                src_port = u16::from_be_bytes(b);
                            }
                        }
                        CTA_PROTO_DST_PORT => {
                            if let Ok(b) = <[u8; 2]>::try_from(pv) {
                                dst_port = u16::from_be_bytes(b);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    Some(ConnTuple {
        src: src?,
        dst: dst?,
        protocol,
        src_port,
        dst_port,
    })
}

fn parse_counter_pair(counter_attr: &[u8]) -> (u64, u64) {
    let mut packets = 0u64;
    let mut bytes = 0u64;
    for (kind, value, _) in attrs(counter_attr) {
        match kind {
            CTA_COUNTERS_PACKETS => {
                if let Ok(b) = <[u8; 8]>::try_from(value) {
                    packets = u64::from_be_bytes(b);
                }
            }
            CTA_COUNTERS_BYTES => {
                if let Ok(b) = <[u8; 8]>::try_from(value) {
                    bytes = u64::from_be_bytes(b);
                }
            }
            _ => {}
        }
    }
    (packets, bytes)
}

fn parse_counter_entry(payload: &[u8]) -> Option<CounterEntry> {
    let body = payload.get(4..)?;
    let mut orig = None;
    let mut reply = None;
    let mut mark = 0u32;
    let mut orig_packets = 0u64;
    let mut reply_packets = 0u64;
    let mut orig_bytes = 0u64;
    let mut reply_bytes = 0u64;

    for (kind, value, _) in attrs(body) {
        match kind {
            CTA_TUPLE_ORIG => orig = parse_tuple(value),
            CTA_TUPLE_REPLY => reply = parse_tuple(value),
            CTA_MARK => {
                if let Ok(b) = <[u8; 4]>::try_from(value) {
                    mark = u32::from_be_bytes(b);
                }
            }
            CTA_COUNTERS_ORIG => {
                let (p, b) = parse_counter_pair(value);
                orig_packets = p;
                orig_bytes = b;
            }
            CTA_COUNTERS_REPLY => {
                let (p, b) = parse_counter_pair(value);
                reply_packets = p;
                reply_bytes = b;
            }
            _ => {}
        }
    }

    Some(CounterEntry {
        orig: orig?,
        reply,
        mark,
        orig_packets,
        reply_packets,
        orig_bytes,
        reply_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(kind: u16, children: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        put_attr(&mut out, kind | NLA_F_NESTED, children);
        out
    }

    fn tuple(kind: u16, src: [u8; 4], dst: [u8; 4]) -> Vec<u8> {
        let mut ip = Vec::new();
        put_attr(&mut ip, CTA_IP_V4_SRC, &src);
        put_attr(&mut ip, CTA_IP_V4_DST, &dst);
        let ip = nested(CTA_TUPLE_IP, &ip);
        nested(kind, &ip)
    }

    fn entry_payload(src: [u8; 4], dst: [u8; 4], mark: u32) -> Vec<u8> {
        let mut p = vec![2, 0, 0, 0];
        p.extend(tuple(CTA_TUPLE_ORIG, src, dst));
        p.extend(tuple(CTA_TUPLE_REPLY, dst, src));
        put_attr(&mut p, CTA_MARK, &mark.to_be_bytes());
        p
    }

    #[test]
    fn parses_dump_entries_and_loopback() {
        let e = parse_entry(&entry_payload([10, 0, 0, 2], [1, 1, 1, 1], 1710)).unwrap();
        assert_eq!(e.mark, 1710);
        assert_eq!(e.addrs.len(), 4);
        assert!(!e.is_loopback());
        // Echoed tuple is nested CTA_TUPLE_ORIG.
        assert_eq!(
            u16::from_ne_bytes([e.orig_tuple[2], e.orig_tuple[3]]),
            CTA_TUPLE_ORIG | NLA_F_NESTED
        );

        let lo = parse_entry(&entry_payload([127, 0, 0, 1], [127, 0, 0, 1], 0)).unwrap();
        assert!(lo.is_loopback());
    }

    #[test]
    fn builds_tuple_attribute() {
        let tuple = ConnTuple {
            src: "10.0.0.2".parse().unwrap(),
            dst: "1.1.1.1".parse().unwrap(),
            protocol: 6,
            src_port: 40000,
            dst_port: 443,
        };
        assert_eq!(tuple.family(), Family::V4);
        let attr = tuple.attr();
        let outer = attrs(&attr);
        assert_eq!(outer.len(), 1);
        assert_eq!(outer[0].0, CTA_TUPLE_ORIG);
        let children = attrs(outer[0].1);
        assert_eq!(children[0].0, CTA_TUPLE_IP);
        assert_eq!(children[1].0, CTA_TUPLE_PROTO);
        let proto = attrs(children[1].1);
        assert_eq!(proto[0].1, &[6]);
        assert_eq!(proto[1].1, &40000u16.to_be_bytes());
        assert_eq!(proto[2].1, &443u16.to_be_bytes());

        let icmp = ConnTuple {
            protocol: 1,
            ..tuple
        };
        let attr = icmp.attr();
        let inner = attrs(attrs(&attr)[0].1);
        assert_eq!(attrs(inner[1].1).len(), 1);
    }

    #[test]
    fn builds_dump_request_with_mark_filter() {
        let mut ct = Conntrack {
            fd: rustix::fs::open(
                "/dev/null",
                rustix::fs::OFlags::RDONLY,
                rustix::fs::Mode::empty(),
            )
            .unwrap(),
            seq: 0,
            rx_buf: Vec::new(),
        };
        let mut a = Vec::new();
        put_attr(&mut a, CTA_MARK, &1710u32.to_be_bytes());
        let m = ct.message(
            IPCTNL_MSG_CT_GET,
            NLM_F_REQUEST | NLM_F_DUMP,
            Family::V6,
            &a,
        );
        assert_eq!(
            u32::from_ne_bytes(m[0..4].try_into().unwrap()) as usize,
            m.len()
        );
        assert_eq!(u16::from_ne_bytes([m[4], m[5]]), 0x0101);
        assert_eq!(m[16], 10);
        assert_eq!(&m[24..28], &1710u32.to_be_bytes());
    }

    #[test]
    fn netlink_errors_map_to_io_errors() {
        assert!(check_error(&0i32.to_ne_bytes()).is_ok());
        let err = check_error(&(-2i32).to_ne_bytes()).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(2));
        assert!(check_error(&[1]).is_err());
        assert!(messages(&[1, 2, 3]).is_empty());
        let mut m = vec![0u8; 20];
        m[0..4].copy_from_slice(&20u32.to_ne_bytes());
        m[4..6].copy_from_slice(&NLMSG_ERROR.to_ne_bytes());
        m[8..12].copy_from_slice(&42u32.to_ne_bytes());
        assert_eq!(messages(&m), vec![(NLMSG_ERROR, 42, &m[16..])]);
    }

    #[test]
    fn parses_conntrack_byte_counters() {
        let mut orig_ip = Vec::new();
        put_attr(&mut orig_ip, CTA_IP_V4_SRC, &[10, 0, 0, 2]);
        put_attr(&mut orig_ip, CTA_IP_V4_DST, &[1, 1, 1, 1]);
        let mut orig_proto = Vec::new();
        put_attr(&mut orig_proto, CTA_PROTO_NUM, &[6]);
        put_attr(&mut orig_proto, CTA_PROTO_SRC_PORT, &45000u16.to_be_bytes());
        put_attr(&mut orig_proto, CTA_PROTO_DST_PORT, &443u16.to_be_bytes());
        let mut orig_body = nested(CTA_TUPLE_IP, &orig_ip);
        orig_body.extend(nested(CTA_TUPLE_PROTO, &orig_proto));

        let mut reply_ip = Vec::new();
        put_attr(&mut reply_ip, CTA_IP_V4_SRC, &[1, 1, 1, 1]);
        put_attr(&mut reply_ip, CTA_IP_V4_DST, &[10, 0, 0, 2]);
        let mut reply_proto = Vec::new();
        put_attr(&mut reply_proto, CTA_PROTO_NUM, &[6]);
        put_attr(&mut reply_proto, CTA_PROTO_SRC_PORT, &443u16.to_be_bytes());
        put_attr(&mut reply_proto, CTA_PROTO_DST_PORT, &45000u16.to_be_bytes());
        let mut reply_body = nested(CTA_TUPLE_IP, &reply_ip);
        reply_body.extend(nested(CTA_TUPLE_PROTO, &reply_proto));

        let mut c_orig = Vec::new();
        put_attr(&mut c_orig, CTA_COUNTERS_BYTES, &12345u64.to_be_bytes());
        let mut c_reply = Vec::new();
        put_attr(&mut c_reply, CTA_COUNTERS_BYTES, &67890u64.to_be_bytes());

        let mut p = vec![2, 0, 0, 0];
        p.extend(nested(CTA_TUPLE_ORIG, &orig_body));
        p.extend(nested(CTA_TUPLE_REPLY, &reply_body));
        p.extend(nested(CTA_COUNTERS_ORIG, &c_orig));
        p.extend(nested(CTA_COUNTERS_REPLY, &c_reply));

        let entry = parse_counter_entry(&p).unwrap();
        assert_eq!(entry.orig.src, "10.0.0.2".parse::<IpAddr>().unwrap());
        assert_eq!(entry.orig.dst, "1.1.1.1".parse::<IpAddr>().unwrap());
        assert_eq!(entry.orig.protocol, 6);
        assert_eq!(entry.orig.src_port, 45000);
        assert_eq!(entry.orig.dst_port, 443);
        assert_eq!(entry.orig_bytes, 12345);
        assert_eq!(entry.reply_bytes, 67890);
    }

    #[test]
    fn conn_tuple_family_detects_ipv6_in_src_or_dst() {
        let tuple = ConnTuple {
            src: "2001:db8::1".parse().unwrap(),
            dst: "1.1.1.1".parse().unwrap(),
            protocol: 6,
            src_port: 1234,
            dst_port: 443,
        };
        assert_eq!(tuple.family(), Family::V6);
    }

    #[test]
    fn zapret_routing_marks_include_zapret_and_accept_without_tunnels() {
        assert!(ZAPRET_ROUTING_MARKS.contains(&Mark::AcceptAlways));
        for slot in 0..16 {
            assert!(ZAPRET_ROUTING_MARKS.contains(&Mark::from_zapret_slot(slot)));
        }
        assert!(!ZAPRET_ROUTING_MARKS.contains(&Mark::RerouteSpn));
        assert!(!ZAPRET_ROUTING_MARKS.contains(&Mark::RerouteSplitTun));
    }

    #[test]
    #[ignore = "needs CAP_NET_ADMIN"]
    fn live_query_marked() {
        let mut ct = Conntrack::open().unwrap();
        let entries = ct.query_mark(Family::V4, 0).unwrap();
        assert!(entries.iter().all(|e| e.mark == 0));
    }
}
