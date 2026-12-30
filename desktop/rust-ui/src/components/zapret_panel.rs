//! Zapret / ByeDPI DPI bypass control panel — full parity with Qt6 `ZapretView.qml`:
//! - Tab 0: Overview, Quick Toggles (Smart Scope, Watchdog), Active Multi-Bypass Slots & Fast Auto-Tune
//! - Tab 1: Strategy Matrix (all strategies with persisted YT/Video/DC/QUIC checkmarks, single-test & editor)
//! - Tab 2: Per-App Multi-Bypass Management (run multiple strategies simultaneously for different apps)

use leptos::prelude::*;

use crate::i18n::Lang;
use crate::state::app_state::ZapretProfile;
use crate::state::AppState;

fn read_profile_str(cfg: &Option<serde_json::Value>, key: &str) -> String {
    let Some(obj) = cfg.as_ref().and_then(|v| v.as_object()) else {
        return String::new();
    };
    if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
        return s.trim().to_string();
    }
    let mut cur = obj;
    let parts: Vec<&str> = key.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        let Some(val) = cur.get(*part) else {
            return String::new();
        };
        if i + 1 == parts.len() {
            return val.as_str().unwrap_or("").trim().to_string();
        }
        let Some(next) = val.as_object() else {
            return String::new();
        };
        cur = next;
    }
    String::new()
}

fn format_checked_ago(ts: i64, is_ru: bool) -> String {
    if ts <= 0 {
        return if is_ru { "не проверялась" } else { "untested" }.to_string();
    }
    let now = (js_sys::Date::now() / 1000.0) as i64;
    let diff = (now - ts).max(0);
    if diff < 60 {
        if is_ru { "только что" } else { "just now" }.to_string()
    } else if diff < 3600 {
        format!("{}{}", diff / 60, if is_ru { " мин назад" } else { "m ago" })
    } else if diff < 86400 {
        format!("{}{}", diff / 3600, if is_ru { " ч назад" } else { "h ago" })
    } else {
        format!("{}{}", diff / 86400, if is_ru { " дн назад" } else { "d ago" })
    }
}

fn tokenize_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == '\\' && q == '"' {
                if let Some(&next) = chars.peek() {
                    if next == '"' || next == '\\' {
                        cur.push(next);
                        chars.next();
                        continue;
                    }
                }
            }
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
            in_token = true;
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            in_token = true;
        } else if ch.is_whitespace() {
            if in_token {
                out.push(std::mem::take(&mut cur));
                in_token = false;
            }
        } else {
            cur.push(ch);
            in_token = true;
        }
    }
    if in_token {
        out.push(cur);
    }
    out
}

