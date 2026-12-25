//! Fast O(1) exact TCP socket lookup via Linux `NETLINK_SOCK_DIAG`.
//!
//! Avoids full `/proc/net/tcp` table dumps and the 10ms table-update sleep on
//! every new connection by querying the kernel's `inet_hashinfo` directly for
//! the exact 4-tuple `(local_ip, local_port, remote_ip, remote_port)`.

use std::io;
use std::net::{IpAddr, Ipv6Addr};
use std::os::fd::OwnedFd;
use std::time::Duration;

use rustix::net::{
    bind, netlink::SocketAddrNetlink, recv, sendto, socket, AddressFamily, RecvFlags, SendFlags,
    SocketType,
};

const SOCK_DIAG_BY_FAMILY: u16 = 20;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const NLM_F_REQUEST: u16 = 1;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;
const IPPROTO_TCP: u8 = 6;
const TCP_LISTEN: u8 = 10;
const INET_DIAG_MSG_LEN: usize = 72;

/// Exact socket metadata returned by `SOCK_DIAG_BY_FAMILY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExactTcpSocket {
    pub uid: i32,
    pub inode: i64,
    pub listening: bool,
}

/// Persistent `NETLINK_SOCK_DIAG` socket for O(1) exact socket queries.
pub(crate) struct SockDiagLookup {
    fd: OwnedFd,
    seq: u32,
    rx_buf: Vec<u8>,
}

impl SockDiagLookup {
    pub fn open() -> io::Result<Self> {
        let fd = socket(
            AddressFamily::NETLINK,
            SocketType::RAW,
            Some(rustix::net::netlink::SOCK_DIAG),
        )?;
        bind(&fd, &SocketAddrNetlink::new(0, 0))?;
        let _ = rustix::net::sockopt::set_socket_timeout(
            &fd,
            rustix::net::sockopt::Timeout::Recv,
            Some(Duration::from_millis(200)),
        );
        Ok(Self {
            fd,
            seq: 0,
            rx_buf: vec![0u8; 4096],
        })
    }

    /// Queries the kernel for a single TCP socket matching the exact 4-tuple.
    /// Returns `None` on `ENOENT` or any non-fatal lookup miss.
    pub fn lookup_tcp_exact(
        &mut self,
        local_ip: IpAddr,
        local_port: u16,
        remote_ip: IpAddr,
        remote_port: u16,
    ) -> Option<ExactTcpSocket> {
        let expected_seq = self.next_seq();
        let req = build_exact_tcp_request(expected_seq, local_ip, local_port, remote_ip, remote_port)?;
        sendto(
            &self.fd,
            &req,
            SendFlags::empty(),
            &SocketAddrNetlink::new(0, 0),
        )
        .ok()?;

        let (n, _) = recv(&self.fd, &mut self.rx_buf[..], RecvFlags::empty()).ok()?;
        if n < 16 {
            return None;
        }
        parse_exact_reply(&self.rx_buf[..n], expected_seq)
    }

    /// Queries IPv4 first, then optionally dual-stack IPv4-mapped IPv6 (`::ffff:a.b.c.d`).
    pub fn lookup_tcp_with_dual_stack(
        &mut self,
        local_ip: IpAddr,
        local_port: u16,
        remote_ip: IpAddr,
        remote_port: u16,
        dual_stack: bool,
    ) -> Option<ExactTcpSocket> {
        if let Some(hit) = self.lookup_tcp_exact(local_ip, local_port, remote_ip, remote_port) {
            return Some(hit);
        }
        if dual_stack {
            if let (IpAddr::V4(l4), IpAddr::V4(r4)) = (local_ip, remote_ip) {
                return self.lookup_tcp_exact(
                    IpAddr::V6(l4.to_ipv6_mapped()),
                    local_port,
                    IpAddr::V6(r4.to_ipv6_mapped()),
                    remote_port,
                );
            }
        }
        None
    }

    fn next_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        if self.seq == 0 {
            self.seq = 1;
        }
        self.seq
    }
}

