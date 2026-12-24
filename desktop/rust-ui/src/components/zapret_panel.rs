//! Zapret / ByeDPI DPI bypass control panel matching Qt6 `ZapretView.qml`:
//! - Windows Mode Switcher (Portmaster firewall + ByeDPI <-> WinDivert Zapret)
//! - Engine selector (ByeDPI userspace, Zapret v2, Flowseal)
//! - Watchdog Self-Healing toggle & immediate health check
//! - ByeByeDPI-style strategy auto-tuner with live progress & ranked results
//! - Strategy profiles list

use leptos::prelude::*;

use crate::i18n::Lang;
use crate::state::AppState;

#[component]
pub fn ZapretPanel() -> impl IntoView {
    let state = expect_context::<AppState>();
    let lang = state.lang;
    let is_ru = move || lang.get() == Lang::Ru;
    let (quic, set_quic) = signal(false);
    let (voice, set_voice) = signal(false);
    let (tune_mode, set_tune_mode) = signal("adaptive".to_string());

    let s_init = state.clone();
    Effect::new(move |_| {
        s_init.refresh_zapret();
    });

    view! {
        <div class="space-y-4">
            // Windows Mode Switcher Banner
            <div class=move || {
                if state.zapret_status.get().firewall_paused_by_zapret {
                    "pm-card-warn flex flex-col md:flex-row md:items-center justify-between gap-3"
                } else {
                    "pm-card-glow flex flex-col md:flex-row md:items-center justify-between gap-3"
                }
            }>
                <div>
                    <div class="flex items-center gap-2 mb-1">
                        <h1 class="text-lg font-bold text-white">
                            {move || if is_ru() { "Обход DPI (ByeDPI / Zapret)" } else { "DPI Bypass (ByeDPI / Zapret)" }}
                        </h1>
                        {move || {
                            let st = state.zapret_status.get();
                            if st.running {
                                view! { <span class="pm-badge pm-badge-ok">"RUNNING"</span> }.into_any()
                            } else {
                                view! { <span class="pm-badge pm-badge-muted">"STOPPED"</span> }.into_any()
                            }
                        }}
                    </div>
                    <p class="text-xs text-[#9e9ea7]" hidden=move || !state.zapret_status.get().windows>
                        {move || if state.zapret_status.get().firewall_paused_by_zapret {
                            if is_ru() {
                                "Включён режим Zapret (WinDivert): драйвер фаервола Windows временно на паузе."
                            } else {
                                "Zapret (WinDivert) mode is active: Portmaster Windows firewall is temporarily paused."
                            }
                        } else if is_ru() {
                            "Режим Portmaster: фаервол активен, ByeDPI работает в userspace без конфликтов (включая UDP-фейки Discord)."
                        } else {
                            "Portmaster mode: firewall is active, ByeDPI runs in userspace without driver conflicts (incl. Discord UDP fakes)."
                        }}
                    </p>
                </div>

                <div class="flex flex-wrap items-center gap-2"
                    style:display=move || if !state.zapret_status.get().windows { "none" } else { "flex" }>
                    <button
                        class=move || if !state.zapret_status.get().firewall_paused_by_zapret { "pm-btn pm-btn-primary" } else { "pm-btn" }
                        on:click={ let s = state.clone(); move |_| s.zapret_set_windows_mode("portmaster") }
                    >
                        {move || if is_ru() { "Режим Portmaster" } else { "Portmaster Mode" }}
                    </button>
                    <button
                        class=move || if state.zapret_status.get().firewall_paused_by_zapret { "pm-btn pm-btn-warn" } else { "pm-btn" }
                        on:click={ let s = state.clone(); move |_| s.zapret_set_windows_mode("zapret") }
                    >
                        {move || if is_ru() { "Режим Zapret (WinDivert)" } else { "Zapret Mode (WinDivert)" }}
                    </button>
                </div>
            </div>

            // Controls & Watchdog Row
            <div class="pm-grid-2">
                // Engine Controls Card
                <div class="pm-card space-y-3">
                    <div class="flex items-center justify-between">
                        <h2 class="text-sm font-semibold text-white">
                            {move || if is_ru() { "Управление движком" } else { "Engine Controls" }}
                        </h2>
                        <span class="pm-badge pm-badge-info font-mono">
                            {move || {
                                let f = state.zapret_status.get().flavor;
                                if f.is_empty() { "byedpi".to_string() } else { f }
                            }}
                        </span>
                    </div>

                    <div class="text-xs text-[#ababab] space-y-1">
                        <div>{move || format!("Active profile: {}", state.zapret_status.get().active_profile_name)}</div>
                        <div>{move || format!("Isolation: {}", state.zapret_status.get().per_app_isolation)}</div>
                    </div>

                    <div class="flex flex-wrap gap-2">
                        <button class="pm-btn pm-btn-ok" on:click={ let s = state.clone(); move |_| s.zapret_action("start") }>
                            {move || if is_ru() { "Запустить" } else { "Start" }}
                        </button>
                        <button class="pm-btn pm-btn-danger" on:click={ let s = state.clone(); move |_| s.zapret_action("stop") }>
                            {move || if is_ru() { "Остановить" } else { "Stop" }}
                        </button>
                        <button class="pm-btn" on:click={ let s = state.clone(); move |_| s.zapret_action("restart") }>
                            {move || if is_ru() { "Перезапустить" } else { "Restart" }}
                        </button>
                        <button class="pm-btn" on:click={ let s = state.clone(); move |_| s.refresh_zapret() }>
                            {move || if is_ru() { "Обновить" } else { "Refresh" }}
                        </button>
                    </div>

                    <div class="flex flex-wrap gap-2 pt-2 border-t border-[#26262a]">
                        <button class="pm-btn" on:click={ let s = state.clone(); move |_| s.zapret_download("byedpi".to_string()) }>
                            {move || {
                                let st = state.zapret_status.get();
                                if st.byedpi_installed { format!("ByeDPI {}", st.byedpi_version) } else { "Install ByeDPI".to_string() }
                            }}
                        </button>
                        <button class="pm-btn" on:click={ let s = state.clone(); move |_| s.zapret_download("zapret2".to_string()) }>
                            {move || {
                                let st = state.zapret_status.get();
                                if st.zapret2_installed { format!("Zapret2 {}", st.zapret2_version) } else { "Install Zapret2".to_string() }
                            }}
                        </button>
                        <button class="pm-btn" disabled=move || !state.zapret_status.get().supports_flowseal
                            on:click={ let s = state.clone(); move |_| s.zapret_download("flowseal".to_string()) }>
                            {move || {
                                let st = state.zapret_status.get();
                                if st.flowseal_installed { format!("Flowseal {}", st.flowseal_version) } else { "Install Flowseal".to_string() }
                            }}
                        </button>
                    </div>
                </div>

                // Watchdog Self-Healing Card
                <div class="pm-card space-y-3">
                    <div class="flex items-center justify-between">
                        <div>
                            <h2 class="text-sm font-semibold text-white">
                                {move || if is_ru() { "Самовосстановление (Watchdog)" } else { "Self-Healing Watchdog" }}
                            </h2>
                            <p class="text-[11px] text-[#888888]">
                                {move || if is_ru() {
                                    "Автоматически переключает стратегию, если YouTube/Discord перестают открываться"
                                } else {
                                    "Auto-switches to the next working strategy when YouTube/Discord fail"
                                }}
                            </p>
                        </div>
                        <button
                            class=move || if state.zapret_status.get().watchdog_enabled { "pm-switch on" } else { "pm-switch" }
                            on:click={
                                let s = state.clone();
                                move |_| {
                                    let next = !s.zapret_status.get_untracked().watchdog_enabled;
                                    s.zapret_set_watchdog(next, false);
                                }
                            }
                        >
                            <span class="pm-switch-knob"></span>
                        </button>
                    </div>

                    <div class="flex flex-wrap items-center gap-2">
                        {move || {
                            let st = state.zapret_status.get();
                            let cls = match st.watchdog_status.as_str() {
                                "healthy" => "pm-badge pm-badge-ok",
                                "switched" | "degraded" => "pm-badge pm-badge-warn",
                                _ => "pm-badge pm-badge-muted",
                            };
                            view! { <span class=cls>{format!("Status: {}", if st.watchdog_status.is_empty() { "disabled" } else { &st.watchdog_status })}</span> }
                        }}
                        <button class="pm-btn" on:click={
                            let s = state.clone();
                            move |_| s.zapret_set_watchdog(s.zapret_status.get_untracked().watchdog_enabled, true)
                        }>
                            {move || if is_ru() { "Проверить сейчас" } else { "Check Now" }}
                        </button>
                    </div>

                    {move || state.zapret_status.get().watchdog_last_switch.map(|sw| {
                        view! {
                            <div class="text-[11px] text-[#f3e048] bg-[#242214] border border-[#4a4319] rounded px-2.5 py-1.5">
                                {format!("Last switch: {sw}")}
                            </div>
                        }
                    })}
                </div>
            </div>

            // ByeByeDPI-style Auto-Tuner
            <div class="pm-card space-y-3">
                <div class="flex flex-col sm:flex-row sm:items-center justify-between gap-2">
                    <div>
                        <h2 class="text-sm font-semibold text-white">
                            {move || if is_ru() { "Автоподбор стратегий" } else { "Strategy Auto-Tuner" }}
                        </h2>
                        <p class="text-[11px] text-[#888888]">
                            {move || if is_ru() {
                                "Три проверки HTTPS для YouTube и Discord. Адаптивный режим проверяет загрузку и создаёт до 12 новых вариантов."
                            } else {
                                "Three HTTPS checks for YouTube and Discord. Adaptive mode tests downloads and generates up to 12 variants."
                            }}
                        </p>
                    </div>
                    <div class="flex items-center gap-2">
                        <label><input type="checkbox" on:change=move |ev| set_quic.set(event_target_checked(&ev))/>" QUIC"</label>
                        <label><input type="checkbox" on:change=move |ev| set_voice.set(event_target_checked(&ev))/>" Discord Voice"</label>
                        <select
                            class="pm-btn"
                            on:change=move |ev| set_tune_mode.set(event_target_value(&ev))
                        >
                            <option value="adaptive" selected=true>{move || if is_ru() { "С генерацией" } else { "Adaptive" }}</option>
                            <option value="byebyedpi">"ByeByeDPI (32 strategies)"</option>
                            <option value="presets">{move || if is_ru() { "Пресеты (на Linux все движки)" } else { "Presets (all engines on Linux)" }}</option>
                        </select>
                        {
                            let s_tune_btn = state.clone();
                            move || if s_tune_btn.zapret_autotune.get().running {
                                let s = s_tune_btn.clone();
                                view! {
                                    <button class="pm-btn pm-btn-danger" on:click=move |_| s.zapret_stop_autotune()>
                                        {if is_ru() { "Стоп" } else { "Stop" }}
                                    </button>
                                }.into_any()
                            } else {
                                let s = s_tune_btn.clone();
                                view! {
                                    <button class="pm-btn pm-btn-primary" on:click=move |_| {
                                        let flavor = s.zapret_status.get_untracked().flavor;
                                        let f = if flavor.is_empty() { "byedpi".to_string() } else { flavor };
                                        s.zapret_start_autotune(tune_mode.get_untracked(), f, quic.get_untracked(), voice.get_untracked());
                                    }>
                                        {if is_ru() { "Запустить подбор" } else { "Start Auto-Tune" }}
                                    </button>
                                }.into_any()
                            }
                        }
                    </div>
                </div>

                <p hidden=move || !voice.get()>{move || if is_ru() { "Оставайтесь в канале Discord или Vesktop. На Linux тест может временно менять обработку UDP звонка." } else { "Stay in Discord or Vesktop voice. On Linux this may temporarily change how call UDP is handled." }}</p>
                {
                    let s_tune_tbl = state.clone();
                    move || {
                        let t = s_tune_tbl.zapret_autotune.get();
                        let pct = if t.total > 0 { t.current_index * 100 / t.total } else { 0 };
                        view! {
                            <div class="space-y-2">
                                <div class="text-[11px] text-[#8ab8f8]">{match (t.voice_state.as_str(), is_ru()) {
                                    ("looking" | "missing",true) => "Ищу подключение Discord или Vesktop. Проверьте брандмауэр и войдите в канал.",
                                    ("looking" | "missing",false) => "Looking for Discord or Vesktop. Check the firewall and join the channel.",
                                    ("found" | "live" | "discovery" | "stun",true) => "Канал найден. Проверяю UDP.",
                                    ("found" | "live" | "discovery" | "stun",false) => "Channel detected. Checking UDP.",
                                    ("ok",true) => "Ответ сервера получен",
                                    ("ok",false) => "Voice server replied",
                                    ("failed" | "scope" | "idle",true) => "Голосовой UDP не подтверждён. См. результаты.",
                                    ("failed" | "scope" | "idle",false) => "Voice UDP not confirmed. Check results.",
                                    _ => "",
                                }}</div>
                                <div class="flex justify-between text-[11px] text-[#9e9ea7]">
                                    <span>{format!("{} / {} ({pct}%)", t.current_index, t.total)}</span>
                                    <span>{t.current_profile.clone()}</span>
                                </div>
                                <div class="pm-progress">
                                    <div class="pm-progress-bar" style=format!("width:{pct}%;")></div>
                                </div>
                                <div class="text-[#fbbf24]">{t.error.clone().unwrap_or_default()}</div>
                                {if !t.results.is_empty() {
                                    let s_rows = s_tune_tbl.clone();
                                    view! {
                                        <div class="overflow-x-auto pt-1">
                                            <table class="pm-table">
                                                <thead>
                                                    <tr>
                                                        <th>"Strategy"</th>
                                                        <th>"Result"</th>
                                                        <th>"Latency"</th>
                                                        <th>"YT / DC"</th>
                                                        <th></th>
                                                    </tr>
                                                </thead>
                                                <tbody>
                                                    {t.results.into_iter().take(12).map(|r| {
                                                        let s_apply = s_rows.clone();
                                                        let pid = r.profile_id.clone();
                                                        let flv = r.flavor.clone();
                                                        let med = r.median_ms.zip(r.p95_ms).map(|(m,p)| format!("p50 {m} / p95 {p} ms")).unwrap_or_else(|| "—".to_string());
                                                        let badge_cls = if r.success_percent >= 80 { "pm-badge pm-badge-ok" } else if r.success_percent >= 40 { "pm-badge pm-badge-warn" } else { "pm-badge pm-badge-err" };
                                                        view! {
                                                            <tr>
                                                                <td class="text-white font-medium">{format!("{} · {}",r.flavor,r.name)}</td>
                                                                <td><span class=badge_cls>{format!("{}/{} ({}%)", r.passed_checks, r.total_checks, r.success_percent)}</span></td>
                                                                <td class="font-mono text-[#ababab]">{med}</td>
                                                                <td class="font-mono text-[11px]">
                                                                    <span class=if r.youtube_ok { "text-[#3df57f]" } else { "text-[#ff6b6b]" }>"YT "</span>
                                                                    <span class=if r.discord_ok { "text-[#3df57f]" } else { "text-[#ff6b6b]" }>"DC"</span>
                                                                    {r.quic_ms.map(|v| format!(" QUIC {v}ms")).or_else(|| r.quic_error.map(|e| format!(" QUIC {e}")))}
                                                                    {r.voice_ms.map(|v| if r.voice_live { " Voice UDP ✓".to_string() } else { format!(" Voice {v}ms") }).or_else(|| r.voice_error.map(|e| format!(" Voice {e}")))}
                                                                </td>
                                                                <td style="text-align:right;">
                                                                    <button class="pm-btn" disabled={t.running || r.success_percent != 100} on:click=move |_| s_apply.zapret_select_profile(pid.clone(), flv.clone())>
                                                                        "Apply"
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
                                    view! { <span/> }.into_any()
                                }}
                            </div>
                        }
                    }
                }
            </div>

            // Profiles List
            <div class="pm-card space-y-2.5">
                <h2 class="text-sm font-semibold text-white">
                    {move || if is_ru() { "Стратегии и профили" } else { "Strategy Profiles" }}
                </h2>
                <div class="pm-grid-2">
                    {move || {
                        let active_id = state.zapret_status.get().active_profile_id;
                        state.zapret_profiles.get().into_iter().map(|p| {
                            let is_active = p.id == active_id;
                            let s_sel = state.clone();
                            let pid = p.id.clone();
                            let flv = p.flavor.clone();
                            let cls = if is_active { "pm-scenario-card active" } else { "pm-scenario-card" };
                            view! {
                                <div class=cls on:click=move |_| s_sel.zapret_select_profile(pid.clone(), flv.clone())>
                                    <div class="flex items-center justify-between gap-2 mb-1">
                                        <span class="text-xs font-semibold text-white">{p.name}</span>
                                        <span class="pm-badge pm-badge-muted font-mono">{p.flavor}</span>
                                    </div>
                                    <p class="text-[11px] text-[#9e9ea7]">{p.description}</p>
                                </div>
                            }
                        }).collect_view()
                    }}
                </div>
            </div>
        </div>
    }
}
