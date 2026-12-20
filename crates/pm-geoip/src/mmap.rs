//! Read-only memory-mapped backing source for MaxMind MMDB files.
//!
//! Keeps large GeoIP databases (50+ MB each for IPv4/IPv6) out of anonymous
//! process heap so the OS kernel manages demand-paged clean file pages.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Arc;

/// Backing storage for a `maxminddb::Reader`.
pub enum MmdbSource {
    Owned(Vec<u8>),
    Mmap(Arc<MappedFile>),
}

impl MmdbSource {
    /// Opens `path` as a read-only memory mapping when supported by the OS,
    /// falling back to `std::fs::read` on other targets. Empty files return
    /// an empty owned buffer so `mmap` is never invoked with length zero.
    pub fn open_file(path: &Path) -> io::Result<MmdbSource> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        if len == 0 {
            return Ok(MmdbSource::Owned(Vec::new()));
        }
        #[cfg(any(unix, windows))]
        {
            let len_usize = usize::try_from(len)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "mmdb file too large for address space"))?;
            Ok(MmdbSource::Mmap(Arc::new(MappedFile::map_read_only(file, len_usize)?)))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = file;
            Ok(MmdbSource::Owned(std::fs::read(path)?))
        }
    }

    /// Returns a cloned handle to the underlying memory mapping, if mmap-backed.
    pub fn mapped_file(&self) -> Option<Arc<MappedFile>> {
        match self {
            MmdbSource::Owned(_) => None,
            MmdbSource::Mmap(mapped) => Some(Arc::clone(mapped)),
        }
    }
}

impl AsRef<[u8]> for MmdbSource {
    fn as_ref(&self) -> &[u8] {
        match self {
            MmdbSource::Owned(bytes) => bytes.as_slice(),
            MmdbSource::Mmap(mapped) => mapped.as_slice(),
        }
    }
}

/// Read-only memory-mapped file region.
#[allow(unsafe_code)]
pub struct MappedFile {
    ptr: *const u8,
    len: usize,
    #[cfg(windows)]
    _file: File,
}

#[allow(unsafe_code)]
// SAFETY: The mapping is created read-only and never mutated or unmapped until Drop.
unsafe impl Send for MappedFile {}
#[allow(unsafe_code)]
// SAFETY: Concurrent reads of an immutable read-only mapping are safe.
unsafe impl Sync for MappedFile {}

impl MappedFile {
    #[cfg(unix)]
    fn map_read_only(file: File, len: usize) -> io::Result<MappedFile> {
        use std::os::unix::io::AsRawFd;
        #[allow(unsafe_code)]
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        #[allow(unsafe_code)]
        // Disable kernel readahead for random radix-tree lookups.
        unsafe {
            let _ = libc::madvise(ptr, len, libc::MADV_RANDOM);
        }
        Ok(MappedFile {
            ptr: ptr as *const u8,
            len,
        })
    }

    #[cfg(windows)]
    fn map_read_only(file: File, len: usize) -> io::Result<MappedFile> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, PAGE_READONLY,
        };

        let raw_handle = file.as_raw_handle() as HANDLE;
        #[allow(unsafe_code)]
        let mapping = unsafe {
            CreateFileMappingW(raw_handle, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null())
        };
        if mapping == 0 {
            return Err(io::Error::last_os_error());
        }
        #[allow(unsafe_code)]
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
        #[allow(unsafe_code)]
        unsafe {
            CloseHandle(mapping);
        }
        if view.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(MappedFile {
            ptr: view.Value as *const u8,
            len,
            _file: file,
        })
    }

    #[cfg(not(any(unix, windows)))]
    fn map_read_only(_file: File, _len: usize) -> io::Result<MappedFile> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "mmap not supported on this platform",
        ))
    }

    pub fn as_slice(&self) -> &[u8] {
        #[allow(unsafe_code)]
        // SAFETY: `ptr` points to a valid read-only mapping of length `len` for `self`'s lifetime.
        unsafe {
            std::slice::from_raw_parts(self.ptr, self.len)
        }
    }

    /// Advises the OS to drop clean resident pages for this read-only mapping.
    pub fn advise_dontneed(&self) {
        #[cfg(unix)]
        if self.len > 0 {
            #[allow(unsafe_code)]
            // SAFETY: On read-only MAP_SHARED file mappings, MADV_DONTNEED unmaps clean PTEs safely.
            unsafe {
                let _ = libc::madvise(
                    self.ptr as *mut libc::c_void,
                    self.len,
                    libc::MADV_DONTNEED,
                );
            }
        }
    }
}

impl Drop for MappedFile {
    fn drop(&mut self) {
        #[cfg(unix)]
        #[allow(unsafe_code)]
        unsafe {
            libc::munmap(self.ptr as *mut libc::c_void, self.len);
        }
        #[cfg(windows)]
        #[allow(unsafe_code)]
        unsafe {
            use windows_sys::Win32::System::Memory::{
                UnmapViewOfFile, MEMORY_MAPPED_VIEW_ADDRESS,
            };
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.ptr as *mut core::ffi::c_void,
            });
        }
    }
}
