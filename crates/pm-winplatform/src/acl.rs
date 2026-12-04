//! Windows ACL locking for Portmaster data directories.
//!
//! Opens the target directory directly by handle with
//! `FILE_FLAG_OPEN_REPARSE_POINT`, rejects symlinks/junctions, and applies a
//! protected DACL via `SetSecurityInfo` on the open handle so there is no path
//! re-open TOCTOU.

use std::io;
use std::path::Path;

/// Locks `path` on Windows using a protected DACL:
/// - `SYSTEM` (`S-1-5-18`) and `Administrators` (`S-1-5-32-544`) get full control.
/// - When `admin_only` is `false`, `Users` (`S-1-5-32-545`) get read + execute.
/// - When `admin_only` is `true`, `Users` are omitted.
///
/// On non-Windows platforms this is a no-op returning `Ok(())`.
pub fn lock_directory(path: &Path, admin_only: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        win::lock_directory(path, admin_only)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, admin_only);
        Ok(())
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod win {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        CloseHandle, LocalFree, ERROR_SUCCESS, GENERIC_ALL, HANDLE, HLOCAL,
        INVALID_HANDLE_VALUE, PSID,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSidToSidW, SetEntriesInAclW, SetSecurityInfo, EXPLICIT_ACCESS_W,
        GRANT_ACCESS, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, TRUSTEE_IS_SID,
        TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::{
        ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE,
        PROTECTED_DACL_SECURITY_INFORMATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, READ_CONTROL,
        WRITE_DAC,
    };

    const SID_SYSTEM: &str = "S-1-5-18";
    const SID_ADMINS: &str = "S-1-5-32-544";
    const SID_USERS: &str = "S-1-5-32-545";

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && self.0 != 0 {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct LocalAllocGuard(HLOCAL);
    impl Drop for LocalAllocGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
            }
        }
    }

    fn to_wide_nul(s: &OsStr) -> io::Result<Vec<u16>> {
        let wide: Vec<u16> = s.encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path contains interior NUL byte",
            ));
        }
        let mut out = wide;
        out.push(0);
        Ok(out)
    }

    fn parse_sid(s: &str) -> io::Result<LocalAllocGuard> {
        let wide = to_wide_nul(OsStr::new(s))?;
        let mut sid: PSID = null_mut();
        let ok = unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) };
        if ok == 0 || sid.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(LocalAllocGuard(sid as HLOCAL))
    }

    fn explicit_access(sid: PSID, permissions: u32) -> EXPLICIT_ACCESS_W {
        EXPLICIT_ACCESS_W {
            grfAccessPermissions: permissions,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
                ptstrName: sid as *mut u16,
            },
        }
    }

    pub(super) fn lock_directory(path: &Path, admin_only: bool) -> io::Result<()> {
        let wide_path = to_wide_nul(path.as_os_str())?;
        let handle = unsafe {
            CreateFileW(
                wide_path.as_ptr(),
                READ_CONTROL | WRITE_DAC,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                0,
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let _handle_guard = HandleGuard(handle);

        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "refusing to lock reparse point / symlink directory",
            ));
        }
        if (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "target is not a directory",
            ));
        }

        let sys_sid = parse_sid(SID_SYSTEM)?;
        let adm_sid = parse_sid(SID_ADMINS)?;
        let users_sid = if admin_only {
            None
        } else {
            Some(parse_sid(SID_USERS)?)
        };

        let mut entries = vec![
            explicit_access(sys_sid.0 as PSID, GENERIC_ALL),
            explicit_access(adm_sid.0 as PSID, GENERIC_ALL),
        ];
        if let Some(ref usr) = users_sid {
            entries.push(explicit_access(
                usr.0 as PSID,
                FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
            ));
        }

        let mut new_acl: *mut ACL = null_mut();
        let status = unsafe {
            SetEntriesInAclW(
                entries.len() as u32,
                entries.as_ptr(),
                null(),
                &mut new_acl,
            )
        };
        if status != ERROR_SUCCESS || new_acl.is_null() {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let _acl_guard = LocalAllocGuard(new_acl as HLOCAL);

        let sec_status = unsafe {
            SetSecurityInfo(
                handle,
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                new_acl,
                null_mut(),
            )
        };
        if sec_status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(sec_status as i32));
        }
        Ok(())
    }
}
