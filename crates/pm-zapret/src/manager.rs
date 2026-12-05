//! Process lifecycle management for `nfqws2` (Linux) and `winws2.exe` (Windows).

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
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
}

impl RunningChild {
    fn kill_and_wait(&mut self) {
        let _ = self.child.kill();
        #[cfg(windows)]
        {
            let pid = self.pid;
            let _ = Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.child.wait();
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
    error: Option<String>,
}

/// Manages `nfqws2` / `winws2.exe` processes and tracks active PIDs for firewall exemption.
pub struct ZapretManager {
    bin_dir: PathBuf,
    data_dir: PathBuf,
    active_pids: Arc<RwLock<HashSet<u32>>>,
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
            inner: Mutex::new(ManagerInner {
                running: false,
                children: Vec::new(),
                slots: Vec::new(),
                error: None,
            }),
        }
    }

    pub fn active_pids_handle(&self) -> Arc<RwLock<HashSet<u32>>> {
        Arc::clone(&self.active_pids)
    }

    pub fn is_running(&self) -> bool {
        self.inner
            .lock()
            .map(|g| g.running)
            .unwrap_or(false)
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

    /// Stops all managed Zapret processes and removes Linux iptables rules.
    pub fn stop(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        for mut ch in guard.children.drain(..) {
            ch.kill_and_wait();
        }
        guard.running = false;
        guard.slots.clear();
        if let Ok(mut pids) = self.active_pids.write() {
            pids.clear();
        }
        drop(guard);
        cleanup_iptables();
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
            let arg = arg
                .replace("{LUA}", &lua_prefix)
                .replace("{FAKE}", &fake_prefix);

            // Drop `--blob=name:@/path/file.bin` if the `.bin` file was not extracted.
            if let Some(rest) = arg.strip_prefix("--blob=") {
                if let Some((blob_name, target)) = rest.split_once(":@") {
                    let clean_target = target.trim_matches('"');
                    if !Path::new(clean_target).is_file() {
                        missing_blobs.insert(blob_name.to_string());
                        continue;
                    }
                }
            }
            // Also drop `--lua-init=@/path/file.lua` if missing.
            if let Some(target) = arg.strip_prefix("--lua-init=@") {
                let clean_target = target.trim_matches('"');
                if !Path::new(clean_target).is_file() {
                    continue;
                }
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
        let _ = std::fs::create_dir_all(&runtime_dir);

        let mut merged_hosts: Vec<String> = profile.hostlist.clone();
        for h in custom_hostlist {
            let t = h.trim();
            if !t.is_empty() && !merged_hosts.iter().any(|x| x == t) {
                merged_hosts.push(t.to_string());
            }
        }
        let hostlist_file = if !merged_hosts.is_empty() {
            let p = runtime_dir.join(format!("hostlist-{}.txt", sanitize_id(&profile.id)));
            let _ = std::fs::write(&p, format!("{}\n", merged_hosts.join("\n")));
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
                let _ = std::fs::write(&p, format!("{}\n", clean.join("\n")));
                Some(p)
            } else {
                None
            }
        } else {
            None
        };

        if hostlist_file.is_some() || exclude_file.is_some() {
            let mut with_lists: Vec<String> = Vec::with_capacity(expanded.len() + 8);
            // Apply hostlist/exclude to every `--filter-tcp` / `--filter-udp` section (after init args).
            let mut in_section = false;
            for arg in expanded {
                if arg == "--new" {
                    in_section = false;
                    with_lists.push(arg);
                    continue;
                }
                with_lists.push(arg.clone());
                if !in_section
                    && (arg.starts_with("--filter-tcp") || arg.starts_with("--filter-udp"))
                {
                    in_section = true;
                    if let Some(ref hf) = hostlist_file {
                        with_lists.push(format!("--hostlist={}", hf.display()));
                    }
                    if let Some(ref ef) = exclude_file {
                        with_lists.push(format!("--hostlist-exclude={}", ef.display()));
                    }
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
        if let Some(wd) = work_dir {
            cmd.current_dir(wd);
        }
        let mut child = cmd.spawn().map_err(|e| {
            Error::Process(format!("failed to start {}: {e}", binary.display()))
        })?;
        let pid = child.id();
        let label = tag.to_string();
        if let Some(stdout) = child.stdout.take() {
            let lbl = label.clone();
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                    tracing::debug!(target: "zapret", %lbl, pid, "{line}");
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
                    tracing::warn!(target: "zapret", %label, pid, "{line}");
                }
            });
        }
        Ok(RunningChild { child, pid })
    }

    /// Starts Zapret for the given active slots.
    pub fn start_slots(
        &self,
        flavor: ZapretFlavor,
        slots: &[SlotSpec],
        custom_hostlist: &[String],
        exclude_hostlist: &[String],
    ) -> Result<()> {
        self.stop();
        if slots.is_empty() {
            return Ok(());
        }

        let binary = match flavor {
            ZapretFlavor::Zapret2 => zapret2_binary_path(&self.bin_dir).ok_or_else(|| {
                Error::Process("zapret2 binary is not installed; download it first".into())
            })?,
            ZapretFlavor::Flowseal => flowseal_binary_path(&self.bin_dir).ok_or_else(|| {
                Error::Process("Flowseal zapret binary is not installed; download it first".into())
            })?,
        };

        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.error = None;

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
            guard.children = spawned_children;
            guard.slots = slot_infos;
            guard.running = true;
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

            let work_dir = binary.parent();
            match self.spawn_binary(&binary, work_dir, &args, &primary.profile.id) {
                Ok(rc) => {
                    let pid = rc.pid;
                    if let Ok(mut pids) = self.active_pids.write() {
                        pids.clear();
                        pids.insert(pid);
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
                }
                if !profile.udp_ports.is_empty() {
                    args.push(format!("--wf-udp-out={}", profile.udp_ports));
                }
            }
        }
        args.extend(self.prepare_profile_args(profile, &[], &[]));

        let rc = self.spawn_binary(&binary, binary.parent(), &args, "autotune")?;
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
        let mut exited = HashMap::new();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut idx = 0;
        while idx < guard.children.len() {
            match guard.children[idx].child.try_wait() {
                Ok(Some(status)) => {
                    let pid = guard.children[idx].pid;
                    exited.insert(pid, status.code());
                    guard.children.remove(idx);
                    if let Ok(mut pids) = self.active_pids.write() {
                        pids.remove(&pid);
                    }
                }
                _ => idx += 1,
            }
        }
        if guard.running && guard.children.is_empty() {
            guard.running = false;
            guard.error = Some("zapret process exited unexpectedly".to_string());
            guard.slots.clear();
        }
        exited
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
