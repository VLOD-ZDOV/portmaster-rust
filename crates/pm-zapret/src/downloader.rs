//! Hash-verified GitHub downloader for `hufrea/byedpi`, `bol-van/zapret2`, and `Flowseal/zapret-discord-youtube`.

use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
type AssetSelector = fn(&[(String, String)]) -> Option<(String, String)>;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::model::ZapretFlavor;
use crate::{Error, Result};

pub const BYEDPI_REPO: &str = "hufrea/byedpi";
pub const ZAPRET2_REPO: &str = "bol-van/zapret2";
pub const FLOWSEAL_REPO: &str = "Flowseal/zapret-discord-youtube";

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn http_agent() -> ureq::Agent {
    let cfg = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_global(Some(Duration::from_secs(180)))
        .build();
    ureq::Agent::new_with_config(cfg)
}

fn latest_release(agent: &ureq::Agent, repo: &str) -> Result<(String, Vec<(String, String)>)> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let mut last_err = None;
    let mut response_opt = None;
    for attempt in 0..3 {
        match agent
            .get(&url)
            .header("User-Agent", "Portmaster-Rust")
            .header("Accept", "application/vnd.github+json")
            .call()
        {
            Ok(resp) => {
                response_opt = Some(resp);
                break;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 2 {
                    std::thread::sleep(Duration::from_millis(600 * (attempt + 1) as u64));
                }
            }
        }
    }
    let mut response = response_opt.ok_or_else(|| {
        Error::Fetch(format!(
            "failed to fetch {repo} release metadata: {}",
            last_err.map(|e| e.to_string()).unwrap_or_default()
        ))
    })?;
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(2 * 1024 * 1024)
        .read_to_end(&mut body)
        .map_err(|e| Error::Fetch(format!("failed to read {repo} release metadata: {e}")))?;
    let release: Value = serde_json::from_slice(&body)
        .map_err(|e| Error::Fetch(format!("invalid {repo} release metadata: {e}")))?;
    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| Error::Fetch(format!("missing tag_name in {repo} release metadata")))?
        .to_string();

    let mut assets = Vec::new();
    if let Some(list) = release.get("assets").and_then(Value::as_array) {
        for asset in list {
            let Some(name) = asset.get("name").and_then(Value::as_str) else {
                continue;
            };
            let digest = asset
                .get("digest")
                .and_then(Value::as_str)
                .and_then(|d| d.strip_prefix("sha256:"))
                .unwrap_or("")
                .to_string();
            assets.push((name.to_string(), digest));
        }
    }
    Ok((tag, assets))
}

fn download_verified_asset(
    agent: &ureq::Agent,
    repo: &str,
    tag: &str,
    asset_name: &str,
    expected_digest: &str,
    max_size: u64,
) -> Result<(Vec<u8>, String)> {
    let url = format!("https://github.com/{repo}/releases/download/{tag}/{asset_name}");
    let mut last_err = None;
    for attempt in 0..3 {
        match agent
            .get(&url)
            .header("User-Agent", "Portmaster-Rust")
            .call()
        {
            Ok(mut resp) => {
                let mut payload = Vec::new();
                match resp
                    .body_mut()
                    .as_reader()
                    .take(max_size + 1)
                    .read_to_end(&mut payload)
                {
                    Ok(_) => {
                        if payload.is_empty() || payload.len() as u64 > max_size {
                            return Err(Error::Process(format!("{asset_name} size out of bounds")));
                        }
                        let actual = hex::encode(Sha256::digest(&payload));
                        if !expected_digest.is_empty()
                            && !actual.eq_ignore_ascii_case(expected_digest)
                        {
                            return Err(Error::Process(format!(
                                "{asset_name} SHA-256 mismatch: expected {expected_digest}, got {actual}"
                            )));
                        }
                        return Ok((payload, actual));
                    }
                    Err(e) => last_err = Some(Error::Process(format!("read {asset_name}: {e}"))),
                }
            }
            Err(e) => last_err = Some(Error::Fetch(format!("download {asset_name}: {e}"))),
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(600 * (attempt + 1) as u64));
        }
    }
    Err(last_err.unwrap_or_else(|| Error::Fetch(format!("failed to download {asset_name}"))))
}