#[component]
pub fn ZapretPanel() -> impl IntoView {
    let state = expect_context::<AppState>();
    let lang = state.lang;
    let is_ru = move || lang.get() == Lang::Ru;

    // 0 = Overview & Auto-Tune, 1 = Strategy Matrix, 2 = Per-App Bypasses
    let (active_tab, set_active_tab) = signal(0u8);
    let (selected_flavor, set_selected_flavor) = signal(String::new());

    // Auto-tune options
    let (tune_yt, set_tune_yt) = signal(true);
    let (tune_dc, set_tune_dc) = signal(true);
    let (tune_quic, set_tune_quic) = signal(false);
    let (tune_auto_apply, set_tune_auto_apply) = signal(true);
    let (tune_mode, set_tune_mode) = signal("smart".to_string());

    // Matrix filters
    let (check_filter, set_check_filter) = signal("all".to_string());
    let (flavor_filter, set_flavor_filter) = signal("all".to_string());
    let (search_query, set_search_query) = signal(String::new());

    // Custom strategy editor drawer
    let (show_editor, set_show_editor) = signal(false);
    let (edit_id, set_edit_id) = signal(String::new());
    let (edit_name, set_edit_name) = signal(String::new());
    let (edit_flavor, set_edit_flavor) = signal("zapret2".to_string());
    let (edit_tcp, set_edit_tcp) = signal("80,443".to_string());
    let (edit_udp, set_edit_udp) = signal("443,19294-19344,50000-50100".to_string());
    let (edit_args, set_edit_args) = signal(String::new());
    let (edit_desc, set_edit_desc) = signal(String::new());

    // Assign-to-App modal state: Some((profile_id, profile_name, flavor))
    let (assign_target, set_assign_target) = signal(Option::<(String, String, String)>::None);
    let (assign_search, set_assign_search) = signal(String::new());

    // 2-step Add-App-Bypass modal: open + optional picked (app_id, app_name)
    let (add_modal_open, set_add_modal_open) = signal(false);
    let (picked_app, set_picked_app) = signal(Option::<(String, String)>::None);
    let (add_search, set_add_search) = signal(String::new());

    let s_init = state.clone();
    Effect::new(move |_| {
        s_init.refresh_zapret();
    });

    let current_flavor = {
        let s = state.clone();
        move || {
            let sel = selected_flavor.get();
            let raw = if !sel.is_empty() {
                sel
            } else {
                s.zapret_status.get().flavor
            };
            match raw.to_ascii_lowercase().as_str() {
                "native" | "rust" | "builtin" => "native".to_string(),
                "byedpi" | "ciadpi" => "byedpi".to_string(),
                "flowseal" => "flowseal".to_string(),
                _ => "zapret2".to_string(),
            }
        }
    };

    let checked_count = {
        let s = state.clone();
        move || {
            s.zapret_profiles
                .get()
                .iter()
                .filter(|p| p.last_check.is_some())
                .count()
        }
    };

    let overridden_apps = {
        let s = state.clone();
        move || {
            s.profiles
                .get()
                .into_iter()
                .filter(|p| {
                    let mode = read_profile_str(&p.config, "zapret/mode");
                    let pid = read_profile_str(&p.config, "zapret/profileId");
                    let args = read_profile_str(&p.config, "zapret/customArgs");
                    (!mode.is_empty() && mode != "default") || !pid.is_empty() || !args.is_empty()
                })
                .collect::<Vec<_>>()
        }
    };

    let open_editor_for = move |prof: Option<ZapretProfile>| {
        if let Some(p) = prof {
            let is_builtin = p.builtin;
            set_edit_id.set(if is_builtin { String::new() } else { p.id.clone() });
            set_edit_name.set(if is_builtin {
                format!("{} (Custom)", p.name)
            } else {
                p.name
            });
            set_edit_flavor.set(p.flavor);
            set_edit_tcp.set(if p.tcp_ports.is_empty() {
                "80,443".to_string()
            } else {
                p.tcp_ports
            });
            set_edit_udp.set(p.udp_ports);
            set_edit_args.set(p.args.join(" "));
            set_edit_desc.set(p.description);
        } else {
            let fl = current_flavor();
            set_edit_id.set(String::new());
            set_edit_name.set(String::new());
            set_edit_flavor.set(fl.clone());
            set_edit_tcp.set("80,443".to_string());
            set_edit_udp.set("443,19294-19344,50000-50100".to_string());
            set_edit_args.set(if fl == "byedpi" {
                "-T 2 -L 3 -s 1+s -d 3+s -r 1+s -a 2".to_string()
            } else {
                "--lua-desync=fake:blob=fake_default_tls --lua-desync=multisplit:pos=1,midsld"
                    .to_string()
            });
            set_edit_desc.set(String::new());
        }
        set_show_editor.set(true);
    };

    view! {
        <div class="space-y-4">
            // 1. HEADER CARD (Status, Actions, Tabs, Engine Switcher)
            <div class=move || {
                if state.zapret_status.get().running {
                    "pm-card-glow space-y-3"
                } else {
                    "pm-card space-y-3"
                }
            }>
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <div class="flex flex-wrap items-center gap-2.5 min-w-0">
                        <span class=move || if state.zapret_status.get().running {
                            "inline-block w-2.5 h-2.5 rounded-full bg-[#1de966]"
                        } else {
                            "inline-block w-2.5 h-2.5 rounded-full bg-[#6b6b76]"
                        }></span>
                        <h1 class="text-base font-bold text-white">
                            "Anti-DPI"
                        </h1>
                        {move || {
                            let st = state.zapret_status.get();
                            if st.running {
                                view! { <span class="pm-badge pm-badge-ok">{if is_ru() { "АКТИВЕН" } else { "ACTIVE" }}</span> }.into_any()
                            } else {
                                view! { <span class="pm-badge pm-badge-muted">{if is_ru() { "ОСТАНОВЛЕН" } else { "STOPPED" }}</span> }.into_any()
                            }
                        }}
                        <span class="text-xs text-[#9e9ea7] truncate">
                            {move || {
                                let st = state.zapret_status.get();
                                let nm = if !st.active_profile_name.is_empty() {
                                    st.active_profile_name
                                } else if !st.active_profile_id.is_empty() {
                                    st.active_profile_id
                                } else {
                                    "—".to_string()
                                };
                                let cnt = st.active_slots.len();
                                if cnt > 1 {
                                    format!("{nm} • {cnt} {}", if is_ru() { "обхода" } else { "slots" })
                                } else {
                                    nm
                                }
                            }}
                        </span>
                    </div>

                    <div class="flex flex-wrap items-center gap-2">
                        {
                            let s_run = state.clone();
                            move || if s_run.zapret_status.get().running {
                                let s = s_run.clone();
                                view! {
                                    <button class="pm-btn pm-btn-danger" on:click=move |_| s.zapret_action("stop")>
                                        {if is_ru() { "Остановить" } else { "Stop" }}
                                    </button>
                                }.into_any()
                            } else {
                                let s = s_run.clone();
                                view! {
                                    <button class="pm-btn pm-btn-ok" on:click=move |_| {
                                        let fl = current_flavor();
                                        let st = s.zapret_status.get_untracked();
                                        if fl == st.flavor && !st.active_profile_id.is_empty() {
                                            s.zapret_action("start");
                                        } else if let Some(p) = s.zapret_profiles.get_untracked().into_iter().find(|p| p.flavor == fl) {
                                            s.zapret_select_profile(p.id, fl);
                                        } else {
                                            s.zapret_download(fl);
                                        }
                                    }>
                                        {if is_ru() { "Запустить" } else { "Start" }}
                                    </button>
                                }.into_any()
                            }
                        }
                        <button
                            class="pm-btn"
                            hidden=move || !state.zapret_status.get().running
                            on:click={ let s = state.clone(); move |_| s.zapret_action("restart") }
                        >
                            {move || if is_ru() { "Перезапуск" } else { "Restart" }}
                        </button>
                        <button
                            class="pm-btn"
                            on:click={ let s = state.clone(); move |_| s.zapret_download(current_flavor()) }
                        >
                            {move || {
                                let st = state.zapret_status.get();
                                let fl = current_flavor();
                                let installed = match fl.as_str() {
                                    "byedpi" => st.byedpi_installed,
                                    "flowseal" => st.flowseal_installed,
                                    _ => st.zapret2_installed,
                                };
                                if installed {
                                    if is_ru() { format!("Обновить {fl}") } else { format!("Update {fl}") }
                                } else {
                                    if is_ru() { format!("Скачать {fl}") } else { format!("Install {fl}") }
                                }
                            }}
                        </button>
                        <button class="pm-btn" title="Refresh" on:click={ let s = state.clone(); move |_| s.refresh_zapret() }>
                            "↻"
                        </button>
                    </div>
                </div>

                // Sub-page Tabs + Engine Selector
                <div class="flex flex-wrap items-center justify-between gap-2 pt-2 border-t border-[#26262a]">
                    <div class="flex flex-wrap items-center gap-1.5">
                        <button
                            class=move || if active_tab.get() == 0 { "pm-btn pm-btn-primary" } else { "pm-btn" }
                            on:click=move |_| set_active_tab.set(0)
                        >
                            {move || if is_ru() { "Обзор и автоподбор" } else { "Overview & Auto-Tune" }}
                        </button>
                        <button
                            class=move || if active_tab.get() == 1 { "pm-btn pm-btn-primary" } else { "pm-btn" }
                            on:click=move |_| set_active_tab.set(1)
                        >
                            {move || {
                                let n = checked_count();
                                let base = if is_ru() { "Матрица стратегий" } else { "Strategy Matrix" };
                                if n > 0 { format!("{base} ({n})") } else { base.to_string() }
                            }}
                        </button>
                        <button
                            class=move || if active_tab.get() == 2 { "pm-btn pm-btn-primary" } else { "pm-btn" }
                            on:click=move |_| set_active_tab.set(2)
                        >
                            {move || {
                                let n = overridden_apps().len();
                                let base = if is_ru() { "Обходы приложений" } else { "Per-App Bypasses" };
                                if n > 0 { format!("{base} ({n})") } else { base.to_string() }
                            }}
                        </button>
                    </div>

                    <div class="flex flex-wrap items-center gap-1.5">
                        <button
                            class=move || if current_flavor() == "native" { "pm-btn pm-btn-ok" } else { "pm-btn" }
                            disabled=move || state.zapret_autotune.get().running
                            on:click=move |_| { set_selected_flavor.set("native".into()); set_flavor_filter.set("native".into()); }
                        >
                            "Portmaster DPI (Rust)"
                        </button>
                        <button
                            class=move || if current_flavor() == "byedpi" { "pm-btn pm-btn-ok" } else { "pm-btn" }
                            disabled=move || state.zapret_autotune.get().running
                            on:click=move |_| { set_selected_flavor.set("byedpi".into()); set_flavor_filter.set("byedpi".into()); }
                        >
                            "ByeDPI"
                        </button>
                        <button
                            class=move || if current_flavor() == "zapret2" { "pm-btn pm-btn-ok" } else { "pm-btn" }
                            disabled=move || state.zapret_autotune.get().running
                            on:click=move |_| { set_selected_flavor.set("zapret2".into()); set_flavor_filter.set("zapret2".into()); }
                        >
                            "Zapret v2"
                        </button>
                        <button
                            class=move || if current_flavor() == "flowseal" { "pm-btn pm-btn-ok" } else { "pm-btn" }
                            disabled=move || !state.zapret_status.get().supports_flowseal || state.zapret_autotune.get().running
                            on:click=move |_| { set_selected_flavor.set("flowseal".into()); set_flavor_filter.set("flowseal".into()); }
                        >
                            {move || if is_ru() { "Flowseal (пресеты)" } else { "Flowseal (presets)" }}
                        </button>
                    </div>
                </div>
            </div>

            // Windows Mode Switcher (only on Windows)
            <div
                class=move || if state.zapret_status.get().firewall_paused_by_zapret {
                    "pm-card-warn flex flex-wrap items-center justify-between gap-2"
                } else {
                    "pm-card flex flex-wrap items-center justify-between gap-2"
                }
                style:display=move || if state.zapret_status.get().windows { "flex" } else { "none" }
            >
                <span class="text-xs font-semibold text-white">
                    {move || if is_ru() { "Режим Windows:" } else { "Windows Mode:" }}
                </span>
                <div class="flex flex-wrap items-center gap-2">
                    <button
                        class=move || if !state.zapret_status.get().firewall_paused_by_zapret { "pm-btn pm-btn-ok" } else { "pm-btn" }
                        on:click={ let s = state.clone(); move |_| s.zapret_set_windows_mode("portmaster") }
                    >
                        {move || if is_ru() { "🛡 Portmaster + ByeDPI (без конфликта)" } else { "🛡 Portmaster + ByeDPI (Recommended)" }}
                    </button>
                    <button
                        class=move || if state.zapret_status.get().firewall_paused_by_zapret { "pm-btn pm-btn-warn" } else { "pm-btn" }
                        on:click={ let s = state.clone(); move |_| s.zapret_set_windows_mode("zapret") }
                    >
                        {move || if is_ru() { "⚡ WinDivert (фаервол на паузе)" } else { "⚡ WinDivert (Firewall Paused)" }}
                    </button>
                </div>
            </div>

            // =================================================================
            // TAB 0: OVERVIEW, QUICK TOGGLES, ACTIVE SLOTS & FAST AUTO-TUNE
            // =================================================================
            <div class="space-y-4" style:display=move || if active_tab.get() == 0 { "block" } else { "none" }>
                // Quick Toggles Strip
                <div class="pm-card flex flex-wrap items-center gap-x-5 gap-y-2.5 text-xs">
                    <label class="flex items-center gap-2 cursor-pointer text-[#d4d4dc]">
                        <input
                            type="checkbox"
                            prop:checked={ let s = state.clone(); move || s.setting_bool("zapret/autoStart", false) }
                            on:change={ let s = state.clone(); move |ev| s.update_setting("zapret/autoStart", serde_json::json!(event_target_checked(&ev))) }
                        />
                        <span>{move || if is_ru() { "Автозапуск" } else { "Auto-Start" }}</span>
                    </label>

                    <label class="flex items-center gap-2 cursor-pointer text-[#3df57f] font-medium">
                        <input
                            type="checkbox"
                            prop:checked={ let s = state.clone(); move || s.setting_bool("zapret/smartScope", true) }
                            on:change={ let s = state.clone(); move |ev| s.update_setting("zapret/smartScope", serde_json::json!(event_target_checked(&ev))) }
                        />
                        <span>{move || if is_ru() { "Не трогать обычные сайты" } else { "Smart Domain Scope" }}</span>
                    </label>

                    <label class="flex items-center gap-2 cursor-pointer text-[#d4d4dc]">
                        <input
                            type="checkbox"
                            prop:checked={ let s = state.clone(); move || s.setting_bool("zapret/gameFilter", false) }
                            on:change={ let s = state.clone(); move |ev| s.update_setting("zapret/gameFilter", serde_json::json!(event_target_checked(&ev))) }
                        />
                        <span>"Game Filter"</span>
                    </label>

                    <label class="flex items-center gap-2 cursor-pointer text-[#d4d4dc]">
                        <input
                            type="checkbox"
                            prop:checked={ let s = state.clone(); move || s.setting_bool("zapret/autoUpdate", true) }
                            on:change={ let s = state.clone(); move |ev| s.update_setting("zapret/autoUpdate", serde_json::json!(event_target_checked(&ev))) }
                        />
                        <span>{move || if is_ru() { "Автообновление" } else { "Auto-Update" }}</span>
                    </label>

                    <div class="flex items-center gap-2 ml-auto">
                        <label class="flex items-center gap-2 cursor-pointer">
                            <input
                                type="checkbox"
                                prop:checked=move || state.zapret_status.get().watchdog_enabled
                                on:change={ let s = state.clone(); move |ev| s.zapret_set_watchdog(event_target_checked(&ev), false) }
                            />
                            {move || {
                                let st = state.zapret_status.get();
                                let cls = match st.watchdog_status.as_str() {
                                    "healthy" | "switched" => "pm-badge pm-badge-ok",
                                    "offline" => "pm-badge pm-badge-warn",
                                    "degraded" => "pm-badge pm-badge-err",
                                    _ => "pm-badge pm-badge-muted",
                                };
                                let lbl = match (st.watchdog_status.as_str(), is_ru()) {
                                    ("healthy", true) => "Watchdog: ОК",
                                    ("healthy", false) => "Watchdog: OK",
                                    ("offline", true) => "Watchdog: Нет сети",
                                    ("offline", false) => "Watchdog: Offline",
                                    ("degraded", true) => "Watchdog: Сбой",
                                    ("degraded", false) => "Watchdog: Degraded",
                                    ("switched", true) => "Watchdog: Переключён",
                                    ("switched", false) => "Watchdog: Switched",
                                    ("idle", true) => "Watchdog: Ожидание",
                                    ("idle", false) => "Watchdog: Idle",
                                    (_, true) => "Watchdog: Выкл",
                                    (_, false) => "Watchdog: Off",
                                };
                                view! { <span class=cls>{lbl}</span> }
                            }}
                        </label>
                        <button class="pm-btn" on:click={
                            let s = state.clone();
                            move |_| s.zapret_set_watchdog(s.zapret_status.get_untracked().watchdog_enabled, true)
                        }>
                            {move || if is_ru() { "Проверить" } else { "Check" }}
                        </button>
                    </div>
                </div>

                // Active Multi-Bypass Slots
                <div class="pm-card space-y-2.5">
                    <div class="flex flex-wrap items-center justify-between gap-2">
                        <h2 class="text-sm font-semibold text-white">
                            {move || format!("{} ({})", if is_ru() { "Активные обходы" } else { "Active Bypass Slots" }, state.zapret_status.get().active_slots.len())}
                        </h2>
                        <button
                            class="pm-btn pm-btn-primary"
                            on:click=move |_| { set_picked_app.set(None); set_add_search.set(String::new()); set_add_modal_open.set(true); }
                        >
                            {move || if is_ru() { "+ Обход для приложения" } else { "+ App Bypass" }}
                        </button>
                    </div>

                    {move || {
                        let slots = state.zapret_status.get().active_slots;
                        if slots.is_empty() {
                            view! {
                                <p class="text-xs text-[#7e7e8a]">
                                    {if is_ru() {
                                        "Сейчас нет запущенных обходов. Запустите глобальный обход, автоподбор или добавьте обход для конкретного приложения."
                                    } else {
                                        "No active bypasses. Start a global bypass, run Auto-Tune, or add a per-app bypass."
                                    }}
                                </p>
                            }.into_any()
                        } else {
                            view! {
                                <div class="flex flex-wrap gap-2">
                                    {slots.into_iter().map(|slot| {
                                        let cls = if slot.is_global {
                                            "flex items-center gap-2 px-3 py-1.5 rounded-md bg-[#152a20] border border-[#1de966]/60 text-xs"
                                        } else {
                                            "flex items-center gap-2 px-3 py-1.5 rounded-md bg-[#182334] border border-[#4e97fa]/60 text-xs"
                                        };
                                        let label = if slot.is_global {
                                            if is_ru() { "Глобальный".to_string() } else { "Global".to_string() }
                                        } else {
                                            format!("#{} ({} {})", slot.slot, slot.apps_count, if is_ru() { "прил." } else { "apps" })
                                        };
                                        let meta = if slot.port > 0 {
                                            format!("{} :{}", slot.flavor, slot.port)
                                        } else if let Some(pid) = slot.pid {
                                            format!("{} PID {pid}", slot.flavor)
                                        } else {
                                            slot.flavor.clone()
                                        };
                                        view! {
                                            <div class=cls>
                                                <span class=if slot.is_global { "font-bold text-[#1de966]" } else { "font-bold text-[#8ab8f8]" }>{label}</span>
                                                <span class="text-white font-medium">{slot.profile_name}</span>
                                                <span class="font-mono text-[11px] text-[#8e8e98]">{meta}</span>
                                            </div>
                                        }
                                    }).collect_view()}
                                </div>
                            }.into_any()
                        }
                    }}
                </div>

                // Fast 2-Stage Auto-Tune Card
                <div class="pm-card space-y-3">
                    <div class="flex flex-wrap items-center justify-between gap-2">
                        <div class="flex flex-wrap items-center gap-3 text-xs">
                            <h2 class="text-sm font-semibold text-white">
                                {move || if is_ru() { "Автоподбор стратегий" } else { "Strategy Auto-Tune" }}
                            </h2>
                            <label class="flex items-center gap-1.5 cursor-pointer text-[#d4d4dc]">
                                <input type="checkbox" prop:checked=move || tune_yt.get() on:change=move |ev| set_tune_yt.set(event_target_checked(&ev))/>
                                "YouTube"
                            </label>
                            <label class="flex items-center gap-1.5 cursor-pointer text-[#d4d4dc]">
                                <input type="checkbox" prop:checked=move || tune_dc.get() on:change=move |ev| set_tune_dc.set(event_target_checked(&ev))/>
                                {move || if is_ru() { "Discord (+голос)" } else { "Discord (+Voice)" }}
                            </label>
                            <label class="flex items-center gap-1.5 cursor-pointer text-[#d4d4dc]">
                                <input type="checkbox" prop:checked=move || tune_quic.get() disabled=move || !tune_yt.get() on:change=move |ev| set_tune_quic.set(event_target_checked(&ev))/>
                                "QUIC"
                            </label>
                            <label class="flex items-center gap-1.5 cursor-pointer text-[#d4d4dc]">
                                <input type="checkbox" prop:checked=move || tune_auto_apply.get() on:change=move |ev| set_tune_auto_apply.set(event_target_checked(&ev))/>
                                {move || if is_ru() { "Автоприменение" } else { "Auto-Apply" }}
                            </label>
                        </div>

                        <div class="flex flex-wrap items-center gap-2">
                            <div class="flex items-center gap-1">
                                <button
                                    class=move || if tune_mode.get() == "smart" { "pm-btn pm-btn-ok" } else { "pm-btn" }
                                    disabled=move || state.zapret_autotune.get().running
                                    on:click=move |_| set_tune_mode.set("smart".into())
                                >
                                    {move || if is_ru() { "Умный (до пробития)" } else { "Smart (Auto)" }}
                                </button>
                                <button
                                    class=move || if tune_mode.get() == "fast" { "pm-btn pm-btn-ok" } else { "pm-btn" }
                                    disabled=move || state.zapret_autotune.get().running
                                    on:click=move |_| set_tune_mode.set("fast".into())
                                >
                                    {move || if is_ru() { "Быстрый" } else { "Fast" }}
                                </button>
                                <button
                                    class=move || if tune_mode.get() == "generate" { "pm-btn pm-btn-ok" } else { "pm-btn" }
                                    disabled=move || state.zapret_autotune.get().running
                                    on:click=move |_| set_tune_mode.set("generate".into())
                                >
                                    {move || if is_ru() { "С генерацией" } else { "Generate" }}
                                </button>
                                <button
                                    class=move || if tune_mode.get() == "full" { "pm-btn pm-btn-ok" } else { "pm-btn" }
                                    disabled=move || state.zapret_autotune.get().running
                                    on:click=move |_| set_tune_mode.set("full".into())
                                >
                                    {move || if is_ru() { "Полный" } else { "Full" }}
                                </button>
                            </div>
                            {
                                let s_tune = state.clone();
                                move || if s_tune.zapret_autotune.get().running {
                                    let s = s_tune.clone();
                                    view! {
                                        <button class="pm-btn pm-btn-danger" on:click=move |_| s.zapret_stop_autotune()>
                                            {if is_ru() { "Остановить" } else { "Stop" }}
                                        </button>
                                    }.into_any()
                                } else {
                                    let s = s_tune.clone();
                                    view! {
                                        <button
                                            class="pm-btn pm-btn-primary"
                                            disabled=move || !tune_yt.get() && !tune_dc.get()
                                            on:click=move |_| {
                                                s.zapret_start_autotune(
                                                    tune_mode.get_untracked(),
                                                    current_flavor(),
                                                    tune_yt.get_untracked(),
                                                    tune_dc.get_untracked(),
                                                    tune_auto_apply.get_untracked(),
                                                    tune_quic.get_untracked() && tune_yt.get_untracked(),
                                                    tune_dc.get_untracked(),
                                                );
                                            }
                                        >
                                            {if is_ru() { "Подобрать стратегию" } else { "Find Best Strategy" }}
                                        </button>
                                    }.into_any()
                                }
                            }
                        </div>
                    </div>

                    {
                        let s_tbl = state.clone();
                        move || {
                            let t = s_tbl.zapret_autotune.get();
                            let pct = if t.total > 0 { t.current_index * 100 / t.total } else { 0 };
                            let running = t.running;
                            let best_id = t.best_profile_id.clone().unwrap_or_default();
                            view! {
                                <div class="space-y-2">
                                    {if running {
                                        view! {
                                            <div class="space-y-1">
                                                <div class="flex justify-between text-[11px] text-[#8ab8f8]">
                                                    <span>{format!("{} / {} ({pct}%)", t.current_index, t.total)}</span>
                                                    <span class="truncate max-w-[60%]">{t.current_profile.clone()}</span>
                                                </div>
                                                <div class="pm-progress">
                                                    <div class="pm-progress-bar" style=format!("width:{pct}%;")></div>
                                                </div>
                                            </div>
                                        }.into_any()
                                    } else {
                                        view! { <span/> }.into_any()
                                    }}

                                    {t.error.clone().map(|err| view! {
                                        <div class="text-xs text-[#fbbf24]">{err}</div>
                                    })}

                                    {if !t.results.is_empty() {
                                        let s_rows = s_tbl.clone();
                                        view! {
                                            <div class="overflow-x-auto">
                                                <table class="pm-table">
                                                    <thead>
                                                        <tr>
                                                            <th>{if is_ru() { "Стратегия" } else { "Strategy" }}</th>
                                                            <th>{if is_ru() { "Успех" } else { "Score" }}</th>
                                                            <th>"YT / Vid / DC"</th>
                                                            <th>{if is_ru() { "Пинг" } else { "Latency" }}</th>
                                                            <th></th>
                                                        </tr>
                                                    </thead>
                                                    <tbody>
                                                        {t.results.into_iter().take(20).map(|r| {
                                                            let s_apply = s_rows.clone();
                                                            let pid = r.profile_id.clone();
                                                            let pid2 = r.profile_id.clone();
                                                            let pname = r.name.clone();
                                                            let flv = r.flavor.clone();
                                                            let flv2 = r.flavor.clone();
                                                            let is_best = !best_id.is_empty() && r.profile_id == best_id;
                                                            let usable = r.youtube_ok || r.discord_ok;
                                                            let badge_cls = if r.success_percent >= 75 {
                                                                "pm-badge pm-badge-ok"
                                                            } else if r.success_percent >= 40 {
                                                                "pm-badge pm-badge-warn"
                                                            } else {
                                                                "pm-badge pm-badge-err"
                                                            };
                                                            let lat = r.median_ms.map(|m| format!("{m} ms")).unwrap_or_else(|| "—".to_string());
                                                            view! {
                                                                <tr>
                                                                    <td class="text-white font-medium">
                                                                        {format!("{}{} · {}", if is_best { "★ " } else { "" }, r.flavor, r.name)}
                                                                    </td>
                                                                    <td><span class=badge_cls>{format!("{}%", r.success_percent)}</span></td>
                                                                    <td class="font-mono text-[11px] space-x-1.5">
                                                                        <span class=if r.youtube_ok { "text-[#1de966] font-bold" } else { "text-[#ef5350]" }>
                                                                            {if r.youtube_ok { "YT ✓" } else { "YT ✗" }}
                                                                        </span>
                                                                        <span
                                                                            class=if r.video_ok { "text-[#1de966]" } else { "text-[#7e7e8a]" }
                                                                            title="YouTube Video CDN (redirector.googlevideo.com)"
                                                                        >
                                                                            {if r.video_ok { "Vid ✓" } else { "Vid ✗" }}
                                                                        </span>
                                                                        <span class=if r.discord_ok { "text-[#1de966] font-bold" } else { "text-[#ef5350]" }>
                                                                            {if r.discord_ok { "DC ✓" } else { "DC ✗" }}
                                                                        </span>
                                                                    </td>
                                                                    <td class="font-mono text-[#ababab]">{lat}</td>
                                                                    <td class="text-right space-x-1.5 whitespace-nowrap">
                                                                        <button
                                                                            class="pm-btn"
                                                                            disabled={running || !usable}
                                                                            on:click=move |_| {
                                                                                set_assign_search.set(String::new());
                                                                                set_assign_target.set(Some((pid2.clone(), pname.clone(), flv2.clone())));
                                                                            }
                                                                        >
                                                                            {if is_ru() { "Для прил." } else { "For app" }}
                                                                        </button>
                                                                        <button
                                                                            class="pm-btn pm-btn-primary"
                                                                            disabled={running || !usable}
                                                                            on:click=move |_| s_apply.zapret_select_profile(pid.clone(), flv.clone())
                                                                        >
                                                                            {if is_ru() { "Выбрать" } else { "Apply" }}
                                                                        </button>
                                                                    </td>
                                                                </tr>
                                                            }
                                                        }).collect_view()}
                                                    </tbody>
                                                </table>
                                            </div>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <p class="text-xs text-[#6b6b76] text-center py-4">
                                                {if is_ru() {
                                                    "Нажмите «Подобрать стратегию» — быстрый 2-этапный тест проверит YouTube, Video CDN и Discord и сохранит галочки во вкладке «Матрица стратегий»."
                                                } else {
                                                    "Click \"Find Best Strategy\" to benchmark YouTube, Video CDN & Discord and persist checkmarks to the Strategy Matrix tab."
                                                }}
                                            </p>
                                        }.into_any()
                                    }}
                                </div>
                            }
                        }
                    }
                </div>
            </div>

            // =================================================================
            // TAB 1: STRATEGY MATRIX (ALL STRATEGIES + PERSISTED CHECKMARKS)
            // =================================================================
            <div class="pm-card space-y-3" style:display=move || if active_tab.get() == 1 { "block" } else { "none" }>
                // Filters toolbar
                <div class="flex flex-wrap items-center gap-2">
                    <div class="flex flex-wrap items-center gap-1">
                        {["all", "working", "yt", "dc", "checked"].into_iter().map(|id| {
                            let id_s = id.to_string();
                            let id_cmp = id.to_string();
                            view! {
                                <button
                                    class=move || if check_filter.get() == id_cmp { "pm-btn pm-btn-ok" } else { "pm-btn" }
                                    on:click=move |_| set_check_filter.set(id_s.clone())
                                >
                                    {move || match (id, is_ru()) {
                                        ("all", true) => "Все",
                                        ("all", false) => "All",
                                        ("working", _) => "✓ YT + DC",
                                        ("yt", _) => "✓ YouTube",
                                        ("dc", _) => "✓ Discord",
                                        ("checked", true) => "Проверенные",
                                        _ => "Checked",
                                    }}
                                </button>
                            }
                        }).collect_view()}
                    </div>

                    <div class="flex flex-wrap items-center gap-1">
                        {["all", "native", "byedpi", "zapret2", "flowseal"].into_iter().map(|id| {
                            let id_s = id.to_string();
                            let id_cmp = id.to_string();
                            view! {
                                <button
                                    class=move || if flavor_filter.get() == id_cmp { "pm-btn pm-btn-primary" } else { "pm-btn" }
                                    on:click=move |_| set_flavor_filter.set(id_s.clone())
                                >
                                    {move || match (id, is_ru()) {
                                        ("all", true) => "Все движки",
                                        ("all", false) => "All Engines",
                                        ("native", _) => "Rust DPI",
                                        ("byedpi", _) => "ByeDPI",
                                        ("zapret2", _) => "Zapret v2",
                                        _ => "Flowseal",
                                    }}
                                </button>
                            }
                        }).collect_view()}
                    </div>

                    <input
                        type="text"
                        class="pm-input flex-1 min-w-[160px]"
                        placeholder=move || if is_ru() { "Поиск стратегии..." } else { "Search strategy..." }
                        prop:value=move || search_query.get()
                        on:input=move |ev| set_search_query.set(event_target_value(&ev))
                    />

                    <button class="pm-btn pm-btn-primary" on:click=move |_| open_editor_for(None)>
                        {move || if is_ru() { "+ Своя" } else { "+ Custom" }}
                    </button>

                    <button
                        class="pm-btn pm-btn-danger"
                        hidden=move || checked_count() == 0
                        on:click={ let s = state.clone(); move |_| s.zapret_clear_checks() }
                    >
                        {move || if is_ru() { "Сбросить проверки" } else { "Clear Checks" }}
                    </button>
                </div>

                // Inline Custom Strategy Editor
                <div
                    class="p-3 rounded-lg bg-[#121318] border border-[#385278] space-y-2"
                    style:display=move || if show_editor.get() { "block" } else { "none" }
                >
                    <div class="flex flex-wrap gap-2">
                        <input
                            type="text"
                            class="pm-input flex-1"
                            placeholder=move || if is_ru() { "Название стратегии" } else { "Strategy name" }
                            prop:value=move || edit_name.get()
                            on:input=move |ev| set_edit_name.set(event_target_value(&ev))
                        />
                        <select
                            class="pm-btn"
                            prop:value=move || edit_flavor.get()
                            on:change=move |ev| set_edit_flavor.set(event_target_value(&ev))
                        >
                            <option value="byedpi">"byedpi"</option>
                            <option value="zapret2">"zapret2"</option>
                            <option value="flowseal">"flowseal"</option>
                        </select>
                    </div>
                    <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
                        <input
                            type="text"
                            class="pm-input"
                            placeholder="TCP ports (80,443)"
                            prop:value=move || edit_tcp.get()
                            on:input=move |ev| set_edit_tcp.set(event_target_value(&ev))
                        />
                        <input
                            type="text"
                            class="pm-input"
                            placeholder="UDP ports (443,50000-50100)"
                            prop:value=move || edit_udp.get()
                            on:input=move |ev| set_edit_udp.set(event_target_value(&ev))
                        />
                    </div>
                    <input
                        type="text"
                        class="pm-input w-full font-mono"
                        placeholder=move || if is_ru() { "Аргументы ciadpi / nfqws2 / winws2" } else { "ciadpi / nfqws2 / winws2 args" }
                        prop:value=move || edit_args.get()
                        on:input=move |ev| set_edit_args.set(event_target_value(&ev))
                    />
                    <div class="flex flex-wrap items-center gap-2">
                        <input
                            type="text"
                            class="pm-input flex-1"
                            placeholder=move || if is_ru() { "Описание" } else { "Description" }
                            prop:value=move || edit_desc.get()
                            on:input=move |ev| set_edit_desc.set(event_target_value(&ev))
                        />
                        <button
                            class="pm-btn pm-btn-ok"
                            on:click={
                                let s = state.clone();
                                move |_| {
                                    let nm = edit_name.get_untracked().trim().to_string();
                                    if nm.is_empty() { return; }
                                    let payload = serde_json::json!({
                                        "id": edit_id.get_untracked().trim(),
                                        "name": nm,
                                        "flavor": edit_flavor.get_untracked(),
                                        "description": edit_desc.get_untracked().trim(),
                                        "tcpPorts": edit_tcp.get_untracked().trim(),
                                        "udpPorts": edit_udp.get_untracked().trim(),
                                        "args": tokenize_args(&edit_args.get_untracked()),
                                        "builtin": false,
                                    });
                                    s.zapret_save_profile(payload);
                                    set_show_editor.set(false);
                                }
                            }
                        >
                            {move || if is_ru() { "Сохранить" } else { "Save" }}
                        </button>
                        <button class="pm-btn" on:click=move |_| set_show_editor.set(false)>
                            {move || if is_ru() { "Отмена" } else { "Cancel" }}
                        </button>
                    </div>
                </div>

                // Strategy Matrix Rows
                <div class="space-y-2">
                    {{
                        let s_matrix = state.clone();
                        move || {
                            let st = s_matrix.zapret_status.get();
                            let active_id = st.active_profile_id;
                            let is_running = st.running;
                            let checking_id = s_matrix.zapret_checking_id.get();
                            let tune_busy = s_matrix.zapret_autotune.get().running;
                            let q = search_query.get().to_lowercase();
                            let fl = flavor_filter.get();
                            let cf = check_filter.get();

                            let mut list: Vec<ZapretProfile> = s_matrix
                                .zapret_profiles
                                .get()
                            .into_iter()
                            .filter(|p| {
                                if fl != "all" && p.flavor != fl {
                                    return false;
                                }
                                let chk = p.last_check.as_ref();
                                match cf.as_str() {
                                    "checked" if chk.is_none() => return false,
                                    "yt" if !chk.is_some_and(|c| c.youtube_ok) => return false,
                                    "dc" if !chk.is_some_and(|c| c.discord_ok) => return false,
                                    "working" if !chk.is_some_and(|c| c.youtube_ok && c.discord_ok) => return false,
                                    _ => {}
                                }
                                if !q.is_empty() {
                                    let hay = format!("{} {} {}", p.name, p.id, p.description).to_lowercase();
                                    if !hay.contains(&q) {
                                        return false;
                                    }
                                }
                                true
                            })
                            .collect();

                        list.sort_by(|a, b| {
                            let sa = a.last_check.as_ref().map_or(i64::MIN, |c| c.score);
                            let sb = b.last_check.as_ref().map_or(i64::MIN, |c| c.score);
                            sb.cmp(&sa).then_with(|| a.name.cmp(&b.name))
                        });

                        list.into_iter().map(|p| {
                            let is_active = is_running && p.id == active_id;
                            let is_checking = checking_id == p.id;
                            let chk = p.last_check.clone();
                            let both_ok = chk.as_ref().is_some_and(|c| c.youtube_ok && c.discord_ok);
                            let row_cls = if is_active {
                                "flex flex-wrap items-center justify-between gap-2 p-2.5 rounded-md bg-[#132338] border border-[#4e97fa]"
                            } else if both_ok {
                                "flex flex-wrap items-center justify-between gap-2 p-2.5 rounded-md bg-[#1c2220] border border-[#1f5a38]"
                            } else {
                                "flex flex-wrap items-center justify-between gap-2 p-2.5 rounded-md bg-[#1e1e24] border border-[#2c2c34]"
                            };

                            let s_test = s_matrix.clone();
                            let s_sel = s_matrix.clone();
                            let s_del = s_matrix.clone();
                            let p_for_edit = p.clone();
                            let pid_test = p.id.clone();
                            let flv_test = p.flavor.clone();
                            let pid_app = p.id.clone();
                            let name_app = p.name.clone();
                            let flv_app = p.flavor.clone();
                            let pid_sel = p.id.clone();
                            let flv_sel = p.flavor.clone();
                            let pid_del = p.id.clone();
                            let is_custom = !p.builtin && p.source_file.is_none();

                            let checked_lbl = chk
                                .as_ref()
                                .map(|c| format_checked_ago(c.checked_at, is_ru()))
                                .unwrap_or_else(|| if is_ru() { "не проверялась".into() } else { "untested".into() });

                            view! {
                                <div class=row_cls>
                                    <div class="min-w-0 flex-1">
                                        <div class="flex flex-wrap items-center gap-2">
                                            <span class="text-xs font-semibold text-white">{p.name.clone()}</span>
                                            <span class="pm-badge pm-badge-muted font-mono">{p.flavor.clone()}</span>
                                            <span class="text-[10px] text-[#7e7e8a]">{checked_lbl}</span>
                                        </div>
                                        <p class="text-[11px] text-[#8e8e98] truncate">{p.description.clone()}</p>
                                    </div>

                                    // Persisted Checkmark Badges
                                    <div class="flex flex-wrap items-center gap-1.5 font-mono text-[10px]">
                                        {match &chk {
                                            None => view! {
                                                <span class="pm-badge pm-badge-muted">"YT —"</span>
                                                <span class="pm-badge pm-badge-muted" title="YouTube Video CDN (redirector.googlevideo.com)">"Vid —"</span>
                                                <span class="pm-badge pm-badge-muted">"DC —"</span>
                                            }.into_any(),
                                            Some(c) => {
                                                let yt_txt = if c.youtube_ok {
                                                    c.youtube_ms.map(|m| format!("YT ✓ {m}ms")).unwrap_or_else(|| "YT ✓".into())
                                                } else {
                                                    "YT ✗".into()
                                                };
                                                let dc_txt = if c.discord_ok {
                                                    c.discord_ms.map(|m| format!("DC ✓ {m}ms")).unwrap_or_else(|| "DC ✓".into())
                                                } else {
                                                    "DC ✗".into()
                                                };
                                                view! {
                                                    <span class=if c.youtube_ok { "pm-badge pm-badge-ok" } else { "pm-badge pm-badge-err" }>{yt_txt}</span>
                                                    <span class=if c.video_ok { "pm-badge pm-badge-ok" } else { "pm-badge pm-badge-muted" } title="YouTube Video CDN (redirector.googlevideo.com)">{if c.video_ok { "Vid ✓" } else { "Vid ✗" }}</span>
                                                    <span class=if c.discord_ok { "pm-badge pm-badge-ok" } else { "pm-badge pm-badge-err" }>{dc_txt}</span>
                                                    {c.cap16k_ok.then(|| view! { <span class="pm-badge pm-badge-ok">"16K ✓"</span> })}
                                                    {c.quic_ok.then(|| view! { <span class="pm-badge pm-badge-ok">"QUIC ✓"</span> })}
                                                }.into_any()
                                            }
                                        }}
                                    </div>

                                    // Row Actions
                                    <div class="flex flex-wrap items-center gap-1.5">
                                        <button
                                            class="pm-btn"
                                            disabled={!checking_id.is_empty() || tune_busy}
                                            on:click=move |_| s_test.zapret_check_one(pid_test.clone(), flv_test.clone(), true, true, false)
                                        >
                                            {if is_checking { "…" } else if is_ru() { "Тест" } else { "Test" }}
                                        </button>
                                        <button
                                            class="pm-btn"
                                            on:click=move |_| {
                                                set_assign_search.set(String::new());
                                                set_assign_target.set(Some((pid_app.clone(), name_app.clone(), flv_app.clone())));
                                            }
                                        >
                                            {if is_ru() { "Для прил." } else { "For app" }}
                                        </button>
                                        <button class="pm-btn" on:click=move |_| open_editor_for(Some(p_for_edit.clone()))>"✎"</button>
                                        {is_custom.then(|| view! {
                                            <button class="pm-btn pm-btn-danger" on:click=move |_| s_del.zapret_delete_profile(pid_del.clone())>"×"</button>
                                        })}
                                        <button
                                            class=if is_active { "pm-btn pm-btn-ok" } else { "pm-btn pm-btn-primary" }
                                            on:click=move |_| s_sel.zapret_select_profile(pid_sel.clone(), flv_sel.clone())
                                        >
                                            {if is_active {
                                                if is_ru() { "Активна" } else { "Active" }
                                            } else if is_ru() {
                                                "Глобально"
                                            } else {
                                                "Global"
                                            }}
                                        </button>
                                    </div>
                                </div>
                            }
                        }).collect_view()
                        }
                    }}
                </div>
            </div>

            // =================================================================
            // TAB 2: PER-APP MULTI-BYPASS MANAGEMENT
            // =================================================================
            <div class="pm-card space-y-3" style:display=move || if active_tab.get() == 2 { "block" } else { "none" }>
                <div class="flex flex-wrap items-center justify-between gap-2">
                    <div>
                        <h2 class="text-sm font-semibold text-white">
                            {move || if is_ru() { "Независимые обходы для приложений" } else { "Independent Per-App Bypasses" }}
                        </h2>
                        <p class="text-[11px] text-[#8e8e98]">
                            {move || if is_ru() {
                                "Можно одновременно запустить разные стратегии для разных программ (например, одну для Discord, другую для браузера)."
                            } else {
                                "Run different strategies simultaneously for different apps (e.g. one for Discord, another for your browser)."
                            }}
                        </p>
                    </div>
                    <button
                        class="pm-btn pm-btn-primary"
                        on:click=move |_| { set_picked_app.set(None); set_add_search.set(String::new()); set_add_modal_open.set(true); }
                    >
                        {move || if is_ru() { "+ Добавить обход" } else { "+ Add App Bypass" }}
                    </button>
                </div>

                {{
                    let s_apps = state.clone();
                    move || {
                    let apps = overridden_apps();
                    let profiles = s_apps.zapret_profiles.get();
                    if apps.is_empty() {
                        view! {
                            <p class="text-xs text-[#6b6b76] text-center py-6">
                                {if is_ru() {
                                    "Пока нет отдельных правил. Нажмите «+ Добавить обход», чтобы назначить приложению собственную стратегию."
                                } else {
                                    "No per-app overrides yet. Click \"+ Add App Bypass\" to assign a dedicated strategy to any app."
                                }}
                            </p>
                        }.into_any()
                    } else {
                        view! {
                            <div class="space-y-2">
                                {apps.into_iter().map(|app| {
                                    let mode = read_profile_str(&app.config, "zapret/mode");
                                    let pid = read_profile_str(&app.config, "zapret/profileId");
                                    let custom_args = read_profile_str(&app.config, "zapret/customArgs");
                                    let pname = profiles
                                        .iter()
                                        .find(|p| p.id == pid)
                                        .map(|p| p.name.clone())
                                        .unwrap_or_else(|| pid.clone());
                                    let app_id = app.id.clone();
                                    let s_rst = s_apps.clone();
                                    let display_name = if app.name.is_empty() { app.id.clone() } else { app.name.clone() };
                                    let mode_lbl = match (mode.as_str(), is_ru()) {
                                        ("disabled", true) => "Отключён",
                                        ("disabled", false) => "Disabled",
                                        ("enabled", true) => "Активен",
                                        ("enabled", false) => "Enabled",
                                        (_, true) => "Авто",
                                        (_, false) => "Auto",
                                    };
                                    view! {
                                        <div class="flex flex-wrap items-center justify-between gap-2 p-2.5 rounded-md bg-[#1e1e24] border border-[#2c2c34]">
                                            <div class="min-w-0">
                                                <div class="text-xs font-semibold text-white">{display_name}</div>
                                                <div class="text-[11px] text-[#8ab8f8] truncate">
                                                    {format!("{mode_lbl}{}{}",
                                                        if !pname.is_empty() { format!(" • {pname}") } else { String::new() },
                                                        if !custom_args.is_empty() { format!(" • {custom_args}") } else { String::new() }
                                                    )}
                                                </div>
                                            </div>
                                            <button class="pm-btn pm-btn-danger" on:click=move |_| s_rst.zapret_reset_app(app_id.clone())>
                                                {if is_ru() { "Сброс" } else { "Reset" }}
                                            </button>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any()
                    }
                    }
                }}
            </div>

            // =================================================================
            // MODAL 1: ASSIGN STRATEGY TO APP
            // =================================================================
            {{
                let s_m1 = state.clone();
                move || assign_target.get().map(|(pid, pname, flv)| {
                let s_list = s_m1.clone();
                view! {
                    <div class="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4">
                        <div class="pm-card w-full max-w-md space-y-3 border border-[#3f4450]">
                            <div class="flex items-center justify-between">
                                <h3 class="text-sm font-bold text-white">
                                    {if is_ru() { "Назначить обход приложению" } else { "Assign Bypass to App" }}
                                </h3>
                                <button class="pm-btn" on:click=move |_| set_assign_target.set(None)>"×"</button>
                            </div>
                            <div class="text-xs text-[#8ab8f8]">{format!("{flv} · {pname}")}</div>
                            <input
                                type="text"
                                class="pm-input w-full"
                                placeholder=move || if is_ru() { "Поиск приложения..." } else { "Search app..." }
                                prop:value=move || assign_search.get()
                                on:input=move |ev| set_assign_search.set(event_target_value(&ev))
                            />
                            <div class="max-h-64 overflow-y-auto space-y-1">
                                {move || {
                                    let q = assign_search.get().to_lowercase();
                                    s_list.profiles.get().into_iter().filter(|a| {
                                        !a.internal && (q.is_empty() || a.name.to_lowercase().contains(&q) || a.id.to_lowercase().contains(&q))
                                    }).map(|a| {
                                        let s_pick = s_list.clone();
                                        let aid = a.id.clone();
                                        let pid_c = pid.clone();
                                        let aname = if a.name.is_empty() { a.id.clone() } else { a.name.clone() };
                                        view! {
                                            <button
                                                class="w-full text-left px-3 py-2 rounded bg-[#202026] hover:bg-[#263246] text-xs text-white"
                                                on:click=move |_| {
                                                    s_pick.zapret_assign_app(aid.clone(), pid_c.clone());
                                                    set_assign_target.set(None);
                                                }
                                            >
                                                {aname}
                                            </button>
                                        }
                                    }).collect_view()
                                }}
                            </div>
                        </div>
                    </div>
                }
            })
            }}

            // =================================================================
            // MODAL 2: 2-STEP ADD PER-APP BYPASS
            // =================================================================
            {{
                let s_m2 = state.clone();
                move || add_modal_open.get().then(|| {
                let s_modal = s_m2.clone();
                view! {
                    <div class="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4">
                        <div class="pm-card w-full max-w-lg space-y-3 border border-[#3f4450]">
                            <div class="flex items-center justify-between">
                                <h3 class="text-sm font-bold text-white">
                                    {move || match picked_app.get() {
                                        None => if is_ru() { "Шаг 1/2: Выберите приложение".to_string() } else { "Step 1/2: Choose App".to_string() },
                                        Some((_, nm)) => if is_ru() { format!("Шаг 2/2: Стратегия для {nm}") } else { format!("Step 2/2: Strategy for {nm}") },
                                    }}
                                </h3>
                                <button class="pm-btn" on:click=move |_| set_add_modal_open.set(false)>"×"</button>
                            </div>
                            <input
                                type="text"
                                class="pm-input w-full"
                                placeholder=move || if picked_app.get().is_none() {
                                    if is_ru() { "Поиск приложения..." } else { "Search app..." }
                                } else if is_ru() {
                                    "Поиск стратегии..."
                                } else {
                                    "Search strategy..."
                                }
                                prop:value=move || add_search.get()
                                on:input=move |ev| set_add_search.set(event_target_value(&ev))
                            />
                            <div class="max-h-72 overflow-y-auto space-y-1">
                                {move || {
                                    let q = add_search.get().to_lowercase();
                                    match picked_app.get() {
                                        None => s_modal.profiles.get().into_iter().filter(|a| {
                                            !a.internal && (q.is_empty() || a.name.to_lowercase().contains(&q) || a.id.to_lowercase().contains(&q))
                                        }).map(|a| {
                                            let aid = a.id.clone();
                                            let aname = if a.name.is_empty() { a.id.clone() } else { a.name.clone() };
                                            let aname2 = aname.clone();
                                            view! {
                                                <button
                                                    class="w-full text-left px-3 py-2 rounded bg-[#202026] hover:bg-[#263246] text-xs text-white"
                                                    on:click=move |_| {
                                                        set_picked_app.set(Some((aid.clone(), aname2.clone())));
                                                        set_add_search.set(String::new());
                                                    }
                                                >
                                                    {aname}
                                                </button>
                                            }
                                        }).collect_view().into_any(),
                                        Some((aid, _)) => s_modal.zapret_profiles.get().into_iter().filter(|p| {
                                            q.is_empty() || p.name.to_lowercase().contains(&q) || p.flavor.to_lowercase().contains(&q)
                                        }).map(|p| {
                                            let s_assign = s_modal.clone();
                                            let aid_c = aid.clone();
                                            let pid_c = p.id.clone();
                                            let yt_ok = p.last_check.as_ref().is_some_and(|c| c.youtube_ok);
                                            let dc_ok = p.last_check.as_ref().is_some_and(|c| c.discord_ok);
                                            view! {
                                                <button
                                                    class="w-full flex items-center justify-between gap-2 px-3 py-2 rounded bg-[#202026] hover:bg-[#263246] text-xs text-white"
                                                    on:click=move |_| {
                                                        s_assign.zapret_assign_app(aid_c.clone(), pid_c.clone());
                                                        set_add_modal_open.set(false);
                                                    }
                                                >
                                                    <span class="truncate">{p.name}</span>
                                                    <span class="flex items-center gap-1.5 font-mono text-[10px]">
                                                        {yt_ok.then(|| view! { <span class="text-[#1de966]">"YT ✓"</span> })}
                                                        {dc_ok.then(|| view! { <span class="text-[#1de966]">"DC ✓"</span> })}
                                                        <span class="text-[#8e8e98]">{p.flavor}</span>
                                                    </span>
                                                </button>
                                            }
                                        }).collect_view().into_any(),
                                    }
                                }}
                            </div>
                            <div class="flex justify-between">
                                <button
                                    class="pm-btn"
                                    hidden=move || picked_app.get().is_none()
                                    on:click=move |_| { set_picked_app.set(None); set_add_search.set(String::new()); }
                                >
                                    {move || if is_ru() { "← Назад" } else { "← Back" }}
                                </button>
                                <button class="pm-btn ml-auto" on:click=move |_| set_add_modal_open.set(false)>
                                    {move || if is_ru() { "Закрыть" } else { "Close" }}
                                </button>
                            </div>
                        </div>
                    </div>
                }
            })
            }}
        </div>
    }
}
