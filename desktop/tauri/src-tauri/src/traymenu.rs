use std::ops::Deref;
use std::sync::atomic::AtomicBool;
use std::sync::RwLock;
use std::{sync::atomic::Ordering};
use chrono::{DateTime, Local};

use log::{debug, error};
use tauri::{
    image::Image,
    menu::{
        CheckMenuItemBuilder, Menu, MenuBuilder, MenuItemBuilder, PredefinedMenuItem,
        SubmenuBuilder,
    },
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder},
    Manager, Wry,
};
use tauri_plugin_window_state::{AppHandleExt, StateFlags};

use crate::config;
use crate::{
    portapi::{
        client::PortAPI,
        message::{ParseError},
        models::{
            config::BooleanValue,
            spn::SPNStatus,
            system_status_types::{self, SystemStatus},
        },
        types::{Request, Response},
    },
    portmaster::PortmasterExt,
    window::{create_main_window, may_navigate_to_ui, open_window, open_window_target},
};

pub type AppIcon = TrayIcon<Wry>;
pub type ContextMenu = Menu<Wry>;

static SPN_STATE: AtomicBool = AtomicBool::new(false);
static SPN_USE_STATE: AtomicBool = AtomicBool::new(false);
pub(crate) const DEFAULT_UI_FLAVOR: &str = if cfg!(windows) { "angular" } else { "qt" };
pub(crate) static ACTIVE_UI_IS_QT: AtomicBool = AtomicBool::new(!cfg!(windows));
static ACTIVE_UI_IS_RUST: AtomicBool = AtomicBool::new(false);

#[derive(Copy, Clone)]
enum IconColor {
    Red,
    Green,
    Blue,
    Yellow,
}

static CURRENT_ICON_COLOR: RwLock<IconColor> = RwLock::new(IconColor::Red);
pub static USER_THEME: RwLock<dark_light::Mode> = RwLock::new(dark_light::Mode::Unspecified);
const OPEN_KEY: &str = "open";
const OPEN_ANGULAR_KEY: &str = "open_angular";
const OPEN_RUST_KEY: &str = "open_rust";
const OPEN_QT_KEY: &str = "open_qt";
const OPEN_BROWSER_KEY: &str = "open_browser";
const EXIT_UI_KEY: &str = "exit_ui";
const SPN_STATUS_KEY: &str = "spn_status";
const SPN_BUTTON_KEY: &str = "spn_toggle";
const SPN_USE_KEY: &str = "spn_route_all";
const GLOBAL_STATUS_KEY: &str = "global_status";
const SHUTDOWN_KEY: &str = "shutdown";
const SYSTEM_THEME_KEY: &str = "system_theme";
const LIGHT_THEME_KEY: &str = "light_theme";
const DARK_THEME_KEY: &str = "dark_theme";
const RELOAD_KEY: &str = "reload";
const FORCE_SHOW_KEY: &str = "force-show";

const PM_TRAY_ICON_ID: &str = "pm_icon";
const PM_TRAY_MENU_ID: &str = "pm_tray_menu";

const PAUSE_SPN_5_KEY: &str = "pause_spn_5";
const PAUSE_SPN_15_KEY: &str = "pause_spn_15";
const PAUSE_SPN_60_KEY: &str = "pause_spn_60";
const PAUSE_PM_5_KEY: &str = "pause_pm_5";
const PAUSE_PM_15_KEY: &str = "pause_pm_15";
const PAUSE_PM_60_KEY: &str = "pause_pm_60";
const RESUME_KEY: &str = "resume_all";
const PAUSE_INFO_KEY: &str = "pause_info";
const PAUSE_INFO_TIME_KEY: &str = "pause_info_time";

// Icons

/// Returns the icon theme to use: the user's choice, or the detected OS
/// theme when the user chose "System".
pub(crate) fn get_theme_mode() -> dark_light::Mode {
    let mode = if let Ok(value) = USER_THEME.read() {
        *value.deref()
    } else {
        dark_light::Mode::Unspecified
    };

    // "System" is stored as Unspecified: detect the current OS theme.
    if mode == dark_light::Mode::Unspecified {
        return dark_light::detect().unwrap_or(dark_light::Mode::Dark);
    }
    mode
}

