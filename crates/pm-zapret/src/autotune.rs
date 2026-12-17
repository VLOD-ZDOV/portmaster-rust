//! Strategy auto-tuning for YouTube and Discord.

use std::net::ToSocketAddrs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
use crate::iptables_linux::set_autotune_probe_rules;
use crate::model::{AutoTuneCandidateResult, AutoTuneStatus, ZapretFlavor, ZapretProfile};
use crate::Zapret;

const YOUTUBE_PROBE_URLS: &[&str] = &[
    "https://www.youtube.com/generate_204",
    "https://i.ytimg.com/generate_204",
];

const DISCORD_PROBE_URLS: &[&str] = &[
    "https://discord.com/api/v10/gateway",
    "https://cdn.discordapp.com/",
];

const PROBE_HOSTS: &[&str] = &[
    "www.youtube.com:443",
    "i.ytimg.com:443",
    "discord.com:443",
    "cdn.discordapp.com:443",
];

/// Coordinates background strategy benchmarking and cancellation.
pub struct AutoTuneController {
    pub status: Mutex<AutoTuneStatus>,
    pub cancel: AtomicBool,
}

impl Default for AutoTuneController {
    fn default() -> Self {
        Self {
            status: Mutex::new(AutoTuneStatus::default()),
            cancel: AtomicBool::new(false),
        }
    }
}

fn resolve_probe_ips() -> Vec<String> {
    let mut ips = Vec::new();
    for host_port in PROBE_HOSTS {
        if let Ok(addrs) = host_port.to_socket_addrs() {
            for addr in addrs {
                let s = addr.ip().to_string();
                if !ips.contains(&s) {
                    ips.push(s);
                }
            }
        }
    }
    ips
}

fn probe_urls(agent: &ureq::Agent, urls: &[&str]) -> (bool, Option<u64>, Option<String>) {
    let mut last_err = None;
    for url in urls {
        let started = Instant::now();
        match agent
            .get(*url)
            .header("User-Agent", "Mozilla/5.0 Portmaster-Zapret-Probe")
            .call()
        {
            Ok(resp) => {
                let code = resp.status().as_u16();
                if (200..500).contains(&code) {
                    return (true, Some(started.elapsed().as_millis().max(1) as u64), None);
                }
                last_err = Some(format!("HTTP {code}"));
            }
            Err(e) => {
                last_err = Some(e.to_string());
            }
        }
    }
    (false, None, last_err)
}

