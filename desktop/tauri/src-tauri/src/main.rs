// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{env, time::Duration};

use tauri::{AppHandle, Emitter, Listener, Manager, RunEvent, WindowEvent};

// Library crates
mod portapi;
mod service;

#[cfg(target_os = "linux")]
mod xdg;

// Linux-only workarounds for WebKitGTK/NVIDIA/Wayland crashes.
// Kept in its own module so it can be adjusted or removed independently.
#[cfg(target_os = "linux")]
mod linux_graphics_workarounds;

// Windows-only: compile-time guard for the patched tao dependency (random UI
// crash fix, issues #2185 / #2255) and a debug-only stress test for it.
#[cfg(target_os = "windows")]
mod windows_tao_patch;

// App modules
mod cli;
mod config;
mod portmaster;
mod traymenu;
mod window;
mod commands;
mod relaunch;

use log::{debug, error, info};
use portmaster::PortmasterExt;
use tauri_plugin_log::RotationStrategy;
use traymenu::setup_tray_menu;
use window::{close_splash_window, hide_splash_window, create_debounced_window_state_saver};
use tauri_plugin_window_state::{AppHandleExt, StateFlags};


#[macro_use]
extern crate lazy_static;

const FALLBACK_TO_OLD_UI_EXIT_CODE: i32 = 77;


// Window state configuration: save all properties except visibility to avoid 
// interference with the "--background" command line argument
pub(crate) const WINDOW_STATE_FLAGS_TO_SAVE: StateFlags = StateFlags::from_bits_truncate(
    StateFlags::all().bits() & !StateFlags::VISIBLE.bits()
);
// Default timeout for debounced window state saving
const WINDOW_STATE_SAVE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, serde::Serialize)]
struct Payload {
    args: Vec<String>,
    cwd: String,
}

struct WsHandler {
    handle: AppHandle,
    background: bool,

    is_first_connect: bool,
}

impl portmaster::Handler for WsHandler {
    fn name(&self) -> String {
        "main-handler".to_string()
    }

    fn on_connect(&mut self, cli: portapi::client::PortAPI) {
        info!("connection established, creating main window");

        // If an restart-ui-process was observed before disconnect (e.g. on upgrade),
        // relaunch the UI process now that the core is reachable again.
        if self.handle.portmaster().consume_restart_ui_proc_requested() {
            info!("restart-ui-process pending, relaunching UI process");
            match relaunch::request_ui_relaunch() {
                Ok(()) => {
                    self.handle.exit(0);
                    return;
                }
                Err(err) => {
                    error!("failed to relaunch UI process after upgrade: {}", err);
                    error!("continuing with current UI process");
                }
            }
        }

        // we successfully connected to Portmaster. Set is_first_connect to false
        // so we don't show the splash-screen when we loose connection.
        self.is_first_connect = false;

        // The order is important. If all current windows are destroyed tauri will exit.
        // First create the main ui window then destroy the splash screen.

        // Hide and close splash screen first; never spawn a hidden 400+ MB WebKit
        // main window in background mode or when Qt native UI is active.
        if let Err(err) = hide_splash_window(&self.handle) {
            error!("failed to close splash window: {}", err);
        }
        if let Err(err) = close_splash_window(&self.handle) {
            error!("failed to close splash window: {}", err);
        }

        let handle_ui = self.handle.clone();
        let cli_ui = cli.clone();
        let background = self.background;
        tauri::async_runtime::spawn(async move {
            let mut flavor = traymenu::DEFAULT_UI_FLAVOR.to_string();
            if let Ok(mut rx) = cli_ui.request(portapi::types::Request::Get("config:core/uiFlavor".to_string())).await {
                if let Some(portapi::types::Response::Ok(_, payload)) = rx.recv().await {
                    if let Ok(v) = payload.parse::<serde_json::Value>() {
                        flavor = v.get("Value").and_then(|x| x.as_str())
                            .or_else(|| v.get("DefaultValue").and_then(|x| x.as_str()))
                            .unwrap_or(traymenu::DEFAULT_UI_FLAVOR)
                            .to_string();
                    }
                }
            }
            traymenu::ACTIVE_UI_IS_QT.store(flavor == "qt", std::sync::atomic::Ordering::Release);
            if flavor == "qt" && traymenu::find_qt_binary().is_some() {
                if let Some(win) = handle_ui.get_webview_window("main") {
                    let _ = win.destroy();
                }
                portapi::client::release_api_port_lease();
                if !background {
                    let _ = traymenu::spawn_qt_gui_no_tray();
                }
            } else if !background {
                traymenu::open_active_ui_flavor(&handle_ui);
            }
        });

        // Cancel the previous tray handler task if it exists
        let portmaster = self.handle.portmaster();
        if let Ok(mut task_guard) = portmaster.tray_handler_task.lock() {
            if let Some(old_task) = task_guard.take() {
                debug!("Aborting previous tray handler task");
                old_task.abort();
            }

            // Start new tray handler and store the task handle
            let handle = self.handle.clone();
            let task = tauri::async_runtime::spawn(async move {
                traymenu::tray_handler(cli, handle).await;
            });
            *task_guard = Some(task);
        }
    }

