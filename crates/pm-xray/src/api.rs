//! API endpoints of the Xray integration.
//!
//! Reads require `PERMIT_USER`, writes require `PERMIT_ADMIN` (matching the
//! pause/resume and config-change endpoints of the core). Like the Go API, one
//! endpoint may serve a read and a write method; the handler dispatches on the
//! effective HTTP method.

use std::sync::Arc;

use pm_api::{Api, Endpoint, PERMIT_ADMIN, PERMIT_USER};
use serde_json::json;

use crate::model::{AddSubscriptionRequest, ConnectRequest, UpdateSubscriptionRequest};
use crate::Xray;

impl Xray {
    /// Registers all Xray endpoints on the API.
    pub fn register_api(self: &Arc<Self>, api: &Api) -> pm_api::Result<()> {
        register_api(self, api)
    }
}

/// Removes userinfo, path, fragment and query parameters from a subscription URL
/// so that credentials never appear in an API reply or a UI tooltip.
fn redact_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        let head = url.split(['?', '#', '/']).next().unwrap_or(url);
        return if url.contains('/') {
            format!("{head}/<redacted>")
        } else {
            head.to_string()
        };
    };
    let lower = scheme.to_ascii_lowercase();
    // These formats carry credentials inside a base64 payload, not in userinfo.
    if matches!(lower.as_str(), "vmess" | "ss" | "ssr") {
        return format!("{lower}://<redacted>");
    }
    let without_frag = rest.split('#').next().unwrap_or(rest);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    let after_userinfo = without_query.rsplit('@').next().unwrap_or(without_query);
    match after_userinfo.split_once('/') {
        Some((authority, path)) if !path.is_empty() => format!("{lower}://{authority}/<redacted>"),
        Some((authority, _)) => format!("{lower}://{authority}"),
        None => format!("{lower}://{after_userinfo}"),
    }
}

