//! v2 command/info backend — port of
//! `service/firewall/interception/windowskext2` and
//! `windows_kext/kextinterface`.
//!
//! The driver exposes a byte stream: the host writes one-byte commands (some
//! followed by a packed value) and reads back framed info messages of the form
//! `[type:u8][size:u32 LE][payload]`. The framing is parsed by the shared,
//! platform-independent [`crate::protocol::parse_info`].

#[cfg(windows)]
mod windows_impl {
    #![allow(unsafe_code)]

    use core::ffi::c_void;

    use crate::protocol::{
        parse_info, simple_command, update_v4_command, update_v6_command, verdict_command, Command,
        Info, KextVerdict, Version, IOCTL_VERSION, MAX_INFO_SIZE,
    };
    use crate::sys::{self, Handle, OverlappedEvent};
    use crate::{Error, Result};

    const ERROR_IO_PENDING: i32 = 997;
    const READ_TIMEOUT_MS: u32 = 2_000;
    const WRITE_TIMEOUT_MS: u32 = 30_000;
    /// Default read buffer size used by Go's `service.OpenFile(1024)`.
    pub(crate) const DEFAULT_READ_BUFFER: usize = 1024;

    #[derive(Debug)]
    struct ReadBuffer {
        buffer: Vec<u8>,
        pending: Vec<u8>,
    }

    /// Buffered, overlapped handle to the kernel driver device file.
    #[derive(Debug)]
    pub struct KextFile {
        handle: Handle,
        reader: std::sync::Mutex<ReadBuffer>,
        writer: std::sync::Mutex<()>,
    }

    impl KextFile {
        /// Wraps an already-opened device handle.
        pub(crate) fn new(handle: Handle, read_buffer_size: usize) -> Self {
            Self {
                handle,
                reader: std::sync::Mutex::new(ReadBuffer {
                    buffer: vec![0_u8; read_buffer_size.max(1)],
                    pending: Vec::new(),
                }),
                writer: std::sync::Mutex::new(()),
            }
        }

        /// Raw device handle, shared with the v1 backend when the driver is
        /// an old one (Go `GetKextHandle`).
        #[must_use]
        pub const fn handle(&self) -> Handle {
            self.handle
        }

        /// Closes the device handle (Go `KextFile.Close`).
        ///
        /// The handle is invalidated before returning — even when
        /// `CloseHandle` fails — so a second close cannot double-close it.
        pub fn close(&mut self) -> Result<()> {
            if sys::is_invalid(self.handle) {
                return Err(Error::KextNotReady);
            }
            let handle = self.handle;
            self.handle = sys::INVALID_HANDLE_VALUE;
            // SAFETY: `handle` was owned by this KextFile and is still open.
            sys::check(unsafe { sys::CloseHandle(handle) })
        }

        /// Cancels any pending overlapped I/O on the device handle so blocked
        /// reader/writer threads wake up cleanly during shutdown.
        pub fn cancel_io(&self) {
            if !sys::is_invalid(self.handle) {
                unsafe {
                    sys::CancelIoEx(self.handle, std::ptr::null_mut());
                }
            }
        }

        /// Reads exactly `out.len()` bytes, refilling from the driver as
        /// needed. Returns `Ok(false)` at a clean end of stream.
        fn read_exact(&self, out: &mut [u8]) -> Result<bool> {
            let mut state = self.reader.lock().unwrap_or_else(|e| e.into_inner());
            let mut filled = 0;
            let mut mid_frame_timeouts = 0u32;
            while filled < out.len() {
                if state.pending.is_empty() {
                    match self.refill(&mut state) {
                        Ok(true) => {
                            mid_frame_timeouts = 0;
                        }
                        Ok(false) => {
                            if filled == 0 {
                                return Ok(false);
                            }
                            return Err(Error::UnexpectedRead("truncated info frame".into()));
                        }
                        Err(Error::Io(ref e))
                            if e.kind() == std::io::ErrorKind::TimedOut && filled > 0 =>
                        {
                            mid_frame_timeouts += 1;
                            if mid_frame_timeouts >= 5 {
                                return Err(Error::Io(std::io::Error::new(
                                    std::io::ErrorKind::TimedOut,
                                    "windows kext read timed out mid-frame",
                                )));
                            }
                            continue;
                        }
                        Err(e) => return Err(e),
                    }
                }
                let available = state.pending.len().min(out.len() - filled);
                out[filled..filled + available].copy_from_slice(&state.pending[..available]);
                state.pending.drain(..available);
                filled += available;
            }
            Ok(true)
        }