    fn on_disconnect(&mut self) {
        // if we're not running in background and this was the first connection attempt
        // then display the splash-screen.
        //
        // Once we had a successful connection the splash-screen will not be shown anymore
        // since there's already a main window with the angular application.
        if !self.background && self.is_first_connect {
            self.is_first_connect = false;
            if traymenu::ACTIVE_UI_IS_QT.load(std::sync::atomic::Ordering::Acquire)
                && traymenu::spawn_qt_gui_no_tray()
            {
                return;
            }
            let _ = window::create_splash_window(&self.handle.clone());
        }
    }
}

fn show_webview_not_installed_dialog() -> i32 {
    use rfd::MessageDialog;

    let result = MessageDialog::new()
        .set_title("Portmaster")
        .set_description("Webkit is not installed. Please install it and run portmaster again")
        .set_buttons(rfd::MessageButtons::OkCancelCustom(
            "Go to install page".to_owned(),
            "Use old UI".to_owned(),
        ))
        .show();
    println!("{:?}", result);
    if let rfd::MessageDialogResult::Custom(result) = result {
        if result.eq("Go to install page") {
            _ = open::that("https://wiki.safing.io/en/Portmaster/Install/Webview");
            std::thread::sleep(Duration::from_secs(2));
            return 0;
        }
    }

    FALLBACK_TO_OLD_UI_EXIT_CODE
}