fn write_file_atomic(dest: &Path, data: &[u8], executable: bool) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| Error::Process(format!("create {}: {e}", parent.display())))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dest.with_file_name(format!(
        "{}.tmp.{}.{}",
        dest.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        std::process::id(),
        seq
    ));
    std::fs::write(&tmp, data)
        .map_err(|e| Error::Process(format!("write {}: {e}", tmp.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if executable { 0o755 } else { 0o644 };
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))
            .map_err(|e| Error::Process(format!("chmod {}: {e}", tmp.display())))?;
    }
    #[cfg(not(unix))]
    let _ = executable;

    #[cfg(windows)]
    let rename_err = {
        let mut last_err = None;
        for attempt in 0..8 {
            match std::fs::rename(&tmp, dest) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last_err = Some(e);
                    if attempt == 2 && dest.exists() {
                        let old = dest.with_file_name(format!(
                            "{}.old",
                            dest.file_name().and_then(|s| s.to_str()).unwrap_or("file")
                        ));
                        if let Err(err) = std::fs::remove_file(&old) {
                            if err.kind() != std::io::ErrorKind::NotFound {
                                tracing::warn!(%err, path = %old.display(), "zapret: failed to remove backup file");
                            }
                        }
                        if std::fs::rename(dest, &old).is_ok() {
                            if std::fs::rename(&tmp, dest).is_ok() {
                                if let Err(err) = std::fs::remove_file(&old) {
                                    if err.kind() != std::io::ErrorKind::NotFound {
                                        tracing::warn!(%err, path = %old.display(), "zapret: failed to remove old backup file");
                                    }
                                }
                                return Ok(());
                            }
                            let _ = std::fs::rename(&old, dest);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
        last_err
    };
    #[cfg(not(windows))]
    let rename_err = match std::fs::rename(&tmp, dest) {
        Ok(()) => return Ok(()),
        Err(e) => Some(e),
    };
    if let Err(err) = std::fs::remove_file(&tmp) {
        if err.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(%err, path = %tmp.display(), "zapret: failed to remove temporary file");
        }
    }
    Err(Error::Process(format!(
        "install {}: {}",
        dest.display(),
        rename_err.map(|e| e.to_string()).unwrap_or_default()
    )))
}

fn read_zip_entry_limited<R: Read>(entry: R, limit: u64, label: &str) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    entry
        .take(limit + 1)
        .read_to_end(&mut buf)
        .map_err(|e| Error::Process(format!("extract {label}: {e}")))?;
    if buf.len() as u64 > limit {
        return Err(Error::Process(format!(
            "extract {label}: uncompressed entry exceeds {limit} bytes"
        )));
    }
    Ok(buf)
}

fn byedpi_asset_suffix() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("-x86_64-w64.zip"),
        ("windows", "x86") => Ok("-i686-w64.zip"),
        ("linux", "x86_64") => Ok("-x86_64.tar.gz"),
        ("linux", "aarch64") => Ok("-aarch64.tar.gz"),
        ("linux", "arm") => Ok("-armv7l.tar.gz"),
        _ => Err(Error::Process(format!(
            "unsupported OS/architecture for ByeDPI: {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))),
    }
}

fn select_byedpi_asset(assets: &[(String, String)]) -> Option<(String, String)> {
    let suffix = byedpi_asset_suffix().ok()?;
    assets
        .iter()
        .find(|(name, _)| name.starts_with("byedpi-") && name.ends_with(suffix))
        .cloned()
}

pub(crate) fn extract_byedpi_from_tar_gz(payload: &[u8]) -> Result<Vec<u8>> {
    const MAX_ENTRY_SIZE: u64 = 16 * 1024 * 1024;
    let mut decoder = flate2::read::GzDecoder::new(Cursor::new(payload));
    let mut header = [0u8; 512];
    loop {
        match decoder.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(Error::Process(format!("read byedpi tar header: {e}"))),
        }
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let name_end = header[..100].iter().position(|&b| b == 0).unwrap_or(100);
        let raw_name = std::str::from_utf8(&header[..name_end])
            .unwrap_or("")
            .trim();
        let size_end = header[124..136]
            .iter()
            .position(|&b| b == 0 || b == b' ')
            .unwrap_or(12);
        let size_str = std::str::from_utf8(&header[124..124 + size_end])
            .unwrap_or("0")
            .trim();
        let size = if size_str.is_empty() {
            0
        } else {
            u64::from_str_radix(size_str, 8)
                .map_err(|e| Error::Process(format!("invalid tar entry size {size_str:?}: {e}")))?
        };
        let typeflag = header[156];
        let is_regular = typeflag == 0 || typeflag == b'0';
        let norm = raw_name.replace('\\', "/");
        let file_name = Path::new(&norm)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let is_safe = !norm.contains("..") || norm.contains(':') && !file_name.is_empty();
        if is_regular && is_safe && file_name.starts_with("ciadpi") {
            if size > MAX_ENTRY_SIZE {
                return Err(Error::Process(format!(
                    "extract {file_name}: uncompressed entry exceeds {MAX_ENTRY_SIZE} bytes"
                )));
            }
            let mut buf = vec![0u8; size as usize];
            decoder
                .read_exact(&mut buf)
                .map_err(|e| Error::Process(format!("extract {file_name}: {e}")))?;
            return Ok(buf);
        }
        let padded = (size + 511) & !511u64;
        std::io::copy(&mut (&mut decoder).take(padded), &mut std::io::sink())
            .map_err(|e| Error::Process(format!("skip tar entry {raw_name}: {e}")))?;
    }
    Err(Error::Process(
        "ciadpi binary not found inside tar.gz archive".into(),
    ))
}

