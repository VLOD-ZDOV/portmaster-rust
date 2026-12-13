//! Process lifecycle management for `nfqws2` (Linux) and `winws2.exe` (Windows).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

use crate::downloader::{flowseal_binary_path, zapret2_binary_path};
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
}

struct ManagerInner {
    running: bool,
    children: Vec<RunningChild>,
    slots: Vec<ActiveSlotInfo>,
    /// `(slot, tcp_ports, udp_ports)` of the applied Linux iptables rules.
    ipt_slots: Vec<(u8, String, String)>,
    error: Option<String>,
}

/// Manages `nfqws2` / `winws2.exe` processes and tracks active PIDs for firewall exemption.
pub struct ZapretManager {
    bin_dir: PathBuf,
    data_dir: PathBuf,
    active_pids: Arc<RwLock<HashSet<u32>>>,
    running: AtomicBool,
    inner: Mutex<ManagerInner>,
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
                slots: Vec::new(),
                ipt_slots: Vec::new(),
                error: None,
            }),
        }
    }

    /// Re-installs the iptables rules of the running slots. Portmaster flushes its
    /// own chains when interception (re)starts, which removes the Zapret rules
    /// placed inside them while `nfqws2` keeps running.
    pub fn reapply_iptables(&self) {
        #[cfg(target_os = "linux")]
        {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.running && !guard.ipt_slots.is_empty() {
                apply_slot_rules(&guard.ipt_slots);
            }
        }
    }

    pub fn active_pids_handle(&self) -> Arc<RwLock<HashSet<u32>>> {
        Arc::clone(&self.active_pids)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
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
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.error.clone())
    }

    fn stop_locked(&self, guard: &mut ManagerInner) {
        for mut ch in guard.children.drain(..) {
            ch.kill_and_wait();
        }
        guard.running = false;
        self.running.store(false, Ordering::Release);
        guard.slots.clear();
        guard.ipt_slots.clear();
        if let Ok(mut pids) = self.active_pids.write() {
            pids.clear();
        }
        cleanup_iptables();
    }

    /// Stops all managed Zapret processes and removes Linux iptables rules.
    pub fn stop(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.stop_locked(&mut guard);
    }

    /// Expands `{LUA}` / `{FAKE}` placeholders in strategy arguments, drops `--blob=` args
    /// whose target `.bin` file is missing, and writes hostlist / exclude files when needed.
    pub fn prepare_profile_args(
        &self,
        profile: &ZapretProfile,
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Vec<String> {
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

        let mut missing_blobs: HashSet<String> = HashSet::new();
        let mut expanded: Vec<String> = Vec::with_capacity(profile.args.len());

        for arg in &profile.args {
            let mut arg = arg
                .replace("{LUA}", &lua_prefix)
                .replace("{FAKE}", &fake_prefix);

            // Drop `--blob=name:@/path/file.bin` if the `.bin` file was not extracted,
            // and normalize `--blob=name:@"path"` to `--blob=name:@path` for child argv.
            if let Some(rest) = arg.strip_prefix("--blob=") {
                if let Some((blob_name, target)) = rest.split_once(":@") {
                    let clean_target = target.trim_matches('"');
                    if !Path::new(clean_target).is_file() {
                        tracing::warn!(
                            profile = %profile.id,
                            blob = blob_name,
                            path = clean_target,
                            "zapret: blob file missing; falling back to built-in fake blob"
                        );
                        missing_blobs.insert(blob_name.to_string());
                        continue;
                    }
                    arg = format!("--blob={blob_name}:@{clean_target}");
                }
            }
            // Also drop `--lua-init=@/path/file.lua` if missing, and strip stray quotes.
            if let Some(target) = arg.strip_prefix("--lua-init=@") {
                let clean_target = target.trim_matches('"');
                if !Path::new(clean_target).is_file() {
                    tracing::warn!(
                        profile = %profile.id,
                        path = clean_target,
                        "zapret: lua init script missing; omitting --lua-init"
                    );
                    continue;
                }
                arg = format!("--lua-init=@{clean_target}");
            }
            expanded.push(arg);
        }

        // Replace missing blob references with zapret2 built-in fake_default_* blobs.
        if !missing_blobs.is_empty() {
            for arg in &mut expanded {
                for blob in &missing_blobs {
                    let needle = format!("blob={blob}");
                    if arg.contains(&needle) {
                        let replacement = if blob.contains("quic") {
                            "blob=fake_default_quic"
                        } else {
                            "blob=fake_default_tls"
                        };
                        tracing::warn!(
                            profile = %profile.id,
                            blob = %blob,
                            replacement,
                            "zapret: substituting missing blob in strategy argument"
                        );
                        *arg = arg.replace(&needle, replacement);
                    }
                    let pat_needle = format!("seqovl_pattern={blob}");
                    if arg.contains(&pat_needle) {
                        *arg = arg.replace(&pat_needle, "seqovl_pattern=fake_default_tls");
                    }
                }
            }
        }

        // Persist per-profile hostlist + global include/exclude hostlists to disk.
        let runtime_dir = self.data_dir.join("zapret").join("runtime");
        let runtime_dir_ready = match std::fs::create_dir_all(&runtime_dir) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, path = %runtime_dir.display(), "zapret: failed to create runtime dir for hostlists");
                false
            }
        };

        let mut merged_hosts: Vec<String> = profile.hostlist.clone();
        for h in custom_hostlist {
            let t = h.trim();
            if !t.is_empty() && !merged_hosts.iter().any(|x| x == t) {
                merged_hosts.push(t.to_string());
            }
        }
        let hostlist_file = if runtime_dir_ready && !merged_hosts.is_empty() {
            let p = runtime_dir.join(format!("hostlist-{}.txt", sanitize_id(&profile.id)));
            match std::fs::write(&p, format!("{}\n", merged_hosts.join("\n"))) {
                Ok(()) => Some(p),
                Err(error) => {
                    tracing::warn!(%error, path = %p.display(), "zapret: failed to write hostlist file");
                    None
                }
            }
        } else {
            None
        };

        let exclude_file = if runtime_dir_ready && !exclude_hostlist.is_empty() {
            let clean: Vec<&str> = exclude_hostlist
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !clean.is_empty() {
                let p = runtime_dir.join("hostlist-exclude-custom.txt");
                match std::fs::write(&p, format!("{}\n", clean.join("\n"))) {
                    Ok(()) => Some(p),
                    Err(error) => {
                        tracing::warn!(%error, path = %p.display(), "zapret: failed to write exclude hostlist file");
                        None
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        if hostlist_file.is_some() || exclude_file.is_some() {
            let profile_has_hostlist = !profile.hostlist.is_empty();
            let mut with_lists: Vec<String> = Vec::with_capacity(expanded.len() + 8);
            for section in expanded.split(|a| a == "--new") {
                if !with_lists.is_empty() {
                    with_lists.push("--new".to_string());
                }
                with_lists.extend(section.iter().cloned());
                if !section_supports_hostlist(section) {
                    continue;
                }
                let section_has_hostlist = section.iter().any(|a| {
                    a.starts_with("--hostlist=")
                        || a.starts_with("--hostlist-domains=")
                        || a == "--hostlist"
                        || a == "--hostlist-domains"
                });
                if let Some(ref hf) = hostlist_file {
                    if profile_has_hostlist || section_has_hostlist {
                        with_lists.push(format!("--hostlist={}", hf.display()));
                    }
                }
                if let Some(ref ef) = exclude_file {
                    with_lists.push(format!("--hostlist-exclude={}", ef.display()));
                }
            }
            return with_lists;
        }

        expanded
    }

    fn spawn_binary(
        &self,
        binary: &Path,
        work_dir: Option<&Path>,
        args: &[String],
        tag: &str,
    ) -> Result<RunningChild> {
        let mut cmd = Command::new(binary);
        cmd.args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Some(wd) = work_dir {
            cmd.current_dir(wd);
        }
        let mut child = cmd.spawn().map_err(|e| {
            Error::Process(format!("failed to start {}: {e}", binary.display()))
        })?;
        let pid = child.id();
        let label = tag.to_string();
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        if let Some(stdout) = child.stdout.take() {
            let lbl = label.clone();
            let tail_buf = Arc::clone(&stderr_tail);
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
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
                for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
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

    /// Starts Zapret for the given active slots.
    pub fn start_slots(
        &self,
        flavor: ZapretFlavor,
        slots: &[SlotSpec],
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Result<()> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.stop_locked(&mut guard);
        guard.error = None;
        if slots.is_empty() {
            return Ok(());
        }

        let binary = match flavor {
            ZapretFlavor::Zapret2 => zapret2_binary_path(&self.bin_dir).ok_or_else(|| {
                let msg = "zapret2 binary is not installed; download it first";
                guard.error = Some(msg.to_string());
                Error::Process(msg.into())
            })?,
            ZapretFlavor::Flowseal => flowseal_binary_path(&self.bin_dir).ok_or_else(|| {
                let msg = "Flowseal zapret binary is not installed; download it first";
                guard.error = Some(msg.to_string());
                Error::Process(msg.into())
            })?,
        };

        #[cfg(target_os = "linux")]
        {
            if flavor == ZapretFlavor::Flowseal {
                return Err(Error::InvalidRequest(
                    "Flowseal zapret only supports Windows".into(),
                ));
            }
            let mut ipt_slots = Vec::with_capacity(slots.len());
            let mut spawned_children = Vec::new();
            let mut slot_infos = Vec::new();
            let mut pids_set = HashSet::new();

            for spec in slots {
                let qnum = (ZAPRET_MARK_BASE + u32::from(spec.slot)) as u16;
                let mark = ZAPRET_MARK_BASE + u32::from(spec.slot);
                let mut args = vec![format!("--qnum={qnum}")];
                args.extend(self.prepare_profile_args(
                    &spec.profile,
                    custom_hostlist,
                    exclude_hostlist,
                ));
                match self.spawn_binary(&binary, None, &args, &spec.profile.id) {
                    Ok(rc) => {
                        let pid = rc.pid;
                        pids_set.insert(pid);
                        spawned_children.push(rc);
                        ipt_slots.push((
                            spec.slot,
                            spec.profile.tcp_ports.clone(),
                            spec.profile.udp_ports.clone(),
                        ));
                        slot_infos.push(ActiveSlotInfo {
                            slot: spec.slot,
                            qnum,
                            mark,
                            profile_id: spec.profile.id.clone(),
                            profile_name: spec.profile.name.clone(),
                            pid: Some(pid),
                            apps_count: spec.apps_count,
                        });
                    }
                    Err(e) => {
                        for mut ch in spawned_children {
                            ch.kill_and_wait();
                        }
                        guard.error = Some(e.to_string());
                        return Err(e);
                    }
                }
            }

            if let Ok(mut pids) = self.active_pids.write() {
                *pids = pids_set;
            }
            apply_slot_rules(&ipt_slots);

            // Verify children stay alive past initial startup (catches SIGSEGV / bad args / missing files).
            std::thread::sleep(std::time::Duration::from_millis(150));
            let mut startup_err: Option<String> = None;
            for (idx, ch) in spawned_children.iter_mut().enumerate() {
                if let Ok(Some(status)) = ch.child.try_wait() {
                    let lbl = slot_infos
                        .get(idx)
                        .map(|s| s.profile_id.as_str())
                        .unwrap_or("zapret2");
                    startup_err = Some(format_exit_error(lbl, status, &ch.stderr_tail));
                    break;
                }
            }
            if let Some(err_msg) = startup_err {
                for mut ch in spawned_children {
                    ch.kill_and_wait();
                }
                if let Ok(mut pids) = self.active_pids.write() {
                    pids.clear();
                }
                guard.running = false;
                self.running.store(false, Ordering::Release);
                guard.slots.clear();
                guard.ipt_slots.clear();
                guard.error = Some(err_msg.clone());
                cleanup_iptables();
                return Err(Error::Process(err_msg));
            }

            guard.children = spawned_children;
            guard.slots = slot_infos;
            guard.ipt_slots = ipt_slots;
            guard.running = true;
            self.running.store(true, Ordering::Release);
            Ok(())
        }

        #[cfg(not(target_os = "linux"))]
        {
            // Windows (`winws2.exe`): launch a single WinDivert process using the primary
            // strategy (slot 0) with optional `--wf-tcp-out`/`--wf-udp-out` and hostlists.
            let primary = &slots[0];
            let mut args = Vec::new();
            let has_wf = primary
                .profile
                .args
                .iter()
                .any(|a| a.starts_with("--wf-tcp") || a.starts_with("--wf-udp"));
            if !has_wf {
                if !primary.profile.tcp_ports.is_empty() {
                    args.push(format!("--wf-tcp-out={}", primary.profile.tcp_ports));
                    if primary.profile.args.iter().any(|a| a.contains("autottl")) {
                        args.push(format!("--wf-tcp-in={}", primary.profile.tcp_ports));
                    }
                }
                if !primary.profile.udp_ports.is_empty() {
                    args.push(format!("--wf-udp-out={}", primary.profile.udp_ports));
                }
            }
            args.extend(self.prepare_profile_args(
                &primary.profile,
                custom_hostlist,
                exclude_hostlist,
            ));

            let work_dir_buf = binary
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.bin_dir.clone());
            match self.spawn_binary(&binary, Some(&work_dir_buf), &args, &primary.profile.id) {
                Ok(mut rc) => {
                    let pid = rc.pid;
                    if let Ok(mut pids) = self.active_pids.write() {
                        pids.clear();
                        pids.insert(pid);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    if let Ok(Some(status)) = rc.child.try_wait() {
                        let msg = format_exit_error(&primary.profile.id, status, &rc.stderr_tail);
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
                    guard.slots = vec![ActiveSlotInfo {
                        slot: 0,
                        qnum: 0,
                        mark: 0,
                        profile_id: primary.profile.id.clone(),
                        profile_name: primary.profile.name.clone(),
                        pid: Some(pid),
                        apps_count: primary.apps_count,
                    }];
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

    /// Spawns a temporary `nfqws2`/`winws2.exe` instance for auto-tuning a candidate profile.
    pub fn spawn_autotune_candidate(
        &self,
        flavor: ZapretFlavor,
        profile: &ZapretProfile,
    ) -> Result<RunningChildHandle> {
        let binary = match flavor {
            ZapretFlavor::Zapret2 => zapret2_binary_path(&self.bin_dir).ok_or_else(|| {
                Error::Process("zapret2 binary is not installed".into())
            })?,
            ZapretFlavor::Flowseal => flowseal_binary_path(&self.bin_dir).ok_or_else(|| {
                Error::Process("Flowseal zapret binary is not installed".into())
            })?,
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
        args.extend(self.prepare_profile_args(profile, &[], &[]));

        let work_dir = binary
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.bin_dir.clone());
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
        let need_cleanup = if guard.running && guard.children.is_empty() {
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
        if need_cleanup {
            cleanup_iptables();
        } else if !exited.is_empty() {
            #[cfg(target_os = "linux")]
            apply_slot_rules(&guard.ipt_slots);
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

fn sanitize_id(raw: &str) -> String {
    raw.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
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
                .all(|p| matches!(p.as_str(), "discord" | "stun" | "wireguard" | "dht" | "bittorrent"));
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

#[cfg(test)]
mod tests {
    use super::*;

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
        };
        let args = mgr.prepare_profile_args(&discord_prof, &["example.com".into()], &[]);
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
        };
        let args2 = mgr.prepare_profile_args(&ipset_prof, &["example.com".into()], &[]);
        assert!(!args2.iter().any(|a| a.starts_with("--hostlist=")));

        // Catch-all global strategy must NOT be narrowed by custom_hostlist,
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
        };
        let args3 = mgr.prepare_profile_args(
            &global_prof,
            &["custom.example".into()],
            &["excluded.example".into()],
        );
        assert!(!args3.iter().any(|a| a.starts_with("--hostlist=")));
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
        };
        let args4 = mgr.prepare_profile_args(&flowseal_hl_prof, &["extra.example".into()], &[]);
        assert!(args4.iter().any(|a| a.starts_with("--hostlist=") && a.contains("hostlist-flowseal-hl.txt")));
        assert!(args4.iter().any(|a| a.starts_with("--lua-init=@") && !a.contains('"')));
        assert!(args4.iter().any(|a| a.starts_with("--blob=b1:@") && !a.contains('"')));

        let _ = std::fs::remove_dir_all(&temp);
    }
}
