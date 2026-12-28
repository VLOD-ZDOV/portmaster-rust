//! Process lifecycle management for `nfqws2` (Linux) and `winws2.exe` (Windows).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use crate::downloader::{byedpi_binary_path, flowseal_binary_path, zapret2_binary_path};
use crate::iptables_linux::cleanup_iptables;
#[cfg(target_os = "linux")]
use crate::iptables_linux::{apply_slot_rules, AUTOTUNE_QNUM, ZAPRET_MARK_BASE};
use crate::model::{ActiveSlotInfo, ZapretFlavor, ZapretProfile};
use crate::{Error, Result};

struct RunningChild {
    child: Child,
    pid: u32,
    stderr_tail: Arc<Mutex<Vec<String>>>,
}

impl Drop for RunningChild {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            self.kill_and_wait();
        }
    }
}

impl RunningChild {
    fn kill_and_wait(&mut self) {
        if let Err(error) = self.child.kill() {
            if !matches!(self.child.try_wait(), Ok(Some(_))) {
                tracing::debug!(pid = self.pid, %error, "zapret: failed to kill child process");
            }
        }
        #[cfg(windows)]
        {
            if matches!(self.child.try_wait(), Ok(None)) {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let pid = self.pid;
                if let Err(error) = Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &pid.to_string()])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                {
                    tracing::debug!(pid, %error, "zapret: taskkill failed");
                }
            }
        }
        if let Err(error) = self.child.wait() {
            tracing::debug!(pid = self.pid, %error, "zapret: failed to wait for child process");
        }
    }
}

fn format_exit_status(status: std::process::ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("exit code {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return format!("signal {sig}");
        }
    }
    "unknown termination status".to_string()
}

fn format_exit_error(
    label: &str,
    status: std::process::ExitStatus,
    stderr: &Arc<Mutex<Vec<String>>>,
) -> String {
    let status_desc = format_exit_status(status);
    let tail = stderr
        .lock()
        .map(|lines| lines.join(" | "))
        .unwrap_or_default();
    if tail.is_empty() {
        format!("zapret ({label}) exited immediately ({status_desc})")
    } else {
        format!("zapret ({label}) exited ({status_desc}): {tail}")
    }
}

/// Slot specification passed to [`ZapretManager::start_slots`].
#[derive(Debug, Clone)]
pub struct SlotSpec {
    pub slot: u8,
    pub profile: ZapretProfile,
    pub apps_count: usize,
    pub is_global: bool,
    pub process_names: Vec<String>,
    pub app_ids: Vec<String>,
}

struct ManagerInner {
    running: bool,
    children: Vec<RunningChild>,
    native_handles: Vec<crate::native_dpi::NativeDpiHandle>,
    slots: Vec<ActiveSlotInfo>,
    /// `(slot, tcp_ports, udp_ports)` of the applied Linux iptables rules.
    ipt_slots: Vec<(u8, String, String)>,
    error: Option<String>,
}

type ApplistCache = HashMap<PathBuf, (u64, Option<std::time::SystemTime>, bool)>;

/// Manages `nfqws2` / `winws2.exe` processes and tracks active PIDs for firewall exemption.
pub struct ZapretManager {
    bin_dir: PathBuf,
    data_dir: PathBuf,
    active_pids: Arc<RwLock<HashSet<u32>>>,
    running: AtomicBool,
    inner: Mutex<ManagerInner>,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    applist_probe_cache: Mutex<ApplistCache>,
}

impl ZapretManager {
    pub fn new(
        bin_dir: PathBuf,
        data_dir: PathBuf,
        active_pids: Arc<RwLock<HashSet<u32>>>,
    ) -> Self {
        Self {
            bin_dir,
            data_dir,
            active_pids,
            running: AtomicBool::new(false),
            inner: Mutex::new(ManagerInner {
                running: false,
                children: Vec::new(),
                native_handles: Vec::new(),
                slots: Vec::new(),
                ipt_slots: Vec::new(),
                error: None,
            }),
            applist_probe_cache: Mutex::new(HashMap::new()),
        }
    }

    /// Probes whether the installed Windows binary supports `--applist` process filtering.
    pub fn supports_applist(&self, flavor: ZapretFlavor) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;

            let bin = match flavor {
                ZapretFlavor::Native | ZapretFlavor::ByeDpi => return false,
                ZapretFlavor::Zapret2 => zapret2_binary_path(&self.bin_dir),
                ZapretFlavor::Flowseal => flowseal_binary_path(&self.bin_dir),
            };
            let Some(bin) = bin else {
                return false;
            };
            let meta = match std::fs::metadata(&bin) {
                Ok(m) => m,
                Err(_) => return false,
            };
            let sig = (meta.len(), meta.modified().ok());
            if let Ok(cache) = self.applist_probe_cache.lock() {
                if let Some(&(len, mtime, supported)) = cache.get(&bin) {
                    if len == sig.0 && mtime == sig.1 {
                        return supported;
                    }
                }
            }

