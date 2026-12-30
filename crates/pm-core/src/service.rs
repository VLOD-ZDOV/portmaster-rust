//! Service startup: databases, configuration and the API.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pm_api::{Api, UiArchives};
use pm_config::{Config, ConfigOption, PossibleValue};
use pm_database::{DatabaseInfo, Databases};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::api_auth::{ApiAuthenticator, SystemLookup};
use crate::cli::Options;

/// Current Portmaster release version.
pub const PORTMASTER_VERSION: &str = "2.2.71";
/// GitHub repository for update checks.
pub const CFG_GITHUB_RELEASE_REPO: &str = "core/updates/githubRepo";

/// Configuration keys of the core.
pub const CFG_RELEASE_CHANNEL: &str = "core/releaseChannel";
/// Whether automatic software updates are enabled.
pub const CFG_AUTOMATIC_UPDATES: &str = "core/automaticUpdates";
/// Whether automatic intel data updates are enabled.
pub const CFG_AUTOMATIC_INTEL_UPDATES: &str = "core/automaticIntelUpdates";
pub const CFG_DEV_MODE: &str = "core/devMode";
pub const CFG_LOG_LEVEL: &str = "core/log/level";
pub const CFG_LISTEN_ADDRESS: &str = "core/listenAddress";
pub const CFG_API_KEYS: &str = "core/apiKeys";
/// Whether HTTP/WS TCP port `:817` stays continuously bound. When `false`, the
/// local Unix domain socket stays active and TCP `:817` only opens on demand.
pub const CFG_KEEP_API_PORT_OPEN: &str = "core/keepApiPortOpen";
/// Preferred desktop/web interface flavor (`angular`, `rust-wasm`, or `qt`).
pub const CFG_UI_FLAVOR: &str = "core/uiFlavor";
/// Whether Secure DNS bypass attempts emit desktop notifications.
pub const CFG_NOTIFY_BLOCKED_BYPASS: &str = "core/notifyBlockedBypass";

/// A running core service.
pub struct Service {
    pub config: Arc<Config>,
    pub databases: Arc<Databases>,
    pub api: Arc<Api>,
    /// Runtime value registry, injected as the `runtime` database.
    pub runtime: pm_runtime::Runtime,
    /// Notification registry, injected as the `notifications` database.
    pub notifications: Arc<pm_notifications::Notifications>,
    /// System status: module states and `runtime:system/status`.
    pub status: Arc<pm_status::Status>,
    /// Filter list intelligence on top of the cache database.
    pub filter_lists: Arc<pm_intel::FilterLists>,
    /// GeoIP databases; a future updater loads them.
    pub geoip: Arc<pm_geoip::GeoIp>,
    /// Global profile settings (filter rules and switches).
    pub profile_config: Arc<pm_profile::GlobalProfileConfig>,
    /// Resolver and nameserver.
    pub dns: Arc<crate::dns::Dns>,
    /// Custom filter list and its file watcher.
    pub custom_lists: Arc<pm_intel::customlists::CustomListService>,
    /// Binary updater (`index.json` in the bin dir).
    pub binary_updater: Arc<pm_updates::Updater>,
    /// Intel resource updater (`index.json` in the intel dir).
    pub intel_updater: Arc<pm_updates::Updater>,
    /// Filter lists module glue: cache loading, states and event handling.
    pub filter_lists_module: Arc<pm_intel::FilterListsModule>,
    /// Online status monitor.
    pub online_monitor: Arc<pm_netenv::OnlineMonitor>,
    /// Split tunnel interface environment backed by netenv.
    pub system_interfaces: Arc<pm_splittun::SystemInterfaceEnv>,
    /// Network change monitor.
    pub network_monitor: Arc<pm_netenv::NetworkChangeMonitor>,
    /// Optional Apprise notifications.
    pub apprise: Arc<crate::apprise::Apprise>,
    /// Estimated device locations.
    pub device_locations: Arc<crate::location::CoreDeviceLocations>,
    /// Firewall environment and packet pipeline.
    pub firewall: Arc<crate::firewall::Firewall>,
    /// systemd-resolved DNS monitor (Linux varlink event listener).
    pub dns_monitor: Mutex<Option<pm_dnsmonitor::RunningDnsMonitor>>,
    /// Compatibility module: self-check, conflict notifications and hooks.
    pub compat: Arc<pm_compat::Compat>,
    /// Pause/resume control module.
    pub control: Arc<pm_control::Control<crate::control::CoreControlEnv>>,
    /// YAML-driven broadcast notifications module.
    pub broadcasts: Arc<pm_broadcasts::Broadcasts>,
    /// Interoperability with third-party VPN clients (IVPN).
    pub interop: Arc<pm_interop::Interop>,
    /// Core-side environment of the interoperability module.
    pub interop_env: Arc<crate::interop::CoreInteropEnv>,
    /// Cancelled when the service should stop, both for a graceful shutdown
    /// and for a restart (updater or API).
    pub stop_token: CancellationToken,
    /// Set only when the stop was requested by a restart (API or updater), so
    /// `main` can exit with [`crate::cli::RESTART_EXIT_CODE`] instead of 0.
    restart_requested: Arc<std::sync::atomic::AtomicBool>,
    /// Split tunnel proxies (port 719).
    pub split_proxies: Arc<pm_splittun::Proxies>,
    /// Pending split tunnel requests.
    pub split_queue: Arc<pm_splittun::RequestQueue>,
    /// VPN / Xray tunnel proxies (port 717).
    pub tunnel_proxies: Arc<pm_splittun::Proxies>,
    /// Pending VPN / Xray tunnel requests.
    pub tunnel_queue: Arc<pm_splittun::RequestQueue>,
    /// Profile and settings export/import module.
    pub sync: Arc<pm_sync::Sync>,
    /// Metrics registry module, including persistence and the /metrics API.
    pub metrics: Arc<pm_metrics::Metrics>,
    /// Xray subscriptions, node discovery and child process lifecycle.
    pub xray: Arc<pm_xray::Xray>,
    /// Zapret v2 / Flowseal DPI bypass service.
    pub zapret: Arc<pm_zapret::Zapret>,
    /// Windows OS integration (ETW); a no-op off Windows.
    pub os_integration: Mutex<crate::win_integration::OsIntegration>,
    /// Subscribed in `new` so changes before `run` are not missed.
    profile_changes: Mutex<Option<tokio::sync::broadcast::Receiver<()>>>,
    listener: Mutex<Option<TcpListener>>,
    port_controller: Arc<crate::ui::ApiPortController>,
    unix_socket_path: Option<PathBuf>,
    local_addr: std::net::SocketAddr,
    data_dir: PathBuf,
    bin_dir: PathBuf,
}

