# Desktop & Web Interfaces (`desktop/`)

All graphical frontends that connect to `portmaster-core-rs` over the local HTTP/WebSocket API (`127.0.0.1:817` or Unix domain socket).

| Directory | UI Flavor | Notes |
|---|---|---|
| `qt-ui/` | **Qt 6 / QML Native Desktop** | Primary low-RAM native desktop client (C++20 + QML) with built-in system tray, world map, Xray VPN, Anti-DPI, and live monitor. |
| `rust-ui/` | **Rust WASM (Leptos)** | Lightweight WebAssembly web UI served at `/rust/` by `pm-core`. |
| `angular/` | **Classic Angular Web UI** | Legacy web frontend (optional install via `portmaster.zip`, served at `/ui/modules/portmaster/`). |
| `tauri/` | **Tauri Tray Wrapper** | Optional desktop tray/webview shell (`portmaster` binary). |
