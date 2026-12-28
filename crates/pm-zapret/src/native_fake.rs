//! Isolated low-level userspace fake-packet and socket-TTL primitives for
//! [`crate::native_dpi`].
//!
//! - Cross-platform IPv4/IPv6 TTL & hop-limit helpers (`IP_TTL` / `IPV6_UNICAST_HOPS`).
//! - Linux userspace TCP fake via `mmap` + `pipe2` + `vmsplice(SPLICE_F_GIFT)` +
//!   `sendfile` (and optional `TCP_MD5SIG`): sends a fake prefix with low TTL or
//!   MD5SIG so DPI inspects and drops it before the server, then overwrites the
//!   shared page with the real prefix so kernel TCP retransmission delivers the
//!   genuine ClientHello.
//! - Windows userspace TCP fake via `TransmitFile` over a temporary file: sends
//!   the fake prefix with low TTL, restores TTL, and overwrites the file with the
//!   real prefix for retransmission.

#![allow(unsafe_code)]

use std::io;
#[cfg(target_os = "linux")]
use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

/// Reads the current IPv4 TTL or IPv6 unicast hop limit from a socket.
pub fn get_socket_ttl(sock: &socket2::SockRef<'_>, is_v6: bool, default: u32) -> u32 {
    if is_v6 {
        sock.unicast_hops_v6().unwrap_or(default)
    } else {
        sock.ttl_v4().unwrap_or(default)
    }
}

/// Sets IPv4 `IP_TTL` or IPv6 `IPV6_UNICAST_HOPS` on a TCP or UDP socket.
pub fn set_socket_ttl(sock: &socket2::SockRef<'_>, is_v6: bool, ttl: u32) -> io::Result<()> {
    if is_v6 {
        sock.set_unicast_hops_v6(ttl)
    } else {
        sock.set_ttl_v4(ttl)
    }
}