fn main() {
    // Must run first: adjusts the process environment before any GTK/EGL/WebKit
    // initialisation and before any thread exists. The logger is not ready yet,
    // so the returned messages are logged from the setup hook below.
    #[cfg(target_os = "linux")]
    let graphics_workaround_messages = linux_graphics_workarounds::apply();

    relaunch::run_relaunch_helper_if_requested();

    if tauri::webview_version().is_err() && traymenu::find_qt_binary().is_none() {
        std::process::exit(show_webview_not_installed_dialog());
    }

    let cli_args = cli::parse(std::env::args());

    // TODO(vladimir): Support for other log targets?
    #[cfg(target_os = "linux")]
    let log_target = tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout);
    // let log_target = if let Some(data_dir) = cli_args.data {
    //     tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Folder {
    //         path: Path::new(&format!("{}/logs/app2", data_dir)).into(),
    //         file_name: None,
    //     })
    // } else {
    // };

    // TODO(vladimir): Permission for logs/app2 folder are not guaranteed. Use the default location for now.
    #[cfg(target_os = "windows")]
    let log_target = if let Some(_) = cli_args.data {
        tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir { file_name: None })
    } else {
        tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout)
    };

    // Create a single HTTP client that:
    // - Pools and reuses connections for better performance
    // - Is exposed to UI through 'send_tauri_http_request()' command
    // - Such requests execute directly from the Tauri app binary, not from the WebView process
    let http_client = commands::tauri_http::create_http_client();

    let app = tauri::Builder::default()
        // make HTTP client accessible in commands ('send_tauri_http_request()')
        .manage(http_client) 
        .plugin(tauri_plugin_websocket::init())
        // Shell plugin for open_external support
        .plugin(tauri_plugin_shell::init())
        // Initialize Logging plugin.
        .plugin(
            tauri_plugin_log::Builder::default()
                .level(cli_args.log_level)
                .rotation_strategy(RotationStrategy::KeepAll)
                .clear_targets()
                .target(log_target)
                .build(),
        )
        // Clipboard support
        .plugin(tauri_plugin_clipboard_manager::init())
        // Dialog (Save/Open) support
        .plugin(tauri_plugin_dialog::init())
        // OS Version and Architecture support
        .plugin(tauri_plugin_os::init())
        // Initialize save windows state plugin.
        .plugin(tauri_plugin_window_state::Builder::default()
            // Don't save visibility state, so it will not interfere with "--background" command line argument 
            .with_state_flags(WINDOW_STATE_FLAGS_TO_SAVE) 
            // Don't save splash window state
            .with_denylist(&["splash",])
            .build())
        // Single instance guard
        .plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
            // Do not pop the window when secondary invocation asks for background/tray mode.
            if argv.iter().any(|arg| arg == "--background") {
                return;
            }
            // Send info to already running instance.
            let _ = app.emit("single-instance", Payload { args: argv, cwd });
        }))
        // Notification support
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            portmaster::commands::get_app_info,
            portmaster::commands::get_service_manager_status,
            portmaster::commands::start_service,
            portmaster::commands::get_state,
            portmaster::commands::set_state,
            portmaster::commands::should_show,
            portmaster::commands::should_handle_prompts,
            portmaster::commands::exit_ui,
            portmaster::commands::shutdown_app,
            commands::tauri_http::send_tauri_http_request,
            commands::open_dir::open_dir,
        ])
        // Setup the app an any listeners
        .setup(move |app| {
            #[cfg(target_os = "linux")]
            for msg in &graphics_workaround_messages {
                info!("{}", msg);
            }

            setup_tray_menu(app)?;

            // Debug builds only, enabled with --verify-tao-patch; no-op otherwise.
            #[cfg(target_os = "windows")]
            windows_tao_patch::maybe_start_handle_clone_stress_test(app.handle());

            portmaster::setup(app.handle().clone());
            // Setup the single-instance event listener that will create/focus the main window
            // or the splash-screen.
            let handle = app.handle().clone();
            app.listen_any("single-instance", move |_event| {
                traymenu::open_active_ui_flavor(&handle);
            });

            // Handle cli flags:
            app.portmaster()
                .set_show_after_bootstrap(!cli_args.background);
            app.portmaster()
                .with_notification_support(cli_args.with_notifications);
            app.portmaster()
                .with_connection_prompts(cli_args.with_prompts);

            // prepare a custom portmaster plugin handler that will show the splash-screen
            // (if not in --background) and launch the tray-icon handler.
            let handler = WsHandler {
                handle: app.handle().clone(),
                background: cli_args.background,
                is_first_connect: true,
            };

            // register the custom handler
            app.portmaster().register_handler(handler);

            // Setup window state saving on move/resize events with debouncing
            let save_trigger = create_debounced_window_state_saver(app, 
                WINDOW_STATE_FLAGS_TO_SAVE, 
                WINDOW_STATE_SAVE_TIMEOUT);
            let tx_move = save_trigger.clone();
            let tx_resize = save_trigger;
            app.listen_any("tauri://move",   move |_event| { let _ = tx_move.try_send(()); });
            app.listen_any("tauri://resize", move |_event| { let _ = tx_resize.try_send(()); });

            Ok(())
        })
        .any_thread()
        .build(tauri::generate_context!())
        .expect("error while running tauri application");

    app.run(|handle, e| {
        match e {
            RunEvent::WindowEvent { label, event, .. } => {
                if label != "main" {
                    // We only have one window at most so any other label is unexpected
                    return;
                }

                // Close hides/unloads the webview into the tray, not exits the
                // UI process: destroy the window and let `ExitRequested`
                // (code=None) keep the tray alive.
                if let WindowEvent::CloseRequested { api, .. } = event {
                    debug!(
                        "window (label={}) close request received",
                        label
                    );

                    // Manually save the window state on close attempt.
                    let _ = handle.save_window_state(WINDOW_STATE_FLAGS_TO_SAVE);

                    // If backend is not reachable (disconnected or shut down), exit the UI process completely
                    if !handle.portmaster().is_reachable() {
                        log::info!("[tauri] backend is not reachable on close request; exiting UI process");
                        handle.exit(0);
                        std::thread::spawn(|| {
                            std::thread::sleep(std::time::Duration::from_millis(300));
                            std::process::exit(0);
                        });
                        return;
                    }

                    api.prevent_close();
                    if let Some(window) = handle.get_webview_window(label.as_str()) {
                        // Save window state and destroy window on close to completely unload WebKit/WebView and free RAM.
                        let _ = handle.save_window_state(WINDOW_STATE_FLAGS_TO_SAVE);
                        let _ = window.destroy();
                        portapi::client::release_api_port_lease();
                    } else {
                        error!("window was None");
                    }
                }
            }
            RunEvent::ExitRequested { api, code, .. } => {
                // `app.exit(code)` is explicit and must proceed; destroying the
                // last window reports no exit code and must leave the tray alive.
                if code.is_none() {
                    api.prevent_exit();
                    return;
                }
                debug!("Application exit requested, shutting down websocket");
                portmaster::websocket::shutdown_websocket();
            }
            _ => {}
        }
    });
}