pub fn start_autotune(
    zapret: Arc<Zapret>,
    flavor: ZapretFlavor,
    test_youtube: bool,
    test_discord: bool,
    auto_apply: bool,
) -> crate::Result<AutoTuneStatus> {
    struct RunningGuard<'a> {
        status: &'a std::sync::Mutex<AutoTuneStatus>,
        armed: bool,
    }
    impl Drop for RunningGuard<'_> {
        fn drop(&mut self) {
            if self.armed {
                self.status.lock().unwrap_or_else(|e| e.into_inner()).running = false;
            }
        }
    }

    {
        let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
        if st.running {
            return Err(crate::Error::InvalidRequest(
                "auto-tune is already running".into(),
            ));
        }
        st.running = true;
    }
    let mut guard = RunningGuard {
        status: &zapret.autotune.status,
        armed: true,
    };

    let candidates: Vec<ZapretProfile> = zapret
        .list_profiles()
        .into_iter()
        .filter(|p| p.flavor == flavor)
        .collect();
    if candidates.is_empty() {
        return Err(crate::Error::InvalidRequest(format!(
            "no strategies available for {}",
            flavor.as_str()
        )));
    }

    let mut test_youtube = test_youtube;
    let mut test_discord = test_discord;
    let mut targets = Vec::new();
    if test_youtube {
        targets.push("youtube".to_string());
    }
    if test_discord {
        targets.push("discord".to_string());
    }
    if targets.is_empty() {
        test_youtube = true;
        test_discord = true;
        targets.push("youtube".to_string());
        targets.push("discord".to_string());
    }

    zapret.autotune.cancel.store(false, Ordering::Release);
    let initial = AutoTuneStatus {
        running: true,
        flavor: flavor.as_str().to_string(),
        targets: targets.clone(),
        current_index: 0,
        total: candidates.len(),
        current_profile: candidates[0].name.clone(),
        best_profile_id: None,
        results: Vec::new(),
        error: None,
    };
    {
        let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
        *st = initial.clone();
    }
    guard.armed = false;
    drop(guard);

    std::thread::spawn(move || {
        struct AutoTuneWorkerCleanup {
            zapret: Arc<Zapret>,
            finished: bool,
        }
        impl Drop for AutoTuneWorkerCleanup {
            fn drop(&mut self) {
                #[cfg(target_os = "linux")]
                set_autotune_probe_rules(&[], false);
                if !self.finished {
                    let mut st = self
                        .zapret
                        .autotune
                        .status
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    st.running = false;
                    st.current_profile.clear();
                }
            }
        }

        let mut worker_cleanup = AutoTuneWorkerCleanup {
            zapret: Arc::clone(&zapret),
            finished: false,
        };

        let was_running = zapret.manager.is_running();
        #[cfg(not(target_os = "linux"))]
        if was_running {
            zapret.suspend_for_autotune();
        }

        let probe_ips = resolve_probe_ips();
        #[cfg(target_os = "linux")]
        set_autotune_probe_rules(&probe_ips, true);
        #[cfg(not(target_os = "linux"))]
        let _ = probe_ips;

        let mut results: Vec<AutoTuneCandidateResult> = Vec::with_capacity(candidates.len());

        for (idx, prof) in candidates.iter().enumerate() {
            if zapret.autotune.cancel.load(Ordering::Acquire) {
                break;
            }
            {
                let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
                st.current_index = idx + 1;
                st.current_profile = prof.name.clone();
            }

            let agent_cfg = ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_millis(2500)))
                .timeout_global(Some(Duration::from_millis(3500)))
                .http_status_as_error(false)
                .build();
            let agent = ureq::Agent::new_with_config(agent_cfg);

            let child_res = zapret.manager.spawn_autotune_candidate(flavor, prof);
            let mut child = match child_res {
                Ok(c) => c,
                Err(err) => {
                    let res = AutoTuneCandidateResult {
                        profile_id: prof.id.clone(),
                        name: prof.name.clone(),
                        flavor: flavor.as_str().to_string(),
                        youtube_ok: false,
                        youtube_ms: None,
                        youtube_error: Some(err.to_string()),
                        discord_ok: false,
                        discord_ms: None,
                        discord_error: Some(err.to_string()),
                        score: -1000,
                    };
                    results.push(res.clone());
                    let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
                    st.results.push(res);
                    continue;
                }
            };

            // Give nfqws2/winws2 a brief moment to bind NFQUEUE/WinDivert.
            let settle_ms = if cfg!(windows) { 400 } else { 250 };
            std::thread::sleep(Duration::from_millis(settle_ms));

            if let Some(exit_err) = child.try_wait_error() {
                drop(child);
                if cfg!(windows) {
                    std::thread::sleep(Duration::from_millis(150));
                }
                let res = AutoTuneCandidateResult {
                    profile_id: prof.id.clone(),
                    name: prof.name.clone(),
                    flavor: flavor.as_str().to_string(),
                    youtube_ok: false,
                    youtube_ms: None,
                    youtube_error: Some(exit_err.clone()),
                    discord_ok: false,
                    discord_ms: None,
                    discord_error: Some(exit_err),
                    score: -1000,
                };
                results.push(res.clone());
                let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
                st.results.push(res);
                continue;
            }

            let (yt_ok, yt_ms, yt_err) = if test_youtube {
                probe_urls(&agent, YOUTUBE_PROBE_URLS)
            } else {
                (true, None, None)
            };
            let (dc_ok, dc_ms, dc_err) = if test_discord {
                probe_urls(&agent, DISCORD_PROBE_URLS)
            } else {
                (true, None, None)
            };

            drop(child);
            if cfg!(windows) {
                std::thread::sleep(Duration::from_millis(150));
            }

            let mut score: i64 = 0;
            if test_youtube {
                score += if yt_ok { 1000 - yt_ms.unwrap_or(500) as i64 } else { -500 };
            }
            if test_discord {
                score += if dc_ok { 1000 - dc_ms.unwrap_or(500) as i64 } else { -500 };
            }

            let res = AutoTuneCandidateResult {
                profile_id: prof.id.clone(),
                name: prof.name.clone(),
                flavor: flavor.as_str().to_string(),
                youtube_ok: if test_youtube { yt_ok } else { false },
                youtube_ms: yt_ms,
                youtube_error: yt_err,
                discord_ok: if test_discord { dc_ok } else { false },
                discord_ms: dc_ms,
                discord_error: dc_err,
                score,
            };
            results.push(res);

            let mut sorted = results.clone();
            sorted.sort_by(|a, b| b.score.cmp(&a.score));
            let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
            st.results = sorted;
            st.best_profile_id = st
                .results
                .first()
                .filter(|r| r.score > 0)
                .map(|r| r.profile_id.clone());
        }

        #[cfg(target_os = "linux")]
        set_autotune_probe_rules(&[], false);

        let best_id = {
            let mut sorted = results;
            sorted.sort_by(|a, b| b.score.cmp(&a.score));
            let winner = sorted.first().filter(|r| r.score > 0).map(|r| r.profile_id.clone());
            let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
            st.results = sorted;
            st.best_profile_id = winner.clone();
            st.running = false;
            st.current_profile.clear();
            winner
        };
        worker_cleanup.finished = true;

        let cancelled = zapret.autotune.cancel.load(Ordering::Acquire);
        if auto_apply && !cancelled {
            if let Some(winner_id) = best_id {
                match zapret.select_profile(&winner_id, Some(flavor), true) {
                    Ok(()) => return,
                    Err(error) => {
                        tracing::warn!(%error, winner_id, "zapret: failed to apply autotune winner");
                    }
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        if was_running {
            if let Err(error) = zapret.restart() {
                tracing::warn!(%error, "zapret: failed to restore previous profile after autotune");
            }
        }
        #[cfg(target_os = "linux")]
        let _ = was_running;
    });

    Ok(initial)
}