/// Downloads and installs `hufrea/byedpi` (`ciadpi` / `ciadpi.exe`) into `<bin_dir>/byedpi`.
pub fn download_byedpi(bin_dir: &Path, data_dir: &Path) -> Result<String> {
    let suffix = byedpi_asset_suffix()?;
    let agent = http_agent();
    let (tag, assets) = latest_release(&agent, BYEDPI_REPO)?;
    let (asset_name, expected_digest) = select_byedpi_asset(&assets).ok_or_else(|| {
        Error::Fetch(format!(
            "no ByeDPI asset matching *{suffix} in {BYEDPI_REPO} ({tag})"
        ))
    })?;
    if expected_digest.is_empty() {
        return Err(Error::Fetch(format!(
            "missing SHA-256 digest for {asset_name} in {BYEDPI_REPO} ({tag})"
        )));
    }

    tracing::info!(%tag, %asset_name, "downloading hufrea/byedpi");
    let (payload, digest) = download_verified_asset(
        &agent,
        BYEDPI_REPO,
        &tag,
        &asset_name,
        &expected_digest,
        16 * 1024 * 1024,
    )?;

    let binary_bytes = if asset_name.ends_with(".zip") {
        let mut archive = zip::ZipArchive::new(Cursor::new(payload))
            .map_err(|e| Error::Process(format!("parse {asset_name}: {e}")))?;
        let mut found = None;
        for i in 0..archive.len() {
            let entry = archive
                .by_index(i)
                .map_err(|e| Error::Process(format!("zip entry {i}: {e}")))?;
            if entry.is_dir() {
                continue;
            }
            let Ok(raw_name) = entry.name().map(|s| s.into_owned()) else {
                continue;
            };
            let norm = raw_name.replace('\\', "/");
            if norm.contains("..") || norm.contains(':') {
                continue;
            }
            let fname = Path::new(&norm)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if fname.eq_ignore_ascii_case("ciadpi.exe") {
                found = Some(read_zip_entry_limited(entry, 16 * 1024 * 1024, fname)?);
                break;
            }
        }
        found.ok_or_else(|| Error::Process(format!("ciadpi.exe missing inside {asset_name}")))?
    } else {
        extract_byedpi_from_tar_gz(&payload)?
    };

    let bin_dest = bin_dir.join("byedpi");
    let target_name = if cfg!(windows) {
        "ciadpi.exe"
    } else {
        "ciadpi"
    };
    write_file_atomic(&bin_dest.join(target_name), &binary_bytes, true)?;

    let meta = json!({
        "repo": BYEDPI_REPO,
        "tag": tag,
        "asset": asset_name,
        "digest": digest,
        "installedAt": now_unix(),
    });
    if let Err(err) = write_file_atomic(
        &data_dir.join("zapret/.byedpi_meta.json"),
        &serde_json::to_vec_pretty(&meta).unwrap_or_default(),
        false,
    ) {
        tracing::warn!(%err, "zapret: failed to write .byedpi_meta.json");
    }
    Ok(tag)
}

fn select_zapret2_zip(assets: &[(String, String)]) -> Option<(String, String)> {
    let arch = zapret2_arch_dir().ok()?;
    let (os, cpu) = arch.split_once('-')?;
    assets
        .iter()
        .filter_map(|asset| {
            let name = asset
                .0
                .to_ascii_lowercase()
                .replace("amd64", "x86_64")
                .replace("aarch64", "arm64");
            let stem = name.strip_prefix("zapret2-")?.strip_suffix(".zip")?;
            let parts = stem.split('-').collect::<Vec<_>>();
            if parts.iter().any(|part| match *part {
                "openwrt" | "macos" | "darwin" | "freebsd" | "android" | "source" => true,
                "windows" | "linux" => *part != os,
                "x86" | "x86_64" | "arm64" | "arm" => *part != cpu,
                _ => false,
            }) {
                return None;
            }
            Some((
                usize::from(parts.contains(&os)) + usize::from(parts.contains(&cpu)),
                asset,
            ))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, asset)| asset.clone())
}

