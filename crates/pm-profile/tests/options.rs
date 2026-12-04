use pm_config::Config;
use pm_profile::options::*;
use pm_profile::{GlobalProfileConfig, DEFAULT_ACTION_BLOCK, DEFAULT_ACTION_PERMIT};
use serde_json::{json, Value};

fn go_json(value: &Value) -> String {
    String::from_utf8(pm_dsd::gojson::to_vec(value).unwrap()).unwrap()
}

fn registered() -> std::sync::Arc<Config> {
    let config = Config::new();
    register_options(&config).unwrap();
    config
}

#[test]
fn options_match_go_export() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fixtures/m0/profile_options.json"
    );
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let expected = expected.as_array().unwrap();

    let config = registered();
    let ours = config.export_options();
    // The config registers its own level options; compare upstream keys against
    // the Go export while verifying fork-added `spn/xrayNodeId` is registered.
    assert!(ours.iter().any(|o| o.key == CFG_OPTION_XRAY_NODE_ID_KEY));
    let ours: Vec<_> = ours
        .iter()
        .filter(|o| {
            o.key != CFG_OPTION_XRAY_NODE_ID_KEY
                && ["filter/", "history/", "spn/", "splittun/"]
                    .iter()
                    .any(|p| o.key.starts_with(p))
        })
        .collect();
    assert_eq!(ours.len(), expected.len());
    // This fork replaces the SPN wording with Xray. Keep the rest of the
    // Go export byte-compatible, but do not pretend these descriptions still
    // match upstream.
    const XRAY_DESCRIPTION_KEYS: &[&str] = &[
        "spn/exitHubPolicy",
        "spn/routingAlgorithm",
        "spn/transitHubPolicy",
        "spn/usagePolicy",
        "spn/use",
        "splittun/networkInterface",
        "splittun/proxy",
        "splittun/use",
        "splittun/usagePolicy",
    ];
    for (ours, expected) in ours.iter().zip(expected) {
        // This fork enables network history by default in the local/free mode;
        // the Go fixture still carries upstream's `false`.
        let mut expected = expected.clone();
        if ours.key == CFG_OPTION_ENABLE_HISTORY_KEY {
            expected["DefaultValue"] = json!(true);
        }
        if XRAY_DESCRIPTION_KEYS.contains(&ours.key.as_str()) {
            let ours_value = serde_json::to_value(ours).unwrap();
            let description = ours_value["Description"].as_str().unwrap_or("");
            let expected_token = match ours.key.as_str() {
                "spn/exitHubPolicy" | "spn/routingAlgorithm" | "spn/transitHubPolicy" => "Legacy",
                "splittun/networkInterface" | "splittun/proxy" | "splittun/use"
                | "splittun/usagePolicy" => "Split Tunnel",
                _ => "Xray",
            };
            assert!(
                description.contains(expected_token),
                "fork description for {} must mention {expected_token}: {description}",
                ours.key
            );
            expected["Description"] = ours_value["Description"].clone();
        }
        assert_eq!(
            go_json(&serde_json::to_value(ours).unwrap()),
            go_json(&expected),
            "option {}",
            ours.key
        );
    }
}

#[test]
fn endpoint_list_validation() {
    let config = registered();
    assert!(config
        .set_config_option(CFG_OPTION_ENDPOINTS_KEY, json!(["+ example.com", "- *"]))
        .is_ok());
    assert!(config
        .set_config_option(CFG_OPTION_ENDPOINTS_KEY, json!(["+ 10.0.0.0/33"]))
        .is_err());
    assert!(config
        .set_config_option(CFG_OPTION_ENDPOINTS_KEY, json!(["bad rule"]))
        .is_err());
}

#[test]
fn default_action_and_other_validation() {
    let config = registered();
    for ok in ["permit", "block", "ask"] {
        assert!(config
            .set_config_option(CFG_OPTION_DEFAULT_ACTION_KEY, json!(ok))
            .is_ok());
    }
    assert!(config
        .set_config_option(CFG_OPTION_DEFAULT_ACTION_KEY, json!("nope"))
        .is_err());
    assert!(config
        .set_config_option(CFG_OPTION_FILTER_LISTS_KEY, json!(["MAL", "a b"]))
        .is_err());
    assert!(config
        .set_config_option(CFG_OPTION_SPLIT_TUN_INTERFACE_KEY, json!("  "))
        .is_err());
    assert!(config
        .set_config_option(CFG_OPTION_SPLIT_TUN_INTERFACE_KEY, json!("wlan0"))
        .is_ok());
    for good in [
        "socks5://127.0.0.1:1080",
        "http://u:p@h:3128",
        "socks4://id@h:1",
        "http://h:80",
        "",
    ] {
        assert!(
            config
                .set_config_option(CFG_OPTION_SPLIT_TUN_PROXY_KEY, json!(good))
                .is_ok(),
            "{good}"
        );
    }
    for bad in [
        "ftp://h:1",
        "socks5://h",
        "socks5://h:1/x",
        "socks4://u:p@h:1",
        "http://:3",
        "nonsense",
    ] {
        assert!(
            config
                .set_config_option(CFG_OPTION_SPLIT_TUN_PROXY_KEY, json!(bad))
                .is_err(),
            "{bad}"
        );
    }
}

#[test]
fn global_config_refreshes() {
    let config = registered();
    let global = GlobalProfileConfig::new(&config);
    global.refresh().unwrap();
    assert_eq!(global.default_action_value(), DEFAULT_ACTION_PERMIT);
    assert_eq!(global.filter_lists(), ["TRAC", "MAL", "BAD", "UNBREAK"]);
    assert!(!global.endpoints().is_set());
    // Registered default is true (the Go getter fallback false is never used).
    assert!((global.block_inbound)());

    config
        .set_config_option(CFG_OPTION_DEFAULT_ACTION_KEY, json!("block"))
        .unwrap();
    config
        .set_config_option(CFG_OPTION_ENDPOINTS_KEY, json!(["- example.com"]))
        .unwrap();
    global.refresh().unwrap();
    assert_eq!(global.default_action_value(), DEFAULT_ACTION_BLOCK);
    assert!(global.endpoints().is_set());
    assert_eq!(global.keep_history.as_ref()(), 30);
}

#[test]
fn proxy_credential_limits() {
    use pm_profile::validate_upstream_proxy_url as check;
    // Percent-encoded: 300 raw bytes but only 100 decoded.
    let encoded = "%61".repeat(100);
    assert!(check(&format!("socks5://{encoded}:{encoded}@h:1")).is_ok());
    let long = "a".repeat(256);
    assert!(check(&format!("socks5://{long}@h:1")).is_err());
    assert!(check(&format!("socks5://u:{long}@h:1")).is_err());
    assert!(check(&format!("socks5://{}@h:1", "a".repeat(255))).is_ok());
    assert!(check("socks5://u:@h:1").is_ok());
    assert!(check("nonsense")
        .unwrap_err()
        .contains("unsupported proxy scheme"));
    assert!(check("socks4://u:@h:1")
        .unwrap_err()
        .contains("does not support password"));
}