fn get_green_icon() -> &'static [u8] {
    const LIGHT_GREEN_ICON: &[u8] =
        include_bytes!("../../../../assets/data/icons/pm_light_green_64.png");
    const DARK_GREEN_ICON: &[u8] =
        include_bytes!("../../../../assets/data/icons/pm_dark_green_64.png");

    match get_theme_mode() {
        dark_light::Mode::Light => DARK_GREEN_ICON,
        _ => LIGHT_GREEN_ICON,
    }
}

fn get_blue_icon() -> &'static [u8] {
    const LIGHT_BLUE_ICON: &[u8] =
        include_bytes!("../../../../assets/data/icons/pm_light_blue_64.png");
    const DARK_BLUE_ICON: &[u8] =
        include_bytes!("../../../../assets/data/icons/pm_dark_blue_64.png");
    match get_theme_mode() {
        dark_light::Mode::Light => DARK_BLUE_ICON,
        _ => LIGHT_BLUE_ICON,
    }
}

fn get_red_icon() -> &'static [u8] {
    const LIGHT_RED_ICON: &[u8] =
        include_bytes!("../../../../assets/data/icons/pm_light_red_64.png");
    const DARK_RED_ICON: &[u8] = include_bytes!("../../../../assets/data/icons/pm_dark_red_64.png");
    match get_theme_mode() {
        dark_light::Mode::Light => DARK_RED_ICON,
        _ => LIGHT_RED_ICON,
    }
}

fn get_yellow_icon() -> &'static [u8] {
    const LIGHT_YELLOW_ICON: &[u8] =
        include_bytes!("../../../../assets/data/icons/pm_light_yellow_64.png");
    const DARK_YELLOW_ICON: &[u8] =
        include_bytes!("../../../../assets/data/icons/pm_dark_yellow_64.png");
    match get_theme_mode() {
        dark_light::Mode::Light => DARK_YELLOW_ICON,
        _ => LIGHT_YELLOW_ICON,
    }
}

fn get_icon(icon: IconColor) -> &'static [u8] {
    match icon {
        IconColor::Red => get_red_icon(),
        IconColor::Green => get_green_icon(),
        IconColor::Blue => get_blue_icon(),
        IconColor::Yellow => get_yellow_icon(),
    }
}

pub(crate) fn find_qt_binary() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let name = "portmaster-qt.exe";
    #[cfg(not(windows))]
    let name = "portmaster-qt";

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
            #[cfg(windows)]
            {
                let p_qt = dir.join("qt").join(name);
                if p_qt.is_file() {
                    return Some(p_qt);
                }
            }
        }
    }
    #[cfg(windows)]
    {
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            let base = std::path::PathBuf::from(pf).join("Portmaster");
            for cand in [base.join("qt").join(name), base.join(name)] {
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        for p in [
            "/usr/lib/portmaster/portmaster-qt",
            "/opt/safing/portmaster/portmaster-qt",
            "/usr/local/bin/portmaster-qt",
            "/usr/bin/portmaster-qt",
        ] {
            let pb = std::path::PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    None
}

fn ui_bin_candidates() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.to_path_buf());
        }
    }
    #[cfg(windows)]
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        dirs.push(std::path::PathBuf::from(pf).join("Portmaster"));
    }
    #[cfg(not(windows))]
    {
        dirs.push(std::path::PathBuf::from("/usr/lib/portmaster"));
        dirs.push(std::path::PathBuf::from("/opt/safing/portmaster"));
    }
    dirs
}

fn is_angular_installed() -> bool {
    ui_bin_candidates()
        .iter()
        .any(|d| d.join("portmaster.zip").is_file())
}

fn is_rust_wasm_installed() -> bool {
    ui_bin_candidates().iter().any(|d| {
        d.join("rust-ui").join("index.html").is_file()
            || d.join("pilot-web").join("index.html").is_file()
    })
}

fn ui_availability_snapshot() -> (bool, bool, bool) {
    (
        is_angular_installed(),
        is_rust_wasm_installed(),
        find_qt_binary().is_some(),
    )
}