/// Registers the Xray endpoints on `api`.
pub fn register_api(xray: &Arc<Xray>, api: &Api) -> pm_api::Result<()> {
    // GET: list. POST: add. PUT: update/refresh. DELETE: remove.
    let subscriptions = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/subscriptions",
            "Xray Subscriptions",
            "Lists, adds, updates and removes Xray subscription URLs.",
        )
        .with_read(PERMIT_USER)
        .with_write(PERMIT_ADMIN)
        .with_struct(move |request| {
            if request.read_method {
                let items = subscriptions.store.list().map_err(crate::Error::api)?;
                // The Angular UI expects a plain array. Never expose
                // credentials embedded in the subscription URL.
                let items = items
                    .into_iter()
                    .map(|mut item| {
                        item.url = redact_url(&item.url);
                        item
                    })
                    .collect::<Vec<_>>();
                return serde_json::to_value(items).map_err(pm_api::ApiError::Json);
            }
            match request.effective_method.as_str() {
                "POST" => {
                    let payload: AddSubscriptionRequest = request.body_json()?;
                    let mut subscription = subscriptions
                        .store
                        .add(&payload)
                        .map_err(crate::Error::api)?;
                    if subscription.enabled {
                        subscriptions.refresh(&subscription.id, None);
                    }
                    subscription.url = redact_url(&subscription.url);
                    serde_json::to_value(subscription).map_err(pm_api::ApiError::Json)
                }
                "PUT" => {
                    let payload: UpdateSubscriptionRequest = request.body_json()?;
                    let id = payload.id.clone();
                    if payload.name.is_some() || payload.url.is_some() || payload.enabled.is_some() {
                        subscriptions
                            .store
                            .update(&payload)
                            .map_err(crate::Error::api)?;
                    }
                    let refreshed = subscriptions.refresh(&id, None);
                    serde_json::to_value(json!({ "refreshed": refreshed }))
                        .map_err(pm_api::ApiError::Json)
                }
                "DELETE" => {
                    let id = request
                        .param("id")
                        .or_else(|| request.query_param("id"))
                        .unwrap_or_default();
                    let id = if id.is_empty() {
                        let payload: UpdateSubscriptionRequest = request.body_json()?;
                        payload.id
                    } else {
                        id.to_string()
                    };
                    let active_sub_id = subscriptions.store.active_subscription_id();
                    subscriptions.store.remove(&id).map_err(crate::Error::api)?;
                    let remaining_count = subscriptions
                        .store
                        .list()
                        .map(|list| list.len())
                        .unwrap_or(0);
                    if active_sub_id.as_deref() == Some(&id) || remaining_count == 0 {
                        if let Err(error) = subscriptions.manager.disconnect() {
                            tracing::warn!(%error, "xray: failed to disconnect after subscription removal");
                        }
                        subscriptions.store.clear_active();
                        subscriptions.reset_vpn_config();
                    }
                    serde_json::to_value(json!({ "removed": id })).map_err(pm_api::ApiError::Json)
                }
                method => Err(pm_api::ApiError::WithStatus {
                    status: 405,
                    message: format!("method {method} is not supported"),
                }),
            }
        }),
    )?;

    let refresh_all = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/subscriptions/refresh-all",
            "Refresh All Xray Subscriptions",
            "Refreshes all enabled Xray subscriptions and updates node locations.",
        )
        .with_write(PERMIT_USER)
        .with_write_method("POST")
        .with_struct(move |_| {
            let count = refresh_all.refresh("", None);
            serde_json::to_value(json!({ "success": true, "nodes": count }))
                .map_err(pm_api::ApiError::Json)
        }),
    )?;

    let refresh_geo = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/nodes/refresh-geo",
            "Refresh Node Geolocations",
            "Re-resolves country codes and coordinates for all stored Xray nodes.",
        )
        .with_write(PERMIT_USER)
        .with_write_method("POST")
        .with_struct(move |_| {
            let updated = refresh_geo
                .refresh_node_locations()
                .map_err(crate::Error::api)?;
            serde_json::to_value(json!({ "success": true, "updated": updated }))
                .map_err(pm_api::ApiError::Json)
        }),
    )?;

    // The UI deletes by path segment: DELETE xray/subscriptions/<id>.
    let remove_by_path = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/subscriptions/{id}",
            "Remove Xray Subscription",
            "Removes a subscription by ID.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("DELETE")
        .with_struct(move |request| {
            let id = request.param("id").unwrap_or_default();
            let active_sub_id = remove_by_path.store.active_subscription_id();
            remove_by_path
                .store
                .remove(id)
                .map_err(crate::Error::api)?;
            let remaining_count = remove_by_path.store.list().map(|l| l.len()).unwrap_or(0);
            if active_sub_id.as_deref() == Some(id) || remaining_count == 0 {
                if let Err(error) = remove_by_path.manager.disconnect() {
                    tracing::warn!(%error, "xray: failed to disconnect after subscription removal");
                }
                remove_by_path.store.clear_active();
                remove_by_path.reset_vpn_config();
            }
            serde_json::to_value(json!({ "removed": id })).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let nodes = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/nodes",
            "List Xray Nodes",
            "Returns all discovered nodes, including their countries, for the map.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| {
            let items = nodes.store.list_nodes().map_err(crate::Error::api)?;
            // The Angular UI expects a plain array. `raw_config` contains the
            // full share link (UUIDs/passwords) and must never leave the core.
            let items = items
                .iter()
                .filter_map(|node| {
                    let mut value = serde_json::to_value(node).ok()?;
                    if let Some(object) = value.as_object_mut() {
                        object.remove("raw_config");
                    }
                    Some(value)
                })
                .collect::<Vec<_>>();
            serde_json::to_value(items).map_err(pm_api::ApiError::Json)
        }),
    )?;

    // Single node inspect/edit/delete for the Node Editor & Per-Node Routing UI.
    let node_item = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/nodes/{id}",
            "Inspect, Edit or Remove Xray Node",
            "Returns non-secret editable parameters on GET, updates fields/rules on PUT, and removes on DELETE.",
        )
        .with_read(PERMIT_ADMIN)
        .with_write(PERMIT_ADMIN)
        .with_struct(move |request| {
            let id = request.param("id").unwrap_or_default().to_string();
            if request.read_method {
                let info = node_item.node_edit_info(&id).map_err(crate::Error::api)?;
                return serde_json::to_value(info).map_err(pm_api::ApiError::Json);
            }
            match request.effective_method.as_str() {
                "PUT" | "POST" => {
                    let payload: crate::UpdateNodeRequest = request.body_json()?;
                    let updated = node_item.update_node(&id, payload).map_err(crate::Error::api)?;
                    let mut val = serde_json::to_value(&updated).map_err(pm_api::ApiError::Json)?;
                    if let Some(obj) = val.as_object_mut() {
                        obj.remove("raw_config");
                    }
                    Ok(val)
                }
                "DELETE" => {
                    node_item.delete_node(&id).map_err(crate::Error::api)?;
                    Ok(json!({ "removed": id }))
                }
                method => Err(pm_api::ApiError::WithStatus {
                    status: 405,
                    message: format!("method {method} is not supported"),
                }),
            }
        }),
    )?;

    let geodata_hints = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/geodata/hints",
            "Xray GeoData Rule Hints",
            "Lists GeoIP country codes and GeoSite category names available for the visual rule builder.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| {
            serde_json::to_value(geodata_hints.geodata_hints()).map_err(pm_api::ApiError::Json)
        }),
    )?;

    // Endpoint for adding manual/direct proxy links without an HTTP subscription URL
    let manual_nodes = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/nodes/manual",
            "Add Manual Xray Nodes",
            "Adds direct VLESS, Trojan, Hysteria2, Shadowsocks or JSON links without an HTTP subscription.",
        )
        .with_write(PERMIT_ADMIN)
        .with_struct(move |request| {
            let payload: serde_json::Value = request.body_json()?;
            let content = payload
                .get("links")
                .or_else(|| payload.get("link"))
                .or_else(|| payload.get("url"))
                .or_else(|| payload.get("content"))
                .and_then(|v| v.as_str())
                .unwrap_or_default();

            if content.trim().is_empty() {
                return Err(pm_api::ApiError::WithStatus {
                    status: 400,
                    message: "links or url is required".into(),
                });
            }

            let name = payload
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Manual Nodes");

            let sub_req = AddSubscriptionRequest {
                name: name.to_string(),
                url: content.trim().to_string(),
                enabled: true,
            };
            let subscription = manual_nodes.store.add(&sub_req).map_err(crate::Error::api)?;
            manual_nodes.refresh(&subscription.id, None);
            let created_nodes = manual_nodes
                .store
                .list_nodes_for_subscription(&subscription.id)
                .map_err(crate::Error::api)?;

            let safe_nodes = created_nodes
                .iter()
                .filter_map(|n| {
                    let mut val = serde_json::to_value(n).ok()?;
                    if let Some(obj) = val.as_object_mut() {
                        obj.remove("raw_config");
                    }
                    Some(val)
                })
                .collect::<Vec<_>>();

            serde_json::to_value(json!({
                "subscriptionId": subscription.id,
                "nodeCount": safe_nodes.len(),
                "nodes": safe_nodes
            }))
            .map_err(pm_api::ApiError::Json)
        }),
    )?;

    let connect = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/connect",
            "Connect to Xray Node",
            "Starts Xray with an outbound for the selected node.",
        )
        .with_write(PERMIT_ADMIN)
        .with_struct(move |request| {
            let payload: ConnectRequest = request.body_json()?;
            if let Some(0) = payload.inbound_port {
                return Err(pm_api::ApiError::WithStatus {
                    status: 400,
                    message: "inboundPort must be between 1 and 65535".to_string(),
                });
            }
            let status = if payload.node_id.trim().is_empty() {
                connect.connect_last().map_err(crate::Error::api)?
            } else {
                connect
                    .connect_node(&payload.node_id, payload.inbound_port)
                    .map_err(crate::Error::api)?
            };
            serde_json::to_value(status).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let connect_last = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/connect-last",
            "Connect Last Xray Node",
            "Connects to the last used Xray node with stored settings.",
        )
        .with_write(PERMIT_ADMIN)
        .with_struct(move |_| {
            let status = connect_last.connect_last().map_err(crate::Error::api)?;
            serde_json::to_value(status).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let toggle = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/toggle",
            "Toggle Xray VPN",
            "Connects to the last node if disconnected, or disconnects if active.",
        )
        .with_write(PERMIT_ADMIN)
        .with_struct(move |_| {
            let status = toggle.toggle().map_err(crate::Error::api)?;
            serde_json::to_value(status).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let disconnect = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/disconnect",
            "Disconnect Xray Node",
            "Stops the Xray process.",
        )
        .with_write(PERMIT_ADMIN)
        .with_struct(move |_| {
            serde_json::to_value(disconnect.disconnect()).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let status = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/status",
            "Xray Status",
            "Returns the state of the Xray process, its selected node and live traffic counters.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |_| {
            serde_json::to_value(status.status()).map_err(pm_api::ApiError::Json)
        }),
    )?;

    let stats = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/stats",
            "Xray Traffic Statistics",
            "Returns traffic counters from Xray's gRPC StatsService (GetStats/QueryStats).",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |request| {
            let name = request.query_param("name").unwrap_or("proxy");
            let pattern = request.query_param("pattern").unwrap_or(">>>traffic>>>");
            let available = stats.stats.available();
            let mut counters = Vec::new();
            let mut error = serde_json::Value::Null;
            match stats.stats.query_stats(pattern) {
                Ok(list) => counters = list,
                Err(failure) => error = json!(failure.to_string()),
            }
            let node = match stats.stats.traffic(name) {
                Ok(snapshot) => {
                    json!({ "uplink": snapshot.uplink, "downlink": snapshot.downlink })
                }
                Err(failure) => {
                    if error.is_null() {
                        error = json!(failure);
                    }
                    serde_json::Value::Null
                }
            };
            // Sum the same counter set for a total view; non-positive values
            // (e.g. reset counters) are ignored.
            let mut uplink = 0u64;
            let mut downlink = 0u64;
            for counter in &counters {
                if counter.name.ends_with(">>>uplink") {
                    uplink = uplink.saturating_add(counter.value.max(0) as u64);
                } else if counter.name.ends_with(">>>downlink") {
                    downlink = downlink.saturating_add(counter.value.max(0) as u64);
                }
            }
            serde_json::to_value(json!({
                "available": available,
                "name": name,
                "node": node,
                "total": { "uplink": uplink, "downlink": downlink },
                "counters": counters,
                "error": error,
            }))
            .map_err(pm_api::ApiError::Json)
        }),
    )?;

    let download = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/download-binary",
            "Download Xray Binary",
            "Downloads the latest official Xray-core release binary into the Portmaster bin directory.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |_| {
            let path = download.download_and_install_binary().map_err(|err| {
                tracing::warn!(%err, "xray: download-binary failed");
                err.api()
            })?;
            serde_json::to_value(json!({
                "success": true,
                "path": path,
            }))
            .map_err(pm_api::ApiError::Json)
        }),
    )?;

    let geodata = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/download-geodata",
            "Download Xray GeoIP and GeoSite Databases",
            "Downloads geoip.dat and geosite.dat rulesets using the selected preset or custom HTTPS URLs.",
        )
        .with_write(PERMIT_ADMIN)
        .with_write_method("POST")
        .with_struct(move |request| {
            let payload: serde_json::Value = if request.body.is_empty() {
                json!({})
            } else {
                request.body_json()?
            };
            let source_opt = payload
                .get("source")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let geoip_url_opt = payload
                .get("geoipUrl")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string());
            let geosite_url_opt = payload
                .get("geositeUrl")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string());

            if let Some(ref src) = source_opt {
                geodata
                    .config
                    .set_config_option(crate::CFG_XRAY_GEODATA_SOURCE, serde_json::json!(src))
                    .map_err(|e| pm_api::ApiError::Message(e.to_string()))?;
            }
            if let Some(ref u) = geoip_url_opt {
                if !u.is_empty() {
                    crate::validate_geodata_url(u).map_err(crate::Error::api)?;
                }
                geodata
                    .config
                    .set_config_option(crate::CFG_XRAY_GEOIP_URL, serde_json::json!(u))
                    .map_err(|e| pm_api::ApiError::Message(e.to_string()))?;
            }
            if let Some(ref u) = geosite_url_opt {
                if !u.is_empty() {
                    crate::validate_geodata_url(u).map_err(crate::Error::api)?;
                }
                geodata
                    .config
                    .set_config_option(crate::CFG_XRAY_GEOSITE_URL, serde_json::json!(u))
                    .map_err(|e| pm_api::ApiError::Message(e.to_string()))?;
            }

            let (geoip_path, geosite_path) = geodata
                .download_and_install_geodata_with(
                    source_opt.as_deref(),
                    geoip_url_opt.as_deref(),
                    geosite_url_opt.as_deref(),
                )
                .map_err(crate::Error::api)?;
            if geodata.is_connected() {
                if let Err(error) = geodata.connect_last() {
                    tracing::warn!(%error, "xray: failed to reload active node after geodata update");
                }
            }
            serde_json::to_value(json!({
                "success": true,
                "source": geodata.geodata_source(),
                "geoipPath": geoip_path,
                "geositePath": geosite_path,
                "geoipAvailable": geodata.data_dir.join("xray/geoip.dat").is_file(),
                "geositeAvailable": geodata.data_dir.join("xray/geosite.dat").is_file(),
            }))
            .map_err(pm_api::ApiError::Json)
        }),
    )?;

    // Node latency check without connecting (TCP connect, ICMP echo, or HTTP/HTTPS).
    let check_node = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/check-node",
            "Check Xray Node Latency",
            "Measures the latency to a stored node using TCP, ICMP, or HTTP(S).",
        )
        .with_write(PERMIT_USER)
        .with_write_method("POST")
        .with_struct(move |request| {
            let payload: serde_json::Value = request.body_json()?;
            let node_id = payload
                .get("nodeId")
                .or_else(|| payload.get("node_id"))
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if node_id.trim().is_empty() {
                return Err(pm_api::ApiError::WithStatus {
                    status: 400,
                    message: "nodeId is required".into(),
                });
            }
            let mode_str = payload
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("tcp");
            let mode = crate::PingMode::parse(mode_str);
            let result = check_node
                .check_node_speed_with_mode(node_id.trim(), mode)
                .map_err(crate::Error::api)?;
            serde_json::to_value(result).map_err(pm_api::ApiError::Json)
        }),
    )?;

    // VPN throughput test through the running Xray inbound proxy.
    let speedtest = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/speedtest",
            "Xray VPN Speed Test",
            "Downloads a test payload through the running Xray inbound proxy and measures the VPN throughput.",
        )
        .with_write(PERMIT_USER)
        .with_write_method("POST")
        .with_struct(move |_| {
            let result = speedtest.run_speedtest().map_err(crate::Error::api)?;
            serde_json::to_value(result).map_err(pm_api::ApiError::Json)
        }),
    )?;

    // Update status of the xray-rust binary and geo databases (hash-verified).
    let updates = Arc::clone(xray);
    api.register_endpoint(
        Endpoint::new(
            "xray/updates",
            "Xray Update Status",
            "Returns whether updates for the xray-rust binary and the geo databases are available, comparing SHA-256 hashes with the latest GitHub releases.",
        )
        .with_read(PERMIT_USER)
        .with_struct(move |request| {
            let force = request
                .query_param("force")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            serde_json::to_value(updates.check_updates(force)).map_err(pm_api::ApiError::Json)
        }),
    )?;

    Ok(())
}
