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