fn build_tray_menu(
    app: &tauri::AppHandle,
    status: &str,
    spn_status_text: &str,
    pause_info: &system_status_types::PauseInfo,
) -> core::result::Result<ContextMenu, Box<dyn std::error::Error>> {
    load_theme(app);

    let (angular_available, rust_available, qt_available) = ui_availability_snapshot();
    let web_available = angular_available || rust_available;

    let open_angular_btn = MenuItemBuilder::with_id(
        OPEN_ANGULAR_KEY,
        if angular_available {
            "Open Angular UI"
        } else {
            "Open Angular UI (not installed)"
        },
    )
    .enabled(angular_available)
    .build(app)?;
    let open_rust_btn = MenuItemBuilder::with_id(
        OPEN_RUST_KEY,
        if rust_available {
            "Open Rust WASM UI"
        } else {
            "Open Rust WASM UI (not installed)"
        },
    )
    .enabled(rust_available)
    .build(app)?;
    let open_qt_btn = MenuItemBuilder::with_id(
        OPEN_QT_KEY,
        if qt_available {
            "Open Qt 6 Native GUI"
        } else {
            "Open Qt 6 Native GUI (not installed)"
        },
    )
    .enabled(qt_available)
    .build(app)?;
    let open_browser_btn = MenuItemBuilder::with_id(OPEN_BROWSER_KEY, "Open in Web Browser")
        .enabled(web_available)
        .build(app)?;
    let exit_ui_btn = MenuItemBuilder::with_id(EXIT_UI_KEY, "Exit UI").build(app)?;
    let shutdown_btn = MenuItemBuilder::with_id(SHUTDOWN_KEY, "Shut Down Portmaster").build(app)?;

    // Global status
    let global_status_text = if pause_info.interception {
        format!("Status: {} (PAUSED)", status)
    } else {
        format!("Status: {}", status)
    };
    let global_status = MenuItemBuilder::with_id(GLOBAL_STATUS_KEY, global_status_text)
        .enabled(false)
        .build(app)
        .unwrap();

    // Pause items
    let (pause_status_item, pause_status_time_item, resume_item) = if pause_info.interception || pause_info.spn {
        let status_text = match (pause_info.interception, pause_info.spn) {
            (true, true) => "Portmaster and Xray VPN are paused",
            (true, false) => "Portmaster is paused", 
            (false, true) => "Xray VPN is paused",
            _ => unreachable!(), // We already checked at least one is true
        };
        let status_item = MenuItemBuilder::with_id(PAUSE_INFO_KEY, status_text).enabled(false).build(app).ok();
        
        let time_item = if let Ok(resume_time) = DateTime::parse_from_rfc3339(&pause_info.till_time) {
            let resume_time_local = resume_time.with_timezone(&Local);            
            if resume_time_local > Local::now() {
                let formatted_time = resume_time_local.format("%H:%M:%S").to_string();
                MenuItemBuilder::with_id(PAUSE_INFO_TIME_KEY, format!("Auto-resume at {}", formatted_time)).enabled(false).build(app).ok()
            } else {
                None
            }
        } else {
            None
        };
        
        let resume_item = MenuItemBuilder::with_id(RESUME_KEY, "Resume now").build(app).ok();
        (status_item, time_item, resume_item)
    } else {
        (None, None, None)
    };

    // Xray VPN connection + global routing mode
    let spn_flag = SPN_STATE.load(Ordering::Acquire);
    let effective_spn_status = match (spn_status_text, spn_flag) {
        ("disabled" | "" | "unknown", true) => "connecting",
        (other, _) => other,
    };
    let (spn_enabled, spn_button_text, spn_status_display) = match effective_spn_status {
        "connected" => (true, "Disconnect Xray VPN", "Connected"),
        "connecting" => (true, "Cancel Xray VPN", "Connecting..."),
        "failed" => (false, "Connect Xray VPN", "Failed"),
        "disabled" | "" => (false, "Connect Xray VPN", "Disconnected"),
        other => (false, "Connect Xray VPN", other),
    };

    let spn_status = MenuItemBuilder::with_id(SPN_STATUS_KEY, format!("Xray VPN: {}", spn_status_display))
        .enabled(false)
        .build(app)
        .unwrap();
    let spn_button = MenuItemBuilder::with_id(SPN_BUTTON_KEY, spn_button_text)
        .build(app)
        .unwrap();
    let spn_use_item = CheckMenuItemBuilder::with_id(SPN_USE_KEY, "Route All Apps via Xray VPN")
        .checked(SPN_USE_STATE.load(Ordering::Acquire))
        .build(app)?;

    // Setup Icon theme submenu
    let system_theme = MenuItemBuilder::with_id(SYSTEM_THEME_KEY, "System")
        .build(app)
        .unwrap();
    let light_theme = MenuItemBuilder::with_id(LIGHT_THEME_KEY, "Light")
        .build(app)
        .unwrap();
    let dark_theme = MenuItemBuilder::with_id(DARK_THEME_KEY, "Dark")
        .build(app)
        .unwrap();
    let theme_menu = SubmenuBuilder::new(app, "Icon Theme")
        .items(&[&system_theme, &light_theme, &dark_theme])
        .build()?;


    // Setup Pause/Resume menu items
    let disabled_spn_pause = (!spn_enabled && !pause_info.spn) || pause_info.interception;
    let pause_spn_5min_item = MenuItemBuilder::with_id(PAUSE_SPN_5_KEY, "Pause Xray VPN for 5 minutes").enabled(!disabled_spn_pause).build(app)?;
    let pause_spn_15min_item = MenuItemBuilder::with_id(PAUSE_SPN_15_KEY, "Pause Xray VPN for 15 minutes").enabled(!disabled_spn_pause).build(app)?;
    let pause_spn_1hour_item = MenuItemBuilder::with_id(PAUSE_SPN_60_KEY, "Pause Xray VPN for 1 hour").enabled(!disabled_spn_pause).build(app)?;

    let pause_pm_5min_item = MenuItemBuilder::with_id(PAUSE_PM_5_KEY, "Pause for 5 minutes").build(app)?;
    let pause_pm_15min_item = MenuItemBuilder::with_id(PAUSE_PM_15_KEY, "Pause for 15 minutes").build(app)?;
    let pause_pm_1hour_item = MenuItemBuilder::with_id(PAUSE_PM_60_KEY, "Pause for 1 hour").build(app)?;

    let pause_menu =  if !spn_enabled && !pause_info.spn {
        SubmenuBuilder::new(app, "Pause")
            .items(&[
                &pause_pm_5min_item,
                &pause_pm_15min_item,
                &pause_pm_1hour_item,
            ])
            .build()?
    } else {
        SubmenuBuilder::new(app, "Pause")
            .items(&[
                &pause_spn_5min_item,
                &pause_spn_15min_item,
                &pause_spn_1hour_item,
                &PredefinedMenuItem::separator(app)?,
                &pause_pm_5min_item,
                &pause_pm_15min_item,
                &pause_pm_1hour_item,
            ])
            .build()?
    };

    /* DEV MENU
    let force_show_window = MenuItemBuilder::with_id(FORCE_SHOW_KEY, "Force Show UI").build(app)?;
    let reload_btn = MenuItemBuilder::with_id(RELOAD_KEY, "Reload User Interface").build(app)?;
    let developer_menu = SubmenuBuilder::new(app, "Developer")
        .items(&[&reload_btn, &force_show_window])
        .build()?;
    */
    
    // Assemble menu items
    let s = PredefinedMenuItem::separator(app)?;
    let mut items: Vec<&dyn tauri::menu::IsMenuItem<Wry>> = Vec::new();



    items.push(&global_status);    
    items.push(&s);

    if let Some(ref pause_status_item) = pause_status_item {
        items.push(pause_status_item);
    }
    if let Some(ref pause_status_time_item) = pause_status_time_item {
        items.push(pause_status_time_item);
    }
    if let Some(ref resume_item) = resume_item {
        items.push(resume_item);
    }
    items.push(&pause_menu);
    items.push(&s);

    items.push(&spn_status);
    items.push(&spn_button);
    items.push(&spn_use_item);
    items.push(&s);

    items.push(&theme_menu);
    items.push(&s);
    
    items.push(&open_angular_btn);
    items.push(&open_rust_btn);
    items.push(&open_qt_btn);
    items.push(&open_browser_btn);
    items.push(&s);

    items.push(&exit_ui_btn);
    items.push(&shutdown_btn);
    //items.push(&developer_menu);
    
    let menu = MenuBuilder::with_id(app, PM_TRAY_MENU_ID)
        .items(&items)
        .build()?;

    Ok(menu)
}

