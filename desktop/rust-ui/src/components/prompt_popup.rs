//! Floating interactive connection prompt card with quick routing to
//! Allow / Block / Xray VPN / ByeDPI.

use leptos::prelude::*;

use crate::i18n::Lang;
use crate::state::AppState;

#[component]
pub fn PromptPopup() -> impl IntoView {
    let state = expect_context::<AppState>();
    let is_ru = move || state.lang.get() == Lang::Ru;

    move || {
        let prompt = state
            .notifications
            .get()
            .into_iter()
            .find(|n| n.is_prompt);
        let Some(p) = prompt else {
            return view! { <span/> }.into_any();
        };
        let pid_allow = p.id.clone();
        let pid_block = p.id.clone();
        let pid_xray = p.id.clone();
        let pid_dpi = p.id.clone();
        let app_allow = p.app_id.clone().unwrap_or_default();
        let app_block = app_allow.clone();
        let app_xray = app_allow.clone();
        let app_dpi = app_allow.clone();
        let s_allow = state.clone();
        let s_block = state.clone();
        let s_xray = state.clone();
        let s_dpi = state.clone();

        view! {
            <div class="pm-prompt-float space-y-2.5">
                <div class="flex items-start justify-between gap-2">
                    <div>
                        <span class="pm-badge pm-badge-warn mb-1">
                            {if is_ru() { "Новое подключение" } else { "Connection Prompt" }}
                        </span>
                        <div class="text-sm font-semibold text-white">{p.title}</div>
                        <div class="text-[11px] text-[#ababab] mt-0.5">{p.message}</div>
                    </div>
                </div>
                <div class="grid grid-cols-2 gap-2 pt-1">
                    <button class="pm-btn pm-btn-ok" on:click=move |_| s_allow.route_prompt(pid_allow.clone(), app_allow.clone(), "allow")>
                        {if is_ru() { "Разрешить" } else { "Allow" }}
                    </button>
                    <button class="pm-btn pm-btn-danger" on:click=move |_| s_block.route_prompt(pid_block.clone(), app_block.clone(), "block")>
                        {if is_ru() { "Заблокировать" } else { "Block" }}
                    </button>
                    <button class="pm-btn pm-btn-primary" on:click=move |_| s_xray.route_prompt(pid_xray.clone(), app_xray.clone(), "xray")>
                        {if is_ru() { "Через Xray" } else { "Via Xray" }}
                    </button>
                    <button class="pm-btn pm-btn-warn" on:click=move |_| s_dpi.route_prompt(pid_dpi.clone(), app_dpi.clone(), "byedpi")>
                        {if is_ru() { "Через ByeDPI" } else { "Via ByeDPI" }}
                    </button>
                </div>
            </div>
        }.into_any()
    }
}