impl Service {
    /// Starts the core: prepares directories, databases, configuration and the
    /// API listener.
    pub async fn start(options: &Options) -> anyhow::Result<Service> {
        let data_dir = options.data_dir.clone();
        let databases_dir = data_dir.join("databases");
        pm_database::ensure_directory(&databases_dir)?;
        pm_database::ensure_directory(&options.log_dir)?;
        #[cfg(windows)]
        {
            let xray_dir = data_dir.join("xray");
            if let Err(error) = pm_database::ensure_directory(&xray_dir) {
                tracing::warn!(%error, path = %xray_dir.display(), "xray: failed to create xray data directory");
            }
            let zapret_dir = data_dir.join("zapret");
            if let Err(error) = pm_database::ensure_directory(&zapret_dir) {
                tracing::warn!(%error, path = %zapret_dir.display(), "zapret: failed to create zapret data directory");
            }
            for (dir, admin_only) in [
                (&data_dir, false),
                (&databases_dir, true),
                (&options.log_dir, true),
                (&xray_dir, true),
                (&zapret_dir, true),
            ] {
                if let Err(error) = pm_winplatform::acl::lock_directory(dir, admin_only) {
                    tracing::warn!(%error, path = %dir.display(), "acl: failed to lock Windows directory permissions");
                }
            }
        }

        // Databases: the same two the Go core registers.
        let databases = Arc::new(Databases::new(&databases_dir)?);
        for (name, description) in [
            ("core", "Holds core data, such as settings and profiles"),
            ("cache", "Cached data, such as Intelligence and DNS Records"),
        ] {
            databases.register(DatabaseInfo {
                name: name.to_string(),
                description: description.to_string(),
                storage_type: "sqlite".to_string(),
                shadow_delete: false,
            })?;
            databases.controller(name)?;
        }

        // Data migrations, like Go `service/profile` runs at startup.
        let migration_db = pm_migration::internal_interface(&databases);
        if let Err(error) = pm_profile::migrations::migrate(&migration_db) {
            tracing::warn!(%error, "profile: migrations failed");
        }

        // Runtime values: modules expose computed records through `runtime`.
        let mut runtime = pm_runtime::Runtime::new();
        runtime.start(&databases)?;

        // Notifications: an injected database backed by the registry.
        let notifications = Arc::new(pm_notifications::Notifications::new());
        databases.register_injected("notifications", "Notifications")?;
        let notifications_controller = databases.inject(
            "notifications",
            Box::new(pm_notifications::NotificationsStorage::new(Arc::clone(
                &notifications,
            ))),
        )?;
        notifications.set_db_controller(notifications_controller);

        // System status publishes itself through the runtime registry.
        let status = Arc::new(pm_status::Status::new(
            pm_netenv::shared(),
            Arc::clone(&notifications),
        ));
        status.register(runtime.registry())?;

        // GeoIP databases start empty; the updater will load them.
        let geoip = Arc::new(pm_geoip::GeoIp::new());

        // Filter lists live in the cache database.
        let filter_lists = Arc::new(pm_intel::FilterLists::new(pm_intel::cache_interface(
            &databases,
        )));

        // One token stops the service for both a graceful shutdown and a
        // restart. A separate flag records *why* it stopped: a restart must
        // exit with the supervisor's restart code (23) so that the service
        // manager actually starts the new binary. Without it, `run()` returns
        // Ok and main exits 0, which `Restart=on-failure` never acts on.
        let stop_token = CancellationToken::new();
        let restart_requested = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let updater_stop = stop_token.clone();
        let updater_restart_requested = Arc::clone(&restart_requested);
        let service_stop_token = stop_token.clone();

        // Binary updater: checks GitHub releases (or the release channel), downloads and applies on
        // user action only, needs a restart.
        #[allow(unused_mut)] // mutated only in the Linux SELinux block below
        let mut binary_config = pm_updates::UpdaterConfig {
            name: pm_updates::DEFAULT_BINARY_INDEX_NAME.to_string(),
            directory: options.bin_dir.to_string_lossy().into_owned(),
            download_directory: data_dir
                .join("download_binaries")
                .to_string_lossy()
                .into_owned(),
            purge_directory: data_dir
                .join("upgrade_obsolete_binaries")
                .to_string_lossy()
                .into_owned(),
            ignore: vec![
                "xray-rust".to_string(),
                "xray-rust.exe".to_string(),
                "xray".to_string(),
                "xray.exe".to_string(),
                "byedpi".to_string(),
                "zapret2".to_string(),
                "zapret-flowseal".to_string(),
                "rust-ui".to_string(),
                "pilot-web".to_string(),
                "qt".to_string(),
                "portmaster-qt".to_string(),
                "portmaster-qt.exe".to_string(),
                "portmaster-core-rs".to_string(),
                "portmaster-core-rs.exe".to_string(),
                "portmaster-core-go".to_string(),
                "portmaster-core-go.exe".to_string(),
            ],
            index_urls: pm_updates::binary_update_url_list("stable"),
            index_file: "index.json".to_string(),
            verify: Some(pm_jess::binary_trust_store()),
            auto_check: true,
            auto_download: false,
            auto_apply: false,
            needs_restart: true,
            notify: true,
            github_repo: Some("VLOD-ZDOV/portmaster-rust".to_string()),
            ..pm_updates::UpdaterConfig::default()
        };
        #[cfg(target_os = "linux")]
        if let Ok(exe) = std::env::current_exe() {
            let exe = exe.to_string_lossy().into_owned();
            // Restore the SELinux context of the new core binary, like Go.
            binary_config.post_upgrade_commands.push(pm_updates::UpdateCommandConfig {
                command: "restorecon".to_string(),
                args: vec![exe.clone()],
                trigger_artifact_fname: exe,
                fail_on_error: false,
            });
        }
        let binary_updater = Arc::new(
            pm_updates::Updater::new(
                binary_config,
                Arc::new(pm_updates::HttpsClient::new()),
                PORTMASTER_VERSION,
                Some(Arc::clone(&notifications)),
                Some(Arc::new(move || {
                    updater_restart_requested.store(true, Ordering::SeqCst);
                    updater_stop.cancel();
                })),
            )
            .map_err(|error| anyhow::anyhow!("create binary updater: {error}"))?,
        );

        // Intel resource updater and the filter lists module.
        let intel_updater = Arc::new(
            pm_updates::Updater::new(
                pm_updates::UpdaterConfig {
                    name: "Portmaster Intel".to_string(),
                    directory: data_dir.join("intel").to_string_lossy().into_owned(),
                    download_directory: data_dir
                        .join("download_intel")
                        .to_string_lossy()
                        .into_owned(),
                    purge_directory: data_dir
                        .join("upgrade_obsolete_intel")
                        .to_string_lossy()
                        .into_owned(),
                    index_urls: vec!["https://updates.safing.io/intel.v3.json".to_string()],
                    index_file: "index.json".to_string(),
                    verify: Some(pm_jess::intel_trust_store()),
                    auto_check: true,
                    auto_download: true,
                    auto_apply: true,
                    needs_restart: false,
                    notify: false,
                    ..pm_updates::UpdaterConfig::default()
                },
                Arc::new(pm_updates::HttpsClient::new()),
                env!("CARGO_PKG_VERSION"),
                None,
                None,
            )
            .map_err(|error| anyhow::anyhow!("create intel updater: {error}"))?,
        );
        load_geoip_databases(&intel_updater, &geoip);
        let filter_lists_module = Arc::new(pm_intel::FilterListsModule::new(
            Arc::clone(&filter_lists),
            Arc::new(pm_mgr::StateMgr::new("FilterLists")),
        ));
        if let Err(error) = filter_lists_module.start() {
            tracing::warn!(%error, "intel/filterlists: module start failed");
        }


        // Network environment notifications (offline/limited/captive portal).
        pm_netenv::shared().set_notification_sink(Arc::new(
            crate::netenv_sink::NetEnvNotificationSink::new(Arc::clone(&notifications)),
        ));

        // Online status monitor: addresses, portal probe and (later) the DNS
        // check. The first check runs when the service starts serving.
        let online_monitor = Arc::new(pm_netenv::OnlineMonitor::new(
            pm_netenv::shared(),
            Arc::clone(&pm_netenv::network().addresses),
            Arc::new(pm_netenv::SystemPortalProbe::new()),
            None,
        ));

        // Device location estimation from addresses, GeoIP, traceroute and
        // the local time zone.
        let device_locations = Arc::new(
            crate::location::CoreLocationEnvironment::new(
                Arc::clone(&pm_netenv::network().addresses),
                Arc::clone(&geoip),
                pm_netenv::network_changed_flag(),
            )
            .into_service(),
        );

        // Network change monitor: checksum of the interfaces; a change
        // triggers an online status investigation.
        let online_monitor_for_changes = Arc::clone(&online_monitor);
        let network_monitor = Arc::new(pm_netenv::NetworkChangeMonitor::new(
            Arc::new(pm_netenv::SystemInterfaces),
            pm_netenv::shared(),
            Some(Arc::new(move || online_monitor_for_changes.trigger())),
        ));

        // Split tunnel interface lookups use the netenv caches.
        let system_interfaces = Arc::new(pm_splittun::SystemInterfaceEnv::new(
            Arc::clone(&pm_netenv::network().interfaces),
            Arc::clone(&pm_netenv::network().addresses),
        ));

        // Configuration.
        let config = Config::new();
        register_options(&config, options)?;
        pm_metrics::config::register_options_with(
            &config,
            &pm_metrics::config::MetricsCliDefaults {
                instance: options.metrics_instance.clone(),
                comment: options.metrics_comment.clone(),
                push: options.push_metrics.clone(),
            },
        )?;
        pm_xray::register_options(&config)?;
        pm_zapret::register_options(&config)?;
        crate::features_api::register_options(&config)?;
        pm_profile::options::register_options(&config)?;
        pm_firewall::register_options(&config)?;
        pm_splittun::register_options(&config)?;
        pm_intel::customlists::register_options(&config)?;
        crate::dns::register_options(&config, &options.nameserver_address)?;
        config.register_database(&databases)?;
        let config_file = data_dir.join("config.json");
        match config.start(&config_file) {
            Ok(outcome) => {
                for error in &outcome.validation_errors {
                    tracing::warn!(error = %error, "config: validation error");
                }
            }
            Err(pm_config::Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        // Interoperability with third-party VPN clients. The shared flag lets
        // the interop module register its external verdict handler lazily,
        // like the Go owner's `EnsureVerdictHandlerRegistered`.
        let verdict_enabled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let interop_env = Arc::new(crate::interop::CoreInteropEnv::new(
            Arc::clone(&config),
            &databases,
            Arc::clone(&notifications),
            Arc::clone(&device_locations),
            Arc::clone(&verdict_enabled),
            env!("CARGO_PKG_VERSION").to_string(),
        )?);
        let interop: Arc<pm_interop::Interop> = Arc::new(pm_interop::Interop::new(
            interop_env.clone() as Arc<dyn pm_interop::InteropEnv>,
            Arc::new(pm_interop::TcpIvpnClientFactory::system()),
        ));

        // Optional Apprise notifications.
        let apprise = crate::apprise::from_config(&config);

        // Apply the update settings from the config.
        let release_channel = config.get_as_string(CFG_RELEASE_CHANNEL, "stable")();
        let auto_software = config.get_as_bool(CFG_AUTOMATIC_UPDATES, true)();
        let auto_intel = config.get_as_bool(CFG_AUTOMATIC_INTEL_UPDATES, true)();
        binary_updater.set_github_repo(config.get_as_string(CFG_GITHUB_RELEASE_REPO, "VLOD-ZDOV/portmaster-rust")());
        binary_updater.configure(
            auto_software,
            pm_updates::binary_update_url_list(&release_channel),
        );
        intel_updater.configure(auto_intel, pm_updates::intel_update_urls());

        let profile_changes = config.subscribe_changes();
        let profile_config = Arc::new(pm_profile::GlobalProfileConfig::new(&config));
        let fl_for_resolver = Arc::clone(&filter_lists);
        profile_config.set_list_resolver(Box::new(move |ids| {
            match pm_intel::resolve_list_ids(fl_for_resolver.cache(), ids) {
                Ok(Some(resolved)) => Ok(resolved),
                Ok(None) => Ok(ids.to_vec()),
                Err(error) => Err(error.to_string()),
            }
        }));
        if let Err(error) = profile_config.refresh() {
            tracing::warn!(%error, "profile: some global settings are invalid");
        }

        // The config file is stronger than the command line flags.
        let listen_address = config.get_as_string(CFG_LISTEN_ADDRESS, &options.api_address)();
        let dev_mode = config.get_as_bool(CFG_DEV_MODE, options.dev_mode)();
        let api_keys = config.get_as_string_array(CFG_API_KEYS, &[])();

        let api = Api::new(&listen_address);
        api.set_dev_mode(dev_mode);
        api.set_databases(Arc::clone(&databases));
        api.register_config_endpoints(Arc::clone(&config));
        api.update_api_keys(&api_keys);
        api.set_ui_archives(Arc::new(UiArchives::new(&options.bin_dir)));
        pm_api::ui::register_ui_endpoints(&api)
            .map_err(|error| anyhow::anyhow!("register ui api: {error}"))?;

        // Metrics: namespace, config, API and persistent counter state.
        let metrics = pm_metrics::Metrics::new(&config);
        metrics
            .set_namespace(pm_metrics::NAMESPACE)
            .map_err(|error| anyhow::anyhow!("set metrics namespace: {error}"))?;
        metrics
            .register_api(&api)
            .map_err(|error| anyhow::anyhow!("register metrics api: {error}"))?;
        metrics
            .start(&databases)
            .map_err(|error| anyhow::anyhow!("start metrics: {error}"))?;

        // The remaining core endpoints: shutdown and directory map.
        let shutdown_token = service_stop_token.clone();
        api.register_endpoint(
            pm_api::Endpoint::new("core/shutdown", "Shut Down Portmaster", "Shut down the Portmaster Core Service and all UI components.")
                .with_write(pm_api::PERMIT_ADMIN)
                .with_action(move |_| {
                    shutdown_token.cancel();
                    Ok("shutdown initiated".to_string())
                }),
        )
        .map_err(|error| anyhow::anyhow!("register shutdown api: {error}"))?;

        let bin_dir = options.bin_dir.to_string_lossy().into_owned();
        let data_dir_str = data_dir.to_string_lossy().into_owned();
        let log_dir = options.log_dir.to_string_lossy().into_owned();
        api.register_endpoint(
            pm_api::Endpoint::new("core/paths", "Get Directories", "Returns the directories used by Portmaster: binaries (bin), variable data (data) and log files (logs).")
                .with_read(pm_api::PERMIT_USER)
                .with_struct(move |_| Ok(json!({
                    "bin": bin_dir,
                    "data": data_dir_str,
                    "logs": log_dir,
                }))),
        )
        .map_err(|error| anyhow::anyhow!("register paths api: {error}"))?;

        // Restart endpoint: stop gracefully, but remember that this was a
        // restart so main exits with the supervisor's restart exit code.
        let api_restart = service_stop_token.clone();
        let api_restart_requested = Arc::clone(&restart_requested);
        api.register_endpoint(
            pm_api::Endpoint::new("core/restart", "Restart Portmaster", "Restart the Portmaster Core Service.")
                .with_write(pm_api::PERMIT_ADMIN)
                .with_action(move |_| {
                    api_restart_requested.store(true, Ordering::SeqCst);
                    api_restart.cancel();
                    Ok("restart initiated".to_string())
                }),
        )
        .map_err(|error| anyhow::anyhow!("register restart api: {error}"))?;

        // The country table is static, the endpoint is always available.
        pm_geoip::register_api(&api)
            .map_err(|error| anyhow::anyhow!("register geoip api: {error}"))?;

        // Custom filter list: option, endpoint and background reloader.
        let custom_lists = Arc::new(pm_intel::customlists::CustomListService::with_reporting(
            Some(Arc::clone(&notifications)),
            Some(Arc::new(pm_mgr::StateMgr::new("CustomList"))),
        ));
        custom_lists.set_file_path(
            &config.get_as_string(
                pm_intel::customlists::CFG_OPTION_CUSTOM_LIST_FILE_KEY,
                "",
            )(),
        );
        pm_intel::customlists::register_api(&api, Arc::clone(&custom_lists))
            .map_err(|error| anyhow::anyhow!("register customlists api: {error}"))?;

        // Register optional administrator lock (off unless a password is set).
        crate::admin_lock::AdminLock::load(&data_dir)
            .install(&api)
            .map_err(|error| anyhow::anyhow!("install admin lock: {error}"))?;

        let xray_for_updates: Arc<std::sync::OnceLock<Arc<pm_xray::Xray>>> =
            Arc::new(std::sync::OnceLock::new());
        let profiles_for_updates: Arc<std::sync::OnceLock<Arc<crate::firewall::CoreProfiles>>> =
            Arc::new(std::sync::OnceLock::new());

        register_update_endpoints(
            &api,
            Arc::clone(&binary_updater),
            Arc::clone(&intel_updater),
            Arc::clone(&filter_lists),
            Arc::clone(&filter_lists_module),
            Arc::clone(&geoip),
            api.ui_archives(),
            Arc::clone(&xray_for_updates),
            Arc::clone(&profile_config),
            Arc::clone(&profiles_for_updates),
        )?;

        let parsed_addr: std::net::SocketAddr = listen_address
            .parse()
            .map_err(|error| anyhow::anyhow!("invalid listen address {listen_address}: {error}"))?;
        let keep_api_port_open = if cfg!(unix) {
            config.get_as_bool(CFG_KEEP_API_PORT_OPEN, true)()
        } else {
            // Non-Unix builds have no Unix socket IPC; disabling TCP would cut off all UIs.
            true
        };
        let (initial_listener, local_addr) = if keep_api_port_open {
            let listener = crate::ui::bind_tcp_listener(parsed_addr).map_err(|error| {
                anyhow::anyhow!("failed to bind api socket on {listen_address}: {error}")
            })?;
            let bound = listener.local_addr()?;
            tracing::info!(address = %bound, "api: listening");
            (Some(listener), bound)
        } else {
            let resolved_addr = if parsed_addr.port() == 0 {
                let probe = crate::ui::bind_tcp_listener(parsed_addr).map_err(|error| {
                    anyhow::anyhow!("failed to reserve ephemeral api address {listen_address}: {error}")
                })?;
                probe.local_addr()?
            } else {
                parsed_addr
            };
            tracing::info!(
                address = %resolved_addr,
                "api: TCP port kept closed at startup (core/keepApiPortOpen = false)"
            );
            (None, resolved_addr)
        };

        let port_controller = Arc::new(crate::ui::ApiPortController::new(
            local_addr,
            keep_api_port_open,
        ));
        #[cfg(unix)]
        let unix_socket_path = Some(crate::ui::default_unix_socket_path(&data_dir));
        #[cfg(not(unix))]
        let unix_socket_path: Option<PathBuf> = None;

        crate::ui_metrics::register_ui_control_api(
            &api,
            Arc::clone(&config),
            data_dir.clone(),
            options.bin_dir.clone(),
            Arc::clone(&port_controller),
            unix_socket_path.clone(),
        )
        .map_err(|error| anyhow::anyhow!("register ui control api: {error}"))?;

        // Authenticate local clients by their process; the server address is
        // the bound one, so a port of 0 works.
        let allowed_clients = options.allowed_clients.clone();
        api.set_authenticator(Arc::new(ApiAuthenticator::new(
            Arc::new(SystemLookup::new()),
            options.bin_dir.clone(),
            allowed_clients,
            local_addr,
        )));

        // A nameserver that cannot listen is reported by a notification only.
        let dns = Arc::new(
            crate::dns::Dns::start(
                &config,
                &databases,
                &notifications,
                &api,
                &options.nameserver_address,
            )
            .await?,
        );

        // Profiles from the `core` database and the IP-info store.
        let profile_store = pm_profile::ProfileStore::new(
            databases.interface(pm_database::Options {
                local: true,
                internal: true,
                ..pm_database::Options::default()
            }),
        );

        // Go service/sync: register the export/import API and start the module.
        let sync = pm_sync::Sync::new(Arc::clone(&config), &databases, databases_dir.join("icons"));
        sync.register_api(&api)
            .map_err(|error| anyhow::anyhow!("register sync api: {error}"))?;
        sync.start();
        let xray_pid = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let zapret_pids = Arc::new(std::sync::RwLock::new(std::collections::HashSet::new()));
        let zapret = pm_zapret::Zapret::new(
            &config,
            &databases,
            data_dir.clone(),
            options.bin_dir.clone(),
            Arc::clone(&zapret_pids),
        );
        let profiles = Arc::new(crate::firewall::CoreProfiles::new(
            Arc::clone(&config),
            Arc::clone(&profile_config),
            profile_store,
            Arc::clone(&xray_pid),
            Arc::clone(&zapret_pids),
        )
        .map_err(|error| anyhow::anyhow!("load local profiles: {error}"))?);
        profiles.set_notifications(Arc::clone(&notifications));

        if profiles_for_updates.set(Arc::clone(&profiles)).is_err() {
            tracing::warn!("updates: profiles handle was already initialized");
        }
        cleanup_legacy_splittun_xray_coupling(&config, &profiles);

        // Save initial global configuration profile (profiles/special/global-config)
        // so UI and clients have a reference copy of all global settings.
        let initial_global_profile = pm_profile::build_global_config_profile(&config);
        if let Err(error) = profiles.store().save(&initial_global_profile) {
            tracing::warn!(%error, "profile: failed to save initial global config profile");
        }
        let ip_info = Arc::new(pm_resolver::IpInfoStore::new(
            databases.interface(pm_resolver::ipinfo::ip_info_interface_options()),
        ));

        // Compatibility module (Go service/compat). Wired into the firewall
        // hooks, the periodic self-check worker and the debug output below.
        let warning_profiles = Arc::clone(&profiles);
        let set_app_warning: pm_compat::module::SetAppWarning = Arc::new(move |id, message| {
            let Ok(mut profile) = warning_profiles.store().get(id) else {
                return;
            };
            let now = pm_database::now();
            if profile.warning == message && now - profile.warning_last_updated < 3600 {
                return;
            }
            profile.warning = message.to_string();
            profile.warning_last_updated = now;
            if let Err(error) = warning_profiles.store().save(&profile) {
                tracing::warn!(%error, "compat: failed to save profile warning");
            }
        });
        let compat = pm_compat::Compat::new(pm_compat::CompatDeps {
            notifications: Arc::clone(&notifications),
            probe: Arc::new(pm_compat::RealProbe::new()),
            states: Arc::new(pm_mgr::StateMgr::new("Compat")),
            net_changed: pm_netenv::network_changed_flag(),
            dns_query_interception: config.get_as_bool("filter/dnsQueryInterception", true)(),
            nameserver_listen_ip: "127.0.0.1".to_string(),
            resolver_disabled: dns.resolver().is_disabled(),
            set_app_warning: Some(set_app_warning),
        });

        // Go service/firewall/interception/dnsmonitor: watch systemd-resolved
        // query results and attribute the reported domains to IPs in the
        // resolver cache. The source and sink are injected so the module is
        // testable without systemd or root; the production source connects to
        // the varlink socket and only runs where it exists.
        #[cfg(target_os = "linux")]
        let dns_monitor = if std::path::Path::new(pm_dnsmonitor::DEFAULT_SYSTEMD_SOCKET).exists() {
            let dns_monitor_ip_info = Arc::clone(&ip_info);
            let dns_monitor_self_check = Arc::clone(&compat);
            Some(
                pm_dnsmonitor::DnsMonitor::new(
                    Box::new(pm_dnsmonitor::SystemdVarlinkSource::new()),
                    Arc::new(pm_dnsmonitor::IpInfoStoreSink::new(dns_monitor_ip_info)),
                    Arc::new(move |subdomain: &str| {
                        dns_monitor_self_check.submit_dns_check_domain(subdomain)
                    }),
                )
                .start(),
            )
        } else {
            tracing::info!("dnsmonitor: systemd resolver monitor socket is not present");
            None
        };
        #[cfg(not(target_os = "linux"))]
        let dns_monitor = None;

        // Split tunnel (port 719) and VPN/Xray tunnel (port 717) queues and proxies.
        let split_queue = Arc::new(pm_splittun::RequestQueue::new());
        let split_proxies = Arc::new(pm_splittun::Proxies::new());
        let split_env = Arc::new(pm_splittun::SplitTunnelEnvAdapter::new(
            std::process::id() as i32,
            Arc::clone(&split_queue),
            Arc::clone(&split_proxies),
            Arc::clone(&system_interfaces) as Arc<dyn pm_splittun::InterfaceEnv>,
            Arc::clone(&profiles) as Arc<dyn pm_splittun::SplitTunnelProfiles>,
        ));

        let tunnel_queue = Arc::new(pm_splittun::RequestQueue::new());
        let tunnel_proxies = Arc::new(pm_splittun::Proxies::new());
        let tunnel_adapter = Arc::new(pm_splittun::SplitTunnelEnvAdapter::new(
            std::process::id() as i32,
            Arc::clone(&tunnel_queue),
            Arc::clone(&tunnel_proxies),
            Arc::clone(&system_interfaces) as Arc<dyn pm_splittun::InterfaceEnv>,
            Arc::clone(&profiles) as Arc<dyn pm_splittun::SplitTunnelProfiles>,
        ));

        let dns_ip_info = Arc::clone(&ip_info);
        let xray_node_ports = Arc::new(std::sync::RwLock::new(std::collections::HashMap::new()));
        let firewall = Arc::new(crate::firewall::Firewall::new(
            crate::firewall::FirewallDeps {
                config: Arc::clone(&config),
                databases: Arc::clone(&databases),
                runtime: &runtime,
                data_dir: data_dir.clone(),
                bin_dir: options.bin_dir.clone(),
                local_addr,
                custom_lists: Arc::clone(&custom_lists),
                filter_lists: Arc::clone(&filter_lists),
                geoip: Arc::clone(&geoip),
                resolver: Arc::new(dns.resolver().clone()),
                profiles,
                split_tunnel: split_env,
                tunnel_adapter,
                ip_info,
                compat: Arc::clone(&compat),
                interop: Arc::clone(&interop),
                verdict_enabled: Arc::clone(&verdict_enabled),
                notifications: Arc::clone(&notifications),
                packet_metrics_file: options.packet_metrics_file.clone(),
                xray_node_ports: Arc::clone(&xray_node_ports),
                zapret: Arc::clone(&zapret),
            },
        )?);



        // DNS firewall filtering and rogue-DNS detection, wired after the
        // firewall owns the shared pieces.
        if let Err(error) = dns.set_firewall_dns_hook_with_analytics(
            Arc::clone(&firewall.env) as Arc<dyn pm_firewall::packet::PacketEnv>,
            Arc::clone(&firewall.profiles) as Arc<dyn pm_firewall::packet::LayeredProfileLookup>,
            dns_ip_info,
            Some(Arc::clone(&firewall.network)),
            Some(Arc::clone(&firewall.analytics)),
        ) {
            tracing::warn!(%error, "dns: firewall DNS hook was already set");
        }

        // Network attempt, interception funnel, and eBPF kernel analytics endpoints.
        {
            let fw_read = Arc::clone(&firewall);
            api.register_endpoint(
                pm_api::Endpoint::new(
                    "analytics/network",
                    "Network Attempt & Kernel Interception Analytics",
                    "Returns attempted vs actual network traffic, interception stage funnel, retry-storm/beacon alerts, and eBPF pre-handshake kernel telemetry.",
                )
                .with_read(pm_api::PERMIT_USER)
                .with_struct(move |request| {
                    let profile = request.query_param("profile");
                    let now = pm_database::now();
                    let snap = fw_read.analytics.snapshot(now, profile);
                    serde_json::to_value(snap).map_err(pm_api::ApiError::Json)
                }),
            )
            .map_err(|error| anyhow::anyhow!("register analytics/network api: {error}"))?;

            let fw_reset = Arc::clone(&firewall);
            api.register_endpoint(
                pm_api::Endpoint::new(
                    "analytics/reset",
                    "Reset Network Analytics",
                    "Clears in-memory attempt analytics and eBPF kernel counters.",
                )
                .with_write(pm_api::PERMIT_ADMIN)
                .with_write_method("POST")
                .with_struct(move |_| {
                    fw_reset.reset_analytics();
                    Ok(serde_json::json!({ "ok": true }))
                }),
            )
            .map_err(|error| anyhow::anyhow!("register analytics/reset api: {error}"))?;

            let fw_ebpf = Arc::clone(&firewall);
            api.register_endpoint(
                pm_api::Endpoint::new(
                    "analytics/ebpf",
                    "Toggle eBPF Pre-Handshake Interception",
                    "Enables or disables Linux cgroup v2 eBPF pre-handshake connect/sendmsg enforcement at runtime.",
                )
                .with_write(pm_api::PERMIT_ADMIN)
                .with_write_method("POST")
                .with_struct(move |request| {
                    let payload: serde_json::Value = request.body_json()?;
                    let enabled = payload
                        .get("enabled")
                        .and_then(|v| v.as_bool())
                        .ok_or_else(|| {
                            pm_api::ApiError::Message("expected boolean 'enabled'".into())
                                .with_status(400)
                        })?;
                    fw_ebpf
                        .set_ebpf_enabled(enabled)
                        .map_err(|e| pm_api::ApiError::Message(e).with_status(500))?;
                    let snap = fw_ebpf.analytics.snapshot(pm_database::now(), None);
                    serde_json::to_value(snap.ebpf).map_err(pm_api::ApiError::Json)
                }),
            )
            .map_err(|error| anyhow::anyhow!("register analytics/ebpf api: {error}"))?;
        }
        let matcher_handler = Arc::clone(&firewall);
        dns.set_matcher_sink(Arc::new(move |matcher| {
            matcher_handler
                .handler
                .set_nameserver_ip_matcher(Box::new(move |ip| matcher.matches_ip(ip)));
        }));
        if let Some(matcher) = dns.nameserver_ip_matcher() {
            firewall
                .handler
                .set_nameserver_ip_matcher(Box::new(move |ip| matcher.matches_ip(ip)));
        }
        if let Err(error) = online_monitor.set_dns_check(dns.resolver().dns_check()) {
            tracing::warn!(%error, "netenv: online monitor dns check was already set");
        }

        // Go service/control: pause/resume with automatic resume.
        let control = Arc::new(pm_control::Control::new(
            crate::control::CoreControlEnv::new(
                Arc::clone(&config),
                Arc::clone(&firewall),
                service_stop_token.clone(),
            ),
            Arc::new(crate::control::CoreNotificationSink(Arc::clone(&notifications)))
                as Arc<dyn pm_control::NotificationSink>,
        ));
        crate::control::register_api(&api, Arc::clone(&control))
            .map_err(|error| anyhow::anyhow!("register control api: {error}"))?;

        // Broadcast notifications: the YAML source comes from the intel
        // updater and `run()` starts the 10-minute notifier worker.
        let broadcasts_env = Arc::new(crate::broadcasts::CoreBroadcastEnvironment::new(
            Arc::clone(&config),
            Arc::clone(&binary_updater),
            Arc::clone(&intel_updater),
            Arc::clone(&device_locations),
        ));
        let broadcasts = Arc::new(pm_broadcasts::Broadcasts::new(
            databases.interface(pm_database::Options {
                local: true,
                internal: true,
                ..pm_database::Options::default()
            }),
            Arc::clone(&notifications),
            broadcasts_env,
            Arc::new(crate::broadcasts::IntelBroadcastFileSource::new(Arc::clone(
                &intel_updater,
            ))),
            Arc::new(crate::broadcasts::CoreBroadcastAttachment),
        ));
        broadcasts
            .register_api(&api)
            .map_err(|error| anyhow::anyhow!("register broadcasts api: {error}"))?;
        if let Err(error) = broadcasts.ensure_install_info() {
            tracing::warn!(%error, "broadcasts: failed to ensure install info");
        }

        // Compatibility self-check endpoint (Go compat/self-check).
        let compat_api = Arc::clone(&compat);
        api.register_endpoint(
            pm_api::Endpoint::new(
                "compat/self-check",
                "Run Integration Self-Check",
                "Runs a couple integration self-checks in order to see if the system integration works.",
            )
            .with_read(pm_api::PERMIT_USER)
            .with_action(move |_| match compat_api.run_selfcheck() {
                Ok(()) => Ok("self-check successful".to_string()),
                Err(error) => Err(pm_api::ApiError::Message(error.message)),
            }),
        )
        .map_err(|error| anyhow::anyhow!("register compat api: {error}"))?;

        // Netquery API on top of the live connection database.
        let retention_profiles = Arc::clone(&firewall.profiles);
        let retention_config = Arc::clone(&config);
        let retention = Arc::new(move |profile: &str| {
            if let Some(id) = profile.strip_prefix("local/") {
                if let Some(layered) = retention_profiles.layered_for_id(id) {
                    return layered.keep_history();
                }
            }
            retention_config.get_as_int("history/keep", 30)()
        });
        crate::account_api::register_api(&api)
            .map_err(|error| anyhow::anyhow!("register account api: {error}"))?;

        crate::core_api::register_api(
            Arc::clone(&api),
            Arc::clone(&config),
            Arc::clone(&notifications),
            Arc::clone(&firewall),
            &options.data_dir,
        )
        .map_err(|error| anyhow::anyhow!("register core api: {error}"))?;

        // Interoperability ping endpoint and IVPN client connection. Starting
        // waits for the first (fast, file-based) detection attempt, like Go.
        interop
            .register_api(&api)
            .map_err(|error| anyhow::anyhow!("register interop api: {error}"))?;
        interop.start().await;

        pm_netquery::api::register_api(
            &api,
            Arc::clone(&firewall.netquery_db),
            pm_netquery::api::ApiOptions::new(Arc::new(move || dev_mode), retention),
        )
        .map_err(|error| anyhow::anyhow!("register netquery api: {error}"))?;

        // Xray: subscriptions, node discovery and the child process.
        // In strictly ordered startup: databases -> config -> notifications -> status -> dns -> api -> firewall -> xray.
        let xray = pm_xray::Xray::new_with_pid_and_ports(
            &config,
            &databases,
            Arc::clone(&geoip),
            data_dir.clone(),
            options.bin_dir.clone(),
            xray_pid,
            xray_node_ports,
        );
        xray.register_api(&api)
            .map_err(|error| anyhow::anyhow!("register xray api: {error}"))?;
        if let Err(error) = xray.set_app_node_ids(firewall.profiles.collect_xray_node_ids()) {
            tracing::warn!(%error, "xray: failed to apply initial per-app node overrides");
        }
        xray.start();
        if xray_for_updates.set(Arc::clone(&xray)).is_err() {
            tracing::warn!("updates: xray handle was already initialized");
        }
        crate::account_api::register_spn_and_user_profile(&runtime, &databases, Arc::clone(&xray));

        zapret
            .register_api(&api)
            .map_err(|error| anyhow::anyhow!("register zapret api: {error}"))?;
        crate::features_api::register_api(
            &api,
            crate::features_api::FeaturesApiDeps {
                databases: Arc::clone(&databases),
                config: Arc::clone(&config),
                geoip: Arc::clone(&geoip),
                xray: Arc::clone(&xray),
                zapret: Arc::clone(&zapret),
                notifications: Arc::clone(&notifications),
                profiles: Arc::clone(&firewall.profiles),
                firewall: Arc::clone(&firewall),
            },
        )
        .map_err(|error| anyhow::anyhow!("register features api: {error}"))?;
        let fw_for_zapret = Arc::clone(&firewall);
        let cfg_for_zapret = Arc::clone(&config);
        let zapret_for_cb = Arc::clone(&zapret);
        let split_proxies_for_zapret = Arc::clone(&split_proxies);
        let split_queue_for_zapret = Arc::clone(&split_queue);
        let ifaces_for_zapret = Arc::clone(&system_interfaces);
        let rt_for_zapret = tokio::runtime::Handle::try_current().ok();
        zapret.set_on_routing_changed(Arc::new(move || {
            let split_wanted = cfg_for_zapret.get_as_bool("splittun/enable", false)()
                || zapret_for_cb.needs_local_proxy();
            // Ensure port 719 listener is ready BEFORE flushing flows so ByeDPI routing activates immediately.
            if split_wanted && !split_proxies_for_zapret.is_ready() {
                if let Some(rt_handle) = rt_for_zapret.clone() {
                    let proxies = Arc::clone(&split_proxies_for_zapret);
                    let queue = Arc::clone(&split_queue_for_zapret);
                    let ifaces = Arc::clone(&ifaces_for_zapret);
                    let res = std::thread::spawn(move || {
                        rt_handle.block_on(async move {
                            proxies.start(queue, ifaces.as_ref()).await
                        })
                    })
                    .join();
                    match res {
                        Ok(Ok(())) => {}
                        Ok(Err(err)) => {
                            tracing::error!(%err, "splittun: failed to start proxies on port 719 for ByeDPI");
                        }
                        Err(_) => {
                            tracing::error!("splittun: starter thread panicked while starting port 719 for ByeDPI");
                        }
                    }
                }
            }
            fw_for_zapret.reset_zapret_flows();
            if !split_wanted && split_proxies_for_zapret.is_ready() {
                split_proxies_for_zapret.stop();
            }
        }));
        #[cfg(windows)]
        {
            let fw_running = Arc::clone(&firewall);
            let fw_stop = Arc::clone(&firewall);
            let fw_start = Arc::clone(&firewall);
            let rt_start = tokio::runtime::Handle::try_current().ok();
            zapret.set_windows_firewall_hooks(
                Arc::new(move || fw_running.is_running()),
                Arc::new(move || fw_stop.stop_sync()),
                Arc::new(move || {
                    let _guard = rt_start.as_ref().map(|handle| handle.enter());
                    fw_start.start().map_err(|error| error.to_string())
                }),
            );
        }
        zapret.sync_app_overrides(firewall.profiles.collect_zapret_overrides());

        // Watch for external changes to `spn/enable` / `xray/*` (e.g. from UI, CLI, or tray)
        let xray_watcher = Arc::clone(&xray);
        let config_watcher = Arc::clone(&config);
        let control_watcher = Arc::clone(&control);
        let notifications_watcher = Arc::clone(&notifications);
        let mut rx = config.subscribe_changes();
        let stop_watcher = service_stop_token.clone();
        tokio::spawn(async move {
            let mut last_state = xray_watcher.is_connected() && xray_watcher.is_enabled();
            let mut last_rules = xray_watcher.routing_rules();
            let mut recovery_failures = 0u32;
            let mut stable_since: Option<std::time::Instant> = if xray_watcher.is_connected() {
                Some(std::time::Instant::now())
            } else {
                None
            };
            let mut health = tokio::time::interval(Duration::from_secs(5));
            health.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    _ = stop_watcher.cancelled() => break,
                    _ = health.tick() => {
                        if stop_watcher.is_cancelled() { break; }
                        if xray_watcher.is_connected() {
                            if stable_since.is_none() {
                                stable_since = Some(std::time::Instant::now());
                            } else if stable_since
                                .is_some_and(|since| since.elapsed() >= Duration::from_secs(30))
                            {
                                // A connection that stayed up is no longer part
                                // of a crash/restart loop.
                                recovery_failures = 0;
                            }
                        } else if config_watcher.get_as_bool("xray/enable", true)()
                            && config_watcher.get_as_bool("spn/enable", false)()
                        {
                            stable_since = None;
                            recovery_failures += 1;
                            if recovery_failures > 3 {
                                tracing::warn!("Xray keeps dying; disabling spn/enable");
                                notifications_watcher.notify(pm_notifications::Notification::warning(
                                    "xray:connect-failed",
                                    "Xray VPN отключён",
                                    "Процесс Xray завершился с ошибкой. Проверьте выбранный сервер и бинарник Xray.",
                                ));
                                if let Err(error) = config_watcher.set_config_option(
                                    "spn/enable",
                                    serde_json::Value::Bool(false),
                                ) {
                                    tracing::warn!(%error, "xray: failed to clear spn/enable after repeated failures");
                                }
                                last_state = false;
                                recovery_failures = 0;
                            } else {
                                tracing::warn!(recovery_failures, "xray process is not running while spn/enable is true; reconnecting");
                                let xray_rec = Arc::clone(&xray_watcher);
                                let rec_res = match tokio::task::spawn_blocking(move || {
                                    xray_rec.connect_last_for_recovery()
                                })
                                .await
                                {
                                    Ok(res) => res,
                                    Err(err) => Err(pm_xray::Error::Process(format!(
                                        "xray recovery task failed: {err}"
                                    ))),
                                };
                                match rec_res {
                                    Ok(status) if status.connected => {
                                        stable_since = Some(std::time::Instant::now());
                                        last_state = true;
                                        last_rules = xray_watcher.routing_rules();
                                    }
                                    Ok(status) => {
                                        tracing::warn!(?status.state, "Xray recovery returned without a live process");
                                        last_state = false;
                                    }
                                    Err(err) => {
                                        tracing::warn!(%err, "failed to recover Xray");
                                        last_state = false;
                                    }
                                }
                            }
                        }
                    }
                    event = rx.recv() => {
                        if stop_watcher.is_cancelled() { break; }
                        match event {
                            Ok(()) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                                tracing::warn!(skipped, "xray watcher lagged behind config changes; re-reading state");
                                // Fall through and apply the current config.
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }

                        let enabled = config_watcher.get_as_bool("xray/enable", true)();
                        if !enabled {
                            last_state = false;
                            control_watcher.observe_spn_enabled(false);
                            if xray_watcher.is_connected() {
                                tracing::info!("xray/enable is false, disconnecting Xray");
                                let xray_disc = Arc::clone(&xray_watcher);
                                let _ = tokio::task::spawn_blocking(move || xray_disc.disconnect())
                                    .await;
                            }
                            // Keep the VPN switch consistent: a disabled module
                            // must not leave spn/enable=true, or the firewall
                            // would reroute traffic to a non-existent proxy.
                            if config_watcher.get_as_bool("spn/enable", false)() {
                                if let Err(error) = config_watcher.set_config_option(
                                    "spn/enable",
                                    serde_json::Value::Bool(false),
                                ) {
                                    tracing::warn!(%error, "xray: failed to clear spn/enable when xray/enable is false");
                                }
                            }
                            continue;
                        }

                        let desired =
                            config_watcher.get_as_bool("spn/enable", false)();
                        control_watcher.observe_spn_enabled(desired);
                        if desired != last_state {
                            last_state = desired;
                            if desired && !xray_watcher.is_connected() {
                                tracing::info!("spn/enable is true, connecting Xray to last node");
                                let xray_conn = Arc::clone(&xray_watcher);
                                let conn_res = match tokio::task::spawn_blocking(move || {
                                    xray_conn.connect_last()
                                })
                                .await
                                {
                                    Ok(res) => res,
                                    Err(err) => Err(pm_xray::Error::Process(format!(
                                        "xray connect task failed: {err}"
                                    ))),
                                };
                                match conn_res {
                                    Ok(status) if status.connected => {
                                        recovery_failures = 0;
                                        last_rules = xray_watcher.routing_rules();
                                    }
                                    Ok(status) => {
                                        tracing::warn!(?status.state, "Xray did not stay connected");
                                        notifications_watcher.notify(pm_notifications::Notification::warning(
                                            "xray:connect-failed",
                                            "Не удалось подключить Xray VPN",
                                            "Процесс Xray не запустился. Проверьте сервер или переустановите Xray.",
                                        ));
                                        if let Err(error) = config_watcher.set_config_option(
                                            "spn/enable",
                                            serde_json::Value::Bool(false),
                                        ) {
                                            tracing::warn!(%error, "xray: failed to clear spn/enable after failed connect");
                                        }
                                    }
                                    Err(err) => {
                                        tracing::warn!(%err, "failed to connect Xray on spn/enable=true");
                                        notifications_watcher.notify(pm_notifications::Notification::warning(
                                            "xray:connect-failed",
                                            "Не удалось подключить Xray VPN",
                                            &err.to_string(),
                                        ));
                                        if let Err(error) = config_watcher.set_config_option("spn/enable", serde_json::Value::Bool(false)) {
                                            tracing::warn!(%error, "xray: failed to clear spn/enable after connect error");
                                        }
                                    }
                                }
                            } else if !desired && xray_watcher.is_connected() {
                                tracing::info!("spn/enable is false, disconnecting Xray");
                                let xray_disc = Arc::clone(&xray_watcher);
                                let _ = tokio::task::spawn_blocking(move || xray_disc.disconnect())
                                    .await;
                            }
                        }

                        // Reconnect if inbound or xray/rules changed while Xray is running.
                        if desired && xray_watcher.is_connected() {
                            let wanted = (
                                xray_watcher.configured_inbound_port(),
                                xray_watcher.configured_inbound(),
                            );
                            let wanted_rules = xray_watcher.routing_rules();
                            if xray_watcher.active_inbound() != Some(wanted)
                                || wanted_rules != last_rules
                            {
                                tracing::info!(
                                    port = wanted.0,
                                    protocol = wanted.1.as_str(),
                                    "xray settings changed; reconnecting"
                                );
                                last_rules = wanted_rules;
                                let xray_reconn = Arc::clone(&xray_watcher);
                                let reconn_res = match tokio::task::spawn_blocking(move || {
                                    xray_reconn.connect_last()
                                })
                                .await
                                {
                                    Ok(res) => res,
                                    Err(err) => Err(pm_xray::Error::Process(format!(
                                        "xray reconnect task failed: {err}"
                                    ))),
                                };
                                if let Err(err) = reconn_res {
                                    tracing::warn!(%err, "failed to reconnect Xray after config change");
                                    if let Err(error) = config_watcher.set_config_option(
                                        "spn/enable",
                                        serde_json::Value::Bool(false),
                                    ) {
                                        tracing::warn!(%error, "xray: failed to clear spn/enable after reconnect error");
                                    }
                                }
                            }
                        } else {
                            last_rules = xray_watcher.routing_rules();
                        }
                    }
                }
            }
        });

        // Readiness is published in `run()`, after interception startup has
        // been attempted, so `/api/v1/ready` is not true while part of the
        // service is still being wired up.

        Ok(Service {
            config,
            databases,
            api,
            runtime,
            notifications,
            status,
            filter_lists,
            geoip,
            profile_config,
            dns,
            custom_lists,
            binary_updater,
            intel_updater,
            filter_lists_module,
            online_monitor,
            system_interfaces,
            network_monitor,
            apprise,
            device_locations,
            firewall,
            dns_monitor: Mutex::new(dns_monitor),
            compat,
            control,
            broadcasts,
            interop,
            interop_env,
            stop_token,
            restart_requested,
            split_proxies: Arc::clone(&split_proxies),
            split_queue: Arc::clone(&split_queue),
            tunnel_proxies: Arc::clone(&tunnel_proxies),
            tunnel_queue: Arc::clone(&tunnel_queue),
            sync,
            metrics,
            xray,
            zapret,
            os_integration: Mutex::new(crate::win_integration::initialize(&options.bin_dir)),
            profile_changes: Mutex::new(Some(profile_changes)),
            local_addr,
            listener: Mutex::new(initial_listener),
            port_controller,
            unix_socket_path,
            data_dir,
            bin_dir: options.bin_dir.clone(),
        })
    }