pub(crate) fn spawn_qt_gui_no_tray() -> bool {
    if let Some(qt_bin) = find_qt_binary() {
        match std::process::Command::new(&qt_bin).arg("--no-tray").spawn() {
            Ok(mut child) => {
                // Reap the child asynchronously so closed Qt windows never leave <defunct> zombies.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return true;
            }
            Err(err) => {
                error!("[tauri] failed to launch portmaster-qt ({}): {}", qt_bin.display(), err);
            }
        }
    }
    false
}

pub(crate) fn open_active_ui_flavor(app: &tauri::AppHandle) {
    if ACTIVE_UI_IS_QT.load(Ordering::Acquire) && spawn_qt_gui_no_tray() {
        return;
    }
    crate::portapi::client::lease_api_port_open();
    if ACTIVE_UI_IS_RUST.load(Ordering::Acquire) {
        let _ = open_window_target(app, "http://127.0.0.1:817/rust/");
    } else {
        let _ = open_window(app);
    }
}

pub fn setup_tray_menu(
    app: &mut tauri::App,
) -> core::result::Result<AppIcon, Box<dyn std::error::Error>> {
    let menu = build_tray_menu(app.handle(), "unknown", "disabled", &system_status_types::PauseInfo::default())?;

    let icon = TrayIconBuilder::with_id(PM_TRAY_ICON_ID)
        .icon(Image::from_bytes(get_red_icon()).unwrap())
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            EXIT_UI_KEY => {
                app.exit(0);
            }
            OPEN_KEY => {
                open_active_ui_flavor(app);
            }
            OPEN_ANGULAR_KEY => {
                crate::portapi::client::lease_api_port_open();
                let _ = open_window_target(app, "http://127.0.0.1:817/ui/modules/portmaster/");
            }
            OPEN_RUST_KEY => {
                crate::portapi::client::lease_api_port_open();
                let _ = open_window_target(app, "http://127.0.0.1:817/rust/");
            }
            OPEN_QT_KEY => {
                let _ = spawn_qt_gui_no_tray();
            }
            OPEN_BROWSER_KEY => {
                crate::portapi::client::lease_api_port_open();
                let _ = open::that_detached("http://127.0.0.1:817");
            }
            RELOAD_KEY => {
                if let Ok(mut win) = open_window(app) {
                    may_navigate_to_ui(&mut win, true);
                }
            }
            FORCE_SHOW_KEY => {
                match create_main_window(app) {
                    Ok(mut win) => {
                        may_navigate_to_ui(&mut win, true);
                        if let Err(err) = win.show() {
                            error!("[tauri] failed to show window: {}", err);
                        };
                    }
                    Err(err) => {
                        error!("[tauri] failed to create main window: {}", err);
                    }
                };
            }
            SPN_BUTTON_KEY => {
                let current_state = SPN_STATE.load(Ordering::Acquire);
                let target_enabled = !current_state;
                // The config subscription updates SPN_STATE (and the icon) once
                // the core accepts the change; do not show a fake state here.
                app.portmaster().set_spn_enabled(target_enabled);
            }
            SPN_USE_KEY => {
                let current = SPN_USE_STATE.load(Ordering::Acquire);
                app.portmaster().set_spn_use(!current);
            }
            SHUTDOWN_KEY => {
                app.portmaster().trigger_shutdown();
                let handle = app.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(tokio::time::Duration::from_millis(2000)).await;
                    handle.exit(0);
                    tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                    std::process::exit(0);
                });
            }
            SYSTEM_THEME_KEY => update_icon_theme(app, dark_light::Mode::Unspecified),
            DARK_THEME_KEY => update_icon_theme(app, dark_light::Mode::Dark),
            LIGHT_THEME_KEY => update_icon_theme(app, dark_light::Mode::Light),

            PAUSE_SPN_5_KEY => app.portmaster().set_pause(60*5, true),
            PAUSE_SPN_15_KEY => app.portmaster().set_pause(60*15, true),
            PAUSE_SPN_60_KEY => app.portmaster().set_pause(60*60, true),
            PAUSE_PM_5_KEY => app.portmaster().set_pause(60*5, false),
            PAUSE_PM_15_KEY => app.portmaster().set_pause(60*15, false),
            PAUSE_PM_60_KEY => app.portmaster().set_pause(60*60, false),
            RESUME_KEY => app.portmaster().set_resume(),

            other => {
                error!("unknown menu event id: {}", other);
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::Click {
                id: _,
                position: _,
                rect: _,
                button,
                button_state,
            } = event
            {
                if let (MouseButton::Left, MouseButtonState::Down) = (button, button_state) {
                    let app = tray.app_handle();
                    if let Some(win) = app.get_webview_window("main") {
                        if win.is_minimized().unwrap_or(false) {
                            let _ = win.unminimize();
                            let _ = win.show();
                            let _ = win.set_focus();
                        } else if win.is_visible().unwrap_or(false) {
                            let _ = app.save_window_state(crate::WINDOW_STATE_FLAGS_TO_SAVE);
                            let _ = win.destroy();
                            crate::portapi::client::release_api_port_lease();
                        } else {
                            open_active_ui_flavor(app);
                        }
                    } else {
                        open_active_ui_flavor(app);
                    }
                }
            }
        })
        .build(app)?;

    Ok(icon)
}

