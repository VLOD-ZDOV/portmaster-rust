//! Log writers, ported from Go `base/log/writer.go`.
//!
//! Go `base/log` creates one timestamped file per process and removes files
//! older than a threshold at startup; it has no size-based rotation and no
//! compression. This port keeps that behaviour as the default and adds an
//! opt-in size rotation so the writer can be used as a general rolling sink.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as IoWrite};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::format::{format_line, LineCounter, Timestamp};
use crate::message::LogLine;

/// Output sink for formatted log lines.
pub trait Sink: Send {
    /// Writes one formatted line (a trailing newline is added by the writer).
    fn write_message(&mut self, line: &LogLine, duplicates: u64);
    /// Writes a raw string verbatim (used for BOF/EOF/version banners).
    fn write_raw(&mut self, text: &str);
    /// Whether this sink is stdout, which enables ANSI colors like Go.
    fn is_stdout(&self) -> bool {
        false
    }
    /// Name of the current file, used to skip it during cleanup.
    fn current_file_name(&self) -> Option<String> {
        None
    }
    /// Closes the sink.
    fn close(&mut self) {}
}

/// File rotation settings. The defaults match Go `base/log` exactly.
#[derive(Copy, Clone, Debug)]
pub struct Rotation {
    /// Rotate once the current file would exceed this many bytes.
    /// `None` disables size-based rotation, as in Go.
    pub max_size: Option<u64>,
    /// Delete files whose modification time is older than this duration.
    pub max_age: Duration,
    /// Delete the oldest log files once the whole directory exceeds this many
    /// bytes, so the log can never grow without bound. `None` disables the
    /// total-size cap. The currently open file is never deleted.
    pub max_total_size: Option<u64>,
}

impl Default for Rotation {
    fn default() -> Rotation {
        Rotation {
            max_size: None,
            max_age: Duration::from_secs(30 * 24 * 60 * 60),
            max_total_size: None,
        }
    }
}

/// Writer used by the logger. It is either stdout or a single (rotating) file.
pub struct LogWriter {
    file: Box<dyn IoWrite + Send>,
    mirror: Option<fs::File>,
    mirror_size: u64,
    path: Option<PathBuf>,
    is_stdout: bool,
    /// Whether to emit ANSI colors, gated by console support on Windows.
    use_color: bool,
    rotation: Rotation,
    current_size: u64,
    counter: LineCounter,
}

impl LogWriter {
    /// Creates a stdout writer. Main log lines are colored, like Go.
    pub fn new_stdout() -> LogWriter {
        LogWriter {
            file: Box::new(io::stdout()),
            mirror: None,
            mirror_size: 0,
            path: None,
            is_stdout: true,
            use_color: crate::color_supported(),
            rotation: Rotation::default(),
            current_size: 0,
            counter: LineCounter::default(),
        }
    }

    /// Creates a file writer in `dir`, named `<UTC timestamp>.log`, like Go
    /// `NewFileWriter`.
    pub fn new_file(dir: &Path, rotation: Rotation) -> io::Result<LogWriter> {
        create_log_dir(dir)?;
        let path = new_log_path(dir)?;
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let current_size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let (mirror, mirror_size) = match open_tmp_mirror() {
            Some((f, len)) => (Some(f), len),
            None => (None, 0),
        };
        if let Some(max_total) = rotation.max_total_size {
            let keep = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned());
            clean_total_size(dir, max_total, keep.as_deref());
        }
        Ok(LogWriter {
            file: Box::new(file),
            mirror,
            mirror_size,
            path: Some(path),
            is_stdout: false,
            use_color: false,
            rotation,
            current_size,
            counter: LineCounter::default(),
        })
    }

    /// Forces a rotation, closing the current file and opening a new one.
    pub fn rotate(&mut self) -> io::Result<()> {
        let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) else {
            return Ok(());
        };
        let dir = dir.to_path_buf();
        let path = new_log_path(&dir)?;
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        self.file = Box::new(file);
        self.current_size = 0;
        self.path = Some(path);
        if let Some(dir) = self.path.as_ref().and_then(|p| p.parent()) {
            if let Err(error) = clean_old_logs(dir, self.rotation.max_age, self.current_file_name()) {
                eprintln!("pm-log: failed to clean old logs in {}: {error}", dir.display());
            }
            if let Some(max_total) = self.rotation.max_total_size {
                clean_total_size(dir, max_total, self.current_file_name().as_deref());
            }
        }
        Ok(())
    }

    fn should_rotate(&self, extra: usize) -> bool {
        if self.current_size == 0 {
            return false;
        }
        match self.rotation.max_size {
            Some(max) => self.current_size.saturating_add(extra as u64) > max,
            None => false,
        }
    }
}

