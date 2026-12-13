//! `download` subcommand: fetch all artifacts of an index into a directory,
//! port of Go `cmds/updatemgr/download.go`.

use std::sync::Arc;

use pm_updates::{HttpClient, HttpsClient, Updater, UpdaterConfig};

/// Current platform in Go's `GOOS_GOARCH` form.
pub fn current_platform() -> String {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "arm" => "arm",
        other => other,
    };
    format!("{}_{arch}", std::env::consts::OS)
}

static NEXT_TEMP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn temp_dir(prefix: &str) -> Result<std::path::PathBuf, String> {
    use std::hash::BuildHasher;

    #[allow(unused_mut)]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }

    let base = std::env::temp_dir();
    let random_state = std::collections::hash_map::RandomState::new();
    for attempt in 0..16u64 {
        let seq = NEXT_TEMP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let entropy = random_state.hash_one((std::process::id(), nanos, seq, attempt));
        let path = base.join(format!(
            "portmaster-updatemgr-{prefix}-{}-{entropy:016x}",
            std::process::id(),
        ));
        match builder.create(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("could not create unique temporary directory".to_string())
}

/// Downloads the index and all its artifacts into `target_dir`.
pub fn download(index_url: &str, target_dir: &std::path::Path, platform: &str) -> Result<(), String> {
    let stat = std::fs::metadata(target_dir)
        .map_err(|error| format!("failed to access target dir: {error}"))?;
    if !stat.is_dir() {
        return Err("target is not a directory".to_string());
    }

    let download_dir = temp_dir("download")?;
    let purge_dir = temp_dir("purge")?;

    let config = UpdaterConfig {
        name: "Downloader".to_string(),
        directory: target_dir.to_string_lossy().into_owned(),
        download_directory: download_dir.to_string_lossy().into_owned(),
        purge_directory: purge_dir.to_string_lossy().into_owned(),
        index_urls: vec![index_url.to_string()],
        index_file: "index.json".to_string(),
        platform: platform.to_string(),
        auto_check: false,
        auto_download: false,
        auto_apply: false,
        needs_restart: false,
        notify: false,
        allow_unverified: true,
        ..UpdaterConfig::default()
    };

    let client: Arc<dyn HttpClient> = Arc::new(HttpsClient::new());
    let result = Updater::new(config, client, "", None, None)
        .and_then(|updater| updater.force_update())
        .map_err(|error| error.to_string());

    if let Err(error) = std::fs::remove_dir_all(&download_dir) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("failed to remove temporary dir {}: {error}", download_dir.display());
        }
    }
    if let Err(error) = std::fs::remove_dir_all(&purge_dir) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("failed to remove temporary dir {}: {error}", purge_dir.display());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_has_go_shape() {
        let platform = current_platform();
        assert!(platform.contains('_'), "{platform}");
        assert!(!platform.contains("x86_64"), "{platform}");
    }

    #[test]
    fn rejects_non_directories() {
        let file = std::env::temp_dir().join(format!(
            "updatemgr-not-a-dir-{}",
            std::process::id()
        ));
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            download("https://example.com/index.json", &file, "linux_amd64"),
            Err("target is not a directory".to_string())
        );
        let _ = std::fs::remove_file(&file);
    }
}