    /// Returns the bound API address.
    pub fn local_addr(&self) -> std::net::SocketAddr {
        self.local_addr
    }

    /// Returns the Unix domain socket path for passwordless/portless IPC, if configured.
    pub fn unix_socket_path(&self) -> Option<&PathBuf> {
        self.unix_socket_path.as_ref()
    }

    /// Returns the dynamic TCP API port controller.
    pub fn port_controller(&self) -> &Arc<crate::ui::ApiPortController> {
        &self.port_controller
    }

    /// Returns whether the service was asked to restart rather than shut down.
    ///
    /// `main` uses this to exit with [`crate::cli::RESTART_EXIT_CODE`] so the
    /// supervisor restarts the process. A plain shutdown (including SIGTERM)
    /// leaves this false and exits 0.
    pub fn restart_requested(&self) -> bool {
        self.restart_requested.load(Ordering::SeqCst)
    }

    /// Returns the addresses the nameserver listens on.
    pub async fn nameserver_addrs(&self) -> Vec<std::net::SocketAddr> {
        self.dns.listen_addrs().await
    }

    /// Returns the data directory.
    pub fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    /// Serves the API until the process is asked to stop.
    pub async fn run(self: Arc<Self>) -> anyhow::Result<()> {
        let api_for_keys = Arc::clone(&self.api);
        let databases = Arc::clone(&self.databases);
        let initial_listener = self
            .listener
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();

        let app = crate::ui::build_router(
            Arc::clone(&self.api),
            Arc::clone(&self.config),
            self.data_dir(),
            &self.bin_dir,
        );
        let tcp_ctrl = Arc::clone(&self.port_controller);
        let tcp_app = app.clone();
        let tcp_stop = self.stop_token.clone();
        let tcp_server = tokio::spawn(async move {
            if let Err(error) = tcp_ctrl
                .serve_tcp_controlled(tcp_app, initial_listener, tcp_stop)
                .await
            {
                tracing::error!(%error, "api: tcp server exited with error");
            }
        });
        #[cfg(unix)]
        let unix_server = self.unix_socket_path.clone().map(|sock_path| {
            let unix_app = app.clone();
            let unix_stop = self.stop_token.clone();
            tokio::spawn(async move {
                if let Err(error) =
                    crate::ui::serve_unix_socket(unix_app, sock_path, unix_stop).await
                {
                    tracing::warn!(%error, "api: unix socket server failed");
                }
            })
        });

        // Keep the parsed global rules and the custom filter list in sync with
        // config changes.
        let profile_config = Arc::clone(&self.profile_config);
        let custom_lists = Arc::clone(&self.custom_lists);
        let binary_updater = Arc::clone(&self.binary_updater);
        let intel_updater = Arc::clone(&self.intel_updater);
        let config = Arc::clone(&self.config);
        let port_ctrl_refresh = Arc::clone(&self.port_controller);
        let firewall_env = Arc::clone(&self.firewall.env);
        let firewall_profiles = Arc::clone(&self.firewall.profiles);
        let compat_refresh = Arc::clone(&self.compat);
        let resolver_for_compat = self.dns.resolver().clone();
        let update_module = Arc::clone(&self.filter_lists_module);
        let update_lists = Arc::clone(&self.filter_lists);
        let update_geoip = Arc::clone(&self.geoip);
        let zapret_refresh = Arc::clone(&self.zapret);
        let mut changes = self
            .profile_changes
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
            .ok_or_else(|| anyhow::anyhow!("service is already running"))?;
        let refresher = tokio::spawn(async move {
            #[derive(PartialEq, Eq)]
            struct ZapretCfg {
                enable: bool,
                flavor: String,
                active_profile: String,
                game_filter: bool,
                custom_hostlist: Vec<String>,
                exclude_hostlist: Vec<String>,
            }
            let read_zapret_cfg = |cfg: &Arc<Config>| ZapretCfg {
                enable: cfg.get_as_bool(pm_zapret::CFG_ZAPRET_ENABLE, false)(),
                flavor: cfg.get_as_string(
                    pm_zapret::CFG_ZAPRET_FLAVOR,
                    pm_zapret::default_flavor_str(),
                )(),
                active_profile: cfg.get_as_string(
                    pm_zapret::CFG_ZAPRET_ACTIVE_PROFILE,
                    pm_zapret::default_profile_id_str(),
                )(),
                game_filter: cfg.get_as_bool(pm_zapret::CFG_ZAPRET_GAME_FILTER, false)(),
                custom_hostlist: cfg.get_as_string_array(pm_zapret::CFG_ZAPRET_CUSTOM_HOSTLIST, &[])(),
                exclude_hostlist: cfg.get_as_string_array(pm_zapret::CFG_ZAPRET_EXCLUDE_HOSTLIST, &[])(),
            };
            let mut prev_zapret = read_zapret_cfg(&config);

            while let Ok(()) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) =
                changes.recv().await
            {
                if let Err(error) = profile_config.refresh() {
                    tracing::warn!(%error, "profile: some global settings are invalid");
                }
                // Sync global-config profile with current config so UI subscribers
                // receive updated default values immediately.
                let global_profile = pm_profile::build_global_config_profile(&config);
                if let Err(error) = firewall_profiles.store().save(&global_profile) {
                    tracing::warn!(%error, "profile: failed to update global config profile");
                }
                // Like Go's EventConfigChange callback "update API keys":
                // reparse core/apiKeys on every config change so keys added or
                // removed via the settings UI take effect without a restart.
                api_for_keys.update_api_keys(&config.get_as_string_array(CFG_API_KEYS, &[])());
                let keep_open = if cfg!(unix) {
                    config.get_as_bool(CFG_KEEP_API_PORT_OPEN, true)()
                } else {
                    true
                };
                port_ctrl_refresh.set_keep_open(keep_open);
                firewall_env.refresh_options(&config);
                if let Err(error) = firewall_profiles.refresh() {
                    tracing::warn!(%error, "profile: failed to reload local profiles");
                }
                custom_lists.set_file_path(
                    &config.get_as_string(
                        pm_intel::customlists::CFG_OPTION_CUSTOM_LIST_FILE_KEY,
                        "",
                    )(),
                );
                // Update settings may have changed.
                let release_channel = config.get_as_string(CFG_RELEASE_CHANNEL, "stable")();
                let auto_software = config.get_as_bool(CFG_AUTOMATIC_UPDATES, true)();
                let auto_intel = config.get_as_bool(CFG_AUTOMATIC_INTEL_UPDATES, true)();
                let repo_changed = binary_updater.set_github_repo(
                    config.get_as_string(CFG_GITHUB_RELEASE_REPO, "VLOD-ZDOV/portmaster-rust")(),
                );
                let binary_result = binary_updater.configure_with_check(
                    auto_software,
                    pm_updates::binary_update_url_list(&release_channel),
                );
                if binary_result.should_check || (repo_changed && auto_software) {
                    let updater = Arc::clone(&binary_updater);
                    tokio::task::spawn_blocking(move || {
                        if let Err(error) = updater.update_check() {
                            tracing::warn!(%error, "updates/binaries: update check failed");
                        }
                    });
                }
                let intel_result = intel_updater
                    .configure_with_check(auto_intel, pm_updates::intel_update_urls());
                if intel_result.should_check {
                    let updater = Arc::clone(&intel_updater);
                    let module = Arc::clone(&update_module);
                    let lists = Arc::clone(&update_lists);
                    let geoip = Arc::clone(&update_geoip);
                    let pcfg = Arc::clone(&profile_config);
                    let profs = Arc::clone(&firewall_profiles);
                    tokio::task::spawn_blocking(move || {
                        let _ = module.handle_resources_updated(|| {
                            run_intel_update_op(&updater, &geoip, || updater.update_check())
                                .map_err(|error| error.to_string())?;
                            apply_intel_update(&updater, &lists, &geoip, Some(&pcfg), Some(&profs))
                        });
                    });
                }
                compat_refresh.refresh_options(
                    config.get_as_bool("filter/dnsQueryInterception", true)(),
                    resolver_for_compat.is_disabled(),
                );
                let curr_zapret = read_zapret_cfg(&config);
                if curr_zapret != prev_zapret {
                    prev_zapret = curr_zapret;
                    let zap = Arc::clone(&zapret_refresh);
                    tokio::task::spawn_blocking(move || {
                        if let Err(err) = zap.reconcile_from_config() {
                            tracing::warn!(%err, "zapret: failed to apply updated config");
                        }
                    });
                }
            }
        });

