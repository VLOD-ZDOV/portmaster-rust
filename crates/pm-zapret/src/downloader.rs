//! Hash-verified GitHub downloader for `bol-van/zapret2` and `Flowseal/zapret-discord-youtube`.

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
        match agent.get(&url).header("User-Agent", "Portmaster-Rust").call() {
            Ok(mut resp) => {
                let mut payload = Vec::new();
                match resp.body_mut().as_reader().take(max_size + 1).read_to_end(&mut payload) {
                    Ok(_) => {
                        if payload.is_empty() || payload.len() as u64 > max_size {
                            return Err(Error::Process(format!(
                                "{asset_name} size out of bounds"
                            )));
                        }
                        let actual = hex::encode(Sha256::digest(&payload));
                        if !expected_digest.is_empty() && !actual.eq_ignore_ascii_case(expected_digest) {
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
    std::fs::write(&tmp, data).map_err(|e| Error::Process(format!("write {}: {e}", tmp.display())))?;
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

fn select_zapret2_zip(assets: &[(String, String)]) -> Option<(String, String)> {
    assets
        .iter()
        .find(|(name, _)| {
            name.starts_with("zapret2-")
                && name.ends_with(".zip")
                && !name.contains("openwrt")
        })
        .cloned()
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
    let (asset_name, expected_digest) = select_zapret2_zip(&assets).ok_or_else(|| {
        Error::Fetch(format!("no zapret2 zip asset in {ZAPRET2_REPO} ({tag})"))
    })?;
    if expected_digest.is_empty() {
        return Err(Error::Fetch(format!(
            "missing SHA-256 digest for {asset_name} in {ZAPRET2_REPO} ({tag})"
        )));
    }

    tracing::info!(%tag, %asset_name, "downloading bol-van/zapret2");
    let (payload, digest) =
        download_verified_asset(&agent, ZAPRET2_REPO, &tag, &asset_name, &expected_digest, 64 * 1024 * 1024)?;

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
        if norm.contains("..") {
            continue;
        }

        let bin_file = norm
            .strip_prefix(&bin_prefix_rel)
            .or_else(|| norm.find(&bin_prefix).map(|pos| &norm[pos + bin_prefix.len()..]));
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
                write_file_atomic(&bin_dest.join(file_name), &buf, true)?;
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
                write_file_atomic(&lua_dest.join(file_name), &buf, false)?;
            }
        } else if let Some(file_name) = fake_file {
            if !file_name.is_empty()
                && !file_name.contains('/')
                && file_name.to_ascii_lowercase().ends_with(".bin")
            {
                let label = format!("fake/{file_name}");
                let buf = read_zip_entry_limited(entry, 4 * 1024 * 1024, &label)?;
                write_file_atomic(&fake_dest.join(file_name), &buf, false)?;
            }
        }
    }

    if !main_binary_installed {
        return Err(Error::Process(format!(
            "zapret2 binary missing inside {asset_name} for {arch_dir}"
        )));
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

/// Downloads and installs `Flowseal/zapret-discord-youtube` (Windows only).
pub fn download_flowseal(bin_dir: &Path, data_dir: &Path) -> Result<String> {
    if !cfg!(windows) {
        return Err(Error::InvalidRequest(
            "Flowseal zapret-discord-youtube only provides Windows builds".to_string(),
        ));
    }

    let agent = http_agent();
    let (tag, assets) = latest_release(&agent, FLOWSEAL_REPO)?;
    let (asset_name, expected_digest) = select_flowseal_zip(&assets).ok_or_else(|| {
        Error::Fetch(format!("no zip asset in {FLOWSEAL_REPO} ({tag})"))
    })?;
    if expected_digest.is_empty() {
        return Err(Error::Fetch(format!(
            "missing SHA-256 digest for {asset_name} in {FLOWSEAL_REPO} ({tag})"
        )));
    }

    tracing::info!(%tag, %asset_name, "downloading Flowseal/zapret-discord-youtube");
    let (payload, digest) =
        download_verified_asset(&agent, FLOWSEAL_REPO, &tag, &asset_name, &expected_digest, 64 * 1024 * 1024)?;

    // Flowseal only ships strategies/data; the WinDivert binary comes from the
    // official zapret2 release so both flavors share the current winws2.exe.
    if zapret2_binary_path(bin_dir).is_none() {
        download_zapret2(bin_dir, data_dir)?;
    }

    let bin_dest = bin_dir.join("zapret-flowseal");
    let data_dest = data_dir.join("zapret").join("flowseal");
    let data_bin_dest = data_dest.join("bin");
    let lua_dest = data_dest.join("lua");
    let lists_dest = data_dest.join("lists");
    let utils_dest = data_dest.join("utils");
    for d in [&bin_dest, &data_bin_dest, &lua_dest, &lists_dest, &utils_dest] {
        std::fs::create_dir_all(d)
            .map_err(|e| Error::Process(format!("create {}: {e}", d.display())))?;
    }

    // Remove stale Flowseal .bat profiles before extracting the new release.
    // Executable cleanup happens after extraction succeeds so a corrupt archive
    // never leaves an existing install without winws/winws2.
    if let Ok(existing) = std::fs::read_dir(&data_dest) {
        for entry in existing.flatten() {
            let fname = entry.file_name().to_string_lossy().into_owned();
            let low = fname.to_ascii_lowercase();
            if low.starts_with("general") && low.ends_with(".bat") && entry.path().is_file() {
                if let Err(err) = std::fs::remove_file(entry.path()) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        tracing::warn!(%err, path = %entry.path().display(), "zapret: failed to remove stale bat profile");
                    }
                }
            }
        }
    }

    let mut archive = zip::ZipArchive::new(Cursor::new(payload))
        .map_err(|e| Error::Process(format!("parse {asset_name}: {e}")))?;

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
        let file_name = Path::new(&norm)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if file_name.is_empty() || norm.contains("..") {
            continue;
        }

        if norm.starts_with("bin/") || norm.contains("/bin/") {
            let low = file_name.to_ascii_lowercase();
            if low.ends_with(".bin") {
                let label = format!("bin/{file_name}");
                let buf = read_zip_entry_limited(entry, 16 * 1024 * 1024, &label)?;
                write_file_atomic(&data_bin_dest.join(file_name), &buf, false)?;
                // Also mirror .bin into bin_dest so exe-relative lookups work too.
                let _ = write_file_atomic(&bin_dest.join(file_name), &buf, false);
            }
        } else if (norm.starts_with("lua/") || norm.contains("/lua/")) && file_name.to_ascii_lowercase().ends_with(".lua") {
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
        }
    }

    // Ensure default user lists exist so Flowseal strategies referencing *-user.txt never fail.
    for (fname, default_body) in [
        ("ipset-exclude-user.txt", "203.0.113.113/32\n"),
        ("list-general-user.txt", "domain.example.abc\n"),
        ("list-exclude-user.txt", "domain.example.abc\n"),
    ] {
        let p = lists_dest.join(fname);
        if !p.exists() {
            if let Err(err) = std::fs::write(&p, default_body) {
                tracing::warn!(%err, path = %p.display(), "zapret: failed to write default user list");
            }
        }
    }

    // Drop binaries left by older installs that bundled Flowseal's own winws2.
    if let Ok(existing) = std::fs::read_dir(&bin_dest) {
        for entry in existing.flatten() {
            let path = entry.path();
            let low = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if path.is_file() && (low.ends_with(".exe") || low.ends_with(".dll") || low.ends_with(".sys")) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    let meta = json!({
        "repo": FLOWSEAL_REPO,
        "tag": tag,
        "asset": asset_name,
        "digest": digest,
        "installedAt": now_unix(),
    });
    if let Err(err) = write_file_atomic(
        &data_dir.join("zapret/.flowseal_meta.json"),
        &serde_json::to_vec_pretty(&meta).unwrap_or_default(),
        false,
    ) {
        tracing::warn!(%err, "zapret: failed to write .flowseal_meta.json");
    }
    Ok(tag)
}

/// Reads installed version tag from metadata stamp file.
pub fn installed_tag(data_dir: &Path, flavor: ZapretFlavor) -> String {
    let fname = match flavor {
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

/// Checks GitHub release update status for `zapret2` and (on Windows) `flowseal`.
pub fn check_updates(bin_dir: &Path, data_dir: &Path) -> Value {
    let agent = http_agent();

    let check_one = |flavor: ZapretFlavor, repo: &str, installed: bool, select_fn: AssetSelector| -> Value {
        let meta_name = match flavor {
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

        if flavor == ZapretFlavor::Flowseal && !cfg!(windows) {
            obj["status"] = json!("windows-only");
            return obj;
        }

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
                        obj["status"] = json!(if avail { "update-available" } else { "up-to-date" });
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

    let zapret2_installed = zapret2_binary_path(bin_dir).is_some();
    let flowseal_installed = data_dir.join("zapret/.flowseal_meta.json").is_file();

    json!({
        "checkedAt": now_unix(),
        "zapret2": check_one(ZapretFlavor::Zapret2, ZAPRET2_REPO, zapret2_installed, select_zapret2_zip),
        "flowseal": check_one(ZapretFlavor::Flowseal, FLOWSEAL_REPO, flowseal_installed, select_flowseal_zip),
    })
}

pub fn zapret2_binary_path(bin_dir: &Path) -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) { "winws2.exe" } else { "nfqws2" };
    let p = bin_dir.join("zapret2").join(name);
    p.is_file().then_some(p)
}

pub fn flowseal_binary_path(bin_dir: &Path) -> Option<std::path::PathBuf> {
    if !cfg!(windows) {
        return None;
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
