# Portmaster Qt 6 Native Desktop UI (`desktop/qt-ui/`)

Native C++20 / Qt 6 Quick (QML) client for `portmaster-core-rs`.

## Layout

- `src/main.cpp` — Application entrypoint, single-instance IPC, GPU/software SceneGraph setup, window icon, and `--demo` / `--selfcheck` / `--screenshot` flags.
- `src/PortApiClient.{h,cpp}` — HTTP + WebSocket (PortAPI) transport over TCP (`127.0.0.1:817`) or Unix domain socket.
- `src/PortmasterBackend.{h,cpp}` — Main `QObject` bridge exposed to QML as `pm`, handling apps/connections models, system tray, Xray, Anti-DPI, settings, and cleanup/update actions.
- `qml/Main.qml` — Root window, navigation shell, and persisted `SideDash`.
- `qml/AppsView.qml` / `AppDetailView.qml` — Application list, per-app rules, Xray/Anti-DPI overrides, and stale profile cleanup drawer.
- `qml/MonitorView.qml` / `DashboardView.qml` — Live network activity monitor and traffic charts.
- `qml/XrayView.qml` / `NodeEditorModal.qml` — World map, subscriptions (with Auto/Random/Custom HWID), and node editor (VLESS, VMess, Trojan, Shadowsocks, Hysteria2, TUIC v5, AnyTLS, WireGuard).
- `qml/ZapretView.qml` — Anti-DPI engine switcher, strategy matrix, auto-tuner, and watchdog controls.
- `qml/SettingsView.qml` — Global settings, UI flavor switcher, and self-update command drawer.
- `qml/PmWheelHelper.qml` — Accelerated smooth mouse-wheel and touchpad scrolling helper.
- `cfg_i18n.json` — Localized setting labels and descriptions (RU/EN).

## Build & Self-Check

```bash
cmake -S desktop/qt-ui -B /tmp/qt-ui-build -DCMAKE_BUILD_TYPE=Release
cmake --build /tmp/qt-ui-build -j
QT_QPA_PLATFORM=offscreen /tmp/qt-ui-build/portmaster-qt --demo --selfcheck
```