        // Network change checks and their feedback into the online monitor.
        let network_monitor = Arc::clone(&self.network_monitor);
        let network_worker = tokio::spawn(async move {
            network_monitor
                .run(tokio_util::sync::CancellationToken::new())
                .await;
        });
        let trigger_network_monitor = Arc::clone(&self.network_monitor);
        let apprise = Arc::clone(&self.apprise);
        let mut online_events = pm_netenv::shared()
            .online_status_events()
            .subscribe("network-change", 8);
        let online_feedback = tokio::spawn(async move {
            while let Some(status) = online_events.recv().await {
                trigger_network_monitor.trigger();
                apprise.online_status(status).await;
            }
        });

        // Online status checks: immediately, on triggers and after the
        // per-status delay.
        let online_monitor = Arc::clone(&self.online_monitor);
        let online_worker = tokio::spawn(async move {
            online_monitor
                .run(tokio_util::sync::CancellationToken::new())
                .await;
        });

        // Compatibility self-check: first run after 15 seconds, then every
        // five minutes (Go selfcheckWorkerMgr). The check blocks on channel
        // waits, so it runs on a blocking worker.
        let compat_check = Arc::clone(&self.compat);
        let compat_worker = tokio::spawn(async move {
            let start = tokio::time::Instant::now()
                + pm_compat::SELF_CHECK_RETRY_AFTER;
            let mut interval =
                tokio::time::interval_at(start, pm_compat::SELF_CHECK_REPEAT);
            loop {
                interval.tick().await;
                let compat = Arc::clone(&compat_check);
                let _ = tokio::task::spawn_blocking(move || compat.periodic_selfcheck()).await;
            }
        });