fn select_flowseal_zip(assets: &[(String, String)]) -> Option<(String, String)> {
    assets
        .iter()
        .find(|(name, _)| name.starts_with("zapret-discord-youtube-") && name.ends_with(".zip"))
        .cloned()
}

fn zapret2_arch_dir() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("linux-x86_64"),
        ("linux", "aarch64") => Ok("linux-arm64"),
        ("windows", "x86_64") => Ok("windows-x86_64"),
        ("windows", "x86") => Ok("windows-x86"),
        _ => Err(Error::Process(format!(
            "unsupported OS/architecture for zapret2: {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))),
    }
}

/// Downloads and installs `bol-van/zapret2` into `<bin_dir>/zapret2` and `<data_dir>/zapret/zapret2`.
pub fn download_zapret2(bin_dir: &Path, data_dir: &Path) -> Result<String> {
    let arch_dir = zapret2_arch_dir()?;
    let agent = http_agent();
    let (tag, assets) = latest_release(&agent, ZAPRET2_REPO)?;
    let (asset_name, expected_digest) = select_zapret2_zip(&assets)
        .ok_or_else(|| Error::Fetch(format!("no zapret2 zip asset in {ZAPRET2_REPO} ({tag})")))?;
    if expected_digest.is_empty() {
        return Err(Error::Fetch(format!(
            "missing SHA-256 digest for {asset_name} in {ZAPRET2_REPO} ({tag})"
        )));
    }

    tracing::info!(%tag, %asset_name, "downloading bol-van/zapret2");
    let (payload, digest) = download_verified_asset(
        &agent,
        ZAPRET2_REPO,
        &tag,
        &asset_name,
        &expected_digest,
        64 * 1024 * 1024,
    )?;

    let bin_dest = bin_dir.join("zapret2");
    let data_dest = data_dir.join("zapret").join("zapret2");
    let lua_dest = data_dest.join("lua");
    let fake_dest = data_dest.join("fake");
    std::fs::create_dir_all(&bin_dest)
        .map_err(|e| Error::Process(format!("create {}: {e}", bin_dest.display())))?;
    std::fs::create_dir_all(&lua_dest)
        .map_err(|e| Error::Process(format!("create {}: {e}", lua_dest.display())))?;
    std::fs::create_dir_all(&fake_dest)
        .map_err(|e| Error::Process(format!("create {}: {e}", fake_dest.display())))?;

    let mut archive = zip::ZipArchive::new(Cursor::new(payload))
        .map_err(|e| Error::Process(format!("parse {asset_name}: {e}")))?;

    let bin_prefix_rel = format!("binaries/{arch_dir}/");
    let bin_prefix = format!("/{bin_prefix_rel}");
    let mut main_binary_installed = false;
    let mut files = Vec::new();
    let mut remaining = 96u64 * 1024 * 1024;

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| Error::Process(format!("zip entry {i}: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let Ok(raw_name) = entry.name().map(|s| s.into_owned()) else {
            continue;
        };
        let norm = raw_name.replace('\\', "/");
        if norm.contains("..") || norm.contains(':') {
            continue;
        }

        let bin_file = norm.strip_prefix(&bin_prefix_rel).or_else(|| {
            norm.find(&bin_prefix)
                .map(|pos| &norm[pos + bin_prefix.len()..])
        });
        let lua_file = norm
            .strip_prefix("lua/")
            .or_else(|| norm.find("/lua/").map(|pos| &norm[pos + 5..]));
        let fake_file = norm
            .strip_prefix("files/fake/")
            .or_else(|| norm.find("/files/fake/").map(|pos| &norm[pos + 12..]));

        if let Some(file_name) = bin_file {
            if file_name.is_empty() || file_name.contains('/') {
                continue;
            }
            let low = file_name.to_ascii_lowercase();
            let keep = if cfg!(windows) {
                low == "winws2.exe" || low.ends_with(".dll") || low.ends_with(".sys")
            } else {
                file_name == "nfqws2"
            };
            if keep {
                let buf = read_zip_entry_limited(entry, 32 * 1024 * 1024, file_name)?;
                remaining = remaining
                    .checked_sub(buf.len() as u64)
                    .ok_or_else(|| Error::Process("zapret2 archive too large".into()))?;
                files.push((bin_dest.join(file_name), buf, true));
                if file_name == "nfqws2" || low == "winws2.exe" {
                    main_binary_installed = true;
                }
            }
        } else if let Some(file_name) = lua_file {
            if !file_name.is_empty()
                && !file_name.contains('/')
                && file_name.to_ascii_lowercase().ends_with(".lua")
            {
                let label = format!("lua/{file_name}");
                let buf = read_zip_entry_limited(entry, 4 * 1024 * 1024, &label)?;
                remaining = remaining
                    .checked_sub(buf.len() as u64)
                    .ok_or_else(|| Error::Process("zapret2 archive too large".into()))?;
                files.push((lua_dest.join(file_name), buf, false));
            }
        } else if let Some(file_name) = fake_file {
            if !file_name.is_empty()
                && !file_name.contains('/')
                && file_name.to_ascii_lowercase().ends_with(".bin")
            {
                let label = format!("fake/{file_name}");
                let buf = read_zip_entry_limited(entry, 4 * 1024 * 1024, &label)?;
                remaining = remaining
                    .checked_sub(buf.len() as u64)
                    .ok_or_else(|| Error::Process("zapret2 archive too large".into()))?;
                files.push((fake_dest.join(file_name), buf, false));
            }
        }
    }

    if !main_binary_installed {
        return Err(Error::Process(format!(
            "zapret2 binary missing inside {asset_name} for {arch_dir}"
        )));
    }

    for file in [
        "lua/zapret-lib.lua",
        "lua/zapret-antidpi.lua",
        "fake/discord-ip-discovery-with-port.bin",
        "fake/quic_initial_www_google_com.bin",
        "fake/tls_clienthello_www_google_com.bin",
    ] {
        if !files
            .iter()
            .any(|(path, buf, _)| *path == data_dest.join(file) && !buf.is_empty())
        {
            return Err(Error::Process(format!("zapret2 archive missing {file}")));
        }
    }
    for (path, buf, executable) in files {
        write_file_atomic(&path, &buf, executable)?;
    }
    let meta = json!({
        "repo": ZAPRET2_REPO,
        "tag": tag,
        "asset": asset_name,
        "digest": digest,
        "installedAt": now_unix(),
    });
    if let Err(err) = write_file_atomic(
        &data_dir.join("zapret/.zapret2_meta.json"),
        &serde_json::to_vec_pretty(&meta).unwrap_or_default(),
        false,
    ) {
        tracing::warn!(%err, "zapret: failed to write .zapret2_meta.json");
    }
    Ok(tag)
}

/// Install Flowseal strategies alongside the official native zapret2 engine.
pub fn download_flowseal(bin_dir: &Path, data_dir: &Path) -> Result<String> {
    let agent = http_agent();
    let (tag, assets) = latest_release(&agent, FLOWSEAL_REPO)?;
    let (asset_name, expected_digest) = select_flowseal_zip(&assets)
        .ok_or_else(|| Error::Fetch(format!("no zip asset in {FLOWSEAL_REPO} ({tag})")))?;
    if expected_digest.is_empty() {
        return Err(Error::Fetch(format!(
            "missing SHA-256 digest for {asset_name} in {FLOWSEAL_REPO} ({tag})"
        )));
    }

    tracing::info!(%tag, %asset_name, "downloading Flowseal/zapret-discord-youtube");
    let (payload, digest) = download_verified_asset(
        &agent,
        FLOWSEAL_REPO,
        &tag,
        &asset_name,
        &expected_digest,
        64 * 1024 * 1024,
    )?;

    if zapret2_binary_path(bin_dir).is_none() {
        download_zapret2(bin_dir, data_dir)?;
    }
    install_flowseal_archive(data_dir, &payload)?;
    let meta = json!({
        "repo": FLOWSEAL_REPO,
        "tag": tag,
        "asset": asset_name,
        "digest": digest,
        "installedAt": now_unix(),
    });
    write_file_atomic(
        &data_dir.join("zapret/.flowseal_meta.json"),
        &serde_json::to_vec_pretty(&meta).unwrap_or_default(),
        false,
    )?;
    Ok(tag)
}

fn install_flowseal_archive(data_dir: &Path, payload: &[u8]) -> Result<()> {
    let root = data_dir.join("zapret");
    let live = root.join("flowseal");
    let staged = root.join(format!(
        ".flowseal-{}-{}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let io_err = |e| Error::Process(format!("install Flowseal: {e}"));
    std::fs::create_dir_all(&root).map_err(io_err)?;
    std::fs::create_dir(&staged).map_err(io_err)?;
    let result = (|| {
        extract_flowseal(&staged, &live, payload)?;
        let previous = root.join(".flowseal-previous");
        if live.exists() {
            if previous.exists() {
                std::fs::remove_dir_all(&previous).map_err(io_err)?;
            }
            std::fs::rename(&live, &previous).map_err(io_err)?;
        }
        if let Err(err) = std::fs::rename(&staged, &live) {
            if previous.exists() {
                std::fs::rename(previous, &live).map_err(io_err)?;
            }
            return Err(io_err(err));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(staged);
    }
    result
}

fn extract_flowseal(data_dest: &Path, live: &Path, payload: &[u8]) -> Result<()> {
    let data_bin_dest = data_dest.join("bin");
    let lua_dest = data_dest.join("lua");
    let lists_dest = data_dest.join("lists");
    let utils_dest = data_dest.join("utils");
    for d in [&data_bin_dest, &lua_dest, &lists_dest, &utils_dest] {
        std::fs::create_dir_all(d)
            .map_err(|e| Error::Process(format!("create {}: {e}", d.display())))?;
    }

    let mut extracted_bats: HashSet<String> = HashSet::new();
    let mut archive = zip::ZipArchive::new(Cursor::new(payload))
        .map_err(|e| Error::Process(format!("parse Flowseal: {e}")))?;

    let mut remaining = 64u64 * 1024 * 1024;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| Error::Process(format!("zip entry {i}: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let Ok(raw_name) = entry.name().map(|s| s.into_owned()) else {
            continue;
        };
        remaining = remaining
            .checked_sub(entry.size())
            .ok_or_else(|| Error::Process("Flowseal archive too large".into()))?;
        let norm = raw_name.replace('\\', "/");
        let file_name = Path::new(&norm)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if file_name.is_empty() || norm.contains("..") || norm.contains(':') {
            continue;
        }

        if norm.starts_with("bin/") || norm.contains("/bin/") {
            let low = file_name.to_ascii_lowercase();
            if low.ends_with(".bin") {
                let label = format!("bin/{file_name}");
                let buf = read_zip_entry_limited(entry, 16 * 1024 * 1024, &label)?;
                write_file_atomic(&data_bin_dest.join(file_name), &buf, false)?;
            }
        } else if (norm.starts_with("lua/") || norm.contains("/lua/"))
            && file_name.to_ascii_lowercase().ends_with(".lua")
        {
            let label = format!("lua/{file_name}");
            let buf = read_zip_entry_limited(entry, 4 * 1024 * 1024, &label)?;
            write_file_atomic(&lua_dest.join(file_name), &buf, false)?;
        } else if (norm.starts_with("lists/") || norm.contains("/lists/"))
            && (file_name.to_ascii_lowercase().ends_with(".txt")
                || file_name.to_ascii_lowercase().ends_with(".lst"))
        {
            let target_list = lists_dest.join(file_name);
            if file_name.to_ascii_lowercase().ends_with("-user.txt") && target_list.exists() {
                continue;
            }
            let label = format!("lists/{file_name}");
            let buf = read_zip_entry_limited(entry, 8 * 1024 * 1024, &label)?;
            write_file_atomic(&target_list, &buf, false)?;
        } else if (norm.starts_with("utils/") || norm.contains("/utils/"))
            && file_name.eq_ignore_ascii_case("youtube_ws.enabled")
        {
            let buf = read_zip_entry_limited(entry, 1024 * 1024, file_name)?;
            write_file_atomic(&utils_dest.join("youtube_ws.enabled"), &buf, false)?;
        } else if file_name.to_ascii_lowercase().starts_with("general")
            && file_name.to_ascii_lowercase().ends_with(".bat")
        {
            let buf = read_zip_entry_limited(entry, 1024 * 1024, file_name)?;
            write_file_atomic(&data_dest.join(file_name), &buf, false)?;
            extracted_bats.insert(file_name.to_ascii_lowercase());
        }
    }

    for rel in [
        "lists/ipset-exclude-user.txt",
        "lists/list-general-user.txt",
        "lists/list-exclude-user.txt",
        "utils/youtube_ws.enabled",
    ] {
        let old = live.join(rel);
        let new = data_dest.join(rel);
        match std::fs::read(&old) {
            Ok(bytes) => write_file_atomic(&new, &bytes, false)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                if !new.exists() && rel.ends_with("-user.txt") {
                    write_file_atomic(&new, b"\n", false)?;
                }
            }
            Err(err) => return Err(Error::Process(format!("read {}: {err}", old.display()))),
        }
    }
    let profiles = crate::flowseal_parser::load_flowseal_profiles(data_dest, false);
    let ids: HashSet<_> = profiles.iter().map(|p| &p.id).collect();
    if !extracted_bats.contains("general.bat") || ids.len() != extracted_bats.len() {
        return Err(Error::Process(
            "missing, duplicate or malformed Flowseal profiles".into(),
        ));
    }
    for file in [
        "lua/blobs.lua",
        "lua/zapret-lib.lua",
        "lua/zapret-antidpi.lua",
    ] {
        require_file(&data_dest.join(file))?;
    }
    let blobs = std::fs::read_to_string(lua_dest.join("blobs.lua"))
        .map_err(|e| Error::Process(format!("read blobs.lua: {e}")))?;
    for file in blobs.split(['"', '\'']).filter(|s| s.ends_with(".bin")) {
        require_file(&data_bin_dest.join(file))?;
    }
    for arg in profiles.iter().flat_map(|p| &p.args) {
        for prefix in [
            "--lua-init=@",
            "--hostlist=",
            "--hostlist-exclude=",
            "--ipset=",
            "--ipset-exclude=",
        ] {
            if let Some(path) = arg.strip_prefix(prefix) {
                let path = Path::new(path);
                if !path.starts_with(data_dest) || !path.is_file() {
                    return Err(Error::Process(format!(
                        "invalid Flowseal resource {}",
                        path.display()
                    )));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn require_file(path: &Path) -> Result<()> {
    if !path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Err(Error::Process(format!(
            "missing or empty resource {}",
            path.display()
        )));
    }
    Ok(())
}

/// Reads installed version tag from metadata stamp file.
pub fn installed_tag(data_dir: &Path, flavor: ZapretFlavor) -> String {
    let fname = match flavor {
        ZapretFlavor::ByeDpi => ".byedpi_meta.json",
        ZapretFlavor::Zapret2 => ".zapret2_meta.json",
        ZapretFlavor::Flowseal => ".flowseal_meta.json",
    };
    let path = data_dir.join("zapret").join(fname);
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|v| v.get("tag").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

/// Checks GitHub release update status for `byedpi`, `zapret2`, and `flowseal`.
pub fn check_updates(bin_dir: &Path, data_dir: &Path) -> Value {
    let agent = http_agent();

    let check_one =
        |flavor: ZapretFlavor, repo: &str, installed: bool, select_fn: AssetSelector| -> Value {
            let meta_name = match flavor {
                ZapretFlavor::ByeDpi => ".byedpi_meta.json",
                ZapretFlavor::Zapret2 => ".zapret2_meta.json",
                ZapretFlavor::Flowseal => ".flowseal_meta.json",
            };
            let meta_val = std::fs::read(data_dir.join("zapret").join(meta_name))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
            let installed_tag = meta_val
                .as_ref()
                .and_then(|v| v.get("tag").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let installed_digest = meta_val
                .as_ref()
                .and_then(|v| v.get("digest").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();

            let mut obj = json!({
                "installed": installed,
                "repo": repo,
                "installedTag": installed_tag,
                "latestTag": "",
                "updateAvailable": false,
                "status": if installed { "unknown" } else { "not-installed" },
                "error": "",
            });

            match latest_release(&agent, repo) {
                Ok((tag, assets)) => {
                    obj["latestTag"] = json!(tag);
                    if installed {
                        if let Some((_, latest_digest)) = select_fn(&assets) {
                            let avail = if !latest_digest.is_empty() {
                                !installed_digest.eq_ignore_ascii_case(&latest_digest)
                            } else {
                                !installed_tag.is_empty() && installed_tag != tag
                            };
                            obj["updateAvailable"] = json!(avail);
                            obj["status"] = json!(if avail {
                                "update-available"
                            } else {
                                "up-to-date"
                            });
                        }
                    }
                }
                Err(err) => {
                    obj["status"] = json!("error");
                    obj["error"] = json!(err.to_string());
                }
            }
            obj
        };

    let byedpi_installed = byedpi_binary_path(bin_dir).is_some();
    let zapret2_installed = zapret2_binary_path(bin_dir).is_some();
    let flowseal_installed = data_dir.join("zapret/.flowseal_meta.json").is_file();

    json!({
        "checkedAt": now_unix(),
        "byedpi": check_one(ZapretFlavor::ByeDpi, BYEDPI_REPO, byedpi_installed, select_byedpi_asset),
        "zapret2": check_one(ZapretFlavor::Zapret2, ZAPRET2_REPO, zapret2_installed, select_zapret2_zip),
        "flowseal": check_one(ZapretFlavor::Flowseal, FLOWSEAL_REPO, flowseal_installed, select_flowseal_zip),
    })
}

pub fn byedpi_binary_path(bin_dir: &Path) -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) {
        "ciadpi.exe"
    } else {
        "ciadpi"
    };
    let p = bin_dir.join("byedpi").join(name);
    p.is_file().then_some(p)
}

pub fn zapret2_binary_path(bin_dir: &Path) -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) {
        "winws2.exe"
    } else {
        "nfqws2"
    };
    let p = bin_dir.join("zapret2").join(name);
    p.is_file().then_some(p)
}

pub fn flowseal_binary_path(bin_dir: &Path) -> Option<std::path::PathBuf> {
    if !cfg!(windows) {
        return zapret2_binary_path(bin_dir);
    }
    // Prefer the shared official zapret2 binary; keep the legacy bundled
    // Flowseal exe only as a fallback for old installations.
    if let Some(p) = zapret2_binary_path(bin_dir) {
        return Some(p);
    }
    for name in ["winws2.exe", "winws.exe"] {
        let p = bin_dir.join("zapret-flowseal").join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn zapret2_prefers_matching_platform_then_universal_archive() {
        let Ok(arch) = zapret2_arch_dir() else {
            return;
        };
        let mut assets = vec![
            ("zapret2-1.0-openwrt.zip".into(), String::new()),
            ("zapret2-1.0.zip".into(), "universal".into()),
        ];
        assert_eq!(select_zapret2_zip(&assets).unwrap().1, "universal");
        assets.push((format!("zapret2-1.0-{arch}.zip"), "native".into()));
        assert_eq!(select_zapret2_zip(&assets).unwrap().1, "native");
    }

    fn append_tar_entry(tar: &mut Vec<u8>, name: &str, data: &[u8]) {
        let mut hdr = [0u8; 512];
        let nb = name.as_bytes();
        hdr[..nb.len()].copy_from_slice(nb);
        let size_oct = format!("{:011o}\0", data.len());
        hdr[124..136].copy_from_slice(size_oct.as_bytes());
        hdr[156] = b'0';
        tar.extend_from_slice(&hdr);
        tar.extend_from_slice(data);
        let rem = data.len() % 512;
        if rem != 0 {
            tar.extend(std::iter::repeat_n(0u8, 512 - rem));
        }
    }

    #[test]
    fn extract_byedpi_from_tar_gz_finds_binary_and_skips_traversal() {
        let mut tar = Vec::new();
        append_tar_entry(&mut tar, "../ciadpi-evil", b"BAD");
        append_tar_entry(&mut tar, "README.txt", b"hello");
        append_tar_entry(&mut tar, "ciadpi-x86_64", b"ELF-BYEDPI-BIN");
        tar.extend(std::iter::repeat_n(0u8, 1024));

        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(&tar).unwrap();
        let payload = gz.finish().unwrap();

        let extracted = extract_byedpi_from_tar_gz(&payload).unwrap();
        assert_eq!(extracted, b"ELF-BYEDPI-BIN");
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "requires FLOWSEAL_ZIP and NFQWS2 paths"]
fn native_flowseal_release_dry_run() {
    let root = std::env::temp_dir().join(format!("pm-flowseal-{}", std::process::id()));
    let archive = std::fs::read(std::env::var("FLOWSEAL_ZIP").unwrap()).unwrap();
    install_flowseal_archive(&root, &archive).unwrap();
    let dir = root.join("zapret/flowseal");
    let list = dir.join("lists/list-general-user.txt");
    std::fs::write(&list, "user.example\n").unwrap();
    assert!(install_flowseal_archive(&root, b"broken").is_err());
    assert_eq!(std::fs::read_to_string(&list).unwrap(), "user.example\n");
    install_flowseal_archive(&root, &archive).unwrap();
    assert_eq!(std::fs::read_to_string(&list).unwrap(), "user.example\n");
    for games in [false, true] {
        let mut profiles = crate::flowseal_parser::load_flowseal_profiles(&dir, games);
        let mut search = crate::search::Search::new(1234, &profiles);
        let ranked = profiles
            .iter()
            .map(|p| crate::autotune::failed_candidate(p, p.flavor, String::new(), 8))
            .collect::<Vec<_>>();
        for generation in 1..=2 {
            let batch = search.generate(&ranked, generation);
            assert_eq!(batch.len(), crate::search::BATCH);
            profiles.extend(batch);
        }
        for host in [crate::autotune::YOUTUBE, crate::autotune::DISCORD] {
            assert!(
                profiles
                    .iter()
                    .all(|p| crate::autotune::covers(p, host, &[], &[])),
                "{host}"
            );
        }
        assert!(!profiles.is_empty());
        assert!(
            profiles
                .iter()
                .any(|p| crate::autotune::quic_host(p, &[], &[]).is_some()),
            "no usable Flowseal QUIC profile"
        );
        for profile in &profiles {
            let out = std::process::Command::new(std::env::var("NFQWS2").unwrap())
                .current_dir(dir.join("bin"))
                .args(["--dry-run", "--qnum=17299"])
                .args(&profile.args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}: {} {}",
                profile.id,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        println!("{} profiles passed, game filter: {games}", profiles.len());
    }
    std::fs::remove_dir_all(root).unwrap();
}
