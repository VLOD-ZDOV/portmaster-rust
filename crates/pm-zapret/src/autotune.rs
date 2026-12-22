//! Strategy auto-tuning for YouTube and Discord, including a ByeByeDPI-style
//! parallel multi-domain strategy tester for userspace `ciadpi`.

use std::collections::HashSet;
use std::io::Read;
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

const BYEBYEDPI_YOUTUBE_DOMAINS: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "i.ytimg.com",
    "yt3.ggpht.com",
    "youtubei.googleapis.com",
    "manifest.googlevideo.com",
    "rr1---sn-4axm-n8vs.googlevideo.com",
    "rr1---sn-gvnuxaxjvh-o8ge.googlevideo.com",
];

const BYEBYEDPI_DISCORD_DOMAINS: &[&str] = &[
    "discord.com",
    "discord.gg",
    "discordapp.com",
    "discord.media",
    "cdn.discordapp.com",
    "gateway.discord.gg",
    "stable.dl2.discordapp.net",
];

const PROBE_HOSTS: &[&str] = &[
    "www.youtube.com:443",
    "i.ytimg.com:443",
    "discord.com:443",
    "cdn.discordapp.com:443",
];

/// Battle-tested ByeDPI strategies adapted from `romanvht/ByeByeDPI`'s
/// `proxytest_strategies.list`. `{sni}` is replaced with `www.google.com`,
/// unsupported `-At,r,s,c` is normalized to `-At,r,s`, and Linux-only `-S`
/// (`--md5sig`) is omitted on Windows.
const BYEBYEDPI_RAW_STRATEGIES: &[&str] = &[
    "-d1 -d3:5:3+s -r1+s -a1",
    "-o1 -r1+s -s1+s -d3+s -a1",
    "-o1 -r-5+se -a1",
    "-s1 -d3+s -a1 -At,r,s,c -r1+s -a1",
    "-d1 -s1+s -r1+s -f-1 -t8 -a1",
    "-f-1 -t8 -n {sni} -a1",
    "-q1 -r25+s -a1",
    "-o1+s -d3+s -a1",
    "-d1 -s1+s -d3+s -s6+s -d9+s -s12+s -d15+s -s20+s -d25+s -s30+s -d35+s -a1",
    "-d1 -s1+s -d2+s -s3+s -d6+s -s12+s -d14+s -s20+s -d24+s -s30+s -a1",
    "-d1 -s1+s -s3+s -s6+s -s9+s -s12+s -s15+s -s20+s -s30+s -a1",
    "-o1 -a1 -At,r,s,c -f-1 -a1 -At,r,s,c -d1+sm -a1 -At,r,s,c -n {sni} -Qr -f1 -d1+sm -s2+sm -S -a1",
    "-o1 -a1 -At,r,s,c -f-1 -a1 -At,r,s,c -o1 -a1 -At,r,s,c -r1+s -f-1 -t6 -a1",
    "-f-1 -Qr -a1 -At,r,s,c -r1+s -d8+s -a1",
    "-n {sni} -Qr -f-1 -r1+s -a1",
    "-n {sni} -Qr -d1 -f-1 -a1",
    "-n {sni} -Qr -s1+sm -f-204 -a1 -At,r,s,c -d1 -s3+s -s5+s -a1 -At,r,s,c -o2 -f-43 -a1 -At,r,s,c -r6 -Mh -s1+s -s3+sm -a1",
    "-n {sni} -Qr -f-205 -a1 -At,r,s,c -s1:3:2+sm -a1 -At,r,s,c -s5:8:2+sm -a1 -At,r,s,c -d3 -q7 -r6 -Mh -f-43 -a1",
    "-s3:5:2+sm -f-200 -Qr -a1 -At,r,s,c -d1 -s4+sm -s8+sm -d10:3:4+sm -a1 -At,r,s,c -o2 -f-30 -At,r,s,c -Mh -r6+s -s2:7:2+sm -s16:6:3+sm -f-250 -a1 -At,r,s,c -s3+sm -s6+sm -s7+sm -q30+sm -a1",
    "-q2 -s4 -s3+s -r3+s -s5+s -s6+s -s7+s -s9+s -Mh,d,r -a1 -At,r,s,c -s2+s -r2+s -d4+s -d5+s -s6+s -s7+s -d8+s -a1",
    "-o1 -a1 -At,r,s,c -s1 -s5+s -s10+s -s15+s -s20+s -r1+s -a1 -At,r,s,c -s1 -s5+s -s10+s -s15+s -s20+s -a1",
    "-d1+s -s50+s -a1 -At,r,s,c -f20 -r2+s -a1 -At,r,s,c -d2 -s1+s -s5+s -s10+s -s15+s -s25+s -s35+s -s50+s -s60+s -a1",
    "-d1 -q2 -a1 -At,r,s,c -s5 -o1+s -d3+s -s6+s -d9+s -s12+s -d15+s -s20+s -d25+s -s30+s -d35+s -a1",
    "-f1+nm -t6 -a1 -At,r,s,c -s1+sm -a1 -At,r,s,c -s5+sm -a1 -At,r,s,c -d3 -q7 -r6 -Mh -a1",
    "-d1 -d3+s -s5+s -d6+s -s7+s -d8+s -s10+s -a1 -t12 -At,r,s,c -r6",
    "-o1 -r-5+se -a1 -At,r,s,c -d1 -n {sni} -Qr -f-1 -a1",
    "-d1 -s1+s -o2+s -r1+s -e1 -m1 -f-1 -t2 -a1",
    "-d1 -o2 -a1 -At,r,s,c -o1 -a1 -At,r,s,c -f-1 -r1+s -a1",
    "-f-1 -n {sni} -Qr -r6 -t4 -a1",
    "-s4+s -r9+s -a1",
    "-o1 -a1 -At,r,s,c -f1+nm -t6 -a1",
    "-o1 -a1 -At,r,s,c -d1 -a1",
];

