//! Extended user-facing features API: full backup export/import, 1-click
//! protection scenarios, live self-test diagnostics, and interactive prompt
//! quick-routing to Xray or ByeDPI.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use pm_api::{Api, ApiError, Endpoint, PERMIT_ADMIN, PERMIT_USER};
use pm_config::{Config, ConfigOption, EXPERTISE_LEVEL_USER, OPT_TYPE_STRING};
use pm_database::{Databases, Key, Meta, Options, Query, Record};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const CFG_ACTIVE_SCENARIO: &str = "core/activeScenario";

const BACKUP_VERSION: u64 = 1;
const SETTINGS_KEY: &str = "core:config/settings";
const LOCAL_PROFILE_PREFIX: &str = "core:profiles/local/";
const XRAY_DB_PREFIX: &str = "xray:";
const ZAPRET_DB_PREFIX: &str = "zapret:";

pub struct FeaturesApiDeps {
    pub databases: Arc<Databases>,
    pub config: Arc<Config>,
    pub geoip: Arc<pm_geoip::GeoIp>,
    pub xray: Arc<pm_xray::Xray>,
    pub zapret: Arc<pm_zapret::Zapret>,
    pub notifications: Arc<pm_notifications::Notifications>,
    pub profiles: Arc<crate::firewall::CoreProfiles>,
    pub firewall: Arc<crate::firewall::Firewall>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioDef {
    pub id: &'static str,
    pub name_en: &'static str,
    pub name_ru: &'static str,
    pub description_en: &'static str,
    pub description_ru: &'static str,
    pub icon: &'static str,
    pub active: bool,
}

fn scenario_settings(id: &str) -> Option<Vec<(&'static str, Value)>> {
    match id {
        "balanced" => Some(vec![
            ("filter/defaultAction", json!("permit")),
            ("filter/blockInbound", json!(true)),
            ("filter/blockLan", json!(false)),
            ("filter/blockP2P", json!(false)),
            ("dns/noInsecureNameservers", json!(false)),
            ("filter/preventBypassing", json!(false)),
            ("zapret/gameFilter", json!(false)),
        ]),
        "gaming" => Some(vec![
            ("filter/defaultAction", json!("permit")),
            ("filter/blockInbound", json!(false)),
            ("filter/blockLan", json!(false)),
            ("filter/blockP2P", json!(false)),
            ("dns/noInsecureNameservers", json!(false)),
            ("zapret/gameFilter", json!(true)),
        ]),
        "privacy" => Some(vec![
            ("filter/defaultAction", json!("permit")),
            ("filter/blockInbound", json!(true)),
            ("filter/blockLan", json!(false)),
            ("filter/blockP2P", json!(false)),
            ("dns/noInsecureNameservers", json!(true)),
            ("filter/preventBypassing", json!(true)),
        ]),
        "public_wifi" => Some(vec![
            ("filter/defaultAction", json!("prompt")),
            ("filter/blockInbound", json!(true)),
            ("filter/blockLan", json!(true)),
            ("filter/blockP2P", json!(true)),
            ("dns/noInsecureNameservers", json!(true)),
            ("filter/preventBypassing", json!(true)),
        ]),
        _ => None,
    }
}

fn build_scenarios_list(active_id: &str) -> Vec<ScenarioDef> {
    vec![
        ScenarioDef {
            id: "balanced",
            name_en: "Balanced",
            name_ru: "Обычный",
            description_en: "Permits apps, blocks unsolicited inbound traffic, and keeps LAN access.",
            description_ru: "Разрешает программы, блокирует входящие подключения и сохраняет доступ к LAN.",
            icon: "shield",
            active: active_id == "balanced",
        },
        ScenarioDef {
            id: "gaming",
            name_en: "Gaming",
            name_ru: "Игры",
            description_en: "Low-friction mode with game port range DPI bypass enabled.",
            description_ru: "Минимум ограничений и расширенный диапазон игровых портов для обхода DPI.",
            icon: "gamepad",
            active: active_id == "gaming",
        },
        ScenarioDef {
            id: "privacy",
            name_en: "Privacy",
            name_ru: "Приватность",
            description_en: "Enforces encrypted DNS and prevents apps from bypassing firewall rules.",
            description_ru: "Только шифрованный DNS и запрет обхода правил фаервола.",
            icon: "lock",
            active: active_id == "privacy",
        },
        ScenarioDef {
            id: "public_wifi",
            name_en: "Public Wi-Fi",
            name_ru: "Публичный Wi-Fi",
            description_en: "Prompts on new apps, blocks inbound/LAN/P2P, enforces encrypted DNS.",
            description_ru: "Спрашивает о новых программах, блокирует входящие/LAN/P2P и включает защищённый DNS.",
            icon: "wifi",
            active: active_id == "public_wifi",
        },
    ]
}

pub fn register_options(config: &Config) -> pm_config::Result<()> {
    config.register(
        ConfigOption::new(
            "Active Scenario",
            CFG_ACTIVE_SCENARIO,
            "ID of the currently selected 1-click protection scenario.",
            OPT_TYPE_STRING,
            json!("balanced"),
        )
        .with_expertise_level(EXPERTISE_LEVEL_USER),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub key: String,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupBundle {
    pub version: u64,
    pub exported_at: i64,
    #[serde(default)]
    pub settings: Option<Value>,
    #[serde(default)]
    pub profiles: Vec<BackupEntry>,
    #[serde(default)]
    pub xray: Vec<BackupEntry>,
    #[serde(default)]
    pub zapret: Vec<BackupEntry>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn export_prefix(db: &pm_database::Interface, prefix: &str) -> Vec<BackupEntry> {
    let Ok(records) = db.query(&Query::new(prefix)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rec in records {
        if rec.meta.is_deleted() || rec.data.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_slice::<Value>(&rec.data) else {
            continue;
        };
        out.push(BackupEntry {
            key: rec.key.to_string(),
            data: val,
        });
    }
    out
}

fn put_json_record(db: &pm_database::Interface, full_key: &str, value: &Value) -> pm_database::Result<()> {
    let parsed = Key::parse(full_key);
    let rec = Record::from_typed(parsed, Meta::default(), value)
        .map_err(|e| pm_database::Error::Other(format!("encode json: {e}")))?;
    db.put(rec)
}

pub fn export_backup(databases: &Arc<Databases>, config: &Config) -> BackupBundle {
    let db = databases.interface(Options {
        local: true,
        internal: true,
        ..Options::default()
    });
    let settings = db
        .get(SETTINGS_KEY)
        .ok()
        .and_then(|rec| serde_json::from_slice::<Value>(&rec.data).ok())
        .or_else(|| Some(Value::Object(config.active_config_values())));

    BackupBundle {
        version: BACKUP_VERSION,
        exported_at: now_unix(),
        settings,
        profiles: export_prefix(&db, LOCAL_PROFILE_PREFIX),
        xray: export_prefix(&db, XRAY_DB_PREFIX),
        zapret: export_prefix(&db, ZAPRET_DB_PREFIX),
    }
}

pub fn import_backup(
    databases: &Arc<Databases>,
    config: &Config,
    profiles: &crate::firewall::CoreProfiles,
    bundle: BackupBundle,
) -> std::result::Result<Value, String> {
    if bundle.version != BACKUP_VERSION {
        return Err(format!("unsupported backup version: {}", bundle.version));
    }
    let db = databases.interface(Options {
        local: true,
        internal: true,
        ..Options::default()
    });

    let mut imported_settings = false;
    if let Some(settings) = bundle.settings {
        if let Some(map) = settings.as_object() {
            let outcome = config.replace_config(map);
            let _ = config.save_config();
            let _ = put_json_record(&db, SETTINGS_KEY, &settings);
            imported_settings = outcome.validation_errors.is_empty() || !map.is_empty();
        }
    }

    let mut imported_profiles = 0usize;
    for entry in bundle.profiles {
        if !entry.key.starts_with(LOCAL_PROFILE_PREFIX) {
            continue;
        }
        if put_json_record(&db, &entry.key, &entry.data).is_ok() {
            imported_profiles += 1;
        }
    }

    let mut imported_xray = 0usize;
    for entry in bundle.xray {
        if !entry.key.starts_with(XRAY_DB_PREFIX) {
            continue;
        }
        if put_json_record(&db, &entry.key, &entry.data).is_ok() {
            imported_xray += 1;
        }
    }

    let mut imported_zapret = 0usize;
    for entry in bundle.zapret {
        if !entry.key.starts_with(ZAPRET_DB_PREFIX) {
            continue;
        }
        if put_json_record(&db, &entry.key, &entry.data).is_ok() {
            imported_zapret += 1;
        }
    }

    let _ = profiles.refresh();
    Ok(json!({
        "success": true,
        "imported": {
            "settings": imported_settings,
            "profiles": imported_profiles,
            "xray": imported_xray,
            "zapret": imported_zapret,
        }
    }))
}

fn update_local_profile_config(
    databases: &Arc<Databases>,
    profiles: &crate::firewall::CoreProfiles,
    app_id: &str,
    key_path: &[&str],
    value: Value,
) -> std::result::Result<(), String> {
    let trimmed = app_id.trim();
    if trimmed.is_empty() {
        return Err("missing appId".to_string());
    }
    let clean_id = trimmed.strip_prefix("core:profiles/").unwrap_or(trimmed);
    if !clean_id.starts_with("local/") {
        return Err(format!("appId must reference a local profile, got {app_id}"));
    }
    let full_key = format!("core:profiles/{clean_id}");
    let db = databases.interface(Options {
        local: true,
        internal: true,
        ..Options::default()
    });
    let rec = db
        .get(&full_key)
        .map_err(|e| format!("profile {clean_id} not found: {e}"))?;
    let mut doc: Value = serde_json::from_slice(&rec.data)
        .map_err(|e| format!("invalid profile JSON: {e}"))?;
    let root = doc
        .as_object_mut()
        .ok_or_else(|| "profile record is not an object".to_string())?;
    let cfg = root
        .entry("Config")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    let mut cur = cfg;
    for (idx, seg) in key_path.iter().enumerate() {
        if idx + 1 == key_path.len() {
            let map = cur
                .as_object_mut()
                .ok_or_else(|| "profile config node is not an object".to_string())?;
            map.insert((*seg).to_string(), value);
            break;
        }
        cur = cur
            .as_object_mut()
            .ok_or_else(|| "profile config node is not an object".to_string())?
            .entry((*seg).to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
    }
    put_json_record(&db, &full_key, &doc).map_err(|e| format!("save profile: {e}"))?;
    let _ = profiles.refresh();
    Ok(())
}

fn find_prompt_action(notif: &pm_notifications::Notification, allow: bool) -> Option<String> {
    let prefix = if allow { "allow" } else { "block" };
    notif
        .available_actions
        .iter()
        .find(|a| a.id.to_ascii_lowercase().starts_with(prefix))
        .or_else(|| {
            if allow {
                notif.available_actions.first()
            } else {
                notif.available_actions.get(1)
            }
        })
        .map(|a| a.id.clone())
}

pub fn register_api(api: &Api, deps: FeaturesApiDeps) -> pm_api::Result<()> {
    // 1. Full Backup Export
    let exp_db = Arc::clone(&deps.databases);
    let exp_cfg = Arc::clone(&deps.config);
    api.register_endpoint(
        Endpoint::new(
            "backup/export",
            "Export Full Backup",
            "Exports settings, app profiles, Xray nodes, and Zapret/ByeDPI strategies into one JSON bundle.",
        )
        .with_read(PERMIT_ADMIN)
        .with_struct(move |_| {
            let bundle = export_backup(&exp_db, &exp_cfg);
            serde_json::to_value(bundle).map_err(ApiError::Json)
        }),
    )?;

    // 2. Full Backup Import
    let imp_db = Arc::clone(&deps.databases);
    let imp_cfg = Arc::clone(&deps.config);
    let imp_profs = Arc::clone(&deps.profiles);
    api.register_endpoint(
        Endpoint::new(
            "backup/import",
            "Import Full Backup",
            "Restores settings, app profiles, Xray nodes, and Zapret/ByeDPI strategies from a JSON bundle.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let bundle: BackupBundle = req.body_json()?;
            import_backup(&imp_db, &imp_cfg, &imp_profs, bundle).map_err(ApiError::Message)
        }),
    )?;

    // 3. Scenarios list & apply
    let sc_cfg = Arc::clone(&deps.config);
    api.register_endpoint(
        Endpoint::new(
            "scenarios",
            "List Protection Scenarios",
            "Returns 1-click protection scenarios and which scenario is active.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| {
            let active = sc_cfg.get_as_string(CFG_ACTIVE_SCENARIO, "balanced")();
            let list = build_scenarios_list(&active);
            serde_json::to_value(json!({
                "active": active,
                "scenarios": list,
            }))
            .map_err(ApiError::Json)
        }),
    )?;

    let sc_apply_cfg = Arc::clone(&deps.config);
    api.register_endpoint(
        Endpoint::new(
            "scenarios/apply",
            "Apply Protection Scenario",
            "Applies a 1-click protection preset across firewall, DNS, and DPI settings.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = req.body_json()?;
            let id = body
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            let Some(updates) = scenario_settings(&id) else {
                return Err(ApiError::Message(format!("unknown scenario: {id}")));
            };
            let mut applied = Vec::new();
            for (key, value) in updates {
                if sc_apply_cfg.is_registered(key) {
                    if let Err(err) = sc_apply_cfg.set_config_option(key, value) {
                        tracing::warn!(%err, key, scenario = id, "scenarios: failed to set option");
                    } else {
                        applied.push(key);
                    }
                }
            }
            if sc_apply_cfg.is_registered(CFG_ACTIVE_SCENARIO) {
                let _ = sc_apply_cfg.set_config_option(CFG_ACTIVE_SCENARIO, json!(id));
            }
            let _ = sc_apply_cfg.save_config();
            serde_json::to_value(json!({
                "active": id,
                "appliedKeys": applied,
                "scenarios": build_scenarios_list(&id),
            }))
            .map_err(ApiError::Json)
        }),
    )?;

    // 4. Protection Self-Test (IP / GeoIP / DNS / Firewall / DPI)
    let st_cfg = Arc::clone(&deps.config);
    let st_geoip = Arc::clone(&deps.geoip);
    let st_xray = Arc::clone(&deps.xray);
    let st_zapret = Arc::clone(&deps.zapret);
    let st_fw = Arc::clone(&deps.firewall);
    api.register_endpoint(
        Endpoint::new(
            "diagnostics/self-test",
            "Run Protection Self-Test",
            "Checks external IP/GeoIP, DNS encryption, firewall status, Xray, and YouTube/Discord DPI bypass.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| {
            let zapret_st = st_zapret.status();
            let xray_st = st_xray.status();
            let fw_running = st_fw.is_running();

            let nameservers = st_cfg.get_as_string_array("dns/nameservers", &[])();
            let encrypted_dns = nameservers.is_empty()
                || nameservers.iter().any(|ns| {
                    let s = ns.trim().to_ascii_lowercase();
                    s.starts_with("dot://")
                        || s.starts_with("https://")
                        || s.starts_with("tls://")
                        || s.starts_with("quic://")
                });
            let no_insecure_dns = st_cfg.get_as_bool("dns/noInsecureNameservers", false)();

            let external_ip = st_zapret.probe_external_ip();
            let geo = external_ip
                .as_deref()
                .and_then(|s| s.parse::<std::net::IpAddr>().ok())
                .and_then(|ip| st_geoip.get_location(ip).ok());
            let dpi_health = st_zapret.probe_live_health();

            let grade = if !fw_running && !zapret_st.firewall_paused_by_zapret {
                "degraded"
            } else if !encrypted_dns || (zapret_st.enabled && (!dpi_health.youtube_ok || !dpi_health.discord_ok)) {
                "warning"
            } else {
                "protected"
            };

            let checks = vec![
                json!({
                    "id": "firewall",
                    "ok": fw_running,
                    "label": "Firewall",
                    "detail": if fw_running {
                        "Active"
                    } else if zapret_st.firewall_paused_by_zapret {
                        "Paused (Zapret WinDivert mode)"
                    } else {
                        "Stopped"
                    }
                }),
                json!({
                    "id": "dns",
                    "ok": encrypted_dns,
                    "label": "DNS Privacy",
                    "detail": if encrypted_dns {
                        "Encrypted (DoT/DoH)"
                    } else {
                        "Plaintext nameserver configured"
                    },
                    "noInsecure": no_insecure_dns
                }),
                json!({
                    "id": "youtube",
                    "ok": dpi_health.youtube_ok,
                    "label": "YouTube DPI",
                    "ms": dpi_health.youtube_ms,
                    "detail": if dpi_health.youtube_ok {
                        format!("{} ms", dpi_health.youtube_ms.unwrap_or(0))
                    } else {
                        dpi_health.youtube_error.clone().unwrap_or_else(|| "unreachable".to_string())
                    }
                }),
                json!({
                    "id": "discord",
                    "ok": dpi_health.discord_ok,
                    "label": "Discord DPI",
                    "ms": dpi_health.discord_ms,
                    "detail": if dpi_health.discord_ok {
                        format!("{} ms", dpi_health.discord_ms.unwrap_or(0))
                    } else {
                        dpi_health.discord_error.clone().unwrap_or_else(|| "unreachable".to_string())
                    }
                }),
            ];

            serde_json::to_value(json!({
                "grade": grade,
                "checkedAt": now_unix(),
                "externalIp": external_ip,
                "countryCode": geo.as_ref().map(|g| g.country.code.clone()),
                "countryName": geo.as_ref().map(|g| g.country.name.clone()),
                "asn": geo.as_ref().map(|g| g.asn),
                "asOrg": geo.as_ref().map(|g| g.as_org.clone()),
                "firewallRunning": fw_running,
                "windowsMode": zapret_st.windows_mode,
                "firewallPausedByZapret": zapret_st.firewall_paused_by_zapret,
                "encryptedDns": encrypted_dns,
                "nameservers": nameservers,
                "xrayConnected": st_xray.is_connected(),
                "xrayNodeName": xray_st.node_name,
                "dpiEngine": zapret_st.flavor,
                "dpiRunning": zapret_st.running,
                "youtubeOk": dpi_health.youtube_ok,
                "youtubeMs": dpi_health.youtube_ms,
                "discordOk": dpi_health.discord_ok,
                "discordMs": dpi_health.discord_ms,
                "checks": checks,
            }))
            .map_err(ApiError::Json)
        }),
    )?;

    // 5. Interactive prompt quick-route (Allow / Block / Route via Xray / Route via ByeDPI)
    let pr_db = Arc::clone(&deps.databases);
    let pr_profs = Arc::clone(&deps.profiles);
    let pr_notifs = Arc::clone(&deps.notifications);
    api.register_endpoint(
        Endpoint::new(
            "prompts/route",
            "Quick-Route Prompt",
            "Answers a connection prompt and optionally routes the app through Xray or ByeDPI.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = req.body_json()?;
            let prompt_id = body
                .get("promptId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let app_id = body
                .get("appId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let route = body
                .get("route")
                .and_then(Value::as_str)
                .unwrap_or("allow")
                .trim()
                .to_ascii_lowercase();
            if prompt_id.is_empty() {
                return Err(ApiError::Message("missing promptId".to_string()));
            }

            let allow_action = match route.as_str() {
                "allow" => true,
                "block" => false,
                "xray" => {
                    if !app_id.is_empty() {
                        update_local_profile_config(
                            &pr_db,
                            &pr_profs,
                            app_id,
                            &["spn", "use"],
                            json!(true),
                        )
                        .map_err(ApiError::Message)?;
                    }
                    true
                }
                "byedpi" | "zapret" => {
                    if !app_id.is_empty() {
                        update_local_profile_config(
                            &pr_db,
                            &pr_profs,
                            app_id,
                            &["zapret", "mode"],
                            json!("enabled"),
                        )
                        .map_err(ApiError::Message)?;
                    }
                    true
                }
                other => return Err(ApiError::Message(format!("unknown route: {other}"))),
            };

            let answered = if let Some(handle) = pr_notifs.get(prompt_id) {
                let snap = handle.snapshot();
                if let Some(action_id) = find_prompt_action(&snap, allow_action) {
                    pr_notifs.select_action(prompt_id, &action_id)
                } else {
                    false
                }
            } else {
                false
            };

            serde_json::to_value(json!({
                "success": true,
                "promptId": prompt_id,
                "route": route,
                "answered": answered,
            }))
            .map_err(ApiError::Json)
        }),
    )?;

    // ------------------------------------------------------------------
    // 5. Stale / missing-executable application profiles cleanup
    // ------------------------------------------------------------------
    let cl_db = Arc::clone(&deps.databases);
    let cl_profs = Arc::clone(&deps.profiles);
    api.register_endpoint(
        Endpoint::new(
            "profiles/cleanup",
            "Cleanup Stale Profiles",
            "Previews or deletes local application profiles whose executable no longer exists or that have been inactive for longer than staleDays.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |req| {
            let body: Value = req.body_json().unwrap_or_else(|_| json!({}));
            let dry_run = body.get("dryRun").and_then(Value::as_bool).unwrap_or(true);
            let missing_executable = body
                .get("missingExecutable")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let stale_days = body
                .get("staleDays")
                .and_then(Value::as_u64)
                .unwrap_or(90);
            let keep_custom = body
                .get("keepWithCustomRules")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            let stale_cutoff = if stale_days > 0 {
                now.saturating_sub((stale_days as i64).saturating_mul(86_400))
            } else {
                0
            };

            // Collect last activity timestamps and active profile IDs from connection history.
            let mut last_seen: std::collections::HashMap<String, i64> =
                std::collections::HashMap::new();
            let mut active_profiles: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            let net_db = cl_db.interface(Options::default());
            if let Ok(records) = net_db.query(&Query::new("network:tree/")) {
                for rec in records {
                    let Ok(val) = serde_json::from_slice::<Value>(&rec.data) else {
                        continue;
                    };
                    let raw_prof = val
                        .get("Profile")
                        .or_else(|| val.get("profile"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if raw_prof.is_empty() {
                        continue;
                    }
                    let id = raw_prof
                        .strip_prefix("core:profiles/local/")
                        .or_else(|| raw_prof.strip_prefix("local/"))
                        .unwrap_or(raw_prof)
                        .to_string();
                    let started = val
                        .get("Started")
                        .or_else(|| val.get("started"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let ended = val
                        .get("Ended")
                        .or_else(|| val.get("ended"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    if ended == 0 {
                        active_profiles.insert(id.clone());
                    }
                    let ts = ended.max(started);
                    let entry = last_seen.entry(id).or_insert(0);
                    if ts > *entry {
                        *entry = ts;
                    }
                }
            }

            let all_local = cl_profs
                .store()
                .all("local")
                .map_err(|e| ApiError::Message(format!("list local profiles: {e}")))?;
            let total_local = all_local.len();

            let mut missing_count = 0usize;
            let mut stale_count = 0usize;
            let mut matched = 0usize;
            let mut deleted = 0usize;
            let mut errors = 0usize;

            for prof in &all_local {
                if prof.internal || prof.source != "local" {
                    continue;
                }
                if active_profiles.contains(&prof.id) {
                    continue;
                }
                if keep_custom && !prof.config.is_empty() {
                    continue;
                }

                let exe_path = if !prof.linked_path.trim().is_empty() {
                    Some(prof.linked_path.trim())
                } else if !prof.presentation_path.trim().is_empty() {
                    Some(prof.presentation_path.trim())
                } else {
                    None
                };
                let is_missing_exe = missing_executable
                    && exe_path.is_some_and(|p| {
                        let path = std::path::Path::new(p);
                        path.is_absolute() && !path.exists()
                    });

                let seen_ts = last_seen.get(&prof.id).copied().unwrap_or(0);
                let last_activity = seen_ts.max(prof.last_edited).max(prof.created);
                let is_stale =
                    stale_days > 0 && last_activity > 0 && last_activity < stale_cutoff;

                if !is_missing_exe && !is_stale {
                    continue;
                }
                matched += 1;
                if is_missing_exe {
                    missing_count += 1;
                } else if is_stale {
                    stale_count += 1;
                }

                if !dry_run {
                    match cl_profs.store().delete(prof) {
                        Ok(()) => deleted += 1,
                        Err(e) => {
                            errors += 1;
                            tracing::warn!(profile = %prof.id, %e, "cleanup: failed to delete profile");
                        }
                    }
                }
            }

            if !dry_run && deleted > 0 {
                if let Err(e) = cl_profs.refresh() {
                    tracing::warn!(%e, "cleanup: failed to refresh profiles cache");
                }
            }

            serde_json::to_value(json!({
                "dryRun": dry_run,
                "totalLocal": total_local,
                "matched": matched,
                "missingExecutable": missing_count,
                "staleInactive": stale_count,
                "deleted": deleted,
                "errors": errors,
                "staleDays": stale_days,
            }))
            .map_err(ApiError::Json)
        }),
    )?;

    // ------------------------------------------------------------------
    // 6. Self-update command info and background patcher execution
    // ------------------------------------------------------------------
    let upd_cfg = Arc::clone(&deps.config);
    api.register_endpoint(
        Endpoint::new(
            "updates/info",
            "Update Command Info",
            "Returns the current version, GitHub repository, and one-line self-update command.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| {
            let repo = upd_cfg.get_as_string(
                crate::service::CFG_GITHUB_RELEASE_REPO,
                "VLOD-ZDOV/portmaster-rust",
            )();
            let command = if cfg!(windows) {
                format!(
                    "irm https://raw.githubusercontent.com/{repo}/main/scripts/patch-portmaster.ps1 | iex"
                )
            } else {
                format!(
                    "curl -fsSL https://raw.githubusercontent.com/{repo}/main/scripts/patch-portmaster.sh | sudo bash"
                )
            };
            serde_json::to_value(json!({
                "currentVersion": crate::service::PORTMASTER_VERSION,
                "repo": repo,
                "updateCommand": command,
                "releaseUrl": format!("https://github.com/{repo}/releases/latest"),
            }))
            .map_err(ApiError::Json)
        }),
    )?;

    let apply_cfg = Arc::clone(&deps.config);
    api.register_endpoint(
        Endpoint::new(
            "updates/self-update",
            "Run Self-Update",
            "Downloads and runs the official fork patcher script in the background to update Portmaster.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |_| {
            let repo = apply_cfg.get_as_string(
                crate::service::CFG_GITHUB_RELEASE_REPO,
                "VLOD-ZDOV/portmaster-rust",
            )();
            // Allow only valid owner/repo characters so the URL cannot inject shell tokens.
            let valid_repo = !repo.is_empty()
                && repo.contains('/')
                && repo
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'));
            if !valid_repo {
                return Err(ApiError::Message(format!("invalid github repo: {repo}")));
            }

            #[cfg(unix)]
            {
                let url = format!(
                    "https://raw.githubusercontent.com/{repo}/main/scripts/patch-portmaster.sh"
                );
                let cmd_str = format!(
                    "nohup bash -c 'curl -fsSL \"{url}\" | bash' >/tmp/portmaster-self-update.log 2>&1 &"
                );
                std::process::Command::new("/bin/sh")
                    .arg("-c")
                    .arg(&cmd_str)
                    .spawn()
                    .map_err(|e| ApiError::Message(format!("spawn updater: {e}")))?;
            }
            #[cfg(windows)]
            {
                let url = format!(
                    "https://raw.githubusercontent.com/{repo}/main/scripts/patch-portmaster.ps1"
                );
                let ps_cmd = format!("irm '{url}' | iex");
                std::process::Command::new("powershell.exe")
                    .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_cmd])
                    .spawn()
                    .map_err(|e| ApiError::Message(format!("spawn updater: {e}")))?;
            }

            serde_json::to_value(json!({
                "started": true,
                "repo": repo,
                "log": if cfg!(windows) { "" } else { "/tmp/portmaster-self-update.log" },
            }))
            .map_err(ApiError::Json)
        }),
    )?;

    Ok(())
}
