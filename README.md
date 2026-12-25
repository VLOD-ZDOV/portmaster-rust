# Portmaster (Rust Core & Unlocked Edition)

[![CI](https://github.com/VLOD-ZDOV/portmaster-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/VLOD-ZDOV/portmaster-rust/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/VLOD-ZDOV/portmaster-rust?include_prereleases)](https://github.com/VLOD-ZDOV/portmaster-rust/releases/latest)
[![License](https://img.shields.io/badge/license-GPL--3.0-blue.svg)](LICENSE)

An advanced, privacy-first application firewall and traffic controller for Linux and Windows.

This fork modernizes Portmaster by introducing a high-performance **Rust Core** (`pm-core`), unlocking all features locally with zero external account dependencies, and integrating the **Xray proxy engine** and **Zapret 2** for application-level split tunneling and circumvention.

---

## Key Features & Highlights

- **Pure Rust Core (`portmaster-core-rs`)**:
  Rewritten from the ground up in Rust (`crates/pm-*`) for minimal memory footprint, blazing speed, and memory safety. Both the new Rust core and the legacy Go core are supported.
- **Integrated Xray Proxy Engine (`pm-xray` & `pm-splittun`)**:
  Route individual applications, domains, or traffic scopes through your own VLESS (Reality/Vision), Shadowsocks, Trojan, or SOCKS5 proxies without needing external TUN adapters.
- **100% Unlocked & Local**:
  No Safing account, sign-in, or subscription required. Network history recording, per-app bandwidth accounting, and advanced filter rules operate completely offline.
- **Cross-Platform Interception**:
  - **Linux**: Intercepts packets via `NFQUEUE` with `iptables` rules and kernel process resolution via `/proc`.
  - **Windows**: Deep packet inspection and connection verdict handling via the Windows Filtering Platform (WFP) kernel driver (`PortmasterKext.sys`) and IP Helper API.
- **Encrypted DNS**:
  Built-in DNS proxy supporting DNS-over-TLS (DoT) and DNS-over-HTTPS (DoH) with split-horizon routing and blocklist enforcement.
- **Modern UI Options**:
  - **Qt 6 Native UI (`portmaster-qt`)**: Native C++/QML desktop application with Dashboard, live network monitor, per-app controls, and full V2Ray/Xray node editor.
  - Full-featured Angular desktop UI with unlocked settings and proxy routing controls.
  - Experimental ultra-lightweight Leptos/WASM web dashboard (`pilot/leptos/web`).

---

## Qt 6 Native Interface

| Dashboard & Activity Timeline | Xray Routing & Node Editor |
|---|---|
| ![Qt Dashboard](assets/screenshots/qt-dashboard.png) | ![Qt Xray Node Editor](assets/screenshots/qt-node-editor.png) |

---

## Local Loopback Latency

![Local loopback latency benchmark](assets/benchmarks/local-latency.svg)

| Mode | New TCP connect (median) | connect p95 | Established echo RTT |
|---|---:|---:|---:|
| Direct loopback (no core) | 4.7 µs | 6.3 µs | 4.0 µs |
| Rust core (`SOCK_DIAG` + Hot-PID) | ~0.1 ms (98 µs) | 190 µs | 6.5 µs |
| Rust core (legacy `/proc` table) | 10.0 ms | 10.4 ms | 6.5 µs |
| Go core | 21.2 ms | 21.7 ms | 6.4 µs |

Direct loopback, legacy `/proc`, and Go core rows were measured with a C echo client in a Linux network namespace (300 iterations, median; lower is better). On Linux, outbound TCP socket lookup now uses an O(1) `NETLINK_SOCK_DIAG` exact query with a hot-PID MRU cache instead of full `/proc/net/tcp` dumps and the 10 ms `MIN_DURATION_BETWEEN_TABLE_UPDATES` sleep (`pm-netstate` release benchmark: 98 µs median, 190 µs p95, 48 µs min across 100 new TCP connections). Established connections are unaffected (~6.5 µs). After stopping the core, connect latency returns to ~5 µs.

---

## Quick Installation & Patcher

If you already have Portmaster installed or want to switch your installation to the Rust Core and modern UI, run the one-liner for your platform:

### Linux (One-Liner)

```bash
curl -fsSL https://raw.githubusercontent.com/VLOD-ZDOV/portmaster-rust/main/scripts/patch-portmaster.sh | sudo bash
```

*Options:*
- Switch to Go core: `sudo ./scripts/patch-portmaster.sh --core go`
- Restore previous installation: `sudo ./scripts/patch-portmaster.sh --restore`

### Windows (PowerShell Administrator)

```powershell
irm https://raw.githubusercontent.com/VLOD-ZDOV/portmaster-rust/main/scripts/patch-portmaster.ps1 | iex
```

*Options:*
- Switch to Go core: `.\scripts\patch-portmaster.ps1 -Core go`
- Restore previous installation: `.\scripts\patch-portmaster.ps1 -Restore`

---

## Changes in v2.2.64

- Linux **All presets** ranks compatible installed ByeDPI, Zapret v2 and Flowseal profiles together. Adaptive mode still targets the engine selected in the toolbar.
- Linux can run different engines for different applications. In Qt, disable auto-apply if you want to leave the global strategy alone, then choose **For app** beside a passing result. Choosing an app replaces its custom arguments and enables its rule. You can also pick an installed preset from the app details.
- Discord Voice now recognises active Vesktop connections. You can join before starting the search. HTTPS checks start immediately.

## Changes in v2.2.63

- Linux can import Flowseal v2 strategies. The adaptive search in Qt and Rust WASM supports optional QUIC and Discord Voice checks.
- Switching strategies restores the previous route on failure. Stop pauses global and application-specific slots while keeping the saved rules.
- Removing a web interface is remembered across patcher updates. The release patchers share the core executable between its two launch paths.

## Installation size and rollback

Run the local patcher with these options to skip the two optional Rust web dashboards and retain one rollback snapshot.

- Linux — `sudo bash scripts/patch-portmaster.sh --compact --keep-backups 1`
- Windows (Administrator) — `.\scripts\patch-portmaster.ps1 -Compact -KeepBackups 1`

On a fresh installation compact mode downloads the standard Angular UI and requests the Qt client. It skips Rust WASM and Pilot without removing installed copies.

In Qt Settings, select another installed interface before removing Angular or Rust WASM. Removing Rust WASM also removes its legacy Pilot fallback. The API refuses to remove the last available interface. Qt itself is managed by the installer. Use Download to reinstall a removed web interface explicitly.

Both release patchers read `ui-disabled/angular` and `ui-disabled/rust-wasm` under the Portmaster data directory. They also skip missing web bundles on upgrades from earlier versions. The built-in GitHub release checker only notifies you about new versions. A manual backup restore can bring back files from that snapshot.

The default is two completed snapshots. Rotation only covers timestamped backups marked by the new patcher. Older unmarked backups are retained. The active core shares storage with its named executable via a Linux symlink or a Windows hard link where supported.

## DPI strategy selection

In the Qt Zapret panel, choose ByeDPI, Zapret v2 or Flowseal and download the corresponding resources. On Linux, Portmaster imports Flowseal v2 profiles and uses native nfqws2 with NFQUEUE. It reads the batch files as data. The active Portmaster firewall and kernel connection accounting are required for Linux packet routing.

Choose YouTube, Discord or both. Adaptive mode runs three HTTPS checks and a page transfer of up to 32 KiB per selected service and strategy. It ranks full passes by latency and variability. It can generate two rounds of up to six unique variants from the highest ranked profiles. The generator varies supported split positions and preserves filters, ports, resources and UDP sections. Disable auto-apply to inspect the results before switching.

The tests contact the selected services. Auto-apply changes the global engine and profile. Explicit per-app choices stay separate. Linux supports up to 16 simultaneous strategy slots, including the global slot when enabled. Windows keeps the selected engine for per-app rules. Only strategies passing every requested check qualify for automatic selection. The winner is checked again after switching.

- **QUIC** requires YouTube. The test negotiates HTTP/3 (ALPN `h3`) over UDP 443 with certificate and hostname validation. It uses `www.youtube.com` or, where only the video CDN is covered, `redirector.googlevideo.com`. The result includes `quicHost`. The check verifies the handshake and does not measure video throughput.
- **Voice** requires Discord and an active Portmaster firewall. Join a channel in Discord or Vesktop and stay connected during the run. Portmaster checks active UDP connections and can also recognise [Discord IP Discovery](https://docs.discord.com/developers/topics/voice-connections#ip-discovery). It does not need your account token or record audio.
- **Live voice on Linux** temporarily routes the detected direct UDP socket through each native candidate. The call may be interrupted. A pass requires outgoing traffic through the candidate queue and new incoming bytes on the same connection. This checks two-way traffic, not audio quality. The UI displays UDP confirmation instead of presenting the observation interval as ping.
- **Proxied voice** uses a matching Discovery reply or a [STUN Binding](https://www.rfc-editor.org/rfc/rfc8489.html) response. Some WebRTC servers require authenticated ICE and will not answer a standalone STUN request. Missing traffic, an unconfirmed response or an unsupported port cannot qualify a strategy for auto-apply. Watchdog switching stays disabled for voice results.
- Both UDP tests are opt-in. On Linux the native tests require traffic through the candidate queue. ByeDPI tests use SOCKS5 UDP ASSOCIATE. On Windows native WinDivert strategies can affect other applications during the test.

On Linux, sending `"mode":"presets"` tests all installed engines compatible with the requested services. Status reports `flavor` as `all` and each result identifies its own engine. The `voiceState` field tracks detection and verification.

To supply a seed, send an authenticated POST to `/api/v1/zapret/autotune/start` with this body.

```json
{"flavor":"flowseal","mode":"adaptive","youtube":true,"discord":true,"quic":true,"voice":false,"autoApply":false,"seed":1234}
```

The status endpoint at `/api/v1/zapret/autotune/status` reports the seed, generation and results. Replaying a seed also requires the same initial profiles and parent rankings. Changing network conditions can change the next generation.

## Architecture Overview

```
                      ┌──────────────────────────────────────┐
                      │          Portmaster UI               │
                      │  (Angular / Tauri / Leptos Pilot)    │
                      └──────────────────┬───────────────────┘
                                         │ REST / WebSocket API
                                         ▼
                      ┌──────────────────────────────────────┐
                      │    Portmaster Core (Rust / Go)       │
                      │ ┌──────────────┐    ┌──────────────┐ │
                      │ │  pm-firewall │    │  pm-resolver │ │
                      │ └──────┬───────┘    └──────────────┘ │
                      │        │                             │
                      │ ┌──────▼───────┐    ┌──────────────┐ │
                      │ │ pm-splittun  │───►│   pm-xray    │ │
                      │ └──────────────┘    └──────┬───────┘ │
                      └─────────┬──────────────────┼─────────┘
                                │                  │
         ┌──────────────────────┴────────┐         │ Upstream Proxy
         ▼                               ▼         ▼ (VLESS / SS / Trojan)
 ┌──────────────┐                 ┌──────────────┐
 │ Linux Filter │                 │ Windows WFP  │
 │ (NFQUEUE)    │                 │ (KEXT Driver)│
 └──────────────┘                 └──────────────┘
```

### Workspace Crates

| Crate | Description |
|---|---|
| `pm-core` | Application entry point, service manager, and lifecycle orchestration |
| `pm-firewall` | Connection tracking, verdict pipeline, and rule evaluation engine |
| `pm-splittun` | Split tunneling controller directing traffic between local filter and proxy |
| `pm-xray` | Embedded Xray proxy client runtime and configuration manager |
| `pm-resolver` | Secure DNS engine supporting DoH, DoT, blocklists, and caching |
| `pm-winkext` | Windows Filtering Platform (WFP) kernel extension driver interface |
| `pm-network` | Process detection, connection state table, and socket mapper |
| `pm-database` | Local SQLite database storage for connections, history, and metrics |

---

## Building from Source

### Prerequisites

- **Rust**: 1.94+ (`rustup default stable`)
- **Go**: 1.22+ (if building the legacy Go core)
- **Node.js**: 18+ & `npm` (for the Angular desktop UI)

### Build Rust Core

```bash
# Build native release binary
cargo build --release -p pm-core --bin portmaster-core-rs

# Result binary:
# Linux:   target/release/portmaster-core-rs
# Windows: target/release/portmaster-core-rs.exe
```

### Build UI Bundle

```bash
cd desktop/angular
npm ci --legacy-peer-deps
npm run build-libs
npx ng build --configuration production --base-href /ui/modules/portmaster/ portmaster

# Pack bundle
cd dist && zip -r ../../../portmaster.zip .
```

---

## Switching Between Cores on Linux

The system service can be toggled at any time using the bundled switcher:

```bash
# Check active core
sudo ./packaging/linux/portmaster-core-switch.sh status

# Switch to Rust core
sudo ./packaging/linux/portmaster-core-switch.sh rust

# Switch to Go core
sudo ./packaging/linux/portmaster-core-switch.sh go
```

---

## License

This project is licensed under the [GPL-3.0 License](LICENSE).
Portions derived from the upstream project are Copyright (c) Safing ICS Technologies GmbH.
All modifications and Rust core implementation are released under the same open-source terms.