pub fn update_icon(icon: AppIcon, system_status: SystemStatus, spn_status: String) {
    // Extract the worst state type 
    let worst_state_type = system_status.worst_state
        .as_ref()
        .and_then(|ws| ws.state.state_type.clone())
        .unwrap_or(system_status_types::StateType::Undefined);

    // Determine status and icon color in a single match expression
    let (status, icon_color) = match worst_state_type {
        system_status_types::StateType::Error => ("Insecure", IconColor::Red),
        system_status_types::StateType::Warning => ("Insecure", IconColor::Yellow),
        _ => {
            let spn_flag = SPN_STATE.load(Ordering::Acquire);
            let effective_spn_status = match (spn_status.as_str(), spn_flag) {
                ("disabled" | "" | "unknown", true) => "connecting",
                (other, _) => other,
            };
            let color = match effective_spn_status {
                "connected" | "connecting" => IconColor::Blue,
                _ => IconColor::Green,
            };
            ("Secured", color)
        }
    };

    // Extract pause info from system status
    let pause_info = system_status
        .get_module_state("Control", "control:paused")
        .and_then(|state| state.data.as_ref())
        .and_then(|data| serde_json::from_value::<system_status_types::PauseInfo>(data.clone()).ok())
        .unwrap_or_default();

    // Rebuild and set the tray menu
    if let Ok(menu) = build_tray_menu(icon.app_handle(), status, spn_status.as_str(), &pause_info) {
        if let Err(err) = icon.set_menu(Some(menu)) {
            error!("failed to set menu on tray icon: {}", err);
        }
    }

    update_icon_color(&icon, icon_color);
}