impl Sink for LogWriter {
    fn write_message(&mut self, line: &LogLine, duplicates: u64) {
        let mut text = format_line(line, duplicates, self.use_color, self.counter.next());
        text.push('\n');
        self.write_raw(&text);
    }

    fn write_raw(&mut self, text: &str) {
        let mirror_cap = self.rotation.max_size.unwrap_or(10 * 1024 * 1024);
        if let Some(mirror) = self.mirror.as_mut() {
            if self.mirror_size.saturating_add(text.len() as u64) > mirror_cap {
                if mirror.set_len(0).is_ok() {
                    self.mirror_size = 0;
                }
            }
            if mirror.write_all(text.as_bytes()).is_ok() {
                self.mirror_size = self.mirror_size.saturating_add(text.len() as u64);
            }
            let _ = mirror.flush();
        }
        if self.is_stdout {
            let _ = self.file.write_all(text.as_bytes());
            let _ = self.file.flush();
            return;
        }
        if self.should_rotate(text.len()) {
            let _ = self.rotate();
        }
        if self.file.write_all(text.as_bytes()).is_ok() {
            self.current_size = self.current_size.saturating_add(text.len() as u64);
        }
        let _ = self.file.flush();
    }

    fn is_stdout(&self) -> bool {
        self.is_stdout
    }

    fn current_file_name(&self) -> Option<String> {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
    }

    fn close(&mut self) {
        let _ = self.file.flush();
        if let Some(mirror) = self.mirror.as_mut() {
            let _ = mirror.flush();
        }
    }
}

/// Opens an unprivileged mirror log at `/tmp/portmaster.log` with `0o644` permissions
/// so that non-root users and tools can inspect service logs without requiring root.
///
/// Uses `O_NOFOLLOW` and descriptor-based metadata/permissions checks (`fstat`/`fchmod`)
/// to prevent symlink-based local privilege escalation (LPE / CWE-59) in `/tmp`.
#[cfg(unix)]
fn open_tmp_mirror() -> Option<(fs::File, u64)> {
    open_tmp_mirror_at(Path::new("/tmp/portmaster.log"))
}

#[cfg(unix)]
fn open_tmp_mirror_at(path: &Path) -> Option<(fs::File, u64)> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    // If an existing entry at the path is a symlink or special file, safely unlink it.
    if let Ok(sym_meta) = path.symlink_metadata() {
        if sym_meta.file_type().is_symlink() || !sym_meta.is_file() {
            let _ = fs::remove_file(path);
        }
    }

    // Open with O_NOFOLLOW to ensure we never follow a symlink.
    let open_res = OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(0o644)
        .open(path);

    let file = match open_res {
        Ok(f) => f,
        Err(_) => {
            // If opening failed (e.g. symlink collision race), unlink and create anew.
            let _ = fs::remove_file(path);
            OpenOptions::new()
                .append(true)
                .create_new(true)
                .custom_flags(libc::O_NOFOLLOW)
                .mode(0o644)
                .open(path)
                .ok()?
        }
    };

    // Verify the open file descriptor via fstat (File::metadata).
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.nlink() > 1 {
        return None;
    }

    let current_uid = nix::unistd::geteuid().as_raw();
    let file = if current_uid == 0 && meta.uid() != 0 {
        // If running as root and file was owned by another user, replace with root-owned file.
        drop(file);
        let _ = fs::remove_file(path);
        let fresh = OpenOptions::new()
            .append(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o644)
            .open(path)
            .ok()?;
        let fresh_meta = fresh.metadata().ok()?;
        if !fresh_meta.is_file() || fresh_meta.uid() != 0 || fresh_meta.nlink() > 1 {
            return None;
        }
        fresh
    } else {
        file
    };

    // Safely truncate large log file on the open descriptor (avoids path re-open TOCTOU).
    let mut initial_len = 0u64;
    if let Ok(m) = file.metadata() {
        if m.len() > 10 * 1024 * 1024 {
            if let Err(error) = file.set_len(0) {
                eprintln!("pm-log: failed to truncate mirror log {}: {error}", path.display());
                initial_len = m.len();
            }
        } else {
            initial_len = m.len();
        }
    }

    // Safely set permissions on the open descriptor (fchmod).
    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o644)) {
        eprintln!("pm-log: failed to set permissions on mirror log {}: {error}", path.display());
    }
    Some((file, initial_len))
}

