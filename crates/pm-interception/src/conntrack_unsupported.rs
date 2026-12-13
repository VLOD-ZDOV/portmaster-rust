//! Inert conntrack fallback for non-Linux platforms.
//!
//! Connection tracking verdict reset is a netlink feature of the Linux kernel
//! (Go `nfq.DeleteMarkedConnection`). Windows exposes an equivalent only
//! through the kernel extension, which is not part of this port. This module
//! keeps the Linux API surface available so that the firewall compiles, but
//! every operation that needs a kernel socket returns an error. Nothing here
//! touches the network.

use std::io;
use std::net::IpAddr;

use crate::marks::Mark;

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

/// One conntrack entry as needed for deletion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub addrs: Vec<IpAddr>,
    pub mark: u32,
}

impl Entry {
    /// Whether any address of the entry is loopback.
    pub fn is_loopback(&self) -> bool {
        self.addrs.iter().any(IpAddr::is_loopback)
    }
}

/// The original tuple of a connection.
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
        if self.dst.is_ipv6() {
            Family::V6
        } else {
            Family::V4
        }
    }
}

/// Stand-in for a ctnetlink socket.
#[derive(Debug, Default, Clone, Copy)]
pub struct Conntrack;

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "conntrack verdict reset is only available on Linux",
    )
}

impl Conntrack {
    /// Never succeeds off Linux: there is no ctnetlink socket to open.
    pub fn open() -> io::Result<Conntrack> {
        Err(unsupported())
    }

    pub fn query_mark(&mut self, _family: Family, _mark: u32) -> io::Result<Vec<Entry>> {
        Err(unsupported())
    }

    pub fn delete_tuple(&mut self, _tuple: &ConnTuple) -> io::Result<()> {
        Err(unsupported())
    }

    pub fn delete(&mut self, _family: Family, _entry: &Entry) -> io::Result<()> {
        Err(unsupported())
    }

    pub fn delete_marks(&mut self, _family: Family, _marks: &[Mark]) -> (usize, Option<io::Error>) {
        (0, Some(unsupported()))
    }

    pub fn delete_marked(&mut self, _family: Family) -> (usize, Option<io::Error>) {
        (0, Some(unsupported()))
    }

    pub fn delete_zapret_marked(&mut self, _family: Family) -> (usize, Option<io::Error>) {
        (0, Some(unsupported()))
    }

    pub fn delete_unmarked(&mut self, _family: Family) -> (usize, Option<io::Error>) {
        (0, Some(unsupported()))
    }
}