/// Sends `fake_prefix` as a decoy with low TTL (and/or `TCP_MD5SIG` on Linux)
/// while ensuring the remote server ultimately receives `real_prefix` via TCP
/// retransmission. Falls back to simple low-TTL disorder if the OS syscall is
/// unavailable.
pub async fn send_fake_prefix(
    upstream: &mut TcpStream,
    real_prefix: &[u8],
    fake_source: &[u8],
    fake_ttl: Option<u32>,
    md5sig: bool,
    orig_ttl: u32,
    is_v6: bool,
) -> io::Result<()> {
    if real_prefix.is_empty() {
        return Ok(());
    }
    let len = real_prefix.len();
    let mut fake_buf = Vec::with_capacity(len);
    if fake_source.len() >= len {
        fake_buf.extend_from_slice(&fake_source[..len]);
    } else {
        fake_buf.extend_from_slice(fake_source);
        fake_buf.resize(len, 0x00);
    }

    #[cfg(target_os = "linux")]
    {
        upstream.writable().await?;
        if linux_send_fake_vmsplice(
            upstream,
            real_prefix,
            &fake_buf,
            fake_ttl,
            md5sig,
            orig_ttl,
            is_v6,
        )
        .is_ok()
        {
            return Ok(());
        }
    }

    #[cfg(windows)]
    {
        let _ = md5sig;
        upstream.writable().await?;
        if windows_send_fake_transmitfile(
            upstream,
            real_prefix,
            &fake_buf,
            fake_ttl,
            orig_ttl,
            is_v6,
        )
        .is_ok()
        {
            return Ok(());
        }
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = (&fake_buf, md5sig);

    // Portable fallback: low-TTL real-prefix disorder.
    if let Some(ttl) = fake_ttl {
        let _ = set_socket_ttl(&socket2::SockRef::from(&*upstream), is_v6, ttl);
    }
    upstream.write_all(real_prefix).await?;
    upstream.flush().await?;
    if fake_ttl.is_some() {
        let _ = set_socket_ttl(&socket2::SockRef::from(&*upstream), is_v6, orig_ttl);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
struct MmapGuard {
    ptr: *mut libc::c_void,
    len: usize,
}

#[cfg(target_os = "linux")]
impl Drop for MmapGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.ptr != libc::MAP_FAILED {
            unsafe {
                libc::munmap(self.ptr, self.len);
            }
        }
    }
}

#[cfg(target_os = "linux")]
struct FdGuard(libc::c_int);

#[cfg(target_os = "linux")]
impl Drop for FdGuard {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn set_tcp_md5sig(fd: libc::c_int, peer: SocketAddr, enable: bool) -> io::Result<()> {
    // Linux kernel `struct tcp_md5sig` layout (uapi/linux/tcp.h).
    #[repr(C)]
    struct TcpMd5Sig {
        tcpm_addr: libc::sockaddr_storage,
        tcpm_flags: u8,
        tcpm_prefixlen: u8,
        tcpm_keylen: u16,
        tcpm_ifindex: libc::c_int,
        tcpm_key: [u8; 80],
    }

    const TCP_MD5SIG_OPT: libc::c_int = 14;
    let mut sig: TcpMd5Sig = unsafe { std::mem::zeroed() };
    let sa = socket2::SockAddr::from(peer);
    let sa_len = sa.len() as usize;
    if sa_len > std::mem::size_of::<libc::sockaddr_storage>() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "sockaddr too large"));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(
            sa.as_ptr().cast::<u8>(),
            (&mut sig.tcpm_addr as *mut libc::sockaddr_storage).cast::<u8>(),
            sa_len,
        );
    }
    if enable {
        let key = b"pmfake";
        sig.tcpm_keylen = key.len() as u16;
        sig.tcpm_key[..key.len()].copy_from_slice(key);
    } else {
        sig.tcpm_keylen = 0;
    }

    let rc = unsafe {
        libc::setsockopt(
            fd,
            libc::IPPROTO_TCP,
            TCP_MD5SIG_OPT,
            (&sig as *const TcpMd5Sig).cast::<libc::c_void>(),
            std::mem::size_of::<TcpMd5Sig>() as libc::socklen_t,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn linux_send_fake_vmsplice(
    upstream: &TcpStream,
    real_prefix: &[u8],
    fake_buf: &[u8],
    fake_ttl: Option<u32>,
    md5sig: bool,
    orig_ttl: u32,
    is_v6: bool,
) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let len = real_prefix.len();
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as usize;
    let map_len = len.div_ceil(page_size) * page_size;
    if map_len == 0 || map_len > 65_536 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid fake size"));
    }

    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            map_len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if ptr == libc::MAP_FAILED || ptr.is_null() {
        return Err(io::Error::last_os_error());
    }
    let _map = MmapGuard { ptr, len: map_len };

    unsafe {
        std::ptr::copy_nonoverlapping(fake_buf.as_ptr(), ptr.cast::<u8>(), len);
    }

    let mut fds = [-1 as libc::c_int; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let pipe_r = FdGuard(fds[0]);
    let pipe_w = FdGuard(fds[1]);

    let iov = libc::iovec {
        iov_base: ptr,
        iov_len: len,
    };
    let spliced = unsafe { libc::vmsplice(pipe_w.0, &iov, 1, libc::SPLICE_F_GIFT) };
    if spliced != len as isize {
        return Err(io::Error::last_os_error());
    }

    let sock_fd = upstream.as_raw_fd();
    let sock_ref = socket2::SockRef::from(upstream);
    let peer = upstream.peer_addr().ok();

    let mut md5_applied = false;
    if md5sig {
        if let Some(p) = peer {
            md5_applied = set_tcp_md5sig(sock_fd, p, true).is_ok();
        }
    }
    if let Some(ttl) = fake_ttl {
        let _ = set_socket_ttl(&sock_ref, is_v6, ttl);
    }

    let sent = unsafe { libc::sendfile(sock_fd, pipe_r.0, std::ptr::null_mut(), len) };

    // Always restore socket options immediately after sendfile queues the skb.
    if fake_ttl.is_some() {
        let _ = set_socket_ttl(&sock_ref, is_v6, orig_ttl);
    }
    if md5_applied {
        if let Some(p) = peer {
            let _ = set_tcp_md5sig(sock_fd, p, false);
        }
    }

    if sent != len as isize {
        return Err(io::Error::last_os_error());
    }

    // Brief pause so NIC/qdisc transmits the fake frame before we overwrite the
    // shared physical page with the real ClientHello for kernel retransmission.
    std::thread::sleep(Duration::from_millis(2));
    unsafe {
        std::ptr::copy_nonoverlapping(real_prefix.as_ptr(), ptr.cast::<u8>(), len);
    }
    Ok(())
}

#[cfg(windows)]
fn windows_send_fake_transmitfile(
    upstream: &TcpStream,
    real_prefix: &[u8],
    fake_buf: &[u8],
    fake_ttl: Option<u32>,
    orig_ttl: u32,
    is_v6: bool,
) -> io::Result<()> {
    use std::fs::OpenOptions;
    use std::io::{Seek, SeekFrom, Write};
    use std::os::windows::io::{AsRawHandle, AsRawSocket};
    use std::sync::atomic::{AtomicU64, Ordering};

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::Networking::WinSock::{TransmitFile, WSAGetLastError, SOCKET};
    use windows_sys::Win32::System::IO::{CancelIoEx, OVERLAPPED};
    use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = std::env::temp_dir().join(format!(
        "pm-ndpi-fake-{}-{seq}.bin",
        std::process::id()
    ));

    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .read(true)
        .write(true)
        .open(&tmp_path)?;
    file.write_all(fake_buf)?;
    file.flush()?;
    file.seek(SeekFrom::Start(0))?;

    let sock_ref = socket2::SockRef::from(upstream);
    if let Some(ttl) = fake_ttl {
        let _ = set_socket_ttl(&sock_ref, is_v6, ttl);
    }

    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = event;

    let raw_sock = upstream.as_raw_socket() as SOCKET;
    let raw_handle = file.as_raw_handle() as HANDLE;
    let len_u32 = u32::try_from(real_prefix.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "prefix too large"))?;

    let ok = unsafe {
        TransmitFile(
            raw_sock,
            raw_handle,
            len_u32,
            len_u32,
            &mut ov,
            std::ptr::null(),
            0,
        )
    };
    let wsa_err = if ok == 0 {
        unsafe { WSAGetLastError() }
    } else {
        0
    };

    if ok != 0 || wsa_err == ERROR_IO_PENDING as i32 {
        // Let the fake packet go out with low TTL, then restore normal TTL and
        // overwrite the backing file with the real ClientHello bytes.
        std::thread::sleep(Duration::from_millis(2));
        if fake_ttl.is_some() {
            let _ = set_socket_ttl(&sock_ref, is_v6, orig_ttl);
        }
        let _ = file.seek(SeekFrom::Start(0));
        let _ = file.write_all(real_prefix);
        let _ = file.flush();
        if event != 0 {
            unsafe {
                if WaitForSingleObject(event, 200) != WAIT_OBJECT_0 {
                    // Cancel pending overlapped I/O before `ov` leaves the stack.
                    CancelIoEx(raw_sock as HANDLE, &ov);
                    WaitForSingleObject(event, 500);
                }
                CloseHandle(event);
            }
        }
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Ok(());
    }

    if fake_ttl.is_some() {
        let _ = set_socket_ttl(&sock_ref, is_v6, orig_ttl);
    }
    if event != 0 {
        unsafe {
            CloseHandle(event);
        }
    }
    drop(file);
    let _ = std::fs::remove_file(&tmp_path);
    Err(io::Error::from_raw_os_error(wsa_err))
}
