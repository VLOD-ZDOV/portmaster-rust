# Rust Crates (`crates/`)

All Rust workspace crates that make up the Portmaster core (`portmaster-core-rs`).

## Core & Packet Filtering

| Crate | Purpose |
|---|---|
| `pm-core` | Main service daemon binary (`portmaster-core-rs`), wiring together firewall, DNS, API, Xray, Anti-DPI, and updates. |
| `pm-firewall` | Verdict engine, rule evaluation, DNS filter integration, and connection lifecycle. |
| `pm-interception` | OS packet capture and verdict enforcement (`NFQUEUE`/conntrack on Linux, WFP kext on Windows). |
| `pm-winkext` | Windows kernel driver (`PortmasterKext.sys`) client protocol and service control. |
| `pm-winplatform` | Windows IP Helper process lookup and platform utilities. |
| `pm-process` | Cross-platform process attribution, binary metadata, and hot-PID caching. |
| `pm-profile` | Application profile storage, layering, merging, and path matching. |

## Proxy, Split Tunneling & Anti-DPI

| Crate | Purpose |
|---|---|
| `pm-xray` | `xray-rust` lifecycle, subscription/HWID management, URI/JSON parsing (VLESS, VMess, Trojan, Shadowsocks, Hysteria2, TUIC v5, AnyTLS, WireGuard), `.srs` & geodata routing. |
| `pm-splittun` | Per-app and per-domain split tunneling routing layer. |
| `pm-proxy` | Local TCP/UDP redirect proxy bridging intercepted flows to Xray or Anti-DPI. |
| `pm-zapret` | Anti-DPI subsystem: built-in safe-Rust userspace engine (`native_dpi`: TLS padding, TLSRec, TCP split/disorder, OOB, MSS/SndBuf, UDP fakes), ByeDPI (`ciadpi`), Zapret v2, Flowseal, auto-tuner, and watchdog. |

## DNS, Network & Intel

| Crate | Purpose |
|---|---|
| `pm-nameserver` | Local DNS proxy server with caching and split-horizon support. |
| `pm-resolver` | Upstream DoT / DoH / plain DNS resolvers and DNSSEC helpers. |
| `pm-dnsmonitor` | OS DNS configuration monitoring. |
| `pm-network` | Connection state machine, entities, and bandwidth tracking. |
| `pm-netenv` | Network interface, gateway, and IPv4/IPv6 environment tracking. |
| `pm-netstate` | Active OS socket table lookup (`SOCK_DIAG` on Linux, IP Helper on Windows). |
| `pm-netutils` | IP/CIDR, domain, and protocol helper utilities. |
| `pm-endpoints` | Endpoint/domain/IP matching rules (`+` / `-` policies). |
| `pm-intel` | Filter lists, GeoIP integration, and domain intelligence. |
| `pm-geoip` | MaxMind / GeoIP lookup and ASN metadata. |

## Storage, API, Updates & Utilities

| Crate | Purpose |
|---|---|
| `pm-api` / `pm-api-client` | HTTP & WebSocket API server (PortAPI) and client library. |
| `pm-database` | Local key-value/record store (`core:`, `xray:`, `zapret:`, etc.) with subscriptions. |
| `pm-netquery` | SQLite-backed live and historical connection database + query engine. |
| `pm-config` | Hierarchical configuration registry and option validation. |
| `pm-models` | Shared API/UI data models (also consumed by WASM UI). |
| `pm-notifications` / `pm-broadcasts` | Interactive connection prompts, alerts, and update notices. |
| `pm-updates` / `pm-updatemgr` | GitHub release checks and intel/binary resource updater. |
| `pm-control` / `pm-status` / `pm-metrics` / `pm-debug` | Runtime status, health, metrics, and diagnostics. |
| `pm-record` / `pm-sync` / `pm-mgr` / `pm-runtime` / `pm-migration` | Record serialization, synchronization, module manager, and migrations. |
| `pm-compat` / `pm-dsd` / `pm-interop` / `pm-jess` / `pm-log` / `pm-query` / `pm-rng` / `pm-utils` / `pm-apprise` | Compatibility shims, encoding, cryptography, logging, and shared helpers. |

## Testing

Always redirect Cargo build artifacts out of the workspace:

```bash
CARGO_TARGET_DIR=/tmp/cargo-target cargo test -p pm-core -p pm-xray -p pm-zapret
```
