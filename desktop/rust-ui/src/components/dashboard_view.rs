//! Dashboard overview matching Qt6 `DashboardView.qml`:
//! - Animated SecurityShield header with live status badges
//! - 1-click Protection Scenarios (Balanced / Gaming / Privacy / Public Wi-Fi)
//! - Live Connections distribution bar chart (Accepted / Blocked / Rerouted)
//! - Protection Self-Test card (IP/GeoIP, DNS DoT/DoH, Firewall, YouTube & Discord DPI)
//! - Active apps & countries summary

use std::collections::HashMap;

use leptos::prelude::*;

use crate::i18n::Lang;
use crate::state::{AppState, Page};

#[component]
pub fn DashboardView() -> impl IntoView {
    let state = expect_context::<AppState>();
    let lang = state.lang;
    let is_ru = move || lang.get() == Lang::Ru;

    let s_init = state.clone();
    Effect::new(move |_| {
        s_init.refresh_scenarios();
        s_init.refresh_zapret();
        s_init.refresh_network_analytics();
    });

    view! {
        <div class="space-y-5">
            // Hero Header with SecurityShield & Status Pills
            <div class="pm-card-glow flex flex-col md:flex-row md:items-center justify-between gap-4">
                <div class="flex items-center gap-4">
                    <div class="w-12 h-12 rounded-xl flex items-center justify-center bg-[#121213] border border-[#2c2c2c]">
                        <svg viewBox="0 0 24 24" class="w-7 h-7 pm-shield-pulse" fill="none" stroke=move || {
                            if state.zapret_status.get().firewall_paused_by_zapret { "#e9d31d" } else { "#1de966" }
                        } stroke-width="1.8">
                            <path stroke-linecap="round" stroke-linejoin="round" d="M12 3l7 3v6c0 4.5-3 7.8-7 9-4-1.2-7-4.5-7-9V6l7-3z" />
                            <path stroke-linecap="round" stroke-linejoin="round" d="M9 12l2 2 4-4" />
                        </svg>
                    </div>
                    <div>
                        <h1 class="text-xl font-bold text-white">
                            {move || if is_ru() { "Панель управления" } else { "Dashboard" }}
                        </h1>
                        <p class="text-xs text-[#ababab]">
                            {move || if is_ru() {
                                "Быстрые сценарии, проверка утечек, DPI-обход и сводка активности"
                            } else {
                                "Quick scenarios, leak self-test, DPI bypass, and live activity summary"
                            }}
                        </p>
                    </div>
                </div>

                <div class="flex flex-wrap items-center gap-2">
                    {move || {
                        let st = state.zapret_status.get();
                        if st.firewall_paused_by_zapret {
                            view! { <span class="pm-badge pm-badge-warn">"WinDivert Zapret"</span> }.into_any()
                        } else {
                            view! { <span class="pm-badge pm-badge-ok">"Firewall Active"</span> }.into_any()
                        }
                    }}
                    {
                        let s_dpi = state.clone();
                        move || {
                            let st = s_dpi.zapret_status.get();
                            let label = if st.running {
                                format!("DPI: {}", st.flavor)
                            } else {
                                "DPI: Off".to_string()
                            };
                            let cls = if st.running { "pm-badge pm-badge-info" } else { "pm-badge pm-badge-muted" };
                            let s_nav = s_dpi.clone();
                            view! {
                                <button on:click=move |_| s_nav.navigate(Page::Zapret) class=cls style="cursor:pointer;">
                                    {label}
                                </button>
                            }
                        }
                    }
                    {
                        let s_xray = state.clone();
                        move || {
                            let xs = s_xray.xray_status.get();
                            let connected = xs.node_name.is_some() && xs.enabled;
                            let label = xs.node_name.clone().unwrap_or_else(|| "Xray: Off".to_string());
                            let cls = if connected { "pm-badge pm-badge-ok" } else { "pm-badge pm-badge-muted" };
                            let s_nav = s_xray.clone();
                            view! {
                                <button on:click=move |_| s_nav.navigate(Page::Xray) class=cls style="cursor:pointer;">
                                    {label}
                                </button>
                            }
                        }
                    }
                </div>
            </div>

            // 1-Click Protection Scenarios
            <div class="space-y-2.5">
                <div class="flex items-center justify-between">
                    <h2 class="text-sm font-semibold text-white">
                        {move || if is_ru() { "Сценарии защиты в 1 клик" } else { "1-Click Protection Scenarios" }}
                    </h2>
                    <span class="text-[11px] text-[#888888]">
                        {move || if is_ru() { "Мгновенно переключают правила фаервола, DNS и игровых портов" } else { "Instantly adjusts firewall, DNS, and gaming port presets" }}
                    </span>
                </div>
                <div class="pm-grid-4">
                    {
                        let s_sc = state.clone();
                        move || {
                            let list = s_sc.scenarios.get();
                            let ru = is_ru();
                            list.into_iter().map(|sc| {
                                let s_click = s_sc.clone();
                                let id = sc.id.clone();
                                let cls = if sc.active { "pm-scenario-card active" } else { "pm-scenario-card" };
                                let title = if ru { sc.name_ru.clone() } else { sc.name_en.clone() };
                                let desc = if ru { sc.description_ru.clone() } else { sc.description_en.clone() };
                                let active = sc.active;
                                view! {
                                    <button class=cls on:click=move |_| s_click.apply_scenario(id.clone())>
                                        <div class="flex items-center justify-between mb-1.5">
                                            <span class="text-sm font-semibold text-white">{title}</span>
                                            {if active {
                                                view! { <span class="pm-badge pm-badge-info">"ON"</span> }.into_any()
                                            } else {
                                                view! { <span class="text-[10px] text-[#666666]">"Apply"</span> }.into_any()
                                            }}
                                        </div>
                                        <p class="text-[11px] text-[#9e9ea7] leading-relaxed">{desc}</p>
                                    </button>
                                }
                            }).collect_view()
                        }
                    }
                </div>
            </div>

            // Main 2-column row: Live Connections Chart + Protection Self-Test
            <div class="pm-grid-2">
                // Connections Summary & Bar Chart
                <div class="pm-card space-y-3">
                    <div class="flex items-center justify-between">
                        <div>
                            <h2 class="text-sm font-semibold text-white">
                                {move || if is_ru() { "Активность соединений" } else { "Connection Activity" }}
                            </h2>
                            <p class="text-[11px] text-[#888888]">
                                {move || format!("{} total tracked", state.connections.get().len())}
                            </p>
                        </div>
                        <button class="pm-btn" on:click={
                            let s = state.clone();
                            move |_| s.navigate(Page::Monitor)
                        }>
                            {move || if is_ru() { "Монитор" } else { "Monitor" }}
                        </button>
                    </div>
                    {move || {
                        let conns = state.connections.get();
                        let total = conns.len().max(1);
                        let mut accepted = 0usize;
                        let mut blocked = 0usize;
                        let mut tunneled = 0usize;
                        for c in &conns {
                            let reason = c.verdict_reason.to_ascii_lowercase();
                            if reason.contains("tunnel") || reason.contains("xray") || reason.contains("spn") {
                                tunneled += 1;
                            } else if c.verdict.to_ascii_lowercase().contains("block")
                                || c.verdict.to_ascii_lowercase().contains("drop")
                            {
                                blocked += 1;
                            } else {
                                accepted += 1;
                            }
                        }
                        let max_v = accepted.max(blocked).max(tunneled).max(1);
                        let h_acc = (accepted * 100 / max_v).max(4);
                        let h_blk = (blocked * 100 / max_v).max(4);
                        let h_tun = (tunneled * 100 / max_v).max(4);
                        view! {
                            <div class="space-y-3">
                                <div class="pm-bar-chart">
                                    <div class="pm-bar-col">
                                        <span class="text-[11px] font-mono text-[#3df57f]">{accepted}</span>
                                        <div class="pm-bar-fill" style=format!("height:{h_acc}%;background:linear-gradient(180deg,#3df57f,#18823d);")></div>
                                        <span class="text-[10px] text-[#888888]">"Allow"</span>
                                    </div>
                                    <div class="pm-bar-col">
                                        <span class="text-[11px] font-mono text-[#ff6b6b]">{blocked}</span>
                                        <div class="pm-bar-fill" style=format!("height:{h_blk}%;background:linear-gradient(180deg,#ff6b6b,#811818);")></div>
                                        <span class="text-[10px] text-[#888888]">"Block"</span>
                                    </div>
                                    <div class="pm-bar-col">
                                        <span class="text-[11px] font-mono text-[#78b3ff]">{tunneled}</span>
                                        <div class="pm-bar-fill" style=format!("height:{h_tun}%;background:linear-gradient(180deg,#78b3ff,#28559a);")></div>
                                        <span class="text-[10px] text-[#888888]">"Tunnel"</span>
                                    </div>
                                </div>
                                <div class="text-[11px] text-[#888888] flex justify-between border-t border-[#26262a] pt-2">
                                    <span>{format!("Blocked ratio: {}%", blocked * 100 / total)}</span>
                                    <span>{format!("Profiles: {}", state.profiles.get().len())}</span>
                                </div>
                            </div>
                        }
                    }}
                </div>

                // Protection Self-Test (IP / DNS / Firewall / YouTube / Discord)
                <div class="pm-card space-y-3">
                    <div class="flex items-center justify-between">
                        <div>
                            <h2 class="text-sm font-semibold text-white">
                                {move || if is_ru() { "Тест защиты и утечек" } else { "Protection & Leak Self-Test" }}
                            </h2>
                            <p class="text-[11px] text-[#888888]">
                                {move || if is_ru() { "Внешний IP, DNS, фаервол и доступность YouTube/Discord" } else { "External IP, DNS privacy, firewall, YouTube & Discord" }}
                            </p>
                        </div>
                        <button
                            class="pm-btn pm-btn-primary"
                            disabled=move || state.self_test_busy.get()
                            on:click={
                                let s = state.clone();
                                move |_| s.run_self_test()
                            }
                        >
                            {move || if state.self_test_busy.get() {
                                if is_ru() { "Проверка..." } else { "Checking..." }
                            } else if is_ru() {
                                "Проверить защиту"
                            } else {
                                "Run Self-Test"
                            }}
                        </button>
                    </div>

                    {move || match state.self_test_report.get() {
                        None => view! {
                            <div class="text-xs text-[#888888] py-6 text-center border border-dashed border-[#2c2c2c] rounded-lg">
                                {if is_ru() {
                                    "Нажмите «Проверить защиту» для диагностики IP, DNS и обхода DPI."
                                } else {
                                    "Click 'Run Self-Test' to check external IP, DNS, and DPI bypass."
                                }}
                            </div>
                        }.into_any(),
                        Some(rep) => {
                            let grade_cls = match rep.grade.as_str() {
                                "protected" => "pm-badge pm-badge-ok",
                                "warning" => "pm-badge pm-badge-warn",
                                _ => "pm-badge pm-badge-err",
                            };
                            let ip_text = rep.external_ip.clone().unwrap_or_else(|| "—".to_string());
                            let geo_text = format!(
                                "{} {} {}",
                                rep.country_code.clone().unwrap_or_default(),
                                rep.country_name.clone().unwrap_or_default(),
                                rep.as_org.clone().unwrap_or_default()
                            );
                            view! {
                                <div class="space-y-2.5">
                                    <div class="flex items-center justify-between bg-[#151518] border border-[#26262a] rounded-lg p-2.5">
                                        <div>
                                            <div class="text-[11px] text-[#888888]">"External IP"</div>
                                            <div class="text-sm font-mono font-semibold text-white">{ip_text}</div>
                                            <div class="text-[11px] text-[#9e9ea7]">{geo_text}</div>
                                        </div>
                                        <span class=grade_cls>{rep.grade.to_uppercase()}</span>
                                    </div>
                                    <div class="grid grid-cols-2 gap-2">
                                        {rep.checks.into_iter().map(|ch| {
                                            let cls = if ch.ok { "pm-badge pm-badge-ok" } else { "pm-badge pm-badge-err" };
                                            view! {
                                                <div class="flex items-center justify-between bg-[#151518] border border-[#26262a] rounded-md px-2.5 py-2">
                                                    <span class="text-xs text-[#dddde3]">{ch.label}</span>
                                                    <span class=cls>{ch.detail}</span>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                </div>
                            }.into_any()
                        }
                    }}
                </div>
            </div>

            // Attempted Traffic & Kernel Pre-Handshake Analytics Panel
            <div class="pm-card space-y-3">
                {
                    let s_an = state.clone();
                    move || {
                        let ru = is_ru();
                        let snap = s_an.network_analytics.get().unwrap_or_default();
                        let ebpf = snap.ebpf.clone();
                        let funnel = snap.funnel.clone();
                        let totals = snap.totals.clone();
                        let fmt_bytes = |b: u64| -> String {
                            if b < 1024 {
                                format!("{b} B")
                            } else if b < 1024 * 1024 {
                                format!("{:.1} KB", b as f64 / 1024.0)
                            } else if b < 1024 * 1024 * 1024 {
                                format!("{:.2} MB", b as f64 / (1024.0 * 1024.0))
                            } else {
                                format!("{:.2} GB", b as f64 / (1024.0 * 1024.0 * 1024.0))
                            }
                        };
                        let f_tot = funnel.total_attempts.max(1) as f64;
                        let w_dns = (funnel.dns_blocked as f64 / f_tot) * 100.0;
                        let w_kern = (funnel.kernel_pre_handshake_blocked as f64 / f_tot) * 100.0;
                        let w_syn = ((funnel.handshake_syn_blocked + funnel.active_blocked) as f64 / f_tot) * 100.0;
                        let w_udp = ((funnel.udp_blocked + funnel.inspect_blocked) as f64 / f_tot) * 100.0;
                        let w_ok = (funnel.allowed_attempts as f64 / f_tot) * 100.0;
                        let ebpf_aborts = ebpf.connect_blocked + ebpf.sendmsg_blocked;
                        let ebpf_badge = if ebpf.active {
                            if ru {
                                format!("eBPF Ядро: {} хуков • {} правил • {} до SYN", ebpf.hooks.len(), ebpf.rules_synced, ebpf_aborts)
                            } else {
                                format!("Kernel eBPF: {} hooks • {} rules • {} pre-SYN", ebpf.hooks.len(), ebpf.rules_synced, ebpf_aborts)
                            }
                        } else {
                            let mode = if ebpf.mode.is_empty() { "NFQUEUE + conntrack".to_string() } else { ebpf.mode.clone() };
                            match ebpf.reason {
                                Some(ref r) => format!("{mode} ({r})"),
                                None => mode,
                            }
                        };
                        let s_tog = s_an.clone();
                        let s_rst = s_an.clone();
                        let s_ref = s_an.clone();
                        let cur_enabled = ebpf.enabled_setting;
                        let apps = snap.apps.into_iter().take(8).collect::<Vec<_>>();
                        let buckets = snap.timeline_10s;
                        let max_b = buckets
                            .iter()
                            .map(|b| b.blocked_attempts.max(b.allowed_attempts))
                            .max()
                            .unwrap_or(1)
                            .max(1);

                        view! {
                            <div class="space-y-3">
                                <div class="flex flex-wrap items-center justify-between gap-2">
                                    <div>
                                        <h2 class="text-sm font-semibold text-white">
                                            {if ru { "Скрытая активность: Попытки и заблокированный трафик" } else { "Hidden Activity: Blocked Attempts & Prevented Traffic" }}
                                        </h2>
                                        <p class="text-[11px] text-[#888888]">
                                            {if ru { "Сколько раз программы пытались выйти в сеть и сколько данных фаервол не выпустил наружу" } else { "How often apps tried to reach the network and how much data was stopped before leaving" }}
                                        </p>
                                    </div>
                                    <div class="flex flex-wrap items-center gap-2">
                                        <span class=if ebpf.active { "pm-badge pm-badge-ok" } else { "pm-badge pm-badge-muted" }>
                                            {ebpf_badge}
                                        </span>
                                        <button class="pm-btn" on:click=move |_| s_tog.set_ebpf_pre_handshake(!cur_enabled)>
                                            {if cur_enabled { "eBPF: ON" } else { "eBPF: OFF" }}
                                        </button>
                                        <button class="pm-btn" on:click=move |_| s_ref.refresh_network_analytics()>
                                            "↻"
                                        </button>
                                        <button class="pm-btn" on:click=move |_| s_rst.reset_network_analytics()>
                                            {if ru { "Сброс" } else { "Reset" }}
                                        </button>
                                    </div>
                                </div>

                                // 4-Stage Funnel Proportional Bar
                                <div class="w-full h-2.5 rounded-full bg-[#22242c] overflow-hidden flex">
                                    <div style=format!("width:{w_dns:.2}%;background:#a78bfa;")></div>
                                    <div style=format!("width:{w_kern:.2}%;background:#e01d1d;")></div>
                                    <div style=format!("width:{w_syn:.2}%;background:#f97316;")></div>
                                    <div style=format!("width:{w_udp:.2}%;background:#f59e0b;")></div>
                                    <div style=format!("width:{w_ok:.2}%;background:#1de966;")></div>
                                </div>

                                // 4 Funnel Stage KPI Cards
                                <div class="pm-grid-4">
                                    <div class="bg-[#131418] border border-[#252730] rounded-lg p-2.5">
                                        <div class="text-[10px] text-[#9a9ca8]">{if ru { "1. DNS (до IP)" } else { "1. DNS (pre-IP)" }}</div>
                                        <div class="text-lg font-mono font-bold text-[#a78bfa]">{funnel.dns_blocked}</div>
                                        <div class="text-[10px] text-[#6f7382]">{if ru { "Остановлено до резолва" } else { "Stopped before lookup" }}</div>
                                    </div>
                                    <div class="bg-[#131418] border border-[#252730] rounded-lg p-2.5">
                                        <div class="text-[10px] text-[#9a9ca8]">{if ru { "2. Ядро / Фаервол" } else { "2. Kernel / Firewall" }}</div>
                                        <div class="text-lg font-mono font-bold text-[#f03c3c]">
                                            {funnel.kernel_pre_handshake_blocked + funnel.handshake_syn_blocked + funnel.udp_blocked + funnel.inspect_blocked + funnel.active_blocked}
                                        </div>
                                        <div class="text-[10px] text-[#6f7382] font-mono">
                                            {format!("pre-SYN: {} • FW: {}", funnel.kernel_pre_handshake_blocked, funnel.handshake_syn_blocked + funnel.udp_blocked + funnel.inspect_blocked + funnel.active_blocked)}
                                        </div>
                                    </div>
                                    <div class="bg-[#131418] border border-[#252730] rounded-lg p-2.5">
                                        <div class="text-[10px] text-[#9a9ca8]">{if ru { "3. Сорвано попыток (байты)" } else { "3. Blocked Attempted Load" }}</div>
                                        <div class="text-lg font-mono font-bold text-[#f59e0b]">{fmt_bytes(totals.blocked_bytes)}</div>
                                        <div class="text-[10px] text-[#6f7382] font-mono">
                                            {format!("{} pkts • {}/min", totals.blocked_packets, totals.blocked_per_min)}
                                        </div>
                                    </div>
                                    <div class="bg-[#131418] border border-[#252730] rounded-lg p-2.5">
                                        <div class="text-[10px] text-[#9a9ca8]">{if ru { "4. Реально прошло / Retx" } else { "4. Actual Traffic / Retx" }}</div>
                                        <div class="text-lg font-mono font-bold text-[#1de966]">{fmt_bytes(totals.allowed_rx_bytes + totals.allowed_tx_bytes)}</div>
                                        <div class="text-[10px] text-[#6f7382] font-mono">
                                            {format!("TCP retx: {} • storms: {}", totals.tcp_retransmits, totals.retry_storm_apps)}
                                        </div>
                                    </div>
                                </div>

                                // Compact 6m Attempt Timeline Bars
                                <div class="bg-[#131418] border border-[#242630] rounded-lg p-2.5">
                                    <div class="text-[10px] text-[#9a9ca8] mb-1.5">
                                        {if ru { "Таймлайн попыток (6 мин): Ядро / SYN / DNS vs Пропущено" } else { "Attempt Timeline (6m): Kernel / SYN / DNS vs Allowed" }}
                                    </div>
                                    <div class="flex items-end gap-0.5 h-16">
                                        {buckets.into_iter().map(|b| {
                                            let h_blk = ((b.blocked_attempts * 100) / max_b).min(100);
                                            let h_ok = ((b.allowed_attempts * 100) / max_b).min(100);
                                            let color = if b.kernel_aborts > 0 { "#e01d1d" } else if b.dns_blocked > b.handshake_blocked { "#a78bfa" } else { "#f97316" };
                                            view! {
                                                <div class="flex-1 h-full flex items-end relative">
                                                    <div class="w-full rounded-t" style=format!("height:{h_ok}%;background:rgba(29,233,102,0.22);position:absolute;bottom:0;")></div>
                                                    <div class="w-full rounded-t" style=format!("height:{h_blk}%;background:{color};position:relative;")></div>
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                </div>

                                // Per-App Attempted vs Actual Rows
                                <div class="space-y-1.5">
                                    {if apps.is_empty() {
                                        view! {
                                            <div class="text-xs text-[#6c707e]">
                                                {if ru { "Пока нет зафиксированных попыток." } else { "No attempts recorded yet." }}
                                            </div>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <div class="space-y-1.5">
                                                {apps.into_iter().map(|app| {
                                                    let storm = app.retry_storm;
                                                    let beacon = app.beacon_interval_sec;
                                                    let targets = app.top_blocked_targets.iter().take(2).map(|t| format!("{} ({})", t.target, t.attempts)).collect::<Vec<_>>().join(" • ");
                                                    let pkey = app.profile_key.clone();
                                                    let s_open = s_an.clone();
                                                    view! {
                                                        <button
                                                            class="w-full text-left flex flex-wrap items-center justify-between gap-2 bg-[#14151a] hover:bg-[#20222b] border border-[#242630] rounded-md px-3 py-2"
                                                            on:click=move |_| s_open.navigate(Page::AppDetail(pkey.clone()))
                                                        >
                                                            <div class="min-w-[160px] flex-1">
                                                                <div class="flex items-center gap-1.5">
                                                                    <span class="text-xs font-semibold text-white">{app.profile_name}</span>
                                                                    {if storm { view! { <span class="pm-badge pm-badge-err">"RETRY STORM"</span> }.into_any() } else { view! { <span></span> }.into_any() }}
                                                                    {if let Some(sec) = beacon { view! { <span class="pm-badge pm-badge-info">{format!("BEACON ~{sec}s")}</span> }.into_any() } else { view! { <span></span> }.into_any() }}
                                                                </div>
                                                                <div class="text-[10px] font-mono text-[#7f8394] truncate">{targets}</div>
                                                            </div>
                                                            <div class="text-[11px] font-mono text-[#ff8080]">
                                                                {format!("blk: {} ({}/m) • kern:{} fw:{} dns:{}", app.blocked_attempts, app.blocked_per_min, app.kernel_pre_handshake_blocked, app.handshake_syn_blocked + app.udp_blocked + app.inspect_blocked + app.active_blocked, app.dns_blocked)}
                                                            </div>
                                                            <div class="text-[11px] font-mono">
                                                                <span class="text-[#fbbf24]">{format!("try: {}", fmt_bytes(app.blocked_bytes))}</span>
                                                                <span class="text-[#666] mx-1.5">"|"</span>
                                                                <span class="text-[#3df57f]">{format!("real: {}", fmt_bytes(app.allowed_rx_bytes + app.allowed_tx_bytes))}</span>
                                                            </div>
                                                        </button>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        }.into_any()
                                    }}
                                </div>
                            </div>
                        }
                    }
                }
            </div>

            // Top Countries Card
            <div class="pm-card space-y-2.5">
                <h2 class="text-sm font-semibold text-white">
                    {move || if is_ru() { "География подключений" } else { "Top Connection Countries" }}
                </h2>
                {move || {
                    let mut counts: HashMap<String, usize> = HashMap::new();
                    for c in state.connections.get() {
                        if let Some(cc) = c.country.filter(|s| !s.is_empty()) {
                            *counts.entry(cc).or_default() += 1;
                        }
                    }
                    let mut sorted: Vec<(String, usize)> = counts.into_iter().collect();
                    sorted.sort_by(|a, b| b.1.cmp(&a.1));
                    sorted.truncate(8);
                    if sorted.is_empty() {
                        view! { <div class="text-xs text-[#888888]">"No external country data recorded yet."</div> }.into_any()
                    } else {
                        view! {
                            <div class="flex flex-wrap gap-2">
                                {sorted.into_iter().map(|(cc, cnt)| {
                                    view! {
                                        <span class="pm-badge pm-badge-muted font-mono">
                                            {format!("{cc}: {cnt}")}
                                        </span>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any()
                    }
                }}
            </div>
        </div>
    }
}