            let supported = match Command::new(&bin)
                .arg("--help")
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                Ok(out) => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    stdout.contains("--applist") || stderr.contains("--applist")
                }
                Err(error) => {
                    tracing::debug!(%error, path = %bin.display(), "zapret: failed to probe --applist support");
                    false
                }
            };
            if let Ok(mut cache) = self.applist_probe_cache.lock() {
                cache.insert(bin, (sig.0, sig.1, supported));
            }
            supported
        }
        #[cfg(not(windows))]
        {
            let _ = flavor;
            false
        }
    }

    /// Re-installs the iptables rules of the running slots. Portmaster flushes its
    /// own chains when interception (re)starts, which removes the Zapret rules
    /// placed inside them while `nfqws2` keeps running.
    pub fn reapply_iptables(&self) {
        #[cfg(target_os = "linux")]
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.running && !guard.ipt_slots.is_empty() {
                if let Err(err) = apply_slot_rules(&guard.ipt_slots) {
                    self.stop_locked(&mut guard);
                    guard.error = Some(err.to_string());
                    tracing::error!(%err, "failed to restore Zapret rules");
                }
            }
        }
    }

    pub fn active_pids_handle(&self) -> Arc<RwLock<HashSet<u32>>> {
        Arc::clone(&self.active_pids)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn set_running_for_test(&self, running: bool) {
        self.running.store(running, Ordering::Release);
    }

    pub fn pids(&self) -> Vec<u32> {
        self.active_pids
            .read()
            .map(|s| {
                let mut v: Vec<u32> = s.iter().copied().collect();
                v.sort_unstable();
                v
            })
            .unwrap_or_default()
    }

    pub fn active_slots(&self) -> Vec<ActiveSlotInfo> {
        self.inner
            .lock()
            .map(|g| g.slots.clone())
            .unwrap_or_default()
    }

    pub fn last_error(&self) -> Option<String> {
        self.inner.lock().ok().and_then(|g| g.error.clone())
    }

    pub(crate) fn record_error(&self, error: String) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).error = Some(error);
    }

    fn stop_locked(&self, guard: &mut ManagerInner) {
        for mut ch in guard.children.drain(..) {
            ch.kill_and_wait();
        }
        for mut h in guard.native_handles.drain(..) {
            h.stop();
        }
        guard.running = false;
        self.running.store(false, Ordering::Release);
        guard.slots.clear();
        let had_rules = !guard.ipt_slots.is_empty();
        guard.ipt_slots.clear();
        if let Ok(mut pids) = self.active_pids.write() {
            pids.clear();
        }
        if had_rules {
            cleanup_iptables();
        }
    }

    /// Stops all managed Zapret processes and removes Linux iptables rules.
    pub fn stop(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.stop_locked(&mut guard);
    }

    /// Resolve engine resources before launch. Missing files invalidate the strategy.
    pub fn prepare_profile_args(
        &self,
        profile: &ZapretProfile,
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Result<Vec<String>> {
        let zapret2_data = self.data_dir.join("zapret").join("zapret2");
        let lua_dir = zapret2_data.join("lua");
        let fake_dir = zapret2_data.join("fake");
        let ensure_sep = |p: &Path| -> String {
            let mut s = p.to_string_lossy().into_owned();
            if !s.ends_with('/') && !s.ends_with('\\') {
                s.push(std::path::MAIN_SEPARATOR);
            }
            s
        };
        let lua_prefix = ensure_sep(&lua_dir);
        let fake_prefix = ensure_sep(&fake_dir);

        let mut expanded = Vec::with_capacity(profile.args.len());
        for raw in &profile.args {
            let mut arg = raw
                .replace("{LUA}", &lua_prefix)
                .replace("{FAKE}", &fake_prefix);
            if let Some((name, path)) = arg.strip_prefix("--blob=").and_then(|v| v.split_once(":@"))
            {
                let path = path.trim_matches('"');
                crate::downloader::require_file(Path::new(path))?;
                arg = format!("--blob={name}:@{path}");
            }
            if let Some(path) = arg.strip_prefix("--lua-init=@") {
                let path = path.trim_matches('"');
                crate::downloader::require_file(Path::new(path))?;
                arg = format!("--lua-init=@{path}");
            }
            expanded.push(arg);
        }

        // Persist per-profile hostlist + global include/exclude hostlists to disk.
        let runtime_dir = self.data_dir.join("zapret").join("runtime");
        std::fs::create_dir_all(&runtime_dir).map_err(|e| Error::Process(e.to_string()))?;
        let mut merged_hosts: Vec<String> = profile.hostlist.clone();
        for h in custom_hostlist {
            let t = h.trim();
            if !t.is_empty() && !merged_hosts.iter().any(|x| x == t) {
                merged_hosts.push(t.to_string());
            }
        }
        let hostlist_file = if !merged_hosts.is_empty() {
            let p = runtime_dir.join(format!("hostlist-{}.txt", sanitize_id(&profile.id)));
            std::fs::write(&p, format!("{}\n", merged_hosts.join("\n")))
                .map_err(|e| Error::Process(e.to_string()))?;
            Some(p)
        } else {
            None
        };

        let exclude_file = if !exclude_hostlist.is_empty() {
            let clean: Vec<&str> = exclude_hostlist
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !clean.is_empty() {
                let p = runtime_dir.join("hostlist-exclude-custom.txt");
                std::fs::write(&p, format!("{}\n", clean.join("\n")))
                    .map_err(|e| Error::Process(e.to_string()))?;
                Some(p)
            } else {
                None
            }
        } else {
            None
        };

        if hostlist_file.is_some() || exclude_file.is_some() {
            let mut with_lists: Vec<String> = Vec::with_capacity(expanded.len() + 8);
            for section in expanded.split(|a| a == "--new") {
                if !with_lists.is_empty() {
                    with_lists.push("--new".to_string());
                }
                with_lists.extend(section.iter().cloned());
                if !section_supports_hostlist(section) {
                    continue;
                }
                if let Some(ref hf) = hostlist_file {
                    with_lists.push(format!("--hostlist={}", hf.display()));
                }
                if let Some(ref ef) = exclude_file {
                    with_lists.push(format!("--hostlist-exclude={}", ef.display()));
                }
            }
            return Ok(with_lists);
        }

        Ok(expanded)
    }

    /// Builds `ciadpi` arguments enforcing loopback bind address/port, concurrency,
    /// domain resolution policy, global exclude hostlist, and per-profile hostlists.
    pub fn prepare_byedpi_args(
        &self,
        profile: &ZapretProfile,
        port: u16,
        max_conn: u16,
        allow_domain: bool,
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Result<Vec<String>> {
        let mut out = vec![
            "-i".to_string(),
            "127.0.0.1".to_string(),
            "-p".to_string(),
            port.to_string(),
        ];

        let mut has_max_conn = false;
        let mut has_no_domain = false;
        let mut filtered: Vec<String> = Vec::with_capacity(profile.args.len());
        let mut iter = profile.args.iter();
        while let Some(arg) = iter.next() {
            if arg == "-i" || arg == "--ip" || arg == "-p" || arg == "--port" {
                let _ = iter.next();
                continue;
            }
            if arg.starts_with("--ip=") || arg.starts_with("--port=") {
                continue;
            }
            if (arg.starts_with("-i") && arg.len() > 2) || (arg.starts_with("-p") && arg.len() > 2)
            {
                continue;
            }
            if arg == "-c" || arg == "--max-conn" {
                has_max_conn = true;
                filtered.push(arg.clone());
                if let Some(v) = iter.next() {
                    filtered.push(v.clone());
                }
                continue;
            }
            if arg.starts_with("--max-conn=") || (arg.starts_with("-c") && arg.len() > 2) {
                has_max_conn = true;
                filtered.push(arg.clone());
                continue;
            }
            if arg == "-N" || arg == "--no-domain" {
                has_no_domain = true;
                filtered.push(arg.clone());
                continue;
            }
            filtered.push(arg.clone());
        }

        if !has_max_conn {
            out.push("-c".to_string());
            out.push(max_conn.to_string());
        }
        if !allow_domain && !has_no_domain {
            out.push("-N".to_string());
        }

        // Partition leading global pre-group flags from desync group arguments so
        // injected exclude rules sit after global flags and before the first group.
        let mut global_flags: Vec<String> = Vec::new();
        let mut group_tokens: Vec<String> = Vec::new();
        let mut in_groups = false;
        let mut i = 0;
        while i < filtered.len() {
            let tok = &filtered[i];
            if !in_groups {
                if byedpi_is_global_value_flag(tok) {
                    global_flags.push(tok.clone());
                    if i + 1 < filtered.len() {
                        global_flags.push(filtered[i + 1].clone());
                        i += 2;
                        continue;
                    }
                    i += 1;
                    continue;
                }
                if byedpi_is_global_eq_or_bool_flag(tok) {
                    global_flags.push(tok.clone());
                    i += 1;
                    continue;
                }
                in_groups = true;
            }
            group_tokens.push(tok.clone());
            i += 1;
        }
        out.extend(global_flags);

        let runtime_dir = self.data_dir.join("zapret").join("runtime");
        std::fs::create_dir_all(&runtime_dir).map_err(|e| Error::Process(e.to_string()))?;
        // Expand `{DISCORD_UDP_FAKE}` to a generated 74-byte Discord IP Discovery packet file.
        if group_tokens
            .iter()
            .any(|t| t.contains("{DISCORD_UDP_FAKE}"))
        {
            let fake_path = runtime_dir.join("byedpi-discord-udp.bin");
            if !fake_path.is_file() {
                let mut payload = [0u8; 74];
                payload[0] = 0x00;
                payload[1] = 0x01; // request
                payload[2] = 0x00;
                payload[3] = 0x46; // length = 70
                payload[7] = 0x01; // synthetic SSRC
                std::fs::write(&fake_path, payload).map_err(|e| Error::Process(e.to_string()))?;
            }
            if fake_path.is_file() {
                let path_str = fake_path.to_string_lossy();
                for tok in &mut group_tokens {
                    if tok.contains("{DISCORD_UDP_FAKE}") {
                        *tok = tok.replace("{DISCORD_UDP_FAKE}", &path_str);
                    }
                }
            }
        }

        let clean_excludes: Vec<&str> = exclude_hostlist
            .iter()
            .map(|s| s.trim().trim_end_matches('.'))
            .filter(|s| !s.is_empty())
            .collect();
        if !clean_excludes.is_empty() {
            let exclude_path = runtime_dir.join("byedpi-exclude.txt");
            std::fs::write(&exclude_path, format!("{}\n", clean_excludes.join("\n")))
                .map_err(|e| Error::Process(e.to_string()))?;
            out.extend([
                "-H".into(),
                exclude_path.to_string_lossy().into_owned(),
                "-A".into(),
                "none".into(),
            ]);
        }

        let hostlist_path = if !profile.hostlist.is_empty() || !custom_hostlist.is_empty() {
            let mut merged: Vec<String> = Vec::new();
            for h in profile.hostlist.iter().chain(custom_hostlist.iter()) {
                let t = h.trim().trim_end_matches('.');
                if !t.is_empty() && !merged.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                    merged.push(t.to_string());
                }
            }
            if !merged.is_empty() {
                let p =
                    runtime_dir.join(format!("byedpi-hostlist-{}.txt", sanitize_id(&profile.id)));
                std::fs::write(&p, format!("{}\n", merged.join("\n")))
                    .map_err(|e| Error::Process(e.to_string()))?;
                Some(p.to_string_lossy().into_owned())
            } else {
                None
            }
        } else {
            None
        };

        if let Some(ref hf) = hostlist_path {
            let groups = split_byedpi_groups(&group_tokens);
            let mut injected_any = false;
            for (sep, body) in groups {
                out.extend(sep);
                let has_hosts = body.iter().any(|t| {
                    t == "-H"
                        || t == "--hosts"
                        || t.starts_with("--hosts=")
                        || (t.starts_with("-H") && t.len() > 2)
                });
                let is_udp_only = byedpi_group_is_udp_only(&body);
                if !has_hosts && !is_udp_only {
                    out.push("-H".to_string());
                    out.push(hf.clone());
                    injected_any = true;
                }
                out.extend(body);
            }
            if injected_any {
                out.push("-A".to_string());
                out.push("none".to_string());
            }
        } else {
            out.extend(group_tokens);
        }

        Ok(out)
    }

    /// Flowseal's `blobs.lua` resolves `*.bin` relative to the working directory,
    /// so its data dir must stay the cwd when the shared zapret2 binary is used.
    fn work_dir_for(&self, flavor: ZapretFlavor, binary: &Path) -> PathBuf {
        if flavor == ZapretFlavor::Flowseal {
            let flowseal_bin = self.data_dir.join("zapret").join("flowseal").join("bin");
            if flowseal_bin.is_dir() {
                return flowseal_bin;
            }
        }
        binary
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.bin_dir.clone())
    }

    fn spawn_binary(
        &self,
        binary: &Path,
        work_dir: Option<&Path>,
        args: &[String],
        tag: &str,
    ) -> Result<RunningChild> {
        let mut cmd = Command::new(binary);
        cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Some(wd) = work_dir {
            cmd.current_dir(wd);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| Error::Process(format!("failed to start {}: {e}", binary.display())))?;
        let pid = child.id();
        let label = tag.to_string();
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(stdout) = child.stdout.take() {
            let lbl = label.clone();
            let tail_buf = Arc::clone(&stderr_tail);
            thread::spawn(move || {
                for line in BufReader::new(stdout)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    tracing::debug!(target: "zapret", %lbl, pid, "{line}");
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        if let Ok(mut buf) = tail_buf.lock() {
                            if buf.len() >= 20 {
                                buf.remove(0);
                            }
                            buf.push(trimmed.to_string());
                        }
                    }
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let tail_buf = Arc::clone(&stderr_tail);
            thread::spawn(move || {
                for line in BufReader::new(stderr)
                    .lines()
                    .map_while(std::result::Result::ok)
                {
                    tracing::warn!(target: "zapret", %label, pid, "{line}");
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        if let Ok(mut buf) = tail_buf.lock() {
                            if buf.len() >= 20 {
                                buf.remove(0);
                            }
                            buf.push(trimmed.to_string());
                        }
                    }
                }
            });
        }
        Ok(RunningChild {
            child,
            pid,
            stderr_tail,
        })
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    fn build_windows_single_args(
        &self,
        slot: &SlotSpec,
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Result<Vec<String>> {
        let mut args = Vec::new();
        let has_wf = slot
            .profile
            .args
            .iter()
            .any(|a| a.starts_with("--wf-tcp") || a.starts_with("--wf-udp"));
        if !has_wf {
            if !slot.profile.tcp_ports.is_empty() {
                args.push(format!("--wf-tcp-out={}", slot.profile.tcp_ports));
                if slot.profile.args.iter().any(|a| a.contains("autottl")) {
                    args.push(format!("--wf-tcp-in={}", slot.profile.tcp_ports));
                }
            }
            if !slot.profile.udp_ports.is_empty() {
                args.push(format!("--wf-udp-out={}", slot.profile.udp_ports));
            }
        }
        args.extend(self.prepare_profile_args(&slot.profile, custom_hostlist, exclude_hostlist)?);
        Ok(args)
    }

    /// Combines disabled-app exclusions, per-app strategy slots, and the optional global
    /// strategy into a single `winws2` command line using `--applist` and `--filter-applist`.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    fn build_windows_applist_args(
        &self,
        slots: &[SlotSpec],
        disabled_processes: &[String],
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Result<(Vec<String>, Vec<SlotSpec>)> {
        let global_slot = slots.iter().find(|s| s.is_global).cloned();
        let mut per_app_slots: Vec<SlotSpec> = Vec::new();
        for s in slots {
            if s.is_global {
                continue;
            }
            if s.process_names.is_empty() {
                tracing::warn!(
                    slot = s.slot,
                    profile = %s.profile.id,
                    "zapret: skipping Windows per-app slot without extracted process names"
                );
                continue;
            }
            per_app_slots.push(s.clone());
        }

        if global_slot.is_none() && per_app_slots.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }

        let normalized_disabled: Vec<String> = {
            let mut v = Vec::new();
            for p in disabled_processes {
                let lc = p.trim().to_ascii_lowercase();
                if !lc.is_empty() && !v.contains(&lc) {
                    v.push(lc);
                }
            }
            v
        };

        if let Some(gs) = global_slot
            .as_ref()
            .filter(|_| per_app_slots.is_empty() && normalized_disabled.is_empty())
        {
            let args = self.build_windows_single_args(gs, custom_hostlist, exclude_hostlist)?;
            return Ok((args, vec![gs.clone()]));
        }

        // Prepare each slot independently so per-profile hostlists and placeholders resolve cleanly.
        let mut ordered_slots: Vec<SlotSpec> = Vec::with_capacity(per_app_slots.len() + 1);
        for s in &per_app_slots {
            ordered_slots.push(s.clone());
        }
        if let Some(gs) = &global_slot {
            ordered_slots.push(gs.clone());
        }

        let mut wf_tcp_out: Vec<String> = Vec::new();
        let mut wf_tcp_in: Vec<String> = Vec::new();
        let mut wf_udp_out: Vec<String> = Vec::new();
        let mut wf_udp_in: Vec<String> = Vec::new();
        let mut lua_init_files: Vec<String> = Vec::new();
        let mut lua_init_inline: Vec<String> = Vec::new();
        let mut blobs: Vec<(String, String)> = Vec::new();
        let mut other_globals: Vec<String> = Vec::new();
        let mut user_applists: Vec<String> = Vec::new();

        let mut slot_sections: Vec<Vec<Vec<String>>> = Vec::with_capacity(ordered_slots.len());
        let mut used_templates: HashSet<String> = HashSet::new();

        for slot in &ordered_slots {
            let prepared =
                self.prepare_profile_args(&slot.profile, custom_hostlist, exclude_hostlist)?;
            let has_wf = prepared
                .iter()
                .any(|a| a.starts_with("--wf-tcp") || a.starts_with("--wf-udp"));
            if !has_wf {
                if !slot.profile.tcp_ports.is_empty() {
                    wf_tcp_out.push(slot.profile.tcp_ports.clone());
                    if prepared.iter().any(|a| a.contains("autottl")) {
                        wf_tcp_in.push(slot.profile.tcp_ports.clone());
                    }
                }
                if !slot.profile.udp_ports.is_empty() {
                    wf_udp_out.push(slot.profile.udp_ports.clone());
                }
            }

            let raw_sections = split_into_profile_sections(&prepared);
            let mut blob_renames: Vec<(String, String)> = Vec::new();
            let mut kept_sections: Vec<Vec<String>> = Vec::with_capacity(raw_sections.len());

            for section in raw_sections {
                let mut local_args: Vec<String> = Vec::new();
                let mut iter = section.into_iter();
                while let Some(arg) = iter.next() {
                    if let Some(val) = take_opt_val(&arg, "--lua-init", &mut iter) {
                        if val.starts_with('@') {
                            push_unique(&mut lua_init_files, format!("--lua-init={val}"));
                        } else {
                            push_unique(&mut lua_init_inline, format!("--lua-init={val}"));
                        }
                        continue;
                    }
                    if let Some(val) = take_opt_val(&arg, "--blob", &mut iter) {
                        if let Some((bname, bspec)) = val.split_once(':') {
                            let chosen = register_blob(&mut blobs, bname, bspec, slot.slot);
                            if chosen != bname {
                                blob_renames.push((bname.to_string(), chosen));
                            }
                        } else {
                            push_unique(&mut other_globals, format!("--blob={val}"));
                        }
                        continue;
                    }
                    if let Some(val) = take_opt_val(&arg, "--wf-tcp-out", &mut iter) {
                        wf_tcp_out.push(val);
                        continue;
                    }
                    if let Some(val) = take_opt_val(&arg, "--wf-tcp-in", &mut iter) {
                        wf_tcp_in.push(val);
                        continue;
                    }
                    if let Some(val) = take_opt_val(&arg, "--wf-udp-out", &mut iter) {
                        wf_udp_out.push(val);
                        continue;
                    }
                    if let Some(val) = take_opt_val(&arg, "--wf-udp-in", &mut iter) {
                        wf_udp_in.push(val);
                        continue;
                    }
                    if let Some(val) = take_opt_val(&arg, "--applist", &mut iter) {
                        push_unique(&mut user_applists, format!("--applist={val}"));
                        continue;
                    }
                    if arg == "--ctrack-disable" || arg.starts_with("--ctrack-disable=") {
                        let disables = arg
                            .strip_prefix("--ctrack-disable=")
                            .map(|v| v != "0")
                            .unwrap_or(true);
                        if disables {
                            tracing::warn!(
                                profile = %slot.profile.id,
                                "zapret: stripping --ctrack-disable because Windows --applist requires conntrack"
                            );
                            continue;
                        }
                        push_unique(&mut other_globals, arg);
                        continue;
                    }
                    if let Some(global_opt) = take_other_winws_global(&arg, &mut iter) {
                        push_unique(&mut other_globals, global_opt);
                        continue;
                    }
                    local_args.push(arg);
                }

                if !local_args.is_empty() {
                    if !blob_renames.is_empty() {
                        for tok in &mut local_args {
                            for (old_name, new_name) in &blob_renames {
                                *tok = rewrite_blob_ref_in_arg(tok, old_name, new_name);
                            }
                        }
                    }
                    kept_sections.push(local_args);
                }
            }

            if kept_sections.is_empty() && !slot.profile.args.is_empty() {
                kept_sections.push(Vec::new());
            }

            // winws2 rejects duplicate template names, and multiple slots often
            // share the same strategy profile/templates. Rename collisions per slot.
            let declared: Vec<Option<String>> = kept_sections
                .iter()
                .map(|s| section_template_name(s))
                .collect();
            let slot_names: HashSet<String> = declared.iter().flatten().cloned().collect();
            let mut seen_declared: HashSet<String> = HashSet::new();
            let mut template_renames: Vec<(String, String)> = Vec::new();
            for name in declared.into_iter().flatten() {
                if !seen_declared.insert(name.clone()) {
                    continue;
                }
                if used_templates.insert(name.clone()) {
                    continue;
                }
                let mut candidate = format!("{name}_s{}", slot.slot);
                let mut suffix = 2usize;
                while used_templates.contains(&candidate) || slot_names.contains(&candidate) {
                    candidate = format!("{name}_s{}_{}", slot.slot, suffix);
                    suffix += 1;
                }
                used_templates.insert(candidate.clone());
                template_renames.push((name, candidate));
            }
            if !template_renames.is_empty() {
                rename_template_refs(&mut kept_sections, &template_renames);
            }
            slot_sections.push(kept_sections);
        }

        // Write runtime applist files and build preamble flags.
        let runtime_dir = self.data_dir.join("zapret").join("runtime");
        if let Err(error) = std::fs::create_dir_all(&runtime_dir) {
            tracing::warn!(%error, path = %runtime_dir.display(), "zapret: failed to create runtime dir for applists");
        } else if let Ok(entries) = std::fs::read_dir(&runtime_dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.starts_with("applist-") && name.ends_with(".txt") {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }

        // Log ambiguous overlaps between disabled apps and per-app slots.
        let mut seen_procs: HashMap<String, String> = HashMap::new();
        if global_slot.is_some() {
            for proc_name in &normalized_disabled {
                seen_procs.insert(proc_name.clone(), "disabled".to_string());
            }
        }
        for s in &per_app_slots {
            for proc_name in &s.process_names {
                if let Some(prev) = seen_procs.get(proc_name) {
                    tracing::warn!(
                        process = %proc_name,
                        first = %prev,
                        second = %format!("slot-{}", s.slot),
                        "zapret: Windows --applist matches by exe basename; process overlaps multiple rules"
                    );
                } else {
                    seen_procs.insert(proc_name.clone(), format!("slot-{}", s.slot));
                }
            }
        }

        let mut args: Vec<String> = Vec::new();
        let tcp_out_merged = merge_port_specs(&wf_tcp_out);
        let tcp_in_merged = merge_port_specs(&wf_tcp_in);
        let udp_out_merged = merge_port_specs(&wf_udp_out);
        let udp_in_merged = merge_port_specs(&wf_udp_in);

        if !tcp_out_merged.is_empty() {
            args.push(format!("--wf-tcp-out={tcp_out_merged}"));
        }
        if !tcp_in_merged.is_empty() {
            args.push(format!("--wf-tcp-in={tcp_in_merged}"));
        }
        if !udp_out_merged.is_empty() {
            args.push(format!("--wf-udp-out={udp_out_merged}"));
        }
        if !udp_in_merged.is_empty() {
            args.push(format!("--wf-udp-in={udp_in_merged}"));
        }
        args.extend(other_globals);

        if global_slot.is_some() && !normalized_disabled.is_empty() {
            let path = runtime_dir.join("applist-disabled.txt");
            if let Err(error) =
                std::fs::write(&path, format!("{}\n", normalized_disabled.join("\n")))
            {
                tracing::warn!(%error, path = %path.display(), "zapret: failed to write disabled applist file");
            } else {
                args.push(format!("--applist=pm_disabled:@{}", path.to_string_lossy()));
            }
        }

        let mut per_app_list_names: Vec<String> = Vec::with_capacity(per_app_slots.len());
        let mut active_per_app_slots: Vec<bool> = vec![false; per_app_slots.len()];
        for (idx, s) in per_app_slots.iter().enumerate() {
            let list_name = format!("pm_slot_{}", s.slot);
            let path = runtime_dir.join(format!("applist-slot-{}.txt", s.slot));
            let mut sorted_names: Vec<String> = s
                .process_names
                .iter()
                .map(|p| p.trim().to_ascii_lowercase())
                .filter(|p| !p.is_empty())
                .collect();
            sorted_names.sort();
            sorted_names.dedup();
            if sorted_names.is_empty() {
                continue;
            }
            if let Err(error) = std::fs::write(&path, format!("{}\n", sorted_names.join("\n"))) {
                tracing::warn!(%error, path = %path.display(), "zapret: failed to write slot applist file");
                continue;
            }
            args.push(format!("--applist={list_name}:@{}", path.to_string_lossy()));
            per_app_list_names.push(list_name);
            active_per_app_slots[idx] = true;
        }
        args.extend(user_applists);

        args.extend(lua_init_files);
        args.extend(lua_init_inline);
        for (bname, bspec) in blobs {
            args.push(format!("--blob={bname}:{bspec}"));
        }

        // Emit profile sections top-to-bottom joined by `--new`.
        let mut all_sections: Vec<Vec<String>> = Vec::new();
        let mut effective_slots: Vec<SlotSpec> = Vec::new();
        if let Some(gs) = &global_slot {
            effective_slots.push(gs.clone());
        }

        if global_slot.is_some() && !normalized_disabled.is_empty() {
            all_sections.push(vec!["--filter-applist=pm_disabled".to_string()]);
        }

        for (idx, s) in per_app_slots.iter().enumerate() {
            if !active_per_app_slots[idx] {
                continue;
            }
            effective_slots.push(s.clone());
            let list_name = format!("pm_slot_{}", s.slot);
            for mut sec in slot_sections[idx].clone() {
                let is_template = sec
                    .iter()
                    .any(|a| a == "--template" || a.starts_with("--template="));
                let has_applist_filter = sec
                    .iter()
                    .any(|a| a == "--filter-applist" || a.starts_with("--filter-applist="));
                if !is_template && !has_applist_filter {
                    sec.push(format!("--filter-applist={list_name}"));
                }
                all_sections.push(sec);
            }
        }

        if let Some(_gs) = &global_slot {
            if !per_app_list_names.is_empty() {
                all_sections.push(vec![format!(
                    "--filter-applist={}",
                    per_app_list_names.join(",")
                )]);
            }
            if let Some(global_secs) = slot_sections.last() {
                for sec in global_secs {
                    if !sec.is_empty() {
                        all_sections.push(sec.clone());
                    }
                }
            }
        }

        for (idx, sec) in all_sections.into_iter().enumerate() {
            if idx > 0 {
                args.push("--new".to_string());
            }
            args.extend(sec);
        }

        Ok((args, effective_slots))
    }

    /// Starts Zapret for the given active slots.
    pub fn start_slots(
        &self,
        flavor: ZapretFlavor,
        slots: &[SlotSpec],
        disabled_processes: &[String],
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Result<()> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.stop_locked(&mut guard);
        guard.error = None;
        if slots.is_empty() {
            return Ok(());
        }

        let binary_for = |engine: ZapretFlavor| {
            match engine {
                ZapretFlavor::Native => None,
                ZapretFlavor::ByeDpi => byedpi_binary_path(&self.bin_dir),
                ZapretFlavor::Zapret2 => zapret2_binary_path(&self.bin_dir),
                ZapretFlavor::Flowseal => flowseal_binary_path(&self.bin_dir),
            }
            .ok_or_else(|| {
                Error::Process(format!(
                    "{} binary is not installed; download it first",
                    engine.as_str()
                ))
            })
        };

        // Linux can mix NFQUEUE engines and SOCKS slots. On Windows, Native Rust
        // and ByeDPI run in userspace per-slot without WinDivert conflicts.
        if cfg!(target_os = "linux") || flavor.uses_local_proxy() {
            let mut used_ports = HashSet::new();
            let mut children = Vec::with_capacity(slots.len());
            let mut child_infos = Vec::with_capacity(slots.len());
            let mut native_handles = Vec::new();
            let mut infos = Vec::with_capacity(slots.len());
            #[cfg(target_os = "linux")]
            let mut native = Vec::new();
            for spec in slots {
                let engine = spec.profile.flavor;
                if engine == ZapretFlavor::Native {
                    let port = allocate_loopback_port(10810 + u16::from(spec.slot), &used_ports)?;
                    used_ports.insert(port);
                    let mut hosts = spec.profile.hostlist.clone();
                    for h in custom_hostlist {
                        if !hosts.iter().any(|x| x.eq_ignore_ascii_case(h)) {
                            hosts.push(h.clone());
                        }
                    }
                    let cfg = crate::native_dpi::NativeDpiConfig::from_args(
                        &spec.profile.args,
                        hosts,
                        exclude_hostlist.to_vec(),
                    )
                    .with_sticky_cache(self.data_dir.join("zapret").join("native_sticky.json"));
                    let handle = crate::native_dpi::NativeDpiHandle::start(cfg, port)
                        .inspect_err(|e| guard.error = Some(e.to_string()))?;
                    let actual_port = handle.port;
                    infos.push(ActiveSlotInfo {
                        slot: spec.slot,
                        qnum: 0,
                        mark: 0,
                        port: actual_port,
                        flavor: engine.as_str().to_string(),
                        is_global: spec.is_global,
                        profile_id: spec.profile.id.clone(),
                        profile_name: spec.profile.name.clone(),
                        pid: Some(std::process::id()),
                        apps_count: spec.apps_count,
                        app_ids: spec.app_ids.clone(),
                    });
                    native_handles.push(handle);
                    continue;
                }
                let binary =
                    binary_for(engine).inspect_err(|e| guard.error = Some(e.to_string()))?;
                let (args, wd, port, mark) = if engine.uses_local_proxy() {
                    let port = allocate_loopback_port(10810 + u16::from(spec.slot), &used_ports)?;
                    used_ports.insert(port);
                    let args = self.prepare_byedpi_args(
                        &spec.profile,
                        port,
                        2048,
                        false,
                        custom_hostlist,
                        exclude_hostlist,
                    )?;
                    (args, binary.parent().map(Path::to_path_buf), port, 0u32)
                } else {
                    #[cfg(not(target_os = "linux"))]
                    return Err(Error::InvalidRequest("incompatible per-app engine".into()));
                    #[cfg(target_os = "linux")]
                    {
                        let mark = ZAPRET_MARK_BASE + u32::from(spec.slot);
                        let mut args = vec![format!("--qnum={mark}")];
                        args.extend(self.prepare_profile_args(
                            &spec.profile,
                            custom_hostlist,
                            exclude_hostlist,
                        )?);
                        native.push((
                            spec.slot,
                            spec.profile.tcp_ports.clone(),
                            spec.profile.udp_ports.clone(),
                        ));
                        (args, Some(self.work_dir_for(engine, &binary)), 0, mark)
                    }
                };
                let child = self
                    .spawn_binary(&binary, wd.as_deref(), &args, &spec.profile.id)
                    .inspect_err(|e| guard.error = Some(e.to_string()))?;
                let info = ActiveSlotInfo {
                    slot: spec.slot,
                    qnum: mark as u16,
                    mark,
                    port,
                    flavor: spec.profile.flavor.as_str().to_string(),
                    is_global: spec.is_global,
                    profile_id: spec.profile.id.clone(),
                    profile_name: spec.profile.name.clone(),
                    pid: Some(child.pid),
                    apps_count: spec.apps_count,
                    app_ids: spec.app_ids.clone(),
                };
                infos.push(info.clone());
                child_infos.push(info);
                children.push(child);
            }
            if let Ok(mut pids) = self.active_pids.write() {
                pids.extend(children.iter().map(|c| c.pid));
            }
            let ready = (|| -> Result<()> {
                #[cfg(target_os = "linux")]
                if !native.is_empty() {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
                for (child, info) in children.iter_mut().zip(&child_infos) {
                    if info.port != 0 {
                        wait_for_tcp_ready(
                            info.port,
                            child,
                            &info.profile_id,
                            std::time::Duration::from_secs(2),
                        )?;
                    } else if let Ok(Some(status)) = child.child.try_wait() {
                        return Err(Error::Process(format_exit_error(
                            &info.profile_id,
                            status,
                            &child.stderr_tail,
                        )));
                    }
                }
                #[cfg(target_os = "linux")]
                if !native.is_empty() {
                    apply_slot_rules(&native).map_err(|e| Error::Process(e.to_string()))?;
                }
                Ok(())
            })();
            if let Err(error) = ready {
                if let Ok(mut pids) = self.active_pids.write() {
                    for child in &children {
                        pids.remove(&child.pid);
                    }
                }
                #[cfg(target_os = "linux")]
                if !native.is_empty() {
                    cleanup_iptables();
                }
                guard.error = Some(error.to_string());
                return Err(error);
            }
            guard.children = children;
            guard.native_handles = native_handles;
            guard.slots = infos;
            #[cfg(target_os = "linux")]
            {
                guard.ipt_slots = native;
            }
            guard.running = true;
            self.running.store(true, Ordering::Release);
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            let _ = disabled_processes;
            unreachable!("all Linux slots are launched individually");
        }

        #[cfg(not(target_os = "linux"))]
        {
            let binary = binary_for(flavor)?;
            // Windows (`winws2.exe`): launch a single WinDivert process. When the binary
            // supports `--applist` (zapret2 v1.0.9+), combine disabled, per-app, and global
            // strategies into one process; otherwise fall back to the global strategy only.
            let _ = &exclude_hostlist;
            let use_applist = self.supports_applist(flavor);
            let (args, active_specs, primary_label) = if use_applist {
                let (built_args, active) = self.build_windows_applist_args(
                    slots,
                    disabled_processes,
                    custom_hostlist,
                    exclude_hostlist,
                )?;
                if built_args.is_empty() || active.is_empty() {
                    return Ok(());
                }
                let label = if active.len() == 1 {
                    active[0].profile.id.clone()
                } else {
                    format!("winws2-applist-{}slots", active.len())
                };
                (built_args, active, label)
            } else {
                let Some(global_slot) = slots.iter().find(|s| s.is_global) else {
                    return Ok(());
                };
                let built_args =
                    self.build_windows_single_args(global_slot, custom_hostlist, exclude_hostlist)?;
                (
                    built_args,
                    vec![global_slot.clone()],
                    global_slot.profile.id.clone(),
                )
            };

            let work_dir_buf = self.work_dir_for(flavor, &binary);
            match self.spawn_binary(&binary, Some(&work_dir_buf), &args, &primary_label) {
                Ok(mut rc) => {
                    let pid = rc.pid;
                    if let Ok(mut pids) = self.active_pids.write() {
                        pids.clear();
                        pids.insert(pid);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    if let Ok(Some(status)) = rc.child.try_wait() {
                        let msg = format_exit_error(&primary_label, status, &rc.stderr_tail);
                        rc.kill_and_wait();
                        if let Ok(mut pids) = self.active_pids.write() {
                            pids.clear();
                        }
                        guard.running = false;
                        self.running.store(false, Ordering::Release);
                        guard.slots.clear();
                        guard.error = Some(msg.clone());
                        return Err(Error::Process(msg));
                    }
                    guard.children = vec![rc];
                    guard.slots = active_specs
                        .iter()
                        .map(|s| ActiveSlotInfo {
                            slot: s.slot,
                            qnum: 0,
                            mark: 0,
                            port: 0,
                            flavor: s.profile.flavor.as_str().to_string(),
                            is_global: s.is_global,
                            profile_id: s.profile.id.clone(),
                            profile_name: s.profile.name.clone(),
                            pid: Some(pid),
                            apps_count: s.apps_count,
                            app_ids: s.app_ids.clone(),
                        })
                        .collect();
                    guard.running = true;
                    self.running.store(true, Ordering::Release);
                    Ok(())
                }
                Err(e) => {
                    guard.error = Some(e.to_string());
                    Err(e)
                }
            }
        }
    }

    /// Spawns a temporary in-process Native Rust DPI proxy on an ephemeral loopback port.
    pub fn spawn_native_autotune_candidate(
        &self,
        profile: &ZapretProfile,
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Result<crate::native_dpi::NativeDpiHandle> {
        let mut hosts = profile.hostlist.clone();
        for h in custom_hostlist {
            if !hosts.iter().any(|x| x.eq_ignore_ascii_case(h)) {
                hosts.push(h.clone());
            }
        }
        let cfg = crate::native_dpi::NativeDpiConfig::from_args(
            &profile.args,
            hosts,
            exclude_hostlist.to_vec(),
        );
        crate::native_dpi::NativeDpiHandle::start(cfg, 0)
    }

    /// Spawns a temporary `ciadpi` instance on an ephemeral loopback port for SOCKS5 auto-tuning.
    pub fn spawn_byedpi_autotune_candidate(
        &self,
        profile: &ZapretProfile,
        allow_domain: bool,
        includes: &[String],
        excludes: &[String],
    ) -> Result<(RunningChildHandle, u16)> {
        let binary = byedpi_binary_path(&self.bin_dir)
            .ok_or_else(|| Error::Process("ByeDPI binary (ciadpi) is not installed".into()))?;
        let used = HashSet::new();
        let port = allocate_loopback_port(0, &used)?;
        let args =
            self.prepare_byedpi_args(profile, port, 2048, allow_domain, includes, excludes)?;
        let mut rc = self.spawn_binary(&binary, binary.parent(), &args, "byedpi-autotune")?;
        let pid = rc.pid;
        if let Ok(mut pids) = self.active_pids.write() {
            pids.insert(pid);
        }
        if let Err(err) = wait_for_tcp_ready(
            port,
            &mut rc,
            "byedpi-autotune",
            std::time::Duration::from_millis(500),
        ) {
            rc.kill_and_wait();
            if let Ok(mut pids) = self.active_pids.write() {
                pids.remove(&pid);
            }
            return Err(err);
        }
        Ok((
            RunningChildHandle {
                inner: Some(rc),
                active_pids: Arc::clone(&self.active_pids),
            },
            port,
        ))
    }

    /// Spawns a temporary `nfqws2`/`winws2.exe` instance for auto-tuning a candidate profile.
    pub fn spawn_autotune_candidate(
        &self,
        flavor: ZapretFlavor,
        profile: &ZapretProfile,
        includes: &[String],
        excludes: &[String],
    ) -> Result<RunningChildHandle> {
        let binary = match flavor {
            ZapretFlavor::Native => {
                return Err(Error::InvalidRequest(
                    "use spawn_native_autotune_candidate for Native Rust DPI".into(),
                ))
            }
            ZapretFlavor::ByeDpi => {
                return Err(Error::InvalidRequest(
                    "use spawn_byedpi_autotune_candidate for ByeDPI".into(),
                ));
            }
            ZapretFlavor::Zapret2 => zapret2_binary_path(&self.bin_dir)
                .ok_or_else(|| Error::Process("zapret2 binary is not installed".into()))?,
            ZapretFlavor::Flowseal => flowseal_binary_path(&self.bin_dir)
                .ok_or_else(|| Error::Process("Flowseal zapret binary is not installed".into()))?,
        };

        let mut args = Vec::new();
        #[cfg(target_os = "linux")]
        {
            args.push(format!("--qnum={AUTOTUNE_QNUM}"));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let has_wf = profile
                .args
                .iter()
                .any(|a| a.starts_with("--wf-tcp") || a.starts_with("--wf-udp"));
            if !has_wf {
                if !profile.tcp_ports.is_empty() {
                    args.push(format!("--wf-tcp-out={}", profile.tcp_ports));
                    if profile.args.iter().any(|a| a.contains("autottl")) {
                        args.push(format!("--wf-tcp-in={}", profile.tcp_ports));
                    }
                }
                if !profile.udp_ports.is_empty() {
                    args.push(format!("--wf-udp-out={}", profile.udp_ports));
                }
            }
        }
        args.extend(self.prepare_profile_args(profile, includes, excludes)?);

        let work_dir = self.work_dir_for(flavor, &binary);
        let rc = self.spawn_binary(&binary, Some(&work_dir), &args, "autotune")?;
        if let Ok(mut pids) = self.active_pids.write() {
            pids.insert(rc.pid);
        }
        Ok(RunningChildHandle {
            inner: Some(rc),
            active_pids: Arc::clone(&self.active_pids),
        })
    }

    /// Refreshes child exited status; marks stopped/errored if a process died unexpectedly.
    pub fn poll_health(&self) -> HashMap<u32, Option<i32>> {
        self.poll_health_with_dead_slots().0
    }

    /// Refreshes child exited status and returns `(exited_pids, dead_slots)`.
    pub fn poll_health_with_dead_slots(&self) -> (HashMap<u32, Option<i32>>, Vec<u8>) {
        let mut exited = HashMap::new();
        let mut dead_slots = Vec::new();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut idx = 0;
        let had_native = !guard.ipt_slots.is_empty();
        let mut last_exit_msg: Option<String> = None;
        while idx < guard.children.len() {
            match guard.children[idx].child.try_wait() {
                Ok(Some(status)) => {
                    let ch = guard.children.remove(idx);
                    exited.insert(ch.pid, status.code());
                    last_exit_msg = Some(format_exit_error(
                        &ch.pid.to_string(),
                        status,
                        &ch.stderr_tail,
                    ));
                    if let Ok(mut pids) = self.active_pids.write() {
                        pids.remove(&ch.pid);
                    }
                    if let Some(pos) = guard.slots.iter().position(|s| s.pid == Some(ch.pid)) {
                        let dead_slot = guard.slots.remove(pos).slot;
                        dead_slots.push(dead_slot);
                        guard.ipt_slots.retain(|(slot, _, _)| *slot != dead_slot);
                    }
                }
                _ => idx += 1,
            }
        }
        if !exited.is_empty() {
            guard.error = last_exit_msg.clone();
        }
        let need_cleanup =
            if guard.running && guard.children.is_empty() && guard.native_handles.is_empty() {
            guard.running = false;
            self.running.store(false, Ordering::Release);
            guard.error = Some(
                last_exit_msg.unwrap_or_else(|| "zapret process exited unexpectedly".to_string()),
            );
            guard.slots.clear();
            guard.ipt_slots.clear();
            true
        } else {
            false
        };
        if need_cleanup || (had_native && guard.ipt_slots.is_empty()) {
            cleanup_iptables();
        } else if !exited.is_empty() {
            #[cfg(target_os = "linux")]
            if !guard.ipt_slots.is_empty() {
                if let Err(err) = apply_slot_rules(&guard.ipt_slots) {
                    self.stop_locked(&mut guard);
                    guard.error = Some(err.to_string());
                }
            }
        }
        drop(guard);
        (exited, dead_slots)
    }
}

impl Drop for ZapretManager {
    fn drop(&mut self) {
        self.stop();
    }
}

/// RAII handle for a temporary auto-tune candidate child process.
pub struct RunningChildHandle {
    inner: Option<RunningChild>,
    active_pids: Arc<RwLock<HashSet<u32>>>,
}

impl RunningChildHandle {
    /// Checks whether the candidate process has already exited and returns a
    /// formatted diagnostic error when it has.
    pub fn try_wait_error(&mut self) -> Option<String> {
        let ch = self.inner.as_mut()?;
        match ch.child.try_wait() {
            Ok(Some(status)) => Some(format_exit_error("autotune", status, &ch.stderr_tail)),
            _ => None,
        }
    }
}

impl Drop for RunningChildHandle {
    fn drop(&mut self) {
        if let Some(mut ch) = self.inner.take() {
            let pid = ch.pid;
            ch.kill_and_wait();
            if let Ok(mut pids) = self.active_pids.write() {
                pids.remove(&pid);
            }
        }
    }
}

pub(crate) fn sanitize_id(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub(crate) fn parse_port_ranges(spec: &str) -> Vec<(u16, u16)> {
    let mut ranges = Vec::new();
    for part in spec.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((lo_s, hi_s)) = trimmed.split_once('-') {
            if let (Ok(lo), Ok(hi)) = (lo_s.trim().parse::<u16>(), hi_s.trim().parse::<u16>()) {
                if lo <= hi && lo > 0 {
                    ranges.push((lo, hi));
                }
            }
        } else if let Ok(p) = trimmed.parse::<u16>() {
            if p > 0 {
                ranges.push((p, p));
            }
        }
    }
    ranges
}

pub(crate) fn port_matches_ranges(ranges: &[(u16, u16)], port: u16) -> bool {
    ranges.iter().any(|&(lo, hi)| port >= lo && port <= hi)
}

fn allocate_loopback_port(preferred: u16, used: &HashSet<u16>) -> Result<u16> {
    if preferred > 0 && !used.contains(&preferred) {
        if let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", preferred)) {
            if let Ok(addr) = listener.local_addr() {
                return Ok(addr.port());
            }
        }
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| Error::Process(format!("failed to bind ephemeral loopback port: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| Error::Process(format!("failed to query allocated loopback port: {e}")))?
        .port();
    Ok(port)
}

fn wait_for_tcp_ready(
    port: u16,
    rc: &mut RunningChild,
    label: &str,
    timeout: std::time::Duration,
) -> Result<()> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Ok(Some(status)) = rc.child.try_wait() {
            return Err(Error::Process(format_exit_error(
                label,
                status,
                &rc.stderr_tail,
            )));
        }
        if std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(80)).is_ok()
        {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(Error::Process(format!(
                "byedpi ({label}) did not start listening on 127.0.0.1:{port} within {}ms",
                timeout.as_millis()
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

pub(crate) fn byedpi_is_global_value_flag(tok: &str) -> bool {
    matches!(
        tok,
        "-T" | "--timeout"
            | "-L"
            | "--auto-mode"
            | "-u"
            | "--cache-ttl"
            | "-b"
            | "--buf-size"
            | "-g"
            | "--def-ttl"
            | "-x"
            | "--debug"
            | "-w"
            | "--pidfile"
            | "-y"
            | "--cache-dump"
            | "-I"
            | "--conn-ip"
    )
}

pub(crate) fn byedpi_is_global_eq_or_bool_flag(tok: &str) -> bool {
    matches!(
        tok,
        "-U" | "--no-udp" | "-F" | "--tfo" | "-D" | "--daemon" | "-E" | "--transparent"
    ) || [
        "--timeout=",
        "--auto-mode=",
        "--cache-ttl=",
        "--buf-size=",
        "--def-ttl=",
        "--debug=",
        "--pidfile=",
        "--cache-dump=",
        "--conn-ip=",
    ]
    .iter()
    .any(|prefix| tok.starts_with(prefix))
}

/// Splits desync tokens into `(auto_separator_tokens, group_body_tokens)` tuples.
fn split_byedpi_groups(tokens: &[String]) -> Vec<(Vec<String>, Vec<String>)> {
    let mut groups: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    let mut cur_sep: Vec<String> = Vec::new();
    let mut cur_body: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        let is_auto_separate = tok == "-A" || tok == "--auto";
        let is_auto_attached =
            tok.starts_with("--auto=") || (tok.starts_with("-A") && tok.len() > 2);
        if is_auto_separate || is_auto_attached {
            if !cur_sep.is_empty() || !cur_body.is_empty() {
                groups.push((cur_sep, cur_body));
                cur_sep = Vec::new();
                cur_body = Vec::new();
            }
            cur_sep.push(tok.clone());
            if is_auto_separate && i + 1 < tokens.len() {
                cur_sep.push(tokens[i + 1].clone());
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        cur_body.push(tok.clone());
        i += 1;
    }
    if !cur_sep.is_empty() || !cur_body.is_empty() {
        groups.push((cur_sep, cur_body));
    }
    groups
}

fn byedpi_group_is_udp_only(body: &[String]) -> bool {
    let mut i = 0;
    while i < body.len() {
        let tok = &body[i];
        let proto_val = if tok == "-K" || tok == "--proto" {
            i += 1;
            body.get(i).map(String::as_str)
        } else if let Some(v) = tok.strip_prefix("--proto=") {
            Some(v)
        } else if let Some(v) = tok.strip_prefix("-K") {
            (!v.is_empty()).then_some(v)
        } else {
            None
        };
        if let Some(val) = proto_val {
            let parts: Vec<&str> = val
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !parts.is_empty()
                && parts
                    .iter()
                    .all(|p| p.eq_ignore_ascii_case("u") || p.eq_ignore_ascii_case("udp"))
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Hostlist matching only applies to HTTP/TLS/QUIC SNI sections, not IPSet or raw UDP/L7 game/voice.
fn section_supports_hostlist(section: &[String]) -> bool {
    let mut has_tcp = false;
    let mut has_sni_udp = false;

    let mut iter = section.iter();
    while let Some(arg) = iter.next() {
        if arg.starts_with("--ipset=")
            || arg.starts_with("--ipset-ip=")
            || arg == "--ipset"
            || arg == "--ipset-ip"
        {
            return false;
        }
        let l7_opt = if let Some(l7) = arg.strip_prefix("--filter-l7=") {
            Some(l7.to_string())
        } else if arg == "--filter-l7" {
            iter.next().cloned()
        } else {
            None
        };
        if let Some(l7) = l7_opt {
            let all_non_sni = l7
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .all(|p| {
                    matches!(
                        p.as_str(),
                        "discord" | "stun" | "wireguard" | "dht" | "bittorrent"
                    )
                });
            if all_non_sni && !l7.trim().is_empty() {
                return false;
            }
        }
        if arg.starts_with("--filter-tcp") {
            has_tcp = true;
        } else {
            let udp_ports = if let Some(ports) = arg.strip_prefix("--filter-udp=") {
                Some(ports.to_string())
            } else if arg == "--filter-udp" {
                iter.next().cloned()
            } else {
                None
            };
            if let Some(ports) = udp_ports {
                if ports.split(',').any(|p| {
                    let t = p.trim();
                    t == "443" || t == "80" || t == "0-65535" || t == "1-65535"
                }) {
                    has_sni_udp = true;
                }
            }
        }
    }

    has_tcp || has_sni_udp
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn take_opt_val<I>(arg: &str, flag: &str, iter: &mut I) -> Option<String>
where
    I: Iterator<Item = String>,
{
    if let Some(val) = arg.strip_prefix(&format!("{flag}=")) {
        Some(val.to_string())
    } else if arg == flag {
        iter.next()
    } else {
        None
    }
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn take_other_winws_global<I>(arg: &str, iter: &mut I) -> Option<String>
where
    I: Iterator<Item = String>,
{
    const VALUE_FLAGS: &[&str] = &[
        "--wf-iface",
        "--wf-l3",
        "--wf-icmp-in",
        "--wf-icmp-out",
        "--wf-ipp-in",
        "--wf-ipp-out",
        "--wf-raw-part",
        "--wf-raw-filter",
        "--wf-filter-lan",
        "--wf-raw",
        "--wf-priority",
        "--wf-save",
        "--nlm-filter",
        "--nlm-filter-neg",
        "--ctrack-timeouts",
        "--payload-disable",
        "--ipcache-lifetime",
        "--reasm-disable",
        "--lua-gc",
        "--comment",
        "--fwmark",
        "--sockarg",
        "--qnum",
        "--port",
    ];
    const OPTIONAL_OR_BARE_FLAGS: &[&str] = &[
        "--wf-tcp-empty",
        "--wf-dup-check",
        "--server",
        "--ipcache-hostname",
        "--writable",
        "--debug",
        "--bind-fix4",
        "--bind-fix6",
    ];

    for flag in VALUE_FLAGS {
        if arg.starts_with(&format!("{flag}=")) {
            return Some(arg.to_string());
        }
        if arg == *flag {
            if let Some(val) = iter.next() {
                return Some(format!("{flag}={val}"));
            }
            return Some(arg.to_string());
        }
    }
    for flag in OPTIONAL_OR_BARE_FLAGS {
        if arg == *flag || arg.starts_with(&format!("{flag}=")) {
            return Some(arg.to_string());
        }
    }
    None
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn split_into_profile_sections(tokens: &[String]) -> Vec<Vec<String>> {
    let mut sections: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();

    for tok in tokens {
        if tok == "--new" {
            if !current.is_empty() {
                sections.push(current);
                current = Vec::new();
            }
        } else if let Some(name) = tok.strip_prefix("--new=") {
            if !current.is_empty() {
                sections.push(current);
                current = Vec::new();
            }
            if !name.trim().is_empty() {
                current.push(format!("--name={}", name.trim()));
            }
        } else {
            current.push(tok.clone());
        }
    }
    if !current.is_empty() {
        sections.push(current);
    }
    sections
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn section_template_name(section: &[String]) -> Option<String> {
    let mut i = 0;
    while i < section.len() {
        if let Some(name) = section[i].strip_prefix("--template=") {
            if !name.is_empty() {
                return Some(name.to_string());
            }
        } else if section[i] == "--template" {
            if let Some(name) = section.get(i + 1) {
                if !name.starts_with('-') {
                    return Some(name.clone());
                }
            }
        }
        i += 1;
    }
    None
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn rename_template_refs(sections: &mut [Vec<String>], renames: &[(String, String)]) {
    for section in sections {
        let mut i = 0;
        while i < section.len() {
            for key in ["--template", "--import"] {
                if let Some(value) = section[i].strip_prefix(&format!("{key}=")) {
                    if let Some((_, new_name)) = renames.iter().find(|(old, _)| old == value) {
                        section[i] = format!("{key}={new_name}");
                    }
                    break;
                }
                if section[i] == key {
                    if let Some(next) = section.get_mut(i + 1) {
                        if let Some((_, new_name)) = renames.iter().find(|(old, _)| old == next) {
                            *next = new_name.clone();
                        }
                    }
                    break;
                }
            }
            i += 1;
        }
    }
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn register_blob(blobs: &mut Vec<(String, String)>, name: &str, spec: &str, slot: u8) -> String {
    if let Some((_, existing_spec)) = blobs.iter().find(|(n, _)| n == name) {
        if existing_spec == spec {
            return name.to_string();
        }
        let mut candidate = format!("{name}_s{slot}");
        let mut suffix = 2usize;
        while let Some((_, cspec)) = blobs.iter().find(|(n, _)| n == &candidate) {
            if cspec == spec {
                return candidate;
            }
            candidate = format!("{name}_s{slot}_{suffix}");
            suffix += 1;
        }
        blobs.push((candidate.clone(), spec.to_string()));
        return candidate;
    }
    blobs.push((name.to_string(), spec.to_string()));
    name.to_string()
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn merge_port_specs(specs: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    for spec in specs {
        for part in spec.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !out.iter().any(|x| x == trimmed) {
                out.push(trimmed.to_string());
            }
        }
    }
    out.join(",")
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn rewrite_blob_ref_in_arg(arg: &str, old_name: &str, new_name: &str) -> String {
    if old_name.is_empty() || old_name == new_name {
        return arg.to_string();
    }
    let mut current = arg.to_string();
    for key in ["blob=", "seqovl_pattern="] {
        let needle = format!("{key}{old_name}");
        let mut out = String::with_capacity(current.len());
        let mut rest = current.as_str();
        while let Some(idx) = rest.find(&needle) {
            let prefix_ok =
                idx == 0 || matches!(rest.as_bytes()[idx - 1], b':' | b',' | b'=' | b' ' | b'\t');
            let after_idx = idx + needle.len();
            let suffix_ok = after_idx == rest.len()
                || matches!(rest.as_bytes()[after_idx], b':' | b',' | b' ' | b'\t');
            out.push_str(&rest[..idx]);
            if prefix_ok && suffix_ok {
                out.push_str(key);
                out.push_str(new_name);
            } else {
                out.push_str(&needle);
            }
            rest = &rest[after_idx..];
        }
        out.push_str(rest);
        current = out;
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_resources_fail_instead_of_substituting_another_blob() {
        let temp = std::env::temp_dir().join(format!("pm-resources-{}", std::process::id()));
        let mgr = ZapretManager::new(
            temp.join("bin"),
            temp.join("data"),
            Arc::new(RwLock::new(HashSet::new())),
        );
        let mut profile = crate::presets::builtin_zapret2_profiles().remove(0);
        for arg in [
            "--lua-init=@{LUA}missing.lua",
            "--blob=test:@{FAKE}missing.bin",
        ] {
            profile.args = vec![arg.into()];
            assert!(mgr.prepare_profile_args(&profile, &[], &[]).is_err());
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires NFQWS2 and PM_DATA_DIR with zapret2 Lua and blob resources"]
    fn native_presets_dry_run() {
        let root = std::env::temp_dir().join(format!("pm-native-{}", std::process::id()));
        std::fs::create_dir_all(root.join("zapret")).unwrap();
        let src = PathBuf::from(std::env::var("PM_DATA_DIR").unwrap()).join("zapret/zapret2");
        std::os::unix::fs::symlink(src, root.join("zapret/zapret2")).unwrap();
        let mgr = ZapretManager::new(
            root.join("bin"),
            root.clone(),
            Arc::new(RwLock::new(HashSet::new())),
        );
        let profiles = crate::presets::builtin_zapret2_profiles();
        for profile in &profiles {
            let args = mgr
                .prepare_profile_args(profile, &["example.com".into()], &["skip.example".into()])
                .unwrap();
            let out = std::process::Command::new(std::env::var("NFQWS2").unwrap())
                .args(["--dry-run", "--qnum=17299"])
                .args(&args)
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
        println!("{} zapret2 profiles passed", profiles.len());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn builtin_port_metadata_matches_runtime_filters() {
        for profile in crate::presets::builtin_zapret2_profiles() {
            let (tcp, udp) = crate::extract_ports_from_args(&profile.args);
            assert_eq!(profile.tcp_ports, tcp, "{}", profile.id);
            assert_eq!(profile.udp_ports, udp, "{}", profile.id);
        }
    }

    #[test]
    fn hostlist_not_injected_into_discord_voice_or_ipset_sections() {
        let temp = std::env::temp_dir().join(format!("pm-zapret-mgr-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let mgr = ZapretManager::new(
            temp.join("bin"),
            temp.join("data"),
            Arc::new(RwLock::new(HashSet::new())),
        );

        let discord_prof = ZapretProfile {
            id: "zapret2-discord-only".into(),
            name: "Discord".into(),
            flavor: ZapretFlavor::Zapret2,
            description: String::new(),
            args: vec![
                "--filter-tcp=443".into(),
                "--lua-desync=fake".into(),
                "--new".into(),
                "--filter-udp=443".into(),
                "--lua-desync=fake".into(),
                "--new".into(),
                "--filter-udp=19294-19344,50000-50100".into(),
                "--filter-l7=discord,stun".into(),
                "--lua-desync=fake".into(),
            ],
            tcp_ports: "443".into(),
            udp_ports: "443,19294-19344,50000-50100".into(),
            hostlist: vec!["discord.com".into()],
            game_filter: false,
            builtin: true,
            source_file: None,
            last_check: None,
        };
        let args = mgr
            .prepare_profile_args(&discord_prof, &["example.com".into()], &[])
            .unwrap();
        let sections: Vec<&[String]> = args.split(|a| a == "--new").collect();
        assert_eq!(sections.len(), 3);
        assert!(sections[0].iter().any(|a| a.starts_with("--hostlist=")));
        assert!(sections[1].iter().any(|a| a.starts_with("--hostlist=")));
        assert!(!sections[2].iter().any(|a| a.starts_with("--hostlist=")));

        let ipset_prof = ZapretProfile {
            id: "flowseal-alt".into(),
            name: "Flowseal ALT".into(),
            flavor: ZapretFlavor::Flowseal,
            description: String::new(),
            args: vec![
                "--filter-tcp=443".into(),
                "--ipset=ipset-all.txt".into(),
                "--lua-desync=fake".into(),
            ],
            tcp_ports: "443".into(),
            udp_ports: String::new(),
            hostlist: Vec::new(),
            game_filter: false,
            builtin: true,
            source_file: None,
            last_check: None,
        };
        let args2 = mgr
            .prepare_profile_args(&ipset_prof, &["example.com".into()], &[])
            .unwrap();
        assert!(!args2.iter().any(|a| a.starts_with("--hostlist=")));

        // Custom include lists also apply to otherwise unscoped TCP sections,
        // while exclude_hostlist still applies.
        let global_prof = ZapretProfile {
            id: "zapret2-global".into(),
            name: "Global".into(),
            flavor: ZapretFlavor::Zapret2,
            description: String::new(),
            args: vec![
                "--filter-tcp".into(),
                "443".into(),
                "--lua-desync=fake".into(),
            ],
            tcp_ports: "443".into(),
            udp_ports: String::new(),
            hostlist: Vec::new(),
            game_filter: false,
            builtin: true,
            source_file: None,
            last_check: None,
        };
        let args3 = mgr
            .prepare_profile_args(
                &global_prof,
                &["custom.example".into()],
                &["excluded.example".into()],
            )
            .unwrap();
        assert!(args3.iter().any(|a| a.starts_with("--hostlist=")));
        assert!(args3.iter().any(|a| a.starts_with("--hostlist-exclude=")));
        // Two-token `--filter-tcp 443` must remain adjacent (not split by injection).
        let pos = args3.iter().position(|a| a == "--filter-tcp").unwrap();
        assert_eq!(args3[pos + 1], "443");

        // Flowseal profile with an existing --hostlist= section receives custom_hostlist,
        // and quoted --lua-init/@blob paths strip stray quotes.
        let lua_dir = temp.join("data/zapret/zapret2/lua");
        let fake_dir = temp.join("data/zapret/zapret2/fake");
        std::fs::create_dir_all(&lua_dir).unwrap();
        std::fs::create_dir_all(&fake_dir).unwrap();
        std::fs::write(lua_dir.join("test.lua"), "-- lua").unwrap();
        std::fs::write(fake_dir.join("test.bin"), "bin").unwrap();

        let flowseal_hl_prof = ZapretProfile {
            id: "flowseal-hl".into(),
            name: "Flowseal HL".into(),
            flavor: ZapretFlavor::Flowseal,
            description: String::new(),
            args: vec![
                r#"--lua-init=@"{LUA}test.lua""#.into(),
                r#"--blob=b1:@"{FAKE}test.bin""#.into(),
                "--filter-tcp=443".into(),
                "--hostlist=/tmp/base.txt".into(),
                "--lua-desync=fake".into(),
            ],
            tcp_ports: "443".into(),
            udp_ports: String::new(),
            hostlist: Vec::new(),
            game_filter: false,
            builtin: true,
            source_file: None,
            last_check: None,
        };
        let args4 = mgr
            .prepare_profile_args(&flowseal_hl_prof, &["extra.example".into()], &[])
            .unwrap();
        assert!(args4
            .iter()
            .any(|a| a.starts_with("--hostlist=") && a.contains("hostlist-flowseal-hl.txt")));
        assert!(args4
            .iter()
            .any(|a| a.starts_with("--lua-init=@") && !a.contains('"')));
        assert!(args4
            .iter()
            .any(|a| a.starts_with("--blob=b1:@") && !a.contains('"')));

        let _ = std::fs::remove_dir_all(&temp);
    }

    fn make_test_profile(
        id: &str,
        args: Vec<&str>,
        tcp_ports: &str,
        udp_ports: &str,
    ) -> ZapretProfile {
        ZapretProfile {
            id: id.into(),
            name: id.into(),
            flavor: ZapretFlavor::Zapret2,
            description: String::new(),
            args: args.into_iter().map(str::to_string).collect(),
            tcp_ports: tcp_ports.into(),
            udp_ports: udp_ports.into(),
            hostlist: Vec::new(),
            game_filter: false,
            builtin: true,
            source_file: None,
            last_check: None,
        }
    }

    #[test]
    fn windows_applist_builds_combined_command_with_disabled_per_app_stopper_and_global() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-win-applist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let mgr = ZapretManager::new(
            temp.join("bin"),
            temp.join("data"),
            Arc::new(RwLock::new(HashSet::new())),
        );
        let lua_dir = temp.join("data/zapret/zapret2/lua");
        let fake_dir = temp.join("data/zapret/zapret2/fake");
        std::fs::create_dir_all(&lua_dir).unwrap();
        std::fs::create_dir_all(&fake_dir).unwrap();
        std::fs::write(lua_dir.join("zapret-lib.lua"), "-- lib").unwrap();
        std::fs::write(fake_dir.join("tls.bin"), "tls").unwrap();
        std::fs::write(fake_dir.join("quic.bin"), "quic").unwrap();

        let global_slot = SlotSpec {
            slot: 0,
            profile: make_test_profile(
                "global-prof",
                vec![
                    "--lua-init=@{LUA}zapret-lib.lua",
                    "--lua-init=inline_g = 1",
                    "--blob=shared:@{FAKE}tls.bin",
                    "--filter-tcp=80,443",
                    "--lua-desync=multisplit:pos=1",
                    "--new",
                    "--filter-udp=443",
                    "--lua-desync=fake:blob=shared",
                ],
                "80,443",
                "443",
            ),
            apps_count: 3,
            is_global: true,
            process_names: Vec::new(),
            app_ids: Vec::new(),
        };
        let slot1 = SlotSpec {
            slot: 1,
            profile: make_test_profile(
                "discord-prof",
                vec![
                    "--lua-init=@{LUA}zapret-lib.lua",
                    "--blob=shared:@{FAKE}tls.bin",
                    "--filter-tcp=443",
                    "--lua-desync=fake:blob=shared",
                    "--new=voice",
                    "--filter-udp=50000-50100",
                    "--lua-desync=fake",
                ],
                "443,8443",
                "50000-50100",
            ),
            apps_count: 1,
            is_global: false,
            process_names: vec!["discord.exe".into()],
            app_ids: Vec::new(),
        };
        let slot2 = SlotSpec {
            slot: 2,
            profile: make_test_profile(
                "firefox-prof",
                vec![
                    "--blob=shared:@{FAKE}quic.bin",
                    "--filter-tcp=443",
                    "--lua-desync=fake:blob=shared:seqovl_pattern=shared",
                ],
                "443",
                "",
            ),
            apps_count: 1,
            is_global: false,
            process_names: vec!["firefox.exe".into()],
            app_ids: Vec::new(),
        };

        let (args, active) = mgr
            .build_windows_applist_args(
                &[global_slot, slot1, slot2],
                &["curl.exe".into(), "Steam.exe".into()],
                &[],
                &[],
            )
            .unwrap();

        assert_eq!(active.len(), 3);
        assert_eq!(
            args.iter()
                .filter(|a| a.as_str() == "--wf-tcp-out=443,8443,80")
                .count(),
            1
        );
        assert_eq!(
            args.iter()
                .filter(|a| a.as_str() == "--wf-udp-out=50000-50100,443")
                .count(),
            1
        );

        // Preamble order: `@file` lua-init before inline, applists before first --new.
        let first_new = args.iter().position(|a| a == "--new").unwrap();
        let file_lua = args
            .iter()
            .position(|a| a.starts_with("--lua-init=@"))
            .unwrap();
        let inline_lua = args
            .iter()
            .position(|a| a == "--lua-init=inline_g = 1")
            .unwrap();
        assert!(file_lua < inline_lua && inline_lua < first_new);
        assert_eq!(
            args.iter().filter(|a| a.starts_with("--applist=")).count(),
            3
        );
        assert!(
            args.iter()
                .take(first_new)
                .filter(|a| a.starts_with("--applist="))
                .count()
                == 3
        );

        // Blob collision renamed in slot 2 while same-spec duplicate in slot 1 stayed deduplicated.
        assert!(args
            .iter()
            .any(|a| a.starts_with("--blob=shared:@") && a.contains("tls.bin")));
        assert!(args
            .iter()
            .any(|a| a.starts_with("--blob=shared_s2:@") && a.contains("quic.bin")));
        assert_eq!(
            args.iter()
                .filter(|a| a.starts_with("--blob=shared:"))
                .count(),
            1
        );

        let runtime_dir = temp.join("data/zapret/runtime");
        assert_eq!(
            std::fs::read_to_string(runtime_dir.join("applist-disabled.txt")).unwrap(),
            "curl.exe\nsteam.exe\n"
        );
        assert_eq!(
            std::fs::read_to_string(runtime_dir.join("applist-slot-1.txt")).unwrap(),
            "discord.exe\n"
        );
        assert_eq!(
            std::fs::read_to_string(runtime_dir.join("applist-slot-2.txt")).unwrap(),
            "firefox.exe\n"
        );

        let sections: Vec<&[String]> = args.split(|a| a == "--new").collect();
        // 1 disabled + 2 slot1 + 1 slot2 + 1 stopper + 2 global = 7 sections
        assert_eq!(sections.len(), 7);
        assert!(sections[0].contains(&"--filter-applist=pm_disabled".to_string()));
        assert!(sections[1].contains(&"--filter-applist=pm_slot_1".to_string()));
        assert!(sections[2].contains(&"--name=voice".to_string()));
        assert!(sections[2].contains(&"--filter-applist=pm_slot_1".to_string()));
        assert!(sections[3].contains(&"--filter-applist=pm_slot_2".to_string()));
        assert!(sections[3]
            .contains(&"--lua-desync=fake:blob=shared_s2:seqovl_pattern=shared_s2".to_string()));
        assert_eq!(sections[4], &["--filter-applist=pm_slot_1,pm_slot_2"]);
        assert!(!sections[5]
            .iter()
            .any(|a| a.starts_with("--filter-applist")));
        assert!(!sections[6]
            .iter()
            .any(|a| a.starts_with("--filter-applist")));

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn windows_applist_deduplicates_template_names_across_slots() {
        let temp = std::env::temp_dir().join(format!("pm-zapret-win-tpl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let mgr = ZapretManager::new(
            temp.join("bin"),
            temp.join("data"),
            Arc::new(RwLock::new(HashSet::new())),
        );
        let templated_args = vec![
            "--template=i",
            "--ipset-exclude=/tmp/exclude.txt",
            "--new",
            "--template=h",
            "--hostlist-exclude=/tmp/exclude.txt",
            "--import=i",
            "--new",
            "--name=Discord",
            "--filter-tcp=443",
            "--import=h",
            "--lua-desync=fake",
        ];
        let make_slot = |slot: u8, id: &str, global: bool, procs: Vec<String>| SlotSpec {
            slot,
            profile: make_test_profile(id, templated_args.clone(), "443", ""),
            apps_count: 1,
            is_global: global,
            process_names: procs,
            app_ids: Vec::new(),
        };
        let (args, _) = mgr
            .build_windows_applist_args(
                &[
                    make_slot(1, "discord", false, vec!["discord.exe".into()]),
                    make_slot(2, "firefox", false, vec!["firefox.exe".into()]),
                    make_slot(0, "global", true, Vec::new()),
                ],
                &[],
                &[],
                &[],
            )
            .unwrap();
        let templates: Vec<&str> = args
            .iter()
            .filter_map(|a| a.strip_prefix("--template="))
            .collect();
        let mut unique = templates.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            templates.len(),
            unique.len(),
            "duplicate template names: {templates:?}"
        );
        assert_eq!(templates, vec!["i", "h", "i_s2", "h_s2", "i_s0", "h_s0"]);
        assert!(args.contains(&"--import=i".to_string()));
        assert!(args.contains(&"--import=h".to_string()));
        assert!(args.contains(&"--import=i_s2".to_string()));
        assert!(args.contains(&"--import=h_s2".to_string()));
        assert!(args.contains(&"--import=i_s0".to_string()));
        assert!(args.contains(&"--import=h_s0".to_string()));
        let i_template_section = args
            .split(|a| a == "--new")
            .find(|s| s.contains(&"--template=i_s2".to_string()))
            .expect("slot 2 template section");
        assert!(!i_template_section.contains(&"--filter-applist=pm_slot_2".to_string()));
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn windows_applist_global_only_without_overrides_emits_no_applist_flags() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-win-globalonly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let mgr = ZapretManager::new(
            temp.join("bin"),
            temp.join("data"),
            Arc::new(RwLock::new(HashSet::new())),
        );
        let global_slot = SlotSpec {
            slot: 0,
            profile: make_test_profile(
                "global-prof",
                vec!["--filter-tcp=443", "--lua-desync=fake:ip_autottl=-2,3-20"],
                "443",
                "443",
            ),
            apps_count: 0,
            is_global: true,
            process_names: Vec::new(),
            app_ids: Vec::new(),
        };
        let (args, active) = mgr
            .build_windows_applist_args(&[global_slot], &[], &[], &[])
            .unwrap();
        assert_eq!(active.len(), 1);
        assert!(!args.iter().any(|a| a.contains("applist")));
        assert!(args.contains(&"--wf-tcp-out=443".to_string()));
        assert!(args.contains(&"--wf-tcp-in=443".to_string()));
        assert!(args.contains(&"--wf-udp-out=443".to_string()));
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn windows_applist_per_app_only_without_global_has_no_stopper_and_strips_ctrack_disable() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-win-perapponly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let mgr = ZapretManager::new(
            temp.join("bin"),
            temp.join("data"),
            Arc::new(RwLock::new(HashSet::new())),
        );
        let slot1 = SlotSpec {
            slot: 1,
            profile: make_test_profile(
                "app-prof",
                vec![
                    "--ctrack-disable",
                    "--filter-tcp=443",
                    "--lua-desync=multisplit",
                ],
                "443",
                "",
            ),
            apps_count: 1,
            is_global: false,
            process_names: vec!["vesktop.exe".into()],
            app_ids: Vec::new(),
        };
        let empty_proc_slot = SlotSpec {
            slot: 2,
            profile: make_test_profile("ignored", vec!["--filter-tcp=80"], "80", ""),
            apps_count: 1,
            is_global: false,
            process_names: Vec::new(),
            app_ids: Vec::new(),
        };
        let (args, active) = mgr
            .build_windows_applist_args(&[slot1, empty_proc_slot], &["curl.exe".into()], &[], &[])
            .unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].slot, 1);
        assert!(!args.iter().any(|a| a.contains("--ctrack-disable")));
        assert!(!args.iter().any(|a| a.contains("pm_disabled")));
        let sections: Vec<&[String]> = args.split(|a| a == "--new").collect();
        assert_eq!(sections.len(), 1);
        assert!(sections[0].contains(&"--filter-applist=pm_slot_1".to_string()));
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn rewrite_blob_ref_respects_identifier_boundaries() {
        assert_eq!(
            rewrite_blob_ref_in_arg(
                "--lua-desync=fake:blob=fake_tls:blob=fake_tls_extra",
                "fake_tls",
                "fake_tls_s1"
            ),
            "--lua-desync=fake:blob=fake_tls_s1:blob=fake_tls_extra"
        );
        assert_eq!(
            rewrite_blob_ref_in_arg(
                "--lua-desync=multisplit:seqovl_pattern=b1,foo",
                "b1",
                "b1_s2"
            ),
            "--lua-desync=multisplit:seqovl_pattern=b1_s2,foo"
        );
    }

    #[test]
    fn port_range_parsing_and_matching() {
        let ranges = parse_port_ranges("80, 443, 19294-19344, bad, 0, 50000-65535");
        assert!(port_matches_ranges(&ranges, 80));
        assert!(port_matches_ranges(&ranges, 443));
        assert!(port_matches_ranges(&ranges, 19294));
        assert!(port_matches_ranges(&ranges, 19344));
        assert!(port_matches_ranges(&ranges, 60000));
        assert!(!port_matches_ranges(&ranges, 22));
        assert!(!port_matches_ranges(&ranges, 19345));
    }

    #[test]
    fn prepare_byedpi_args_enforces_bind_excludes_and_hostlist() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-byedpi-args-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let mgr = ZapretManager::new(
            temp.join("bin"),
            temp.join("data"),
            Arc::new(RwLock::new(HashSet::new())),
        );
        let profile = ZapretProfile {
            id: "byedpi-discord-test".to_string(),
            name: "Discord Test".to_string(),
            flavor: ZapretFlavor::ByeDpi,
            description: String::new(),
            args: vec![
                "-i".into(),
                "0.0.0.0".into(),
                "--port=9999".into(),
                "-T".into(),
                "2".into(),
                "-L".into(),
                "3".into(),
                "-K".into(),
                "u".into(),
                "-a".into(),
                "3".into(),
                "-A".into(),
                "none".into(),
                "-K".into(),
                "t,h".into(),
                "-s".into(),
                "1+s".into(),
                "-A".into(),
                "torst,ssl_err".into(),
                "-K".into(),
                "t,h".into(),
                "-o".into(),
                "1+s".into(),
            ],
            tcp_ports: "443".into(),
            udp_ports: "19294-19344".into(),
            hostlist: vec!["discord.com".into()],
            game_filter: false,
            builtin: true,
            source_file: None,
            last_check: None,
        };
        let args = mgr
            .prepare_byedpi_args(
                &profile,
                10815,
                512,
                false,
                &["discordapp.net".into()],
                &["local.bank".into()],
            )
            .unwrap();
        assert_eq!(
            &args[..7],
            &["-i", "127.0.0.1", "-p", "10815", "-c", "512", "-N"]
        );
        assert!(!args.iter().any(|a| a == "0.0.0.0" || a == "--port=9999"));
        // Global flags precede the injected exclude rule.
        assert_eq!(&args[7..11], &["-T", "2", "-L", "3"]);
        assert_eq!(args[11], "-H");
        assert!(args[12].ends_with("byedpi-exclude.txt"));
        assert_eq!(&args[13..15], &["-A", "none"]);
        // UDP-only group must NOT get `-H`.
        assert_eq!(&args[15..19], &["-K", "u", "-a", "3"]);
        // TCP groups DO get `-H byedpi-hostlist-byedpi-discord-test.txt`.
        let hostlist_hits = args
            .iter()
            .filter(|a| a.ends_with("byedpi-hostlist-byedpi-discord-test.txt"))
            .count();
        assert_eq!(hostlist_hits, 2);
        // Trailing `-A none` lets non-matching domains pass through.
        assert_eq!(&args[args.len() - 2..], &["-A", "none"]);

        let hf_content = std::fs::read_to_string(
            temp.join("data/zapret/runtime/byedpi-hostlist-byedpi-discord-test.txt"),
        )
        .unwrap();
        assert!(hf_content.contains("discord.com"));
        assert!(hf_content.contains("discordapp.net"));

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn prepare_byedpi_args_expands_discord_udp_fake_token() {
        let temp =
            std::env::temp_dir().join(format!("pm-zapret-discord-udp-fake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let mgr = ZapretManager::new(
            temp.join("bin"),
            temp.join("data"),
            Arc::new(RwLock::new(HashSet::new())),
        );
        let profile = ZapretProfile {
            id: "byedpi-udp-fake-test".to_string(),
            name: "UDP Fake Test".to_string(),
            flavor: ZapretFlavor::ByeDpi,
            description: String::new(),
            args: vec![
                "-K".into(),
                "u".into(),
                "-a".into(),
                "6".into(),
                "-t".into(),
                "8".into(),
                "-l".into(),
                "{DISCORD_UDP_FAKE}".into(),
                "-A".into(),
                "none".into(),
                "-s".into(),
                "1+s".into(),
            ],
            tcp_ports: "443".into(),
            udp_ports: "19294-19344,50000-65535".into(),
            hostlist: Vec::new(),
            game_filter: false,
            builtin: true,
            source_file: None,
            last_check: None,
        };
        let args = mgr
            .prepare_byedpi_args(&profile, 10810, 512, false, &[], &[])
            .unwrap();
        assert!(!args.iter().any(|a| a.contains("{DISCORD_UDP_FAKE}")));
        let fake_file = temp.join("data/zapret/runtime/byedpi-discord-udp.bin");
        assert!(fake_file.is_file());
        let bytes = std::fs::read(&fake_file).unwrap();
        assert_eq!(bytes.len(), 74);
        assert_eq!(&bytes[..4], &[0x00, 0x01, 0x00, 0x46]);
        let _ = std::fs::remove_dir_all(&temp);
    }
}