fn build_exact_tcp_request(
    seq: u32,
    local_ip: IpAddr,
    local_port: u16,
    remote_ip: IpAddr,
    remote_port: u16,
) -> Option<[u8; 72]> {
    let mut msg = [0u8; 72];
    // nlmsghdr (16 bytes)
    msg[0..4].copy_from_slice(&(72u32).to_ne_bytes());
    msg[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    msg[6..8].copy_from_slice(&NLM_F_REQUEST.to_ne_bytes());
    msg[8..12].copy_from_slice(&seq.to_ne_bytes());

    // inet_diag_req_v2 (56 bytes)
    let req = &mut msg[16..];
    let family = match (local_ip, remote_ip) {
        (IpAddr::V4(l), IpAddr::V4(r)) => {
            req[12..16].copy_from_slice(&l.octets());
            req[28..32].copy_from_slice(&r.octets());
            AF_INET
        }
        (IpAddr::V6(l), IpAddr::V6(r)) => {
            req[12..28].copy_from_slice(&l.octets());
            req[28..44].copy_from_slice(&r.octets());
            AF_INET6
        }
        (IpAddr::V4(l), IpAddr::V6(r)) => {
            let l6: Ipv6Addr = l.to_ipv6_mapped();
            req[12..28].copy_from_slice(&l6.octets());
            req[28..44].copy_from_slice(&r.octets());
            AF_INET6
        }
        (IpAddr::V6(l), IpAddr::V4(r)) => {
            let r6: Ipv6Addr = r.to_ipv6_mapped();
            req[12..28].copy_from_slice(&l.octets());
            req[28..44].copy_from_slice(&r6.octets());
            AF_INET6
        }
    };

    req[0] = family;
    req[1] = IPPROTO_TCP;
    req[2] = 0; // no extensions needed — uid & inode are in base inet_diag_msg
    req[3] = 0;
    req[4..8].copy_from_slice(&u32::MAX.to_ne_bytes());
    req[8..10].copy_from_slice(&local_port.to_be_bytes());
    req[10..12].copy_from_slice(&remote_port.to_be_bytes());
    // idiag_if = 0 (any interface)
    // idiag_cookie = [INET_DIAG_NOCOOKIE, INET_DIAG_NOCOOKIE]
    req[48..52].copy_from_slice(&u32::MAX.to_ne_bytes());
    req[52..56].copy_from_slice(&u32::MAX.to_ne_bytes());
    Some(msg)
}

fn parse_exact_reply(buf: &[u8], expected_seq: u32) -> Option<ExactTcpSocket> {
    let mut off = 0usize;
    while off + 16 <= buf.len() {
        let len = u32::from_ne_bytes(buf[off..off + 4].try_into().ok()?) as usize;
        if len < 16 || off + len > buf.len() {
            break;
        }
        let kind = u16::from_ne_bytes(buf[off + 4..off + 6].try_into().ok()?);
        let seq = u32::from_ne_bytes(buf[off + 8..off + 12].try_into().ok()?);
        let payload = &buf[off + 16..off + len];
        let aligned = (len + 3) & !3;
        off += aligned.max(16);

        if seq != expected_seq {
            continue;
        }
        if kind == NLMSG_ERROR || kind == NLMSG_DONE {
            return None;
        }
        if kind == SOCK_DIAG_BY_FAMILY && payload.len() >= INET_DIAG_MSG_LEN {
            let state = payload[1];
            let uid = u32::from_ne_bytes(payload[64..68].try_into().ok()?) as i32;
            let inode = u32::from_ne_bytes(payload[68..72].try_into().ok()?) as i64;
            if inode > 0 {
                return Some(ExactTcpSocket {
                    uid,
                    inode,
                    listening: state == TCP_LISTEN,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::time::Instant;

    use crate::packet::{IpProtocol, PacketInfo};
    use crate::state::NetState;

    #[test]
    fn exact_sockdiag_lookup_resolves_burst_connections_sub_millisecond() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server_addr = listener.local_addr().unwrap();
        let accept_thread = std::thread::spawn(move || {
            let mut conns = Vec::new();
            for _ in 0..100 {
                if let Ok((s, _)) = listener.accept() {
                    conns.push(s);
                }
            }
            conns
        });

        let state = NetState::system();
        let my_pid = std::process::id() as i32;
        let mut latencies_us = Vec::with_capacity(100);
        let mut clients = Vec::with_capacity(100);

        for _ in 0..100 {
            let stream = TcpStream::connect(server_addr).unwrap();
            let local = stream.local_addr().unwrap();
            let mut pkt = PacketInfo::new(local.ip(), server_addr.ip(), IpProtocol::TCP, false);
            pkt.src_port = local.port();
            pkt.dst_port = server_addr.port();
            let t0 = Instant::now();
            let res = state.lookup(&pkt, false).expect("lookup must succeed");
            latencies_us.push(t0.elapsed().as_micros());
            assert_eq!(res.pid, my_pid);
            assert!(!res.inbound);
            clients.push(stream);
        }

        drop(clients);
        let _ = accept_thread.join();

        latencies_us.sort_unstable();
        let median = latencies_us[latencies_us.len() / 2];
        let p95 = latencies_us[(latencies_us.len() * 95) / 100];
        let min = latencies_us[0];
        eprintln!(
            "pm-netstate SOCK_DIAG+HotPID (100 new TCP conns): min={min}us median={median}us p95={p95}us"
        );
        // Previously 10,000 us (10 ms) due to MIN_DURATION_BETWEEN_TABLE_UPDATES!
        assert!(
            median < 2_000,
            "expected sub-2ms median lookup latency, got {median}us"
        );
    }
}