        /// Reads the next chunk from the driver into `pending`.
        fn refill(&self, state: &mut ReadBuffer) -> Result<bool> {
            let mut ev = OverlappedEvent::new()?;
            let buffer_len = state.buffer.len() as u32;
            // SAFETY: the buffer is owned by self and stays alive for the
            // (possibly overlapped) read; `ev.overlapped` outlives the call/wait.
            let result = unsafe {
                sys::ReadFile(
                    self.handle,
                    state.buffer.as_mut_ptr().cast::<c_void>(),
                    buffer_len,
                    std::ptr::null_mut(),
                    &mut ev.overlapped,
                )
            };
            let mut pending = false;
            if result == 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_IO_PENDING) {
                    return Err(error.into());
                }
                pending = true;
            }

            if pending {
                let wait_res =
                    unsafe { sys::WaitForSingleObject(ev.overlapped.h_event, READ_TIMEOUT_MS) };
                if wait_res == sys::WAIT_TIMEOUT {
                    unsafe {
                        sys::CancelIoEx(self.handle, &mut ev.overlapped);
                    }
                    let mut transferred = 0_u32;
                    let res = unsafe {
                        sys::GetOverlappedResult(
                            self.handle,
                            &mut ev.overlapped,
                            &mut transferred,
                            1,
                        )
                    };
                    if res != 0 && transferred > 0 {
                        state
                            .pending
                            .extend_from_slice(&state.buffer[..transferred as usize]);
                        return Ok(true);
                    }
                    return Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "windows kext read timed out",
                    )));
                }
                if wait_res != sys::WAIT_OBJECT_0 {
                    let err = sys::last_error();
                    unsafe {
                        sys::CancelIoEx(self.handle, &mut ev.overlapped);
                    }
                    let mut cancelled_bytes = 0_u32;
                    unsafe {
                        sys::GetOverlappedResult(
                            self.handle,
                            &mut ev.overlapped,
                            &mut cancelled_bytes,
                            1,
                        );
                    }
                    return Err(err);
                }
            }

            let mut transferred = 0_u32;
            // SAFETY: `ev.overlapped` describes the read issued above.
            sys::check(unsafe {
                sys::GetOverlappedResult(self.handle, &mut ev.overlapped, &mut transferred, 1)
            })?;
            if transferred == 0 {
                return Ok(false);
            }
            state
                .pending
                .extend_from_slice(&state.buffer[..transferred as usize]);
            Ok(true)
        }

        /// Writes a whole command to the driver (Go `KextFile.Write`).
        fn write_all(&self, bytes: &[u8]) -> Result<()> {
            let _guard = self.writer.lock().map_err(|_| Error::KextNotReady)?;
            let mut ev = OverlappedEvent::new()?;
            // SAFETY: `bytes` is a live slice and `ev.overlapped` outlives the call/wait.
            let result = unsafe {
                sys::WriteFile(
                    self.handle,
                    bytes.as_ptr().cast::<c_void>(),
                    bytes.len() as u32,
                    std::ptr::null_mut(),
                    &mut ev.overlapped,
                )
            };
            let mut pending = false;
            if result == 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_IO_PENDING) {
                    return Err(error.into());
                }
                pending = true;
            }

            if pending {
                let wait_res =
                    unsafe { sys::WaitForSingleObject(ev.overlapped.h_event, WRITE_TIMEOUT_MS) };
                if wait_res != sys::WAIT_OBJECT_0 {
                    let wait_err = if wait_res == sys::WAIT_TIMEOUT {
                        Error::Io(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            "windows kext write timed out",
                        ))
                    } else {
                        sys::last_error()
                    };
                    unsafe {
                        sys::CancelIoEx(self.handle, &mut ev.overlapped);
                    }
                    let mut cancelled_bytes = 0_u32;
                    unsafe {
                        sys::GetOverlappedResult(
                            self.handle,
                            &mut ev.overlapped,
                            &mut cancelled_bytes,
                            1,
                        );
                    }
                    return Err(wait_err);
                }
            }

            let mut written = 0_u32;
            // SAFETY: `ev.overlapped` describes the write issued above.
            sys::check(unsafe {
                sys::GetOverlappedResult(self.handle, &mut ev.overlapped, &mut written, 1)
            })?;
            if written as usize != bytes.len() {
                return Err(Error::UnexpectedRead("short kext write".into()));
            }
            Ok(())
        }
    }

    impl Drop for KextFile {
        fn drop(&mut self) {
            if !sys::is_invalid(self.handle) {
                let handle = self.handle;
                self.handle = sys::INVALID_HANDLE_VALUE;
                // SAFETY: `handle` is still owned by this KextFile and not yet closed.
                unsafe {
                    sys::CloseHandle(handle);
                }
            }
        }
    }

    /// Reads the driver version via `IOCTL_VERSION` (Go `ReadVersion`).
    pub fn read_version(file: &KextFile) -> Result<Version> {
        let mut data = [0_u8; 4];
        let mut ev = OverlappedEvent::new()?;
        // SAFETY: `data` is a live 4-byte buffer; `ev.overlapped` is a local.
        let result = unsafe {
            sys::DeviceIoControl(
                file.handle(),
                IOCTL_VERSION,
                std::ptr::null_mut(),
                0,
                data.as_mut_ptr().cast::<c_void>(),
                data.len() as u32,
                std::ptr::null_mut(),
                &mut ev.overlapped,
            )
        };
        if result == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING) {
                return Err(error.into());
            }
            let mut transferred = 0_u32;
            // SAFETY: `ev.overlapped` describes the ioctl issued above and
            // `file.handle()` is the same overlapped device handle.
            sys::check(unsafe {
                sys::GetOverlappedResult(file.handle(), &mut ev.overlapped, &mut transferred, 1)
            })?;
        }
        Ok(Version::from_bytes(data))
    }

    /// Sends a command with no payload.
    pub fn send_simple(file: &KextFile, command: Command) -> Result<()> {
        file.write_all(&simple_command(command))
    }

    /// Sends a `Verdict` command.
    pub fn send_verdict(file: &KextFile, id: u64, verdict: KextVerdict) -> Result<()> {
        file.write_all(&verdict_command(id, verdict))
    }

    /// Sends an `UpdateV4` command.
    #[allow(clippy::too_many_arguments)]
    pub fn send_update_v4(
        file: &KextFile,
        protocol: u8,
        local_ip: [u8; 4],
        local_port: u16,
        remote_ip: [u8; 4],
        remote_port: u16,
        verdict: KextVerdict,
    ) -> Result<()> {
        file.write_all(&update_v4_command(
            protocol,
            local_ip,
            local_port,
            remote_ip,
            remote_port,
            verdict,
        ))
    }

    /// Sends an `UpdateV6` command.
    #[allow(clippy::too_many_arguments)]
    pub fn send_update_v6(
        file: &KextFile,
        protocol: u8,
        local_ip: [u8; 16],
        local_port: u16,
        remote_ip: [u8; 16],
        remote_port: u16,
        verdict: KextVerdict,
    ) -> Result<()> {
        file.write_all(&update_v6_command(
            protocol,
            local_ip,
            local_port,
            remote_ip,
            remote_port,
            verdict,
        ))
    }

    /// Receives the next info frame (Go `RecvInfo`).
    pub fn recv_info(file: &KextFile) -> Result<Option<Info>> {
        let mut header = [0_u8; 5];
        if !file.read_exact(&mut header)? {
            return Ok(None);
        }
        let size = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
        // Validate before allocating: a corrupt size field must not make us
        // reserve gigabytes (the same guard `parse_info` applies).
        if size > MAX_INFO_SIZE {
            return Err(Error::UnexpectedInfoSize);
        }
        let mut frame = Vec::with_capacity(5 + size);
        frame.extend_from_slice(&header);
        let mut payload = vec![0_u8; size];
        if !file.read_exact(&mut payload)? {
            return Err(Error::UnexpectedRead("truncated info frame payload".into()));
        }
        frame.extend_from_slice(&payload);
        let (info, _consumed) = parse_info(&frame)?;
        Ok(Some(info))
    }
}

#[cfg(windows)]
pub(crate) use windows_impl::{
    read_version, recv_info, send_simple, send_update_v4, send_update_v6, send_verdict, KextFile,
    DEFAULT_READ_BUFFER,
};