fn normalize_byebyedpi_args(raw: &str) -> Vec<String> {
    let replaced = raw
        .replace("{sni}", "www.google.com")
        .replace("-At,r,s,c", "-At,r,s");
    let mut tokens: Vec<String> = replaced
        .split_whitespace()
        .map(str::to_string)
        .collect();
    if cfg!(windows) {
        let had_s = tokens.iter().any(|t| t == "-S" || t == "--md5sig");
        tokens.retain(|t| t != "-S" && t != "--md5sig");
        if had_s && !tokens.iter().any(|t| t == "-t" || t.starts_with("-t") || t.starts_with("--ttl")) {
            tokens.insert(0, "-t8".to_string());
        }
    }
    tokens
}

/// Returns the curated ByeByeDPI strategy bank sanitized for `ciadpi` v0.17.3.
pub fn byedpi_strategy_bank() -> Vec<ZapretProfile> {
    BYEBYEDPI_RAW_STRATEGIES
        .iter()
        .enumerate()
        .map(|(idx, raw)| {
            let args = normalize_byebyedpi_args(raw);
            let label = args.iter().take(6).cloned().collect::<Vec<_>>().join(" ");
            ZapretProfile {
                id: format!("byedpi-tune-{:02}", idx + 1),
                name: format!("ByeByeDPI #{:02} ({label})", idx + 1),
                flavor: ZapretFlavor::ByeDpi,
                description: raw.replace("{sni}", "www.google.com"),
                args,
                tcp_ports: "80,443,2053,2083,2087,2096,8443".to_string(),
                udp_ports: "443,19294-19344,50000-65535".to_string(),
                hostlist: Vec::new(),
                game_filter: false,
                builtin: false,
                source_file: None,
            }
        })
        .collect()
}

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

pub(crate) fn resolve_probe_ips() -> Vec<String> {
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

fn compute_median(mut values: Vec<u64>) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some((values[mid - 1] + values[mid]) / 2)
    }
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

/// Live reachability report for YouTube and Discord.
#[derive(Debug, Clone, Default)]
pub struct LiveHealthReport {
    pub youtube_ok: bool,
    pub youtube_ms: Option<u64>,
    pub youtube_error: Option<String>,
    pub discord_ok: bool,
    pub discord_ms: Option<u64>,
    pub discord_error: Option<String>,
}