        // A network change triggers an immediate self-check, like the Go
        // EventNetworkChange callback. The module ignores the resulting issue
        // when the network-changed flag is still set.
        let compat_net = Arc::clone(&self.compat);
        let compat_net_worker = tokio::spawn(async move {
            let mut events = pm_netenv::shared()
                .online_status_events()
                .subscribe("compat-selfcheck", 8);
            while events.recv().await.is_some() {
                if compat_net.net_changed_flag().is_set() {
                    let compat = Arc::clone(&compat_net);
                    tokio::spawn(async move {
                        let _ = tokio::task::spawn_blocking(move || compat.periodic_selfcheck())
                            .await;
                    });
                }
            }
        });

        // Forward Compat module states into the system status (Go SyncWithState).
        let status_states = Arc::clone(&self.status);
        let mut compat_states = self.compat.states().events().subscribe("compat-status", 16);
        let compat_state_worker = tokio::spawn(async move {
            while let Some(update) = compat_states.recv().await {
                status_states.handle_module_status_update(update);
            }
        });

        // Clean expired notification thresholds once an hour, like Go.
        let compat_clean = Arc::clone(&self.compat);
        let compat_clean_worker = tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(pm_compat::CLEAN_NOTIFY_THRESHOLD_REPEAT);
            loop {
                interval.tick().await;
                compat_clean.clean_notify_thresholds();
            }
        });

        // Publish the nameserver address used in the manual-DNS notification.
        if let Some(address) = self.dns.listen_addrs().await.first() {
            self.compat
                .set_nameserver_listen_ip(address.ip().to_string());
        }

        // Binary updates: check every hour (first after 15 seconds, like Go).
        let binary_worker = {
            let updater = Arc::clone(&self.binary_updater);
            tokio::spawn(async move {
                let start = tokio::time::Instant::now() + Duration::from_secs(15);
                let mut interval = tokio::time::interval_at(
                    start,
                    pm_updates::UPDATE_TASK_REPEAT_DURATION,
                );
                loop {
                    interval.tick().await;
                    if !updater.config().auto_check {
                        continue;
                    }
                    let updater = Arc::clone(&updater);
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Err(error) = updater.update_check() {
                            tracing::warn!(%error, "updates/binaries: update check failed");
                        }
                    })
                    .await;
                }
            })
        };

        // Intel + Xray geodata updates: check every hour (first after 15 seconds,
        // like Go), then apply the filter list files and due geodata rulesets.
        let intel_worker = {
            let updater = Arc::clone(&self.intel_updater);
            let module = Arc::clone(&self.filter_lists_module);
            let lists = Arc::clone(&self.filter_lists);
            let geoip = Arc::clone(&self.geoip);
            let pcfg = Arc::clone(&self.profile_config);
            let profs = Arc::clone(&self.firewall.profiles);
            let xray_geo = Arc::clone(&self.xray);
            let zapret_upd = Arc::clone(&self.zapret);
            tokio::spawn(async move {
                let start = tokio::time::Instant::now() + Duration::from_secs(15);
                let mut interval = tokio::time::interval_at(
                    start,
                    pm_updates::UPDATE_TASK_REPEAT_DURATION,
                );
                loop {
                    interval.tick().await;
                    let updater = Arc::clone(&updater);
                    let module = Arc::clone(&module);
                    let lists = Arc::clone(&lists);
                    let geoip = Arc::clone(&geoip);
                    let pcfg = Arc::clone(&pcfg);
                    let profs = Arc::clone(&profs);
                    let xray_geo = Arc::clone(&xray_geo);
                    let zapret_upd = Arc::clone(&zapret_upd);
                    let intel_auto = updater.config().auto_check;
                    let result = tokio::task::spawn_blocking(move || {
                        let res = if intel_auto {
                            module.handle_resources_updated(|| {
                                run_intel_update_op(&updater, &geoip, || updater.update_check())
                                    .map_err(|error| error.to_string())?;
                                apply_intel_update(&updater, &lists, &geoip, Some(&pcfg), Some(&profs))
                            })
                        } else {
                            Ok(())
                        };
                        xray_geo.maybe_update_geodata_if_due();
                        xray_geo.maybe_auto_update();
                        zapret_upd.maybe_auto_update();
                        res
                    })
                    .await;
                    match result {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            tracing::warn!(%error, "intel/filterlists: update failed")
                        }
                        Err(error) => {
                            tracing::warn!(%error, "intel/filterlists: update task failed")
                        }
                    }
                }
            })
        };

        // Reload the custom filter list on start and every minute, like the Go
        // module worker (which delays the first run by 20 seconds).
        let list_watcher = {
            let custom_lists = Arc::clone(&self.custom_lists);
            let config = Arc::clone(&self.config);
            tokio::spawn(async move {
                let start = tokio::time::Instant::now() + Duration::from_secs(20);
                let mut interval = tokio::time::interval_at(start, Duration::from_secs(60));
                loop {
                    interval.tick().await;
                    let lists = Arc::clone(&custom_lists);
                    let config = Arc::clone(&config);
                    let _ = tokio::task::spawn_blocking(move || {
                        lists.set_file_path(
                            &config.get_as_string(
                                pm_intel::customlists::CFG_OPTION_CUSTOM_LIST_FILE_KEY,
                                "",
                            )(),
                        );
                        match lists.check_and_update_configured() {
                            Ok(_) => {}
                            Err(error) => {
                                tracing::warn!(%error, "intel/customlists: reload failed");
                            }
                        }
                    })
                    .await;
                }
            })
        };

        // Expire notifications (including unanswered connection prompts) so
        // the UI receives a `del` and does not keep a stale badge forever.
        let notifications_cleaner = Arc::clone(&self.notifications);
        let cleanup_stop = self.stop_token.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(10));
            loop {
                tokio::select! {
                    _ = cleanup_stop.cancelled() => break,
                    _ = interval.tick() => notifications_cleaner.clean_expired(),
                }
            }
        });

        // Expire API session cookies; otherwise the map grows until restart.
        let sessions_cleaner = Arc::clone(&self.api);
        let sessions_stop = self.stop_token.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            loop {
                tokio::select! {
                    _ = sessions_stop.cancelled() => break,
                    _ = interval.tick() => sessions_cleaner.sessions().clean(),
                }
            }
        });

        // Broadcast notifications: check every 10 minutes, like Go
        // `module.mgr.Repeat("broadcast notifier", 10*time.Minute, ...)`.
        let broadcasts = Arc::clone(&self.broadcasts);
        let broadcasts_worker = tokio::spawn(async move {
            let start = tokio::time::Instant::now() + Duration::from_secs(10 * 60);
            let mut interval = tokio::time::interval_at(start, Duration::from_secs(10 * 60));
            loop {
                interval.tick().await;
                let broadcasts = Arc::clone(&broadcasts);
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(error) = broadcasts.run_once() {
                        tracing::warn!(%error, "broadcasts: notifier run failed");
                    }
                })
                .await;
            }
        });

        // Start Split Tunnel (719) and VPN/Xray Tunnel (717) independently.
        let initial_split = self.config.get_as_bool("splittun/enable", false)()
            || self.zapret.needs_local_proxy();
        let initial_tunnel = self.config.get_as_bool("spn/enable", false)();
        sync_proxy_pair(
            &self.split_proxies,
            &self.split_queue,
            &self.tunnel_proxies,
            &self.tunnel_queue,
            self.system_interfaces.as_ref(),
            initial_split,
            initial_tunnel,
        )
        .await;

        // Live-sync tunnel/split proxy listeners and flush conntrack/verdicts
        // strictly in order whenever routing or filtering settings change.
        let proxies_dyn = Arc::clone(&self.split_proxies);
        let queue_dyn = Arc::clone(&self.split_queue);
        let tunnel_proxies_dyn = Arc::clone(&self.tunnel_proxies);
        let tunnel_queue_dyn = Arc::clone(&self.tunnel_queue);
        let ifaces_dyn = Arc::clone(&self.system_interfaces);
        let config_dyn = Arc::clone(&self.config);
        let firewall_dyn = Arc::clone(&self.firewall);
        let zapret_dyn = Arc::clone(&self.zapret);
        let mut config_rx = self.config.subscribe_changes();
        let stop_token_dyn = self.stop_token.clone();
        let proxies_dyn_worker = tokio::spawn(async move {
            let mut prev_snapshot = routing_config_snapshot(&config_dyn);
            loop {
                tokio::select! {
                    _ = stop_token_dyn.cancelled() => break,
                    event = config_rx.recv() => {
                        if stop_token_dyn.is_cancelled() { break; }
                        match event {
                            Ok(()) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                                tracing::warn!(skipped, "routing: config watcher lagged behind; re-reading state");
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                        let current = routing_config_snapshot(&config_dyn);
                        let splittun_on = current.splittun_enable || zapret_dyn.needs_local_proxy();
                        let spn_on = current.spn_enable;

                        // Start newly requested proxy listeners BEFORE flushing
                        // firewall flows so check_tunneling sees is_ready() == true.
                        if splittun_on && !proxies_dyn.is_ready() {
                            if let Err(err) = proxies_dyn.start(queue_dyn.clone(), ifaces_dyn.as_ref()).await {
                                tracing::error!(%err, "splittun: failed to start proxies on port 719");
                            }
                        }
                        if spn_on && !tunnel_proxies_dyn.is_ready() {
                            if let Err(err) = tunnel_proxies_dyn.start_tunnel(tunnel_queue_dyn.clone(), ifaces_dyn.as_ref()).await {
                                tracing::error!(%err, "tunnel: failed to start Xray tunnel proxies on port 717");
                            }
                        }

                        if current != prev_snapshot {
                            prev_snapshot = current;
                            if let Err(error) = firewall_dyn.profiles.refresh() {
                                tracing::warn!(%error, "profile: failed to reload before routing reset");
                            }
                            firewall_dyn.reset_routing_flows(true);
                        }

                        // Stop unneeded proxies AFTER flows were re-evaluated off 717/719.
                        if !splittun_on && proxies_dyn.is_ready() {
                            proxies_dyn.stop();
                        }
                        if !spn_on && tunnel_proxies_dyn.is_ready() {
                            tunnel_proxies_dyn.stop();
                        }
                    }
                }
            }
        });

        // Watch per-app profile writes (`core:profiles/local/*`) so UI toggles
        // immediately refresh LayeredProfile caches, sync per-app Xray nodes,
        // and re-evaluate connections.
        let firewall_db_watch = Arc::clone(&self.firewall);
        let xray_db_watch = Arc::clone(&self.xray);
        let zapret_db_watch = Arc::clone(&self.zapret);
        let stop_token_profiles = self.stop_token.clone();
        let profile_sub_res = databases
            .internal_interface()
            .subscribe(pm_database::Query::new("core:profiles/local/"));
        let profile_db_watcher = tokio::spawn(async move {
            let Ok(mut sub) = profile_sub_res else {
                tracing::warn!("profile: failed to subscribe to local profile DB updates");
                return;
            };
            loop {
                tokio::select! {
                    _ = stop_token_profiles.cancelled() => break,
                    update = sub.recv() => {
                        let Some(update) = update else { break };
                        let Some(id) = update.key.key.strip_prefix("profiles/local/") else {
                            continue;
                        };
                        if id.is_empty() || id.contains('/') {
                            continue;
                        }
                        if let Err(error) = firewall_db_watch.profiles.refresh() {
                            tracing::warn!(%error, %id, "profile: failed to refresh profiles after DB write");
                        } else {
                            let app_node_ids = firewall_db_watch.profiles.collect_xray_node_ids();
                            let zapret_overrides = firewall_db_watch.profiles.collect_zapret_overrides();
                            let xray_sync = Arc::clone(&xray_db_watch);
                            let zapret_sync = Arc::clone(&zapret_db_watch);
                            match tokio::task::spawn_blocking(move || {
                                let _zapret_changed = zapret_sync.sync_app_overrides(zapret_overrides);
                                xray_sync.set_app_node_ids(app_node_ids)
                            })
                            .await
                            {
                                Ok(Ok(())) => {}
                                Ok(Err(error)) => {
                                    tracing::warn!(%error, %id, "xray: failed to sync per-app node overrides");
                                }
                                Err(error) => {
                                    tracing::warn!(%error, %id, "xray: per-app node sync task failed");
                                }
                            }
                            firewall_db_watch.reset_profile_verdicts(pm_profile::SOURCE_LOCAL, id);
                        }
                    }
                }
            }
        });

        // The netquery feed must run regardless of interception state.
        self.firewall.start_netquery_feed();

        // Install iptables and start the packet readers when enabled and
        // privileged. This is a no-op otherwise.
        if let Err(error) = self.firewall.start() {
            tracing::error!(%error, "filter: failed to start interception");
        }
        self.interop_env
            .set_interception_started(self.firewall.is_running());

        // Start Zapret only after firewall iptables chains exist so activate() does not flush them.
        {
            let zapret_start = Arc::clone(&self.zapret);
            let _ = tokio::task::spawn_blocking(move || zapret_start.start_if_enabled()).await;
        }

        // Publish readiness only now that the API is fully wired and packet
        // interception startup has been attempted. A failed start (for example
        // without root privileges) is not fatal: the core keeps serving the
        // API, so it is still "ready". Readiness therefore means "API usable
        // and interception startup attempted", not "interception active".
        self.api.set_ready(true);

        let maintenance_db = Arc::clone(&databases);
        let maintenance_geoip = Arc::clone(&self.geoip);
        let maintenance_worker = tokio::spawn(async move {
            maintenance(maintenance_db, maintenance_geoip).await;
        });

        let netquery_live_worker = tokio::spawn(pm_netquery::workers::run_live_cleaner(
            Arc::clone(&self.firewall.netquery_db),
            self.stop_token.clone(),
        ));
        let netquery_history_worker = tokio::spawn(pm_netquery::workers::run_history_cleaner(
            Arc::clone(&self.firewall.netquery_db),
            Arc::new(CoreHistoryRetention {
                profiles: Arc::clone(&self.firewall.profiles),
                config: Arc::clone(&self.config),
            }),
            self.stop_token.clone(),
        ));

        let watchdog_zapret = Arc::clone(&self.zapret);
        let watchdog_notifs = Arc::clone(&self.notifications);
        let watchdog_stop = self.stop_token.clone();
        let zapret_watchdog_worker = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(120));
            interval.tick().await;
            loop {
                tokio::select! {
                    _ = watchdog_stop.cancelled() => break,
                    _ = interval.tick() => {
                        let z = Arc::clone(&watchdog_zapret);
                        if let Ok(Some(msg)) = tokio::task::spawn_blocking(move || z.run_watchdog_tick(false)).await {
                            let id = format!("zapret:watchdog:{}", pm_zapret::now_unix());
                            let _ = watchdog_notifs.notify_info(&id, "DPI Watchdog", &msg);
                        }
                    }
                }
            }
        });

        let outcome: anyhow::Result<()> = tokio::select! {
            _ = shutdown_signal() => {
                tracing::info!("shutting down");
                Ok(())
            }
            _ = self.stop_token.cancelled() => {
                tracing::info!("stop requested, stopping the service");
                Ok(())
            }
        };

        // Ensure API listeners shut down cleanly (and unlink Unix socket).
        self.stop_token.cancel();
        let _ = tokio::time::timeout(std::time::Duration::from_millis(400), tcp_server).await;
        #[cfg(unix)]
        if let Some(unix_task) = unix_server {
            let _ = tokio::time::timeout(std::time::Duration::from_millis(400), unix_task).await;
        }

        // Terminate all background workers
        refresher.abort();
        network_worker.abort();
        online_feedback.abort();
        online_worker.abort();
        compat_worker.abort();
        compat_net_worker.abort();
        compat_state_worker.abort();
        compat_clean_worker.abort();
        binary_worker.abort();
        intel_worker.abort();
        list_watcher.abort();
        broadcasts_worker.abort();
        proxies_dyn_worker.abort();
        profile_db_watcher.abort();
        maintenance_worker.abort();
        netquery_live_worker.abort();
        netquery_history_worker.abort();
        zapret_watchdog_worker.abort();

        // Mark API not ready immediately
        self.api.set_ready(false);

        // 1. Deactivate firewall / kext:
        // On Windows, close driver handle, stop service, and stop interception,
        // ensuring filtering is cleanly unhooked and network traffic is not blocked.
        self.firewall.stop_netquery_feed();
        if let Err(error) = self.firewall.stop().await {
            tracing::warn!(%error, "filter: failed to stop interception");
        }
        self.interop_env.set_interception_started(false);
        self.tunnel_proxies.stop();
        self.split_proxies.stop();
        self.compat.stop();

        // 2. Stop Xray & Zapret: stop child processes and clean temporary rules/files
        self.xray.stop();
        self.zapret.shutdown();

        // 3. Stop DNS: stop systemd DNS monitor, stop DNS nameserver listeners (closing port 53) and resolver
        self.stop_dns_monitor();
        self.dns.shutdown().await;

        // 4. Stop API: close UI archives, stop control, stop metrics
        if let Some(archives) = self.api.ui_archives() {
            archives.close_archives();
        }
        self.control.shutdown().await;
        self.metrics.stop_and_join().await;
        self.os_integration
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clean_up();

        // 5. Close databases: flush WAL journal, SQLite checkpoint, close DB descriptors
        let netquery_db = Arc::clone(&self.firewall.netquery_db);
        let _ = tokio::task::spawn_blocking(move || pm_netquery::workers::shutdown(&netquery_db))
            .await;
        databases.shutdown()?;
        outcome
    }

    /// Stops the systemd-resolved DNS monitor, if it was started.
    fn stop_dns_monitor(&self) {
        let mut guard = self
            .dns_monitor
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(mut monitor) = guard.take() {
            monitor.stop();
        }
    }

    /// Shuts the service down asynchronously in the exact Go order.
    pub async fn shutdown_async(&self) -> anyhow::Result<()> {
        self.api.set_ready(false);
        self.firewall.stop_netquery_feed();
        if let Err(error) = self.firewall.stop().await {
            tracing::warn!(%error, "filter: failed to stop interception");
        }
        self.interop_env.set_interception_started(false);
        self.tunnel_proxies.stop();
        self.split_proxies.stop();
        self.compat.stop();
        self.xray.stop();
        self.zapret.shutdown();
        self.stop_dns_monitor();
        self.dns.shutdown().await;
        if let Some(archives) = self.api.ui_archives() {
            archives.close_archives();
        }
        self.control.shutdown().await;
        self.metrics.stop_and_join().await;
        self.os_integration
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clean_up();
        let netquery_db = Arc::clone(&self.firewall.netquery_db);
        let _ = tokio::task::spawn_blocking(move || pm_netquery::workers::shutdown(&netquery_db))
            .await;
        self.databases.shutdown()?;
        Ok(())
    }

    /// Shuts the service down.
    pub fn shutdown(&self) -> anyhow::Result<()> {
        self.api.set_ready(false);
        self.firewall.stop_netquery_feed();
        self.firewall.stop_sync();
        self.tunnel_proxies.stop();
        self.split_proxies.stop();
        self.compat.stop();
        self.xray.stop();
        self.zapret.shutdown();
        self.stop_dns_monitor();
        self.dns.stop();
        if let Some(archives) = self.api.ui_archives() {
            archives.close_archives();
        }
        self.metrics.stop();
        self.os_integration
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clean_up();
        pm_netquery::workers::shutdown(&self.firewall.netquery_db);
        self.databases.shutdown()?;
        Ok(())
    }
}