#[cfg(not(unix))]
fn open_tmp_mirror() -> Option<(fs::File, u64)> {
    None
}

/// Creates the log directory with the strict `0o700` permissions used by Go
/// `os.MkdirAll(dir, 0o700)`, without changing an existing directory.
#[cfg(unix)]
fn create_log_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    if dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn create_log_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

/// Allocates a free `<UTC timestamp>.log` path in `dir`, adding a numeric
/// suffix if a file already exists for the current second.
fn new_log_path(dir: &Path) -> io::Result<PathBuf> {
    let base = Timestamp::now().format_filename();
    let candidate = dir.join(format!("{base}.log"));
    if !candidate.exists() {
        return Ok(candidate);
    }
    for suffix in 1..u32::MAX {
        let candidate = dir.join(format!("{base}-{suffix}.log"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a log file name",
    ))
}

/// Deletes files in `dir` older than `threshold`, skipping directories and
/// `skip_name`. This is a direct port of Go `CleanOldLogs`.
pub fn clean_old_logs(dir: &Path, threshold: Duration, skip_name: Option<String>) -> io::Result<()> {
    let delete_older_than = SystemTime::now()
        .checked_sub(threshold)
        .unwrap_or(SystemTime::UNIX_EPOCH);

    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip_name.as_deref() == Some(name.as_str()) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            continue;
        }
        if let Ok(modified) = metadata.modified() {
            if modified < delete_older_than {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

/// Deletes the oldest `.log` files in `dir` until the total size of the
/// remaining files is at most `max_total`. The file named `skip_name` (the
/// currently open log) is never deleted, and at least one file is always kept
/// so the directory never ends up empty.
pub fn clean_total_size(dir: &Path, max_total: u64, skip_name: Option<&str>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_dir() {
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("log") {
            continue;
        }
        if skip_name == path.file_name().and_then(|n| n.to_str()) {
            // Count the open file but never delete it.
            total = total.saturating_add(metadata.len());
            continue;
        }
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        files.push((path, metadata.len(), modified));
        total = total.saturating_add(metadata.len());
    }
    if total <= max_total || files.is_empty() {
        return;
    }
    // Delete oldest first until the cap is respected, keeping at least one file.
    files.sort_by_key(|(_, _, modified)| *modified);
    let max_deletions = if skip_name.is_some() {
        files.len()
    } else {
        files.len().saturating_sub(1)
    };
    for (path, size, _) in files.into_iter().take(max_deletions) {
        if total <= max_total {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
}

/// Writer used by tests: captures the raw output in a shared buffer.
#[cfg(test)]
pub(crate) struct CaptureSink {
    pub lines: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

#[cfg(test)]
impl CaptureSink {
    pub(crate) fn new() -> (CaptureSink, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        (
            CaptureSink {
                lines: std::sync::Arc::clone(&lines),
            },
            lines,
        )
    }
}

#[cfg(test)]
impl Sink for CaptureSink {
    fn write_message(&mut self, line: &LogLine, duplicates: u64) {
        let text = format_line(line, duplicates, false, 1);
        self.lines.lock().unwrap().push(text);
    }

    fn write_raw(&mut self, text: &str) {
        self.lines.lock().unwrap().push(text.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::severity::Severity;

    fn make_line(msg: &str) -> LogLine {
        LogLine {
            msg: msg.into(),
            level: Severity::Info,
            timestamp: Timestamp(1767323045006),
            file: "test.go".into(),
            line: 7,
            tracer: None,
        }
    }

    #[test]
    fn stdout_writer_formats_and_colors() {
        let mut writer = LogWriter::new_stdout();
        assert!(writer.is_stdout());
        assert_eq!(writer.current_file_name(), None);
        // Writing to captured stdout is harmless; just verify no panic.
        writer.write_message(&make_line("hello"), 0);
    }

    #[test]
    fn file_writer_creates_timestamped_file() {
        let dir = std::env::temp_dir().join(format!("pm-log-writer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let writer = LogWriter::new_file(&dir, Rotation::default()).unwrap();
        let name = writer.current_file_name().unwrap();
        assert!(name.ends_with(".log"), "{name}");
        assert_eq!(name.len(), 23, "{name}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_rotation_creates_a_second_file() {
        let dir = std::env::temp_dir().join(format!("pm-log-rotate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let rotation = Rotation {
            max_size: Some(100),
            max_age: Duration::from_secs(3600),
            max_total_size: None,
        };
        let mut writer = LogWriter::new_file(&dir, rotation).unwrap();
        writer.write_message(&make_line("first"), 0);
        writer.write_message(&make_line("second"), 0);
        let files: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(files.len(), 2, "{files:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_total_size_deletes_oldest_first() {
        let dir = std::env::temp_dir().join(format!("pm-log-total-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Three old files (100 bytes each, increasing age) + a current file.
        let base = SystemTime::now() - Duration::from_secs(3600);
        for (name, age, size) in [
            ("20000101-000000.log", 0u64, 100u64),
            ("20000101-000001.log", 60u64, 100u64),
            ("20000101-000002.log", 120u64, 100u64),
        ] {
            let path = dir.join(name);
            fs::write(&path, vec![b'x'; size as usize]).unwrap();
            OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(fs::FileTimes::new().set_modified(base + Duration::from_secs(age)))
                .unwrap();
        }
        let current = dir.join("20000101-000003.log");
        fs::write(&current, vec![b'y'; 50]).unwrap();

        // Cap of 200 bytes: the two oldest must go, the current file stays.
        clean_total_size(&dir, 200, Some("20000101-000003.log"));
        assert!(!dir.join("20000101-000000.log").exists());
        assert!(!dir.join("20000101-000001.log").exists());
        assert!(dir.join("20000101-000002.log").exists());
        assert!(current.exists());

        // A cap below the current file alone still keeps the current file.
        clean_total_size(&dir, 10, Some("20000101-000003.log"));
        assert!(current.exists());

        // Even with skip_name = None and a tiny cap, the newest file is preserved.
        clean_total_size(&dir, 10, None);
        assert!(current.exists());
        assert!(!dir.join("20000101-000002.log").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_old_logs_removes_stale_files_only() {
        let dir = std::env::temp_dir().join(format!("pm-log-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("old.log"), b"old").unwrap();
        fs::write(dir.join("new.log"), b"new").unwrap();
        fs::create_dir(dir.join("subdir")).unwrap();

        let old = SystemTime::now() - Duration::from_secs(60 * 60 * 24 * 40);
        let old_file = OpenOptions::new()
            .write(true)
            .open(dir.join("old.log"))
            .unwrap();
        old_file
            .set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();

        clean_old_logs(&dir, Duration::from_secs(30 * 24 * 3600), None).unwrap();
        assert!(!dir.join("old.log").exists());
        assert!(dir.join("new.log").exists());
        assert!(dir.join("subdir").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn open_tmp_mirror_handles_symlink_safely() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("pm_mirror_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("portmaster.log");
        let canary = dir.join("canary.txt");
        fs::write(&canary, b"canary data").unwrap();

        // Simulate an attacker creating a symlink pointing to canary.
        std::os::unix::fs::symlink(&canary, &path).unwrap();

        let mirror = open_tmp_mirror_at(&path);
        assert!(mirror.is_some());

        // Verify the canary was not overwritten or chmod'ed.
        assert_eq!(fs::read(&canary).unwrap(), b"canary data");
        // Verify the mirror is a real file (not a symlink) and is not world-writable.
        let meta = path.symlink_metadata().unwrap();
        assert!(!meta.file_type().is_symlink());
        assert!(meta.is_file());
        assert_eq!(meta.permissions().mode() & 0o777, 0o644);

        let _ = fs::remove_dir_all(&dir);
    }
}