fn build_quick_agent(proxy_port: Option<u16>, timeout: Duration) -> Option<ureq::Agent> {
    let mut cfg = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false);
    if let Some(port) = proxy_port {
        let proxy_url = format!("socks5://127.0.0.1:{port}");
        let proxy = ureq::Proxy::new(&proxy_url).ok()?;
        cfg = cfg.proxy(Some(proxy));
    }
    Some(cfg.build().into())
}

/// Probes YouTube and Discord endpoints directly or via a local ByeDPI SOCKS5 port.
pub fn probe_live_health(proxy_port: Option<u16>) -> LiveHealthReport {
    let Some(agent) = build_quick_agent(proxy_port, Duration::from_millis(2500)) else {
        return LiveHealthReport {
            youtube_error: Some("failed to build probe client".to_string()),
            discord_error: Some("failed to build probe client".to_string()),
            ..LiveHealthReport::default()
        };
    };
    let (yt_res, dc_res) = std::thread::scope(|s| {
        let yt = s.spawn(|| probe_urls(&agent, &["https://www.youtube.com/generate_204"]));
        let dc = s.spawn(|| probe_urls(&agent, &["https://discord.com/api/v10/gateway"]));
        (
            yt.join().unwrap_or((false, None, Some("probe panicked".to_string()))),
            dc.join().unwrap_or((false, None, Some("probe panicked".to_string()))),
        )
    });
    LiveHealthReport {
        youtube_ok: yt_res.0,
        youtube_ms: yt_res.1,
        youtube_error: yt_res.2,
        discord_ok: dc_res.0,
        discord_ms: dc_res.1,
        discord_error: dc_res.2,
    }
}

