//! HTTP REST API endpoints for Zapret v2 and Flowseal management.

use std::sync::Arc;

use pm_api::{Api, Endpoint, PERMIT_ADMIN, PERMIT_USER};
use serde_json::{json, Value};

use crate::model::{ZapretFlavor, ZapretProfile};
use crate::Zapret;

/// Registers `/api/v1/zapret/*` endpoints on `api`.
pub fn register_api(zapret: &Arc<Zapret>, api: &Api) -> pm_api::Result<()> {
    let st = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/status",
            "Zapret Status",
            "Returns current Zapret DPI bypass status.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| serde_json::to_value(st.status()).map_err(pm_api::ApiError::Json)),
    )?;

    let start = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new("zapret/start", "Start Zapret", "Starts Zapret DPI bypass.")
            .with_write(PERMIT_ADMIN)
            .with_write_method("POST")
            .with_struct(move |_| {
                start.start().map_err(crate::Error::api)?;
                serde_json::to_value(start.status()).map_err(pm_api::ApiError::Json)
            }),
    )?;

    let stop = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new("zapret/stop", "Stop Zapret", "Stops Zapret DPI bypass.")
            .with_write(PERMIT_ADMIN)
            .with_write_method("POST")
            .with_struct(move |_| {
                stop.stop();
                serde_json::to_value(stop.status()).map_err(pm_api::ApiError::Json)
            }),
    )?;

    let restart = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/restart",
            "Restart Zapret",
            "Restarts Zapret DPI bypass.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |_| {
            restart.restart().map_err(crate::Error::api)?;
            serde_json::to_value(restart.status()).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let dl = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/download",
            "Download Zapret",
            "Downloads/updates Zapret v2 (bol-van/zapret2) or Flowseal.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = if req.body.is_empty() {
                json!({})
            } else {
                req.body_json()?
            };
            let flavor_raw = body
                .get("flavor")
                .and_then(Value::as_str)
                .unwrap_or("zapret2");
            let flavor = ZapretFlavor::parse(flavor_raw);
            let tag = dl.download_and_install(flavor).map_err(|e| {
                tracing::warn!(%e, flavor = flavor.as_str(), "zapret: download failed");
                e.api()
            })?;
            serde_json::to_value(json!({
                "success": true,
                "flavor": flavor.as_str(),
                "tag": tag,
            }))
            .map_err(pm_api::ApiError::Json)
        }),
    )?;

    let upd = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/updates",
            "Check Zapret Updates",
            "Checks GitHub releases for Zapret v2 and Flowseal updates.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |req| {
            let force = req
                .query
                .get("force")
                .is_some_and(|v| v == "1" || v == "true");
            Ok(upd.check_updates(force))
        }),
    )?;

    static NEXT_CUSTOM_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let profs = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/profiles",
            "Zapret Profiles",
            "Lists built-in, Flowseal-imported, and custom Zapret strategy profiles.",
        )
        .with_read(PERMIT_USER)
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            if req.effective_method.eq_ignore_ascii_case("POST") {
                let mut profile: ZapretProfile = req.body_json()?;
                if profile.id.trim().is_empty() {
                    let seq = NEXT_CUSTOM_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis());
                    profile.id = format!("custom-{ms}-{seq}");
                }
                let saved = profs
                    .save_custom_profile(profile)
                    .map_err(crate::Error::api)?;
                return serde_json::to_value(saved).map_err(pm_api::ApiError::Json);
            }
            serde_json::to_value(profs.list_profiles()).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let prof_item = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/profiles/{id}",
            "Zapret Profile",
            "Updates or deletes a custom Zapret strategy profile.",
        )
        .with_write(PERMIT_ADMIN)
        .with_struct(move |req| {
            let id = req.param("id").unwrap_or_default().to_string();
            match req.effective_method.as_str() {
                "DELETE" => {
                    prof_item
                        .delete_custom_profile(&id)
                        .map_err(crate::Error::api)?;
                    Ok(json!({ "deleted": id }))
                }
                "PUT" => {
                    let mut profile: ZapretProfile = req.body_json()?;
                    profile.id = id;
                    let saved = prof_item
                        .save_custom_profile(profile)
                        .map_err(crate::Error::api)?;
                    serde_json::to_value(saved).map_err(pm_api::ApiError::Json)
                }
                method => Err(pm_api::ApiError::WithStatus {
                    status: 405,
                    message: format!("method {method} is not supported"),
                }),
            }
        }),
    )?;

    let sel = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/select-profile",
            "Select Zapret Profile",
            "Selects the active Zapret strategy profile and optionally starts/restarts it.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = req.body_json()?;
            let id = body
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if id.is_empty() {
                return Err(pm_api::ApiError::WithStatus {
                    status: 400,
                    message: "missing profile id".into(),
                });
            }
            let flavor = body
                .get("flavor")
                .and_then(Value::as_str)
                .map(ZapretFlavor::parse);
            let apply = body.get("apply").and_then(Value::as_bool).unwrap_or(true);
            if body.get("saveForApp").and_then(Value::as_bool) == Some(true) {
                let profile = sel.tested_profile(id, flavor).map_err(crate::Error::api)?;
                return serde_json::to_value(profile).map_err(pm_api::ApiError::Json);
            }
            sel.select_or_save_profile(id, flavor, apply)
                .map_err(crate::Error::api)?;
            serde_json::to_value(sel.status()).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let win_mode = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/windows-mode",
            "Switch Windows Mode",
            "Switches between Portmaster firewall mode and WinDivert Zapret mode on Windows.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = req.body_json()?;
            let mode = body
                .get("mode")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let status = win_mode.set_windows_mode(mode).map_err(crate::Error::api)?;
            serde_json::to_value(status).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let tune_start = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/autotune/start",
            "Start Zapret Auto-Tune",
            "Benchmarks candidate strategies against YouTube and Discord.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = if req.body.is_empty() {
                json!({})
            } else {
                req.body_json()?
            };
            let flavor = body
                .get("flavor")
                .and_then(Value::as_str)
                .map(ZapretFlavor::parse)
                .unwrap_or_else(|| tune_start.flavor());
            let mode = body
                .get("mode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| "fast".to_string());
            let youtube = body.get("youtube").and_then(Value::as_bool).unwrap_or(true);
            let discord = body.get("discord").and_then(Value::as_bool).unwrap_or(true);
            let auto_apply = body
                .get("autoApply")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let seed = body
                .get("seed")
                .map(|s| {
                    s.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            crate::Error::InvalidRequest(
                                "seed must be an unsigned 32-bit integer".into(),
                            )
                            .api()
                        })
                })
                .transpose()?;
            let status = crate::autotune::start_seeded(
                Arc::clone(&tune_start),
                flavor,
                &mode,
                youtube,
                discord,
                auto_apply,
                crate::autotune::Options {
                    seed,
                    quic: body.get("quic").and_then(Value::as_bool).unwrap_or(false),
                    voice: body.get("voice").and_then(Value::as_bool).unwrap_or(false),
                },
            )
            .map_err(crate::Error::api)?;
            serde_json::to_value(status).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let tune_st = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/autotune/status",
            "Zapret Auto-Tune Status",
            "Returns progress and ranked results of strategy auto-tuning.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| {
            let st = tune_st.autotune.snapshot();
            serde_json::to_value(st).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let tune_stop = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/autotune/stop",
            "Stop Zapret Auto-Tune",
            "Cancels running strategy auto-tuning.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |_| {
            tune_stop
                .autotune
                .cancel
                .store(true, std::sync::atomic::Ordering::Release);
            let st = tune_stop
                .autotune
                .status
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            serde_json::to_value(st).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let wd = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/watchdog",
            "Zapret Watchdog",
            "Enables/disables DPI self-healing watchdog or triggers an immediate check.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = if req.body.is_empty() {
                json!({})
            } else {
                req.body_json()?
            };
            if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
                wd.set_watchdog_enabled(enabled)
                    .map_err(crate::Error::api)?;
            }
            let switched_msg = if body
                .get("checkNow")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                wd.run_watchdog_tick(true)
            } else {
                None
            };
            let mut val = serde_json::to_value(wd.status()).map_err(pm_api::ApiError::Json)?;
            if let Some(msg) = switched_msg {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("watchdogMessage".to_string(), Value::String(msg));
                }
            }
            Ok(val)
        }),
    )?;

    let chk_store = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/checks",
            "Zapret Strategy Checks",
            "Lists or clears persisted per-strategy verification results.",
        )
        .with_read(PERMIT_USER)
        .with_write(PERMIT_ADMIN)
        .with_struct(move |req| {
            if req.effective_method.eq_ignore_ascii_case("DELETE") {
                chk_store.store.clear_checks().map_err(crate::Error::api)?;
                return Ok(json!({ "cleared": true }));
            }
            let checks = chk_store.store.list_checks().map_err(crate::Error::api)?;
            serde_json::to_value(checks).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let chk_one = Arc::clone(zapret);
    api.register_endpoint(
        Endpoint::new(
            "zapret/check-one",
            "Check Single Zapret Strategy",
            "Benchmarks a single strategy profile against YouTube/Discord and persists the result.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = req.body_json()?;
            let id = body
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if id.is_empty() {
                return Err(pm_api::ApiError::WithStatus {
                    status: 400,
                    message: "missing profile id".into(),
                });
            }
            let flavor = body
                .get("flavor")
                .and_then(Value::as_str)
                .map(ZapretFlavor::parse);
            let youtube = body.get("youtube").and_then(Value::as_bool).unwrap_or(true);
            let discord = body.get("discord").and_then(Value::as_bool).unwrap_or(true);
            let quic = body.get("quic").and_then(Value::as_bool).unwrap_or(false);
            let res = crate::autotune::check_single_profile(
                &chk_one, id, flavor, youtube, discord, quic,
            )
            .map_err(crate::Error::api)?;
            serde_json::to_value(res).map_err(pm_api::ApiError::Json)
        }),
    )?;

    api.register_endpoint(
        Endpoint::new(
            "zapret/diagnose",
            "Diagnose ISP DPI Blocking",
            "Runs a quick direct probe to detect DNS/TLS/16KB-cap blocking without bypass.",
        )
        .with_write(PERMIT_USER)
        .with_write_method("POST")
        .with_struct(move |_| {
            let report = crate::autotune::diagnose_network();
            serde_json::to_value(report).map_err(pm_api::ApiError::Json)
        }),
    )?;

    Ok(())
}