pub async fn tray_handler(cli: PortAPI, app: tauri::AppHandle) {
    let icon = match app.tray_by_id(PM_TRAY_ICON_ID) {
        Some(icon) => icon,
        None => {
            error!("cancel try_handler: missing try icon");
            return;
        }
    };

    let mut system_status_subscription = match cli
        .request(Request::QuerySubscribe(
            "query runtime:system/status".to_string(),
        ))
        .await
    {
        Ok(rx) => rx,
        Err(err) => {
            error!(
                "cancel try_handler: failed to subscribe to 'runtime:system/status': {}",
                err
            );
            return;
        }
    };

    let mut spn_status_subscription = match cli
        .request(Request::QuerySubscribe(
            "query runtime:spn/status".to_string(),
        ))
        .await
    {
        Ok(rx) => rx,
        Err(err) => {
            error!(
                "cancel try_handler: failed to subscribe to 'runtime:spn/status': {}",
                err
            );
            return;
        }
    };

    let mut spn_config_subscription = match cli
        .request(Request::QuerySubscribe(
            "query config:spn/enable".to_string(),
        ))
        .await
    {
        Ok(rx) => rx,
        Err(err) => {
            error!(
                "cancel try_handler: failed to subscribe to 'config:spn/enable': {}",
                err
            );
            return;
        }
    };

    let mut spn_use_subscription = match cli
        .request(Request::QuerySubscribe(
            "query config:spn/use".to_string(),
        ))
        .await
    {
        Ok(rx) => rx,
        Err(err) => {
            error!(
                "cancel try_handler: failed to subscribe to 'config:spn/use': {}",
                err
            );
            return;
        }
    };

    let mut ui_flavor_subscription = cli
        .request(Request::QuerySubscribe(
            "query config:core/uiFlavor".to_string(),
        ))
        .await
        .ok();

    let mut portmaster_shutdown_event_subscription = match cli
        .request(Request::Subscribe(
            "query runtime:modules/core/event/shutdown".to_string(),
        ))
        .await
    {
        Ok(rx) => rx,
        Err(err) => {
            error!(
                "cancel try_handler: failed to subscribe to 'runtime:modules/core/event/shutdown': {}",
                err
            );
            return;
        }
    };

    let mut portmaster_restart_ui_proc_event_subscription = match cli
        .request(Request::Subscribe(
            "query runtime:modules/core/event/restart-ui-process".to_string(),
        ))
        .await
    {
        Ok(rx) => rx,
        Err(err) => {
            error!(
                "cancel try_handler: failed to subscribe to 'runtime:modules/core/event/restart-ui-process': {}",
                err
            );
            return;
        }
    };

    update_icon_color(&icon, IconColor::Green);

    let mut system_status = SystemStatus::default();
    let mut spn_status: String = "".to_string();
    let mut last_ui_avail = ui_availability_snapshot();
    let mut ui_check_interval = tokio::time::interval(std::time::Duration::from_secs(10));
    ui_check_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = ui_check_interval.tick() => {
                let avail = ui_availability_snapshot();
                if avail != last_ui_avail {
                    last_ui_avail = avail;
                    update_icon(icon.clone(), system_status.clone(), spn_status.clone());
                }
            },
            msg = system_status_subscription.recv() => {
                let msg = match msg {
                    Some(m) => m,
                    None => { break }
                };

                let res = match msg {
                    Response::Ok(key, payload) => Some((key, payload)),
                    Response::New(key, payload) => Some((key, payload)),
                    Response::Update(key, payload) => Some((key, payload)),
                    _ => None,
                };

                if let Some((_, payload)) = res {
                    match payload.parse::<SystemStatus>() {
                        Ok(system_status_update) => {
                            system_status.clone_from(&system_status_update);
                            update_icon(icon.clone(), system_status.clone(), spn_status.clone());
                        },
                        Err(err) => match err {
                            ParseError::Json(err) => {
                                error!("failed to parse SystemStatus: {}", err);
                            }
                            _ => {
                                error!("unknown error when parsing SystemStatus payload");
                            }
                        },
                    }
                }
            },
            msg = spn_status_subscription.recv() => {
                let msg = match msg {
                    Some(m) => m,
                    None => { break }
                };

                let res = match msg {
                    Response::Ok(key, payload) => Some((key, payload)),
                    Response::New(key, payload) => Some((key, payload)),
                    Response::Update(key, payload) => Some((key, payload)),
                    _ => None,
                };

                if let Some((_, payload)) = res {
                    match payload.parse::<SPNStatus>() {
                        Ok(value) => {
                            debug!("SPN status update: {}", value.status);
                            spn_status.clone_from(&value.status);
                            update_icon(icon.clone(), system_status.clone(), spn_status.clone());
                        },
                        Err(err) => match err {
                            ParseError::Json(err) => {
                                error!("failed to parse spn status value: {}", err)
                            },
                            _ => {
                                error!("unknown error when parsing spn status value")
                            }
                        }
                    }
                }
            },
            msg = spn_config_subscription.recv() => {
                let Some(msg) = msg else { break };
                if let Some(enabled) = parse_bool_config_response(msg) {
                    SPN_STATE.store(enabled, Ordering::Release);
                    update_icon(icon.clone(), system_status.clone(), spn_status.clone());
                }
            },
            msg = spn_use_subscription.recv() => {
                let Some(msg) = msg else { break };
                if let Some(use_all) = parse_bool_config_response(msg) {
                    SPN_USE_STATE.store(use_all, Ordering::Release);
                    update_icon(icon.clone(), system_status.clone(), spn_status.clone());
                }
            },
            Some(msg) = async {
                match ui_flavor_subscription.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Response::Ok(_, p) | Response::New(_, p) | Response::Update(_, p) = msg {
                    if let Ok(v) = p.parse::<serde_json::Value>() {
                        let val = v.get("Value").and_then(|x| x.as_str())
                            .or_else(|| v.get("DefaultValue").and_then(|x| x.as_str()))
                            .unwrap_or(DEFAULT_UI_FLAVOR);
                        let is_qt = val == "qt";
                        ACTIVE_UI_IS_QT.store(is_qt, Ordering::Release);
                        ACTIVE_UI_IS_RUST.store(val == "rust-wasm", Ordering::Release);
                        if is_qt {
                            if let Some(win) = app.get_webview_window("main") {
                                let _ = win.destroy();
                            }
                            crate::portapi::client::release_api_port_lease();
                        }
                    }
                }
            },
            msg = portmaster_shutdown_event_subscription.recv() => {
                let msg = match msg {
                    Some(m) => m,
                    None => { break }
                };
                debug!("Shutdown request received: {:?}", msg);
                match msg {
                    Response::Ok(msg, _) | Response::New(msg, _) | Response::Update(msg, _) => {
                        if let Err(err) = app.save_window_state(StateFlags::SIZE | StateFlags::POSITION) {
                            error!("failed to save window state: {}", err);
                        }
                        debug!("shutting down: {}", msg);
                        app.exit(0)
                    },
                    _ => {},
                }
            },
            msg = portmaster_restart_ui_proc_event_subscription.recv() => {
                let msg = match msg {
                    Some(m) => m,
                    None => { break }
                };

                debug!("Upgrade restart event received: {:?}", msg);
                match msg {
                    Response::Ok(_, _) | Response::New(_, _) | Response::Update(_, _) => {
                        app.portmaster().mark_restart_ui_proc_requested();
                    },
                    _ => {},
                }
            }
        }
    }

    update_icon_nostate(icon.clone());
}