/// Queries an external IP echo service directly or through a local SOCKS5 port.
pub fn probe_external_ip(proxy_port: Option<u16>) -> Option<String> {
    let agent = build_quick_agent(proxy_port, Duration::from_millis(2500))?;
    let mut resp = agent
        .get("https://api.ipify.org?format=json")
        .header("User-Agent", "Portmaster-SelfTest")
        .call()
        .ok()?;
    let body = resp.body_mut().read_to_string().ok()?;
    let val: serde_json::Value = serde_json::from_str(&body).ok()?;
    val.get("ip").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Probes a list of domains in bounded parallel batches, reading up to 64 KB
/// of each response body to detect silent DPI stalls and truncation (mirroring
/// ByeByeDPI's `SiteCheckUtils.kt`).
fn probe_domains_parallel(
    agent: &ureq::Agent,
    domains: &[&str],
    cancel: &AtomicBool,
    max_concurrency: usize,
) -> (usize, Vec<u64>, Option<String>) {
    let mut passed = 0usize;
    let mut latencies = Vec::new();
    let mut last_err = None;

    for chunk in domains.chunks(max_concurrency.max(1)) {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let batch_results: Vec<(bool, Option<u64>, Option<String>)> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|domain| {
                    s.spawn(move || {
                        let url = format!("https://{domain}");
                        let started = Instant::now();
                        match agent
                            .get(&url)
                            .header("User-Agent", "Mozilla/5.0 Portmaster-ByeDPI-Probe")
                            .header("Connection", "close")
                            .call()
                        {
                            Ok(mut resp) => {
                                let code = resp.status().as_u16();
                                if !(200..500).contains(&code) {
                                    return (false, None, Some(format!("HTTP {code}")));
                                }
                                let mut sink = [0u8; 8192];
                                let mut total_read = 0usize;
                                let mut body_reader = resp.body_mut().as_reader().take(65_536);
                                loop {
                                    match body_reader.read(&mut sink) {
                                        Ok(0) => break,
                                        Ok(n) => total_read += n,
                                        Err(e) => {
                                            return (
                                                false,
                                                None,
                                                Some(format!("{domain}: body read error: {e}")),
                                            );
                                        }
                                    }
                                }
                                let _ = total_read;
                                (
                                    true,
                                    Some(started.elapsed().as_millis().max(1) as u64),
                                    None,
                                )
                            }
                            Err(e) => (false, None, Some(format!("{domain}: {e}"))),
                        }
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().ok())
                .collect()
        });
        for (ok, ms, err) in batch_results {
            if ok {
                passed += 1;
                if let Some(m) = ms {
                    latencies.push(m);
                }
            } else if err.is_some() {
                last_err = err;
            }
        }
    }

    (passed, latencies, last_err)
}

fn failed_candidate(
    prof: &ZapretProfile,
    flavor: ZapretFlavor,
    err_msg: String,
    total_checks: usize,
) -> AutoTuneCandidateResult {
    AutoTuneCandidateResult {
        profile_id: prof.id.clone(),
        name: prof.name.clone(),
        flavor: flavor.as_str().to_string(),
        youtube_ok: false,
        youtube_ms: None,
        youtube_error: Some(err_msg.clone()),
        discord_ok: false,
        discord_ms: None,
        discord_error: Some(err_msg),
        passed_checks: 0,
        total_checks,
        success_percent: 0,
        median_ms: None,
        args: prof.args.clone(),
        score: -1000,
    }
}

pub fn start_autotune(
    zapret: Arc<Zapret>,
    flavor: ZapretFlavor,
    test_youtube: bool,
    test_discord: bool,
    auto_apply: bool,
) -> crate::Result<AutoTuneStatus> {
    let mode = if flavor == ZapretFlavor::ByeDpi {
        "byebyedpi"
    } else {
        "presets"
    };
    start_autotune_with_mode(zapret, flavor, mode, test_youtube, test_discord, auto_apply)
}

pub fn start_autotune_with_mode(
    zapret: Arc<Zapret>,
    flavor: ZapretFlavor,
    mode: &str,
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

    let effective_mode = if flavor == ZapretFlavor::ByeDpi
        && mode.trim().eq_ignore_ascii_case("byebyedpi")
    {
        "byebyedpi".to_string()
    } else {
        "presets".to_string()
    };

    let mut candidates: Vec<ZapretProfile> = zapret
        .list_profiles()
        .into_iter()
        .filter(|p| p.flavor == flavor)
        .collect();
    if effective_mode == "byebyedpi" {
        let mut seen_args: HashSet<Vec<String>> =
            candidates.iter().map(|p| p.args.clone()).collect();
        // A saved auto-tune winner keeps its bank ID; skip the bank entry with the same
        // ID so the result ID always maps to the args that were actually probed.
        let seen_ids: HashSet<String> = candidates.iter().map(|p| p.id.clone()).collect();
        for bank_prof in byedpi_strategy_bank() {
            if seen_ids.contains(&bank_prof.id) {
                continue;
            }
            if seen_args.insert(bank_prof.args.clone()) {
                candidates.push(bank_prof);
            }
        }
    }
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
        mode: effective_mode.clone(),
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

        let is_byedpi = flavor == ZapretFlavor::ByeDpi;
        let is_byebyedpi_mode = is_byedpi && effective_mode == "byebyedpi";
        let was_running = zapret.manager.is_running();
        #[cfg(not(target_os = "linux"))]
        if was_running && !is_byedpi {
            zapret.suspend_for_autotune();
        }

        let probe_ips = resolve_probe_ips();
        #[cfg(target_os = "linux")]
        if !is_byedpi && !set_autotune_probe_rules(&probe_ips, true) {
            let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
            st.error = Some(
                "failed to route probe traffic through the candidate (iptables or DNS error)"
                    .to_string(),
            );
            return;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = probe_ips;

        let total_checks = if is_byebyedpi_mode {
            (if test_youtube {
                BYEBYEDPI_YOUTUBE_DOMAINS.len()
            } else {
                0
            }) + (if test_discord {
                BYEBYEDPI_DISCORD_DOMAINS.len()
            } else {
                0
            })
        } else {
            (if test_youtube { 1 } else { 0 }) + (if test_discord { 1 } else { 0 })
        };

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

            let (mut child, proxy_opt) = if is_byedpi {
                // ureq's `socks5://` resolves target domains locally before SOCKS5 CONNECT,
                // so ciadpi runs cleanly with `-N` (`allow_domain = false`).
                match zapret.manager.spawn_byedpi_autotune_candidate(prof, false) {
                    Ok((c, port)) => match ureq::Proxy::new(&format!("socks5://127.0.0.1:{port}")) {
                        Ok(p) => (c, Some(p)),
                        Err(err) => {
                            drop(c);
                            let res = failed_candidate(prof, flavor, err.to_string(), total_checks);
                            results.push(res.clone());
                            let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
                            st.results.push(res);
                            continue;
                        }
                    },
                    Err(err) => {
                        let res = failed_candidate(prof, flavor, err.to_string(), total_checks);
                        results.push(res.clone());
                        let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
                        st.results.push(res);
                        continue;
                    }
                }
            } else {
                match zapret.manager.spawn_autotune_candidate(flavor, prof) {
                    Ok(c) => (c, None),
                    Err(err) => {
                        let res = failed_candidate(prof, flavor, err.to_string(), total_checks);
                        results.push(res.clone());
                        let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
                        st.results.push(res);
                        continue;
                    }
                }
            };

            let (conn_ms, glob_ms) = if is_byebyedpi_mode {
                (2000, 3000)
            } else {
                (2500, 3500)
            };
            let agent_cfg = ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_millis(conn_ms)))
                .timeout_global(Some(Duration::from_millis(glob_ms)))
                .http_status_as_error(false)
                .proxy(proxy_opt)
                .build();
            let agent = ureq::Agent::new_with_config(agent_cfg);

            // Give nfqws2/winws2 a brief moment to bind NFQUEUE/WinDivert.
            if !is_byedpi {
                let settle_ms = if cfg!(windows) { 400 } else { 250 };
                std::thread::sleep(Duration::from_millis(settle_ms));
            }

            if let Some(exit_err) = child.try_wait_error() {
                drop(child);
                if cfg!(windows) && !is_byedpi {
                    std::thread::sleep(Duration::from_millis(150));
                }
                let res = failed_candidate(prof, flavor, exit_err, total_checks);
                results.push(res.clone());
                let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
                st.results.push(res);
                continue;
            }

            let res = if is_byebyedpi_mode {
                let mut all_latencies = Vec::new();
                let (yt_passed, yt_lats, yt_err) = if test_youtube {
                    probe_domains_parallel(&agent, BYEBYEDPI_YOUTUBE_DOMAINS, &zapret.autotune.cancel, 6)
                } else {
                    (0, Vec::new(), None)
                };
                let (dc_passed, dc_lats, dc_err) = if test_discord {
                    probe_domains_parallel(&agent, BYEBYEDPI_DISCORD_DOMAINS, &zapret.autotune.cancel, 6)
                } else {
                    (0, Vec::new(), None)
                };
                let yt_ms = compute_median(yt_lats.clone());
                let dc_ms = compute_median(dc_lats.clone());
                all_latencies.extend(yt_lats);
                all_latencies.extend(dc_lats);
                let median_ms = compute_median(all_latencies);
                let passed_checks = yt_passed + dc_passed;
                let success_percent = if total_checks > 0 {
                    ((passed_checks * 100) / total_checks).min(100) as u8
                } else {
                    0
                };
                let yt_ok = test_youtube && yt_passed > 0 && yt_passed * 2 >= BYEBYEDPI_YOUTUBE_DOMAINS.len();
                let dc_ok = test_discord && dc_passed > 0 && dc_passed * 2 >= BYEBYEDPI_DISCORD_DOMAINS.len();
                let score = if passed_checks == 0 {
                    -1000
                } else {
                    (i64::from(success_percent) * 10_000) - (median_ms.unwrap_or(5000) as i64)
                };
                AutoTuneCandidateResult {
                    profile_id: prof.id.clone(),
                    name: prof.name.clone(),
                    flavor: flavor.as_str().to_string(),
                    youtube_ok: yt_ok,
                    youtube_ms: yt_ms,
                    youtube_error: if yt_ok { None } else { yt_err },
                    discord_ok: dc_ok,
                    discord_ms: dc_ms,
                    discord_error: if dc_ok { None } else { dc_err },
                    passed_checks,
                    total_checks,
                    success_percent,
                    median_ms,
                    args: prof.args.clone(),
                    score,
                }
            } else {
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
                let mut passed_checks = 0usize;
                let mut lats = Vec::new();
                let mut score: i64 = 0;
                if test_youtube {
                    if yt_ok {
                        passed_checks += 1;
                        if let Some(m) = yt_ms {
                            lats.push(m);
                        }
                        score += 1000 - yt_ms.unwrap_or(500) as i64;
                    } else {
                        score -= 500;
                    }
                }
                if test_discord {
                    if dc_ok {
                        passed_checks += 1;
                        if let Some(m) = dc_ms {
                            lats.push(m);
                        }
                        score += 1000 - dc_ms.unwrap_or(500) as i64;
                    } else {
                        score -= 500;
                    }
                }
                let success_percent = if total_checks > 0 {
                    ((passed_checks * 100) / total_checks).min(100) as u8
                } else {
                    0
                };
                let median_ms = compute_median(lats);
                AutoTuneCandidateResult {
                    profile_id: prof.id.clone(),
                    name: prof.name.clone(),
                    flavor: flavor.as_str().to_string(),
                    youtube_ok: if test_youtube { yt_ok } else { false },
                    youtube_ms: yt_ms,
                    youtube_error: yt_err,
                    discord_ok: if test_discord { dc_ok } else { false },
                    discord_ms: dc_ms,
                    discord_error: dc_err,
                    passed_checks,
                    total_checks,
                    success_percent,
                    median_ms,
                    args: prof.args.clone(),
                    score,
                }
            };

            drop(child);
            if cfg!(windows) && !is_byedpi {
                std::thread::sleep(Duration::from_millis(150));
            }

            results.push(res);

            let mut sorted = results.clone();
            sorted.sort_by(|a, b| b.score.cmp(&a.score));
            let mut st = zapret.autotune.status.lock().unwrap_or_else(|e| e.into_inner());
            st.results = sorted;
            st.best_profile_id = st
                .results
                .iter()
                .find(|r| r.meets_targets(test_youtube, test_discord))
                .map(|r| r.profile_id.clone());
        }

        #[cfg(target_os = "linux")]
        set_autotune_probe_rules(&[], false);

        let best_id = {
            let mut sorted = results;
            sorted.sort_by(|a, b| b.score.cmp(&a.score));
            let winner = sorted
                .iter()
                .find(|r| r.meets_targets(test_youtube, test_discord))
                .map(|r| r.profile_id.clone());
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
                match zapret.select_or_save_profile(&winner_id, Some(flavor), true) {
                    Ok(()) => return,
                    Err(error) => {
                        tracing::warn!(%error, winner_id, "zapret: failed to apply autotune winner");
                    }
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        if was_running && !is_byedpi {
            if let Err(error) = zapret.restart() {
                tracing::warn!(%error, "zapret: failed to restore previous profile after autotune");
            }
        }
        #[cfg(target_os = "linux")]
        let _ = was_running;
    });

    Ok(initial)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byebyedpi_strategy_bank_is_sanitized_and_substantial() {
        let bank = byedpi_strategy_bank();
        assert!(bank.len() >= 25);
        for prof in &bank {
            assert_eq!(prof.flavor, ZapretFlavor::ByeDpi);
            assert!(!prof.args.is_empty());
            assert!(
                !prof.args.iter().any(|a| a.contains("-At,r,s,c")),
                "unsupported -At,r,s,c found in {}",
                prof.id
            );
            assert!(
                !prof.args.iter().any(|a| a.contains("{sni}")),
                "unexpanded {{sni}} found in {}",
                prof.id
            );
            #[cfg(windows)]
            assert!(
                !prof.args.iter().any(|a| a == "-S" || a == "--md5sig"),
                "Linux-only -S found on Windows in {}",
                prof.id
            );
        }
    }

    #[test]
    fn median_computation_handles_odd_even_and_empty() {
        assert_eq!(compute_median(vec![]), None);
        assert_eq!(compute_median(vec![42]), Some(42));
        assert_eq!(compute_median(vec![30, 10, 20]), Some(20));
        assert_eq!(compute_median(vec![40, 10, 30, 20]), Some(25));
    }
}