/// Removes stale `v2.2.30` coupling where Xray hijacked `splittun/proxy` and
/// left `splittun/enable = true` on upgrade.
fn cleanup_legacy_splittun_xray_coupling(
    config: &Arc<Config>,
    profiles: &crate::firewall::CoreProfiles,
) {
    let proxy = config.get_as_string("splittun/proxy", "")();
    let iface = config.get_as_string("splittun/networkInterface", "")();
    let xray_port = config
        .get_as_int("xray/inboundPort", 1080)()
        .clamp(1, i64::from(u16::MAX));
    let is_xray_loopback = [1080, xray_port].into_iter().any(|port| {
        proxy == format!("socks5://127.0.0.1:{port}")
            || proxy == format!("http://127.0.0.1:{port}")
    });

    if !is_xray_loopback || !iface.is_empty() {
        return;
    }

    tracing::info!(proxy = %proxy, "splittun: clearing stale legacy Xray proxy setting");
    if let Err(error) = config.set_config_option("splittun/proxy", Value::String(String::new())) {
        tracing::warn!(%error, "splittun: failed to clear stale legacy Xray proxy setting");
    }

    let splittun_enabled = config.get_as_bool("splittun/enable", false)();
    let splittun_use = config.get_as_bool("splittun/use", false)();
    let splittun_policy = config.get_as_string_array("splittun/usagePolicy", &[])();
    if splittun_enabled && !splittun_use && splittun_policy.is_empty() {
        let any_app_uses_split = profiles
            .store()
            .all(pm_profile::SOURCE_LOCAL)
            .map(|list| {
                list.into_iter().any(|p| {
                    p.config
                        .get("splittun/use")
                        .and_then(Value::as_bool)
                        .or_else(|| {
                            p.config
                                .get("splittun")
                                .and_then(Value::as_object)
                                .and_then(|s| s.get("use"))
                                .and_then(Value::as_bool)
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(true);
        if !any_app_uses_split {
            tracing::info!("splittun: disabling stale legacy splittun/enable left by older Xray integration");
            if let Err(error) = config.set_config_option("splittun/enable", Value::Bool(false)) {
                tracing::warn!(%error, "splittun: failed to disable stale legacy splittun/enable");
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RoutingSnapshot {
    filter_enable: bool,
    spn_enable: bool,
    spn_use: bool,
    spn_policy: Vec<String>,
    xray_port: i64,
    xray_proto: String,
    splittun_enable: bool,
    splittun_use: bool,
    splittun_proxy: String,
    splittun_iface: String,
    splittun_policy: Vec<String>,
}

fn routing_config_snapshot(config: &Arc<Config>) -> RoutingSnapshot {
    RoutingSnapshot {
        filter_enable: config.get_as_bool("filter/enable", true)(),
        spn_enable: config.get_as_bool("spn/enable", false)(),
        spn_use: config.get_as_bool("spn/use", false)(),
        spn_policy: config.get_as_string_array("spn/usagePolicy", &[])(),
        xray_port: config.get_as_int("xray/inboundPort", 1080)(),
        xray_proto: config.get_as_string("xray/inboundProtocol", "socks")(),
        splittun_enable: config.get_as_bool("splittun/enable", false)(),
        splittun_use: config.get_as_bool("splittun/use", false)(),
        splittun_proxy: config.get_as_string("splittun/proxy", "")(),
        splittun_iface: config.get_as_string("splittun/networkInterface", "")(),
        splittun_policy: config.get_as_string_array("splittun/usagePolicy", &[])(),
    }
}

async fn sync_proxy_pair(
    split_proxies: &pm_splittun::Proxies,
    split_queue: &Arc<pm_splittun::RequestQueue>,
    tunnel_proxies: &pm_splittun::Proxies,
    tunnel_queue: &Arc<pm_splittun::RequestQueue>,
    ifaces: &pm_splittun::SystemInterfaceEnv,
    split_wanted: bool,
    tunnel_wanted: bool,
) {
    if split_wanted && !split_proxies.is_ready() {
        if let Err(error) = split_proxies.start(split_queue.clone(), ifaces).await {
            tracing::error!(%error, "splittun: failed to start proxies on port 719");
        }
    } else if !split_wanted && split_proxies.is_ready() {
        split_proxies.stop();
    }

    if tunnel_wanted && !tunnel_proxies.is_ready() {
        if let Err(error) = tunnel_proxies.start_tunnel(tunnel_queue.clone(), ifaces).await {
            tracing::error!(%error, "tunnel: failed to start Xray tunnel proxies on port 717");
        }
    } else if !tunnel_wanted && tunnel_proxies.is_ready() {
        tunnel_proxies.stop();
    }
}

fn register_options(config: &Config, options: &Options) -> anyhow::Result<()> {
    config.register(
        ConfigOption::new(
            "Apprise API URL",
            crate::apprise::CFG_APPRISE_URL,
            "Optional Apprise API URL for core notifications, e.g. online status changes. Empty disables notifications.",
            pm_config::OPT_TYPE_STRING,
            Value::String(String::new()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(515))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development")),
    )?;

    config.register(
        ConfigOption::new(
            "Release Channel",
            CFG_RELEASE_CHANNEL,
            r#"Use "Stable" for the best experience. The "Beta" channel will have the newest features and fixes, but may also break and cause interruption. Use others only temporarily and when instructed."#,
            pm_config::OPT_TYPE_STRING,
            Value::String("stable".to_string()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_release_level(pm_config::RELEASE_LEVEL_STABLE)
        .with_requires_restart(true)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(-4))
        .with_annotation(
            pm_config::DISPLAY_HINT_ANNOTATION,
            json!(pm_config::DISPLAY_HINT_ONE_OF),
        )
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Updates"))
        .with_possible_values(vec![
            PossibleValue {
                name: "Stable".to_string(),
                description: "Production releases.".to_string(),
                value: Value::String("stable".to_string()),
            },
            PossibleValue {
                name: "Beta".to_string(),
                description: "Production releases for testing new features that may break and cause interruption.".to_string(),
                value: Value::String("beta".to_string()),
            },
            PossibleValue {
                name: "Support".to_string(),
                description: "Support releases or version changes for troubleshooting. Only use temporarily and when instructed.".to_string(),
                value: Value::String("support".to_string()),
            },
            PossibleValue {
                name: "Staging".to_string(),
                description: "Dangerous development releases for testing random things and experimenting. Only use temporarily and when instructed.".to_string(),
                value: Value::String("staging".to_string()),
            },
        ]),
    )?;

    config.register(
        ConfigOption::new(
            "Automatic Software Updates",
            CFG_AUTOMATIC_UPDATES,
            "Automatically check for and download software updates. This does not include intelligence data updates.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(true),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_EXPERT)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(-12))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Updates")),
    )?;

    config.register(
        ConfigOption::new(
            "Automatic Intelligence Data Updates",
            CFG_AUTOMATIC_INTEL_UPDATES,
            "Automatically check for and download intelligence data updates. This includes filter lists, geo-ip data, and more. Does not include software updates.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(true),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_EXPERT)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(-11))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Updates")),
    )?;

    config.register(
        ConfigOption::new(
            "GitHub Release Repository",
            CFG_GITHUB_RELEASE_REPO,
            "GitHub repository ('owner/repo') to check for software updates.",
            pm_config::OPT_TYPE_STRING,
            Value::String("VLOD-ZDOV/portmaster-rust".to_string()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(-10))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Updates")),
    )?;

    config.register(
        ConfigOption::new(
            "Development Mode",
            CFG_DEV_MODE,
            "In Development Mode, security restrictions are lifted/softened to enable unrestricted access for debugging and testing purposes.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(options.dev_mode),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(512))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development")),
    )?;

    config.register(
        ConfigOption::new(
            "Log Level",
            CFG_LOG_LEVEL,
            "Configure the logging level.",
            pm_config::OPT_TYPE_STRING,
            Value::String(options.log_level.clone()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(513))
        .with_annotation(
            pm_config::DISPLAY_HINT_ANNOTATION,
            json!(pm_config::DISPLAY_HINT_ONE_OF),
        )
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development"))
        .with_possible_values(
            ["critical", "error", "warning", "info", "debug", "trace"]
                .iter()
                .map(|level| PossibleValue {
                    name: (*level).to_string(),
                    description: String::new(),
                    value: Value::String((*level).to_string()),
                })
                .collect(),
        ),
    )?;

    config.register(
        ConfigOption::new(
            "API Listen Address",
            CFG_LISTEN_ADDRESS,
            "Defines the IP address and port on which the internal API listens.",
            pm_config::OPT_TYPE_STRING,
            Value::String(options.api_address.clone()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_requires_restart(true)
        .with_validation_regex(
            r"^(((25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])\.){3}(25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])|\[[:0-9A-Fa-f]+\]):(0|[1-9][0-9]{0,3}|[1-5][0-9]{4}|6[0-4][0-9]{3}|65[0-4][0-9]{2}|655[0-2][0-9]|6553[0-5])$",
        )
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(513))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development")),
    )?;

    config.register(
        ConfigOption::new(
            "API Keys",
            CFG_API_KEYS,
            "Define API keys for privileged access to the API. Every entry is a separate API key with respective permissions. Format is `<key>?read=<perm>&write=<perm>`. Permissions are `anyone`, `user` and `admin`, and may be omitted.",
            pm_config::OPT_TYPE_STRING_ARRAY,
            json!([]),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_DEVELOPER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(514))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development")),
    )?;

    config.register(
        ConfigOption::new(
            "Keep Web API Port Open",
            CFG_KEEP_API_PORT_OPEN,
            "Keep HTTP/WebSocket TCP port 817 continuously open. When disabled, Portmaster uses its local Unix IPC socket and opens port 817 only when a browser or WebView UI is launched.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(true),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_EXPERT)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(515))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Development")),
    )?;

    config.register(
        ConfigOption::new(
            "Kernel Pre-Handshake Interception (eBPF)",
            crate::firewall::CFG_FILTER_EBPF_PREHANDSHAKE,
            "Abort blocked outbound connections inside the Linux kernel (cgroup/connect & sendmsg) before TCP SYN packets are created and account blocked attempts/bytes.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(cfg!(target_os = "linux")),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_EXPERT)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(514))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("Privacy Filter")),
    )?;

    let default_ui_flavor = if cfg!(windows) { "angular" } else { "qt" };
    config.register(
        ConfigOption::new(
            "User Interface",
            CFG_UI_FLAVOR,
            "Select which graphical interface Portmaster uses: angular (Classic Web), rust-wasm (Lightweight Rust WASM), or qt (Native C++/Qt Desktop).",
            pm_config::OPT_TYPE_STRING,
            Value::String(default_ui_flavor.to_string()),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(516))
        .with_annotation(
            pm_config::DISPLAY_HINT_ANNOTATION,
            json!(pm_config::DISPLAY_HINT_ONE_OF),
        )
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("User Interface"))
        .with_possible_values(vec![
            PossibleValue {
                name: "Angular Web UI (~142-707 MB RAM)".to_string(),
                description: "Standard Chromium/WebKit Web UI".to_string(),
                value: Value::String("angular".to_string()),
            },
            PossibleValue {
                name: "Rust WASM / Leptos (~74 MB tab RAM)".to_string(),
                description: "Lighter WebAssembly UI served over /rust/".to_string(),
                value: Value::String("rust-wasm".to_string()),
            },
            PossibleValue {
                name: "Qt 6 Native Desktop (~47 MB RAM)".to_string(),
                description: "Browserless native desktop client using local IPC".to_string(),
                value: Value::String("qt".to_string()),
            },
        ]),
    )?;

    config.register(
        ConfigOption::new(
            "Notify on Blocked Bypass Attempts",
            CFG_NOTIFY_BLOCKED_BYPASS,
            "Show a desktop notification whenever Portmaster blocks an application's attempt to bypass Secure DNS or firewall protections.",
            pm_config::OPT_TYPE_BOOL,
            Value::Bool(true),
        )
        .with_expertise_level(pm_config::EXPERTISE_LEVEL_USER)
        .with_annotation(pm_config::DISPLAY_ORDER_ANNOTATION, json!(517))
        .with_annotation(pm_config::CATEGORY_ANNOTATION, json!("User Interface")),
    )?;

    Ok(())
}

/// Registers the update trigger endpoints.
#[allow(clippy::too_many_arguments)]
fn register_update_endpoints(
    api: &Api,
    binary_updater: Arc<pm_updates::Updater>,
    intel_updater: Arc<pm_updates::Updater>,
    lists: Arc<pm_intel::FilterLists>,
    module: Arc<pm_intel::FilterListsModule>,
    geoip: Arc<pm_geoip::GeoIp>,
    archives: Option<Arc<UiArchives>>,
    xray_slot: Arc<std::sync::OnceLock<Arc<pm_xray::Xray>>>,
    profile_config: Arc<pm_profile::GlobalProfileConfig>,
    profiles_slot: Arc<std::sync::OnceLock<Arc<crate::firewall::CoreProfiles>>>,
) -> anyhow::Result<()> {
    let check_binary = Arc::clone(&binary_updater);
    let check_intel = Arc::clone(&intel_updater);
    let check_lists = Arc::clone(&lists);
    let check_module = Arc::clone(&module);
    let check_geoip = Arc::clone(&geoip);
    let check_archives = archives.clone();
    let check_xray = Arc::clone(&xray_slot);
    let check_profile_config = Arc::clone(&profile_config);
    let check_profiles = Arc::clone(&profiles_slot);
    api.register_endpoint(
        pm_api::Endpoint::new(
            "updates/check",
            "Trigger updates check event",
            "",
        )
        .with_write(pm_api::PERMIT_USER)
        .with_write_method("POST")
        .with_action(move |_| {
            let binary_updater = Arc::clone(&check_binary);
            let intel_updater = Arc::clone(&check_intel);
            let lists = Arc::clone(&check_lists);
            let module = Arc::clone(&check_module);
            let geoip = Arc::clone(&check_geoip);
            let archives = check_archives.clone();
            let xray_slot = Arc::clone(&check_xray);
            let profile_config = Arc::clone(&check_profile_config);
            let profiles_slot = Arc::clone(&check_profiles);
            tokio::task::spawn_blocking(move || {
                if let Some(archives) = &archives {
                    archives.enable_upgrade_lock();
                }
                if let Err(error) = binary_updater.update_check() {
                    tracing::warn!(%error, "updates/binaries: update check failed");
                }
                let _ = module.handle_resources_updated(|| {
                    run_intel_update_op(&intel_updater, &geoip, || intel_updater.update_check())
                        .map_err(|error| error.to_string())?;
                    apply_intel_update(
                        &intel_updater,
                        &lists,
                        &geoip,
                        Some(&profile_config),
                        profiles_slot.get().map(Arc::as_ref),
                    )
                });
                if let Some(xray) = xray_slot.get() {
                    xray.maybe_update_geodata_if_due();
                }
                if let Some(archives) = &archives {
                    archives.disable_upgrade_lock();
                }
            });
            Ok("update check triggered".to_string())
        }),
    )
    .map_err(|error| anyhow::anyhow!("register updates/check: {error}"))?;

    let get_binary = Arc::clone(&binary_updater);
    let get_intel = Arc::clone(&intel_updater);
    api.register_endpoint(
        pm_api::Endpoint::new(
            "updates/get/{artifact_path}/{artifact_name}",
            "Get Resource",
            "Returns the requested resource from the update system",
        )
        .with_read(pm_api::PERMIT_USER)
        .with_data(move |request| {
            let name = request.param("artifact_name").unwrap_or_default();
            if name.is_empty() {
                return Err(pm_api::ApiError::Message("no resource specified".to_string()).with_status(400));
            }
            let artifact = get_binary.get_file(name)
                .or_else(|_| get_intel.get_file(name))
                .map_err(|error| pm_api::ApiError::Message(error.to_string()).with_status(404))?;
            std::fs::read(artifact.path())
                .map_err(|error| pm_api::ApiError::Message(error.to_string()).with_status(500))
        }),
    )
    .map_err(|error| anyhow::anyhow!("register updates/get: {error}"))?;

    api.register_endpoint(
        pm_api::Endpoint::new("updates/apply", "Trigger updates apply event", "")
            .with_write(pm_api::PERMIT_USER)
            .with_write_method("POST")
            .with_action(move |_| {
                let binary_updater = Arc::clone(&binary_updater);
                let intel_updater = Arc::clone(&intel_updater);
                let lists = Arc::clone(&lists);
                let module = Arc::clone(&module);
                let geoip = Arc::clone(&geoip);
                let archives = archives.clone();
                let xray_slot = Arc::clone(&xray_slot);
                let profile_config = Arc::clone(&profile_config);
                let profiles_slot = Arc::clone(&profiles_slot);
                tokio::task::spawn_blocking(move || {
                    if let Some(archives) = &archives {
                        archives.enable_upgrade_lock();
                    }
                    if let Err(error) = binary_updater.upgrade() {
                        tracing::warn!(%error, "updates/binaries: upgrade failed");
                    }
                    let _ = module.handle_resources_updated(|| {
                        run_intel_update_op(&intel_updater, &geoip, || intel_updater.upgrade())
                            .map_err(|error| error.to_string())?;
                        apply_intel_update(
                            &intel_updater,
                            &lists,
                            &geoip,
                            Some(&profile_config),
                            profiles_slot.get().map(Arc::as_ref),
                        )
                    });
                    if let Some(xray) = xray_slot.get() {
                        xray.maybe_update_geodata_if_due();
                    }
                    if let Some(archives) = &archives {
                        archives.disable_upgrade_lock();
                    }
                });
                Ok("upgrade triggered".to_string())
            }),
    )
    .map_err(|error| anyhow::anyhow!("register updates/apply: {error}"))?;

    Ok(())
}

/// Runs an intel updater operation (`update_check` / `upgrade`), releasing
/// memory-mapped `.mmdb` handles on Windows first so `rename` never fails with
/// `ERROR_USER_MAPPED_FILE`, and reloading them unconditionally on drop.
fn run_intel_update_op<T>(
    updater: &pm_updates::Updater,
    geoip: &pm_geoip::GeoIp,
    op: impl FnOnce() -> T,
) -> T {
    #[cfg(windows)]
    struct ReloadGuard<'a> {
        updater: &'a pm_updates::Updater,
        geoip: &'a pm_geoip::GeoIp,
    }
    #[cfg(windows)]
    impl Drop for ReloadGuard<'_> {
        fn drop(&mut self) {
            load_geoip_databases(self.updater, self.geoip);
        }
    }
    #[cfg(windows)]
    let _guard = {
        geoip.clear();
        ReloadGuard { updater, geoip }
    };
    #[cfg(not(windows))]
    let _ = (updater, geoip);
    op()
}

/// Loads `geoipv4.mmdb` and `geoipv6.mmdb` into `geoip` from the updater index
/// or direct files inside the intel directory.
fn load_geoip_databases(updater: &pm_updates::Updater, geoip: &pm_geoip::GeoIp) {
    let cfg = updater.config();
    let base_dir = std::path::Path::new(&cfg.directory);
    for resource in [pm_geoip::V4_RESOURCE, pm_geoip::V6_RESOURCE] {
        let mut loaded = false;
        if let Ok(file) = updater.get_file(resource) {
            match geoip.replace_resource(file.path(), resource) {
                Ok(()) => loaded = true,
                Err(error) => tracing::warn!(%error, resource, "intel/geoip: failed to load database"),
            }
        }
        if !loaded {
            for candidate in [base_dir.join(resource), base_dir.join("geoip").join(resource)] {
                if candidate.is_file() {
                    match geoip.replace_resource(&candidate, resource) {
                        Ok(()) => {
                            loaded = true;
                            break;
                        }
                        Err(error) => tracing::warn!(%error, path = %candidate.display(), "intel/geoip: failed fallback load"),
                    }
                }
            }
        }
        if !loaded {
            if let Ok(entries) = std::fs::read_dir(base_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        let sub = path.join(resource);
                        if sub.is_file() && geoip.replace_resource(&sub, resource).is_ok() {
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Applies the filter list files of the current intel index, like Go
/// `performUpdate` triggered by the resource update event.
fn apply_intel_update(
    updater: &pm_updates::Updater,
    lists: &pm_intel::FilterLists,
    geoip: &pm_geoip::GeoIp,
    profile_config: Option<&pm_profile::GlobalProfileConfig>,
    profiles: Option<&crate::firewall::CoreProfiles>,
) -> std::result::Result<(), String> {
    load_geoip_databases(updater, geoip);

    let index_file = updater
        .get_file(pm_intel::LIST_INDEX_FILE)
        .map_err(|error| format!("list index not found: {error}"))?;
    let candidates: Vec<pm_updates::Artifact> = pm_intel::LIST_FILES
        .iter()
        .filter_map(|filename| updater.get_file(filename).ok())
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    pm_intel::update_filter_lists(
        lists,
        lists.cache(),
        index_file.path(),
        &index_file.version,
        candidates,
        pm_database::now(),
    )
    .map_err(|error| error.to_string())?;

    if let Some(pcfg) = profile_config {
        if let Err(error) = pcfg.refresh() {
            tracing::warn!(%error, "intel/filterlists: failed to refresh global profile config");
        }
    }
    if let Some(profs) = profiles {
        if let Err(error) = profs.refresh() {
            tracing::warn!(%error, "intel/filterlists: failed to refresh local profiles");
        }
    }
    let _ = lists.cache().shrink_memory();
    crate::trim_process_memory();

    Ok(())
}

/// Waits for a shutdown signal (SIGINT/SIGTERM, or Windows control signals).
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(windows)]
    let terminate = async {
        let mut ctrl_break = tokio::signal::windows::ctrl_break().ok();
        let mut ctrl_close = tokio::signal::windows::ctrl_close().ok();
        let mut ctrl_shutdown = tokio::signal::windows::ctrl_shutdown().ok();
        tokio::select! {
            _ = async {
                if let Some(cb) = ctrl_break.as_mut() {
                    cb.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(cc) = ctrl_close.as_mut() {
                    cc.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(cs) = ctrl_shutdown.as_mut() {
                    cs.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    };

    #[cfg(not(any(unix, windows)))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

/// Runs database maintenance until the service stops.
struct CoreHistoryRetention {
    profiles: Arc<crate::firewall::CoreProfiles>,
    config: Arc<Config>,
}

impl pm_netquery::workers::HistoryRetention for CoreHistoryRetention {
    fn local_profile_keep_days(&self, profile_id: &str) -> Option<i64> {
        self.profiles
            .layered_for_id(profile_id)
            .map(|lp| lp.keep_history())
    }

    fn global_keep_days(&self) -> i64 {
        self.config.get_as_int("history/keep", 30)()
    }
}

async fn maintenance(databases: Arc<Databases>, geoip: Arc<pm_geoip::GeoIp>) {
    geoip.trim_mapped_pages();
    let _ = databases.shrink_memory();
    crate::trim_process_memory();
    let mut interval = tokio::time::interval(Duration::from_secs(5 * 60));
    loop {
        interval.tick().await;
        if let Err(error) = databases.maintain_record_states() {
            tracing::warn!(%error, "database maintenance failed");
        }
        if let Err(error) = databases.maintain() {
            tracing::warn!(%error, "database vacuum failed");
        }
        geoip.trim_mapped_pages();
        let _ = databases.shrink_memory();
        crate::trim_process_memory();
    }
}