fn parse_bool_config_response(msg: Response) -> Option<bool> {
    let payload = match msg {
        Response::Ok(_, payload) | Response::New(_, payload) | Response::Update(_, payload) => {
            payload
        }
        _ => return None,
    };
    match payload.parse::<BooleanValue>() {
        Ok(value) => Some(value.value.unwrap_or(false)),
        Err(err) => {
            error!("failed to parse boolean config value: {:?}", err);
            None
        }
    }
}

pub fn update_icon_nostate(icon: AppIcon) {
    update_icon_color(&icon, IconColor::Red);

    if let Ok(menu) = build_tray_menu(icon.app_handle(), "unknown",  "unknown", &system_status_types::PauseInfo::default()) {
        if let Err(err) = icon.set_menu(Some(menu)) {
            error!("failed to set menu on tray icon: {}", err);
        }
    }
}

fn update_icon_color(icon: &AppIcon, new_color: IconColor) {
    if let Ok(mut value) = CURRENT_ICON_COLOR.write() {
        *value = new_color;
    }
    _ = icon.set_icon(Some(Image::from_bytes(get_icon(new_color)).unwrap()));
}

fn update_icon_theme(app: &tauri::AppHandle, theme: dark_light::Mode) {
    if let Ok(mut value) = USER_THEME.write() {
        *value = theme;
    }
    let icon = match app.tray_by_id(PM_TRAY_ICON_ID) {
        Some(icon) => icon,
        None => {
            error!("cancel theme update: missing try icon");
            return;
        }
    };
    if let Ok(value) = CURRENT_ICON_COLOR.read() {
        _ = icon.set_icon(Some(Image::from_bytes(get_icon(*value)).unwrap()));
    }
    for (_, v) in app.webview_windows() {
        super::window::set_window_icon(&v);
    }
    save_theme(app, theme);
}

fn load_theme(app: &tauri::AppHandle) {
    match config::load(app) {
        Ok(config) => {
            let theme = match config.theme {
                config::Theme::Light => dark_light::Mode::Light,
                config::Theme::Dark => dark_light::Mode::Dark,
                config::Theme::System => dark_light::Mode::Unspecified,
            };

            if let Ok(mut value) = USER_THEME.write() {
                *value = theme;
            }
        }
        Err(err) => error!("failed to load config file: {}", err),
    }
}

fn save_theme(app: &tauri::AppHandle, mode: dark_light::Mode) {
    match config::load(app) {
        Ok(mut config) => {
            let theme = match mode {
                dark_light::Mode::Dark => config::Theme::Dark,
                dark_light::Mode::Light => config::Theme::Light,
                dark_light::Mode::Unspecified => config::Theme::System,
            };
            config.theme = theme;
            if let Err(err) = config::save(app, config) {
                error!("failed to save config file: {}", err)
            } else {
                debug!("config updated");
            }
        }
        Err(err) => error!("failed to load config file: {}", err),
    }
}
