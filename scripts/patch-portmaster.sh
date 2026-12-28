#!/usr/bin/env bash
#
# Portmaster Patcher / Installer for Linux
# Replaces or upgrades the Portmaster core with the Rust core (pm-core)
# and modern unlocked web UI with Xray proxy integration.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/VLOD-ZDOV/portmaster-rust/main/scripts/patch-portmaster.sh | sudo bash
#   sudo ./scripts/patch-portmaster.sh [--core rs|go] [--tag latest|<version>] [--compact] [--keep-backups 2] [--restore|--uninstall [--purge]]
#
set -euo pipefail

REPO="VLOD-ZDOV/portmaster-rust"
TARGET_CORE="rs"
TAG="latest"
ACTION="patch"
PURGE="0"
COMPACT=0
WITH_ANGULAR=0
KEEP_BACKUPS=1

while [[ $# -gt 0 ]]; do
  case "$1" in
    --compact)
      COMPACT=1
      shift
      ;;
    --with-angular)
      WITH_ANGULAR=1
      shift
      ;;
    --keep-backups)
      [[ $# -ge 2 && "$2" =~ ^[1-9][0-9]{0,3}$ ]] || { echo "Expected --keep-backups 1..9999" >&2; exit 1; }
      KEEP_BACKUPS="$2"
      shift 2
      ;;
    --core)
      [[ $# -ge 2 ]] || { echo "Missing value for --core" >&2; exit 1; }
      TARGET_CORE="$2"
      if [[ "${TARGET_CORE}" != "rs" && "${TARGET_CORE}" != "go" ]]; then
        echo "Invalid --core value: ${TARGET_CORE} (expected rs or go)" >&2
        exit 1
      fi
      shift 2
      ;;
    --tag)
      [[ $# -ge 2 ]] || { echo "Missing value for --tag" >&2; exit 1; }
      TAG="$2"
      shift 2
      ;;
    --restore)
      ACTION="restore"
      shift
      ;;
    --uninstall)
      ACTION="uninstall"
      shift
      ;;
    --purge)
      PURGE="1"
      shift
      ;;
    --help|-h)
      echo "Portmaster Patcher (Linux)"
      echo "Usage: $0 [options]"
      echo "  --core rs|go       Choose core implementation (default: rs)"
      echo "  --tag <tag>        GitHub release tag or 'latest' (default: latest)"
      echo "  --compact          Skip optional Rust WASM and Pilot UI downloads"
      echo "  --keep-backups N   Retain N managed rollback snapshots (default: 2)"
      echo "  --restore          Restore previous core from backup"
      echo "  --uninstall        Stop service, recover iptables, remove binaries & shortcuts"
      echo "  --purge            With --uninstall, also remove data directory"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

if [[ ${EUID} -ne 0 ]]; then
  echo "[!] Error: Root privileges required. Run with sudo." >&2
  exit 1
fi

ARCH=$(uname -m)
if [[ "${ARCH}" != "x86_64" && "${ARCH}" != "amd64" ]]; then
  echo "[!] Unsupported architecture: ${ARCH}. Only x86_64 / amd64 is supported." >&2
  exit 1
fi

# Only rotate complete snapshots created by this patcher. Leave legacy and
# manually created backups alone, even when their names look like timestamps.
managed_snapshots() {
  local dir
  for dir in "${BACKUP_DIR}"/????????-??????; do
    [[ "${dir##*/}" =~ ^[0-9]{8}-[0-9]{6}$ && -d "$dir" && ! -L "$dir" ]] || continue
    [[ -s "$dir/portmaster-core" && -f "$dir/.pm-snapshot" ]] || continue
    printf '%s\n' "$dir"
  done
}

rotate_snapshots() {
  local dir count=1
  while IFS= read -r dir; do
    [[ "$dir" != "$CURRENT_BACKUP" ]] || continue
    if (( count >= KEEP_BACKUPS )); then
      rm -rf --one-file-system -- "$dir" || echo "[!] Cannot rotate $dir" >&2
    fi
    (( count += 1 ))
  done < <(managed_snapshots | LC_ALL=C sort -r)
}

install_binary() {
  local staged
  staged=$(mktemp "${2}.new.XXXXXX")
  install -m 755 "$1" "$staged"
  mv -Tf "$staged" "$2"
}

link_core() {
  ln -s "$1" "$INSTALL_DIR/.core-link-$$"
  mv -Tf "$INSTALL_DIR/.core-link-$$" "$INSTALL_DIR/portmaster-core"
}

restore_cores() {
  local backup=$1 core alias=""
  for core in portmaster-core-rs portmaster-core-go; do
    [[ -s "$backup/$core" ]] || continue
    install_binary "$backup/$core" "$INSTALL_DIR/$core"
    if [[ "$backup/portmaster-core" -ef "$backup/$core" ]]; then
      alias=$core
    fi
  done
  if [[ -n "$alias" ]]; then
    link_core "$alias"
  else
    install_binary "$backup/portmaster-core" "$INSTALL_DIR/portmaster-core"
  fi
}

# On upgrades preserve absence too, including removals made before the API
# wrote markers. Re-evaluate after service stop in case a download took a while.
want_ui() {
  local flavor=$1
  [[ ! -e "$DATA_DIR/ui-disabled/$flavor" ]] || return 1
  if [[ "$flavor" == rust-wasm && "${COMPACT:-0}" == 1 ]]; then return 1; fi
  if [[ "$flavor" == angular && "${WITH_ANGULAR:-0}" == 1 ]]; then return 0; fi
  if [[ ! -e "$INSTALL_DIR/portmaster-core" && ! -e "$INSTALL_DIR/portmaster-core-rs" ]]; then
    # Fresh install: skip heavy Angular UI by default unless --with-angular was requested.
    [[ "$flavor" != angular ]]
    return $?
  fi
  case "$flavor" in
    angular) [[ -f "$INSTALL_DIR/portmaster.zip" ]] ;;
    rust-wasm) [[ -f "$INSTALL_DIR/rust-ui/index.html" ]] ;;
    *) return 1 ;;
  esac
}

# Detect install directory
INSTALL_DIR="/usr/lib/portmaster"
if [[ ! -d "${INSTALL_DIR}" && -d "/opt/safing/portmaster" ]]; then
  INSTALL_DIR="/opt/safing/portmaster"
fi
DATA_DIR="/var/lib/portmaster"
BACKUP_DIR="${DATA_DIR}/core-backups"

mkdir -p "${INSTALL_DIR}" "${DATA_DIR}" "${BACKUP_DIR}"

chmod 700 "${BACKUP_DIR}"

if [[ "${ACTION}" == "uninstall" ]]; then
  echo "[*] Uninstalling Portmaster..."
  if systemctl is-active --quiet portmaster 2>/dev/null; then
    systemctl stop portmaster || true
  fi
  for proc in portmaster-qt portmaster ciadpi nfqws2 xray-rust xray; do
    pkill -x "${proc}" 2>/dev/null || true
  done
  for core_bin in "${INSTALL_DIR}/portmaster-core-rs" "${INSTALL_DIR}/portmaster-core"; do
    if [[ -x "${core_bin}" ]]; then
      echo "[*] Recovering iptables rules via ${core_bin}..."
      "${core_bin}" --recover-iptables 2>/dev/null || true
      break
    fi
  done
  systemctl disable portmaster.service 2>/dev/null || true
  rm -f /etc/systemd/system/portmaster.service /etc/systemd/system/portmaster.service.d/50-rust-core.conf || true
  rmdir /etc/systemd/system/portmaster.service.d 2>/dev/null || true
  systemctl daemon-reload || true
  rm -f /usr/share/applications/Portmaster.desktop /etc/xdg/autostart/portmaster-autostart.desktop || true
  rm -f /usr/share/icons/hicolor/scalable/apps/portmaster.svg || true
  gtk-update-icon-cache -f -t /usr/share/icons/hicolor 2>/dev/null || true
  rm -f /usr/bin/portmaster || true
  if [[ -d "${INSTALL_DIR}" ]]; then
    rm -rf "${INSTALL_DIR}"
  fi
  if [[ "${PURGE}" == "1" ]]; then
    rm -rf "${DATA_DIR}"
    echo "[+] Portmaster and data directory (${DATA_DIR}) removed."
  else
    echo "[+] Portmaster removed. Settings and data kept in ${DATA_DIR} (pass --purge to delete them)."
  fi
  exit 0
fi

if [[ "${ACTION}" == "restore" ]]; then
  echo "[*] Restoring from backup..."
  LATEST_BACKUP=""
  for snapshot in "${BACKUP_DIR}"/????????-??????; do
    if [[ -d "$snapshot" && ! -L "$snapshot" && -s "$snapshot/portmaster-core" ]]; then
      LATEST_BACKUP="$snapshot"
    fi
  done
  if [[ -z "${LATEST_BACKUP}" || ! -d "${LATEST_BACKUP}" ]]; then
    echo "[!] No backup found in ${BACKUP_DIR}" >&2
    exit 1
  fi
  echo "[*] Restoring from ${LATEST_BACKUP}..."
  if systemctl is-active --quiet portmaster 2>/dev/null; then
    systemctl stop portmaster || true
  fi
  restore_cores "$LATEST_BACKUP"
  if [[ -f "${LATEST_BACKUP}/portmaster" ]]; then
    cp -af "${LATEST_BACKUP}/portmaster" "${INSTALL_DIR}/portmaster"
    chmod 755 "${INSTALL_DIR}/portmaster"
    ln -sf "${INSTALL_DIR}/portmaster" "/usr/bin/portmaster" || true
  fi
  if [[ -f "${LATEST_BACKUP}/portmaster-qt" ]]; then
    cp -af "${LATEST_BACKUP}/portmaster-qt" "${INSTALL_DIR}/portmaster-qt"
    chmod 755 "${INSTALL_DIR}/portmaster-qt"
  fi
  for xbin in xray-rust xray; do
    if [[ -f "${LATEST_BACKUP}/${xbin}" ]]; then
      cp -af "${LATEST_BACKUP}/${xbin}" "${INSTALL_DIR}/${xbin}"
      chown root:root "${INSTALL_DIR}/${xbin}" || true
      chmod 755 "${INSTALL_DIR}/${xbin}"
    fi
  done
  if [[ -f "${LATEST_BACKUP}/portmaster.zip" ]]; then
    cp -af "${LATEST_BACKUP}/portmaster.zip" "${INSTALL_DIR}/portmaster.zip"
  fi
  if [[ -f "${LATEST_BACKUP}/assets.zip" ]]; then
    cp -af "${LATEST_BACKUP}/assets.zip" "${INSTALL_DIR}/assets.zip"
  fi
  if [[ -f "${LATEST_BACKUP}/config.json" ]]; then
    cp -af "${LATEST_BACKUP}/config.json" "${DATA_DIR}/config.json"
  fi
  if [[ -d "${LATEST_BACKUP}/ui" ]]; then
    mkdir -p "${DATA_DIR}/ui/modules/portmaster"
    cp -af "${LATEST_BACKUP}/ui/." "${DATA_DIR}/ui/modules/portmaster/" 2>/dev/null || true
  fi
  if [[ -f "${LATEST_BACKUP}/50-rust-core.conf" ]]; then
    mkdir -p /etc/systemd/system/portmaster.service.d
    cp -af "${LATEST_BACKUP}/50-rust-core.conf" /etc/systemd/system/portmaster.service.d/
  else
    rm -f /etc/systemd/system/portmaster.service.d/50-rust-core.conf || true
  fi
  systemctl daemon-reload || true
  if ! systemctl start portmaster; then
    echo "[!] Error: failed to start portmaster service after restore." >&2
    exit 1
  fi
  echo "[+] Restore completed successfully."
  exit 0
fi

echo "=========================================================="
echo " Portmaster Upgrade & Patcher (Core: ${TARGET_CORE}, Release: ${TAG})"
echo "=========================================================="

download_file() {
  local url="$1"
  local dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fSL --retry 3 --retry-delay 2 "${url}" -o "${dest}"
  elif command -v wget >/dev/null 2>&1; then
    wget --tries=3 -qO "${dest}" "${url}"
  else
    echo "[!] Neither curl nor wget was found." >&2
    return 1
  fi
}

download_verified_file() {
  local url="$1"
  local dest="$2"
  local sha_file="${dest}.sha256"
  if ! download_file "${url}" "${dest}"; then
    rm -f "${dest}"
    return 1
  fi
  if ! download_file "${url}.sha256" "${sha_file}"; then
    rm -f "${dest}" "${sha_file}"
    echo "[!] Missing SHA-256 checksum for ${url}" >&2
    return 1
  fi
  local expected actual
  expected=$(grep -oE '[0-9a-fA-F]{64}' "${sha_file}" | head -n1 | tr '[:upper:]' '[:lower:]' || true)
  rm -f "${sha_file}"
  if [[ -z "${expected}" ]]; then
    rm -f "${dest}"
    echo "[!] Invalid SHA-256 checksum file for ${url}" >&2
    return 1
  fi
  if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "${dest}" | awk '{print tolower($1)}')
  elif command -v shasum >/dev/null 2>&1; then
    actual=$(shasum -a 256 "${dest}" | awk '{print tolower($1)}')
  else
    rm -f "${dest}"
    echo "[!] Neither sha256sum nor shasum found to verify downloads." >&2
    return 1
  fi
  if [[ "${actual}" != "${expected}" ]]; then
    rm -f "${dest}"
    echo "[!] SHA-256 mismatch for ${url}: expected ${expected}, got ${actual}" >&2
    return 1
  fi
  echo "[+] SHA-256 verified for $(basename "${dest}") (${actual})"
}

# Resolve download URL pinned to exact release tag
echo "[*] Resolving GitHub release URL for ${REPO} (${TAG})..."
if [[ "${TAG}" == "latest" ]]; then
  RESOLVED_TAG=""
  API_JSON=$(download_file "https://api.github.com/repos/${REPO}/releases/latest" /dev/stdout 2>/dev/null || true)
  RESOLVED_TAG=$(printf '%s' "${API_JSON}" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n1 || true)
  if [[ -n "${RESOLVED_TAG}" ]]; then
    echo "[*] Resolved latest release tag: ${RESOLVED_TAG}"
    BASE_URL="https://github.com/${REPO}/releases/download/${RESOLVED_TAG}"
  else
    echo "[!] Failed to resolve latest release tag from GitHub API." >&2
    exit 1
  fi
else
  BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
fi

BIN_NAME="portmaster-core-${TARGET_CORE}"
APP_NAME="portmaster-app-linux-amd64"
DOWNLOAD_BIN_URL="${BASE_URL}/${BIN_NAME}"
DOWNLOAD_APP_URL="${BASE_URL}/${APP_NAME}"
DOWNLOAD_UI_URL="${BASE_URL}/portmaster.zip"
DOWNLOAD_ASSETS_URL="${BASE_URL}/assets.zip"
DOWNLOAD_PILOT_URL="${BASE_URL}/pilot-web.zip"
DOWNLOAD_RUST_UI_URL="${BASE_URL}/rust-ui.zip"
DOWNLOAD_QT_URL="${BASE_URL}/portmaster-qt-linux-amd64"

TMP_DIR=$(mktemp -d /tmp/pm-patch.XXXXXX)
trap 'rm -rf "${TMP_DIR}"' EXIT

echo "[*] Downloading ${BIN_NAME}..."
if ! download_verified_file "${DOWNLOAD_BIN_URL}" "${TMP_DIR}/${BIN_NAME}"; then
  echo "[!] Failed to download binary from: ${DOWNLOAD_BIN_URL}" >&2
  exit 1
fi
chmod +x "${TMP_DIR}/${BIN_NAME}"

echo "[*] Downloading tray UI binary (${APP_NAME})..."
if ! download_verified_file "${DOWNLOAD_APP_URL}" "${TMP_DIR}/${APP_NAME}"; then
  echo "[!] Failed to download tray UI binary from: ${DOWNLOAD_APP_URL}" >&2
  exit 1
fi
chmod +x "${TMP_DIR}/${APP_NAME}"

if want_ui angular; then
  echo "[*] Downloading modern UI bundle (portmaster.zip)..."
  if ! download_verified_file "${DOWNLOAD_UI_URL}" "${TMP_DIR}/portmaster.zip"; then
    echo "[!] Failed to download UI bundle from: ${DOWNLOAD_UI_URL}" >&2
    exit 1
  fi

  echo "[*] Downloading UI static assets (assets.zip)..."
  download_verified_file "${DOWNLOAD_ASSETS_URL}" "${TMP_DIR}/assets.zip" || {
    echo "[*] Notice: assets.zip not found in release ${TAG}, keeping existing if any."
  }

fi

if want_ui rust-wasm; then
  echo "[*] Downloading Rust WASM UI bundle (rust-ui.zip)..."
  download_verified_file "${DOWNLOAD_RUST_UI_URL}" "${TMP_DIR}/rust-ui.zip" || {
    echo "[*] Notice: rust-ui.zip not found in release ${TAG}, continuing."
  }

  if [[ ! -f "$INSTALL_DIR/portmaster-core" || -f "$INSTALL_DIR/pilot-web/index.html" ]]; then
    echo "[*] Downloading Rust Pilot UI bundle (pilot-web.zip)..."
    download_verified_file "${DOWNLOAD_PILOT_URL}" "${TMP_DIR}/pilot-web.zip" || {
      echo "[*] Notice: pilot-web.zip download failed or not found, continuing."
    }
  fi
fi

echo "[*] Downloading Qt 6 Native UI binary (portmaster-qt-linux-amd64)..."
if download_verified_file "${DOWNLOAD_QT_URL}" "${TMP_DIR}/portmaster-qt-linux-amd64"; then
  chmod +x "${TMP_DIR}/portmaster-qt-linux-amd64"
else
  echo "[*] Notice: portmaster-qt-linux-amd64 not found in release ${TAG}, continuing."
fi

# Capture any running tray UI processes (exe + desktop session env) before stopping them
TRAY_PID_LIST=()
TRAY_EXE_LIST=()
TRAY_USER=""
TRAY_ENV_VARS=()
TRAY_LAUNCH_EXE=""

for exe_link in /proc/[0-9]*/exe; do
  [[ -L "${exe_link}" ]] || continue
  exe_target=$(readlink -f "${exe_link}" 2>/dev/null || true)
  exe_target="${exe_target% (deleted)}"
  exe_base=$(basename "${exe_target}")
  if [[ "${exe_base}" == "portmaster" || "${exe_base}" == "portmaster-app" || "${exe_base}" == "portmaster-qt" ]]; then
    pid="${exe_link#/proc/}"
    pid="${pid%/exe}"
    TRAY_PID_LIST+=("${pid}")
    if [[ "${exe_base}" != "portmaster-qt" ]]; then
      TRAY_EXE_LIST+=("${exe_target}")
    fi
    if [[ -z "${TRAY_USER}" ]]; then
      TRAY_USER=$(ps -p "${pid}" -o user= 2>/dev/null | xargs || true)
      if [[ "${WITH_ANGULAR}" -eq 0 && -x "${INSTALL_DIR}/portmaster-qt" ]]; then
        TRAY_LAUNCH_EXE="${INSTALL_DIR}/portmaster-qt"
      elif [[ "${exe_base}" == "portmaster-qt" && -x "${INSTALL_DIR}/portmaster" ]]; then
        TRAY_LAUNCH_EXE="${INSTALL_DIR}/portmaster"
      else
        TRAY_LAUNCH_EXE="${exe_target}"
      fi
      if [[ -r "/proc/${pid}/environ" ]]; then
        while IFS= read -r -d '' env_entry; do
          case "${env_entry}" in
            DISPLAY=*|WAYLAND_DISPLAY=*|DBUS_SESSION_BUS_ADDRESS=*|XDG_RUNTIME_DIR=*|XAUTHORITY=*|XDG_CURRENT_DESKTOP=*|XDG_SESSION_TYPE=*)
              TRAY_ENV_VARS+=("${env_entry}")
              ;;
          esac
        done < "/proc/${pid}/environ" || true
      fi
    fi
  fi
done

if [[ ${#TRAY_PID_LIST[@]} -gt 0 ]]; then
  echo "[*] Stopping running tray UI process(es): ${TRAY_PID_LIST[*]}..."
  kill "${TRAY_PID_LIST[@]}" 2>/dev/null || true
  for _ in 1 2 3 4 5 6; do
    still_alive=0
    for pid in "${TRAY_PID_LIST[@]}"; do
      if kill -0 "${pid}" 2>/dev/null; then
        still_alive=1
        break
      fi
    done
    [[ ${still_alive} -eq 0 ]] && break
    sleep 0.5
  done
  for pid in "${TRAY_PID_LIST[@]}"; do
    kill -9 "${pid}" 2>/dev/null || true
  done
fi

# Stop Portmaster service
SERVICE_WAS_ACTIVE=0
if systemctl is-active --quiet portmaster 2>/dev/null; then
  echo "[*] Stopping portmaster service..."
  systemctl stop portmaster || true
  SERVICE_WAS_ACTIVE=1
fi

# Backup existing binaries, config and UI
STAMP=$(date +%Y%m%d-%H%M%S)
CURRENT_BACKUP="$BACKUP_DIR/.$STAMP.partial"
mkdir -m 700 "${CURRENT_BACKUP}"
if [[ -f /etc/systemd/system/portmaster.service.d/50-rust-core.conf ]]; then
  cp -a /etc/systemd/system/portmaster.service.d/50-rust-core.conf "${CURRENT_BACKUP}/"
fi

for target_file in portmaster-core portmaster-core-rs portmaster-core-go portmaster portmaster-qt portmaster.zip assets.zip xray-rust xray; do
  if [[ -f "${INSTALL_DIR}/${target_file}" ]]; then
    if [[ "$target_file" == portmaster-core-* ]] && cmp -s "$INSTALL_DIR/$target_file" "$CURRENT_BACKUP/portmaster-core"; then
      ln "$CURRENT_BACKUP/portmaster-core" "$CURRENT_BACKUP/$target_file" ||
        cp -aL "$INSTALL_DIR/$target_file" "$CURRENT_BACKUP/"
    else
      cp -aL "${INSTALL_DIR}/${target_file}" "${CURRENT_BACKUP}/"
    fi
  fi
done
if [[ -f "${DATA_DIR}/portmaster.zip" ]]; then
  cp -af "${DATA_DIR}/portmaster.zip" "${CURRENT_BACKUP}/data-portmaster.zip"
fi
if [[ -f "${DATA_DIR}/config.json" ]]; then
  cp -af "${DATA_DIR}/config.json" "${CURRENT_BACKUP}/"
fi
if [[ -d "${DATA_DIR}/ui/modules/portmaster" ]]; then
  mkdir -p "${CURRENT_BACKUP}/ui"
  cp -af "${DATA_DIR}/ui/modules/portmaster/." "${CURRENT_BACKUP}/ui/"
fi
if [[ -s "$CURRENT_BACKUP/portmaster-core" ]]; then
  touch "$CURRENT_BACKUP/.pm-snapshot"
fi
mv -T "$CURRENT_BACKUP" "$BACKUP_DIR/$STAMP"
CURRENT_BACKUP="$BACKUP_DIR/$STAMP"
echo "[*] Existing binaries, configuration and UI backed up to: ${CURRENT_BACKUP}"

# Snapshot the decision before the first install creates portmaster-core.
install_angular=0
install_rust=0
want_ui angular && install_angular=1
want_ui rust-wasm && install_rust=1

# Install new binary
TARGET_BIN_PATH="${INSTALL_DIR}/${BIN_NAME}"
install_binary "${TMP_DIR}/${BIN_NAME}" "${TARGET_BIN_PATH}"
# Keep both launch paths without storing the selected core twice.
link_core "$BIN_NAME"
# Remove stale Go core binary when using Rust core to save disk space.
if [[ "${TARGET_CORE}" == "rs" && -f "${INSTALL_DIR}/portmaster-core-go" ]]; then
  rm -f "${INSTALL_DIR}/portmaster-core-go"
fi

# Install standalone systemd service & desktop integration if missing
mkdir -p "${DATA_DIR}/log"
if [[ ! -f "/usr/lib/systemd/system/portmaster.service" && ! -f "/lib/systemd/system/portmaster.service" && ! -f "/etc/systemd/system/portmaster.service" ]]; then
  echo "[*] No existing portmaster.service found; installing standalone systemd service..."
  mkdir -p /usr/lib/systemd/system
  cat > /usr/lib/systemd/system/portmaster.service <<EOF
[Unit]
Description=Portmaster by Safing (standalone fork install)
After=systemd-networkd.service
Before=nss-lookup.target network.target shutdown.target
Conflicts=shutdown.target firewalld.service
Wants=nss-lookup.target

[Service]
Type=simple
Restart=on-failure
RestartSec=10
RestartForceExitStatus=23
RestartPreventExitStatus=24
LockPersonality=yes
# UPX-packed nfqws2 and LuaJIT require writable+executable mappings.
MemoryDenyWriteExecute=no
NoNewPrivileges=yes
PrivateTmp=yes
Environment=LOGLEVEL=info
Environment=MALLOC_ARENA_MAX=2
Environment=PORTMASTER_ARGS=
EnvironmentFile=-/etc/default/portmaster
ProtectSystem=true
ReadWritePaths=${INSTALL_DIR} ${DATA_DIR}
RestrictAddressFamilies=AF_UNIX AF_NETLINK AF_INET AF_INET6
RestrictNamespaces=yes
ProtectHome=read-only
ProtectKernelTunables=no
ProtectKernelLogs=yes
ProtectControlGroups=yes
PrivateDevices=yes
AmbientCapabilities=cap_chown cap_kill cap_net_admin cap_net_bind_service cap_net_broadcast cap_net_raw cap_sys_module cap_sys_ptrace cap_dac_override cap_fowner cap_fsetid cap_sys_resource cap_bpf cap_perfmon
CapabilityBoundingSet=cap_chown cap_kill cap_net_admin cap_net_bind_service cap_net_broadcast cap_net_raw cap_sys_module cap_sys_ptrace cap_dac_override cap_fowner cap_fsetid cap_sys_resource cap_bpf cap_perfmon
StateDirectory=portmaster
WorkingDirectory=${DATA_DIR}
ExecStart=${INSTALL_DIR}/portmaster-core --data-dir=${DATA_DIR} --bin-dir=${INSTALL_DIR} --log=\${LOGLEVEL} --log-dir=${DATA_DIR}/log \$PORTMASTER_ARGS
ExecStopPost=-${INSTALL_DIR}/portmaster-core --recover-iptables

[Install]
WantedBy=multi-user.target
EOF
  systemctl daemon-reload || true
  systemctl enable portmaster.service || true
fi

if [[ ! -f "/usr/share/icons/hicolor/scalable/apps/portmaster.svg" ]]; then
  mkdir -p /usr/share/icons/hicolor/scalable/apps
  cat > /usr/share/icons/hicolor/scalable/apps/portmaster.svg <<'EOF'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128">
  <rect width="128" height="128" rx="28" fill="#121213"/>
  <path fill="#ffffff" fill-rule="evenodd" d="M64 112.64A48.64 48.64 0 1 1 112.64 64 48.64 48.64 0 0 1 64 112.64ZM128 64a64 64 0 1 0-64 64 64 64 0 0 0 64-64Z" transform="translate(12 12) scale(0.8125)"/>
  <path fill="#4e97fa" d="M64 36a28 28 0 0 1 24 13.6l-8.5 5A18 18 0 0 0 46 64a18 18 0 0 0 28.2 14.8l5.8 8A28 28 0 1 1 64 36Z"/>
</svg>
EOF
  gtk-update-icon-cache -f -t /usr/share/icons/hicolor 2>/dev/null || true
fi
# Prefer lightweight native Qt6 tray (zero Tauri/WebKit ~400MB overhead) unless --with-angular was requested.
if [[ "${WITH_ANGULAR}" -eq 0 && -x "${INSTALL_DIR}/portmaster-qt" ]]; then
  ln -sf "${INSTALL_DIR}/portmaster-qt" /usr/bin/portmaster || true
  if [[ -f "/etc/xdg/autostart/portmaster-autostart.desktop" ]]; then
    sed -i "s|^Exec=.*|Exec=${INSTALL_DIR}/portmaster-qt --background|" /etc/xdg/autostart/portmaster-autostart.desktop || true
  fi
  if [[ -f "/usr/share/applications/Portmaster.desktop" ]]; then
    sed -i "s|^Exec=.*|Exec=${INSTALL_DIR}/portmaster-qt|" /usr/share/applications/Portmaster.desktop || true
  fi
elif [[ ! -e "/usr/bin/portmaster" ]]; then
  if [[ -x "${INSTALL_DIR}/portmaster-qt" ]]; then
    ln -sf "${INSTALL_DIR}/portmaster-qt" /usr/bin/portmaster || true
  elif [[ -x "${INSTALL_DIR}/portmaster" ]]; then
    ln -sf "${INSTALL_DIR}/portmaster" /usr/bin/portmaster || true
  fi
fi
if [[ ! -f "/usr/share/applications/Portmaster.desktop" && -d "/usr/share/applications" ]]; then
  cat > /usr/share/applications/Portmaster.desktop <<EOF
[Desktop Entry]
Name=Portmaster
GenericName=Application Firewall & Xray VPN
Exec=/usr/bin/portmaster --with-prompts --with-notifications
Icon=portmaster
StartupWMClass=portmaster
Terminal=false
Type=Application
Categories=System;Network;
EOF
fi
if [[ ! -f "/etc/xdg/autostart/portmaster-autostart.desktop" && -d "/etc/xdg/autostart" ]]; then
  cat > /etc/xdg/autostart/portmaster-autostart.desktop <<EOF
[Desktop Entry]
Name=Portmaster
GenericName=Application Firewall Notifier
Exec=/usr/bin/portmaster --with-prompts --with-notifications --background
Icon=portmaster
Terminal=false
Type=Application
Categories=System;
NoDisplay=true
EOF
fi

# Ensure default execution points to chosen core
if [[ "${TARGET_CORE}" == "rs" ]]; then
  # Also setup systemd drop-in override if service exists
  DROPIN_DIR="/etc/systemd/system/portmaster.service.d"
  if [[ -f "/usr/lib/systemd/system/portmaster.service" || -f "/lib/systemd/system/portmaster.service" || -f "/etc/systemd/system/portmaster.service" ]]; then
    mkdir -p "${DROPIN_DIR}"
    cat > "${DROPIN_DIR}/50-rust-core.conf" <<EOF
[Service]
ExecStart=
ExecStart=${TARGET_BIN_PATH} --data-dir=${DATA_DIR} --bin-dir=${INSTALL_DIR} --log=\${LOGLEVEL} --log-dir=${DATA_DIR}/log \$PORTMASTER_ARGS
ReadWritePaths=${INSTALL_DIR} ${DATA_DIR}
MemoryDenyWriteExecute=no
Environment=MALLOC_ARENA_MAX=2
ProtectKernelTunables=no
RestartForceExitStatus=23
RestartSec=1
EOF
    systemctl daemon-reload || true
  fi
else
  rm -f /etc/systemd/system/portmaster.service.d/50-rust-core.conf || true
  systemctl daemon-reload || true
fi

echo "[*] Updating tray UI binary..."
install_binary "${TMP_DIR}/${APP_NAME}" "${INSTALL_DIR}/portmaster"
for extra_exe in "${TRAY_EXE_LIST[@]}"; do
  if [[ -n "${extra_exe}" && "${extra_exe}" != "${INSTALL_DIR}/portmaster" && "${extra_exe}" != "/usr/bin/portmaster" ]]; then
    if [[ -f "${extra_exe}" ]]; then
      cp -af "${extra_exe}" "${CURRENT_BACKUP}/$(basename "${extra_exe}").prev" 2>/dev/null || true
    fi
    cp -af "${TMP_DIR}/${APP_NAME}" "${extra_exe}"
    chmod 755 "${extra_exe}"
  fi
done
if [[ -f "/opt/safing/portmaster/portmaster-app" ]]; then
  cp -af "${TMP_DIR}/${APP_NAME}" "/opt/safing/portmaster/portmaster-app"
  chmod 755 "/opt/safing/portmaster/portmaster-app"
fi
if [[ -f "/usr/bin/portmaster" && ! -L "/usr/bin/portmaster" ]]; then
  mv -f "/usr/bin/portmaster" "${CURRENT_BACKUP}/usr-bin-portmaster" || true
fi
ln -sf "${INSTALL_DIR}/portmaster" "/usr/bin/portmaster" || true

# Clear WebKit/Tauri HTTP cache so UI reloads fresh assets immediately
rm -rf /home/*/.cache/io.safing.portmaster /home/*/.cache/portmaster /root/.cache/io.safing.portmaster 2>/dev/null || true

if (( install_angular )) && [[ -s "$TMP_DIR/portmaster.zip" ]]; then
  # Update Web UI archive (read directly by pm-core UiArchives from INSTALL_DIR only)
  echo "[*] Updating Web UI archive (portmaster.zip) in ${INSTALL_DIR}..."
  cp -af "${TMP_DIR}/portmaster.zip" "${INSTALL_DIR}/portmaster.zip"
  chmod 644 "${INSTALL_DIR}/portmaster.zip"

  if [[ -f "${TMP_DIR}/assets.zip" ]]; then
    echo "[*] Installing UI assets archive (assets.zip)..."
    cp -af "${TMP_DIR}/assets.zip" "${INSTALL_DIR}/assets.zip"
    chmod 644 "${INSTALL_DIR}/assets.zip"
  fi

  if [[ "${TARGET_CORE}" == "go" ]] && command -v unzip >/dev/null 2>&1; then
    UI_DEST="${DATA_DIR}/ui/modules/portmaster"
    rm -rf "${UI_DEST}"
    mkdir -p "${UI_DEST}"
    unzip -q -o "${TMP_DIR}/portmaster.zip" -d "${UI_DEST}" || {
      echo "[!] Warning: failed to unpack portmaster.zip to ${UI_DEST}" >&2
    }

    UPDATES_UI="${INSTALL_DIR}/updates/linux_amd64/ui/modules/portmaster"
    if [[ -d "${UPDATES_UI}" ]]; then
      cp -af "${TMP_DIR}/portmaster.zip" "${UPDATES_UI}/portmaster.zip"
      unzip -q -o "${TMP_DIR}/portmaster.zip" -d "${UPDATES_UI}" || true
    fi
  fi

fi

# Install Qt 6 Native UI if present
if [[ -f "${TMP_DIR}/portmaster-qt-linux-amd64" ]]; then
  echo "[*] Installing Qt 6 Native UI (portmaster-qt)..."
  install_binary "${TMP_DIR}/portmaster-qt-linux-amd64" "${INSTALL_DIR}/portmaster-qt"
  ln -sf "${INSTALL_DIR}/portmaster-qt" "/usr/bin/portmaster-qt" || true
  if command -v ldd >/dev/null 2>&1 && ldd "${INSTALL_DIR}/portmaster-qt" 2>/dev/null | grep -q "not found"; then
    echo "[!] Notice: portmaster-qt needs Qt 6 runtime libraries (qt6-declarative, qt6-websockets / qml6-module-qtquick-controls)."
  fi
fi

# Unpack Rust WASM UI bundle into trusted INSTALL_DIR if present
if (( install_rust )) && [[ -f "${TMP_DIR}/rust-ui.zip" ]] && command -v unzip >/dev/null 2>&1; then
  echo "[*] Updating Rust WASM UI in ${INSTALL_DIR}/rust-ui..."
  RUST_UI_DEST="${INSTALL_DIR}/rust-ui"
  rm -rf "${RUST_UI_DEST}"
  mkdir -p "${RUST_UI_DEST}"
  if ! unzip -q -o "${TMP_DIR}/rust-ui.zip" -d "${RUST_UI_DEST}"; then
    echo "[!] Warning: failed to unpack rust-ui.zip to ${RUST_UI_DEST}" >&2
  fi
  chmod -R a+rX "${RUST_UI_DEST}"
fi

# Unpack Rust Pilot UI bundle into trusted INSTALL_DIR if present
if (( install_rust )) && [[ -f "${TMP_DIR}/pilot-web.zip" ]] && command -v unzip >/dev/null 2>&1; then
  echo "[*] Updating Rust Pilot UI in ${INSTALL_DIR}/pilot-web..."
  PILOT_DEST="${INSTALL_DIR}/pilot-web"
  rm -rf "${PILOT_DEST}"
  mkdir -p "${PILOT_DEST}"
  if ! unzip -q -o "${TMP_DIR}/pilot-web.zip" -d "${PILOT_DEST}"; then
    echo "[!] Warning: failed to unpack pilot-web.zip to ${PILOT_DEST}" >&2
  fi
  chmod -R a+rX "${PILOT_DEST}"
fi

# Clean legacy UI bundles from mutable DATA_DIR and lock directory permissions.
rm -rf "${DATA_DIR}/portmaster.zip" "${DATA_DIR}/assets.zip" "${DATA_DIR}/rust-ui" "${DATA_DIR}/pilot-web"
chmod 755 "${INSTALL_DIR}" "${DATA_DIR}"
mkdir -p "${DATA_DIR}/databases" "${DATA_DIR}/log" "${DATA_DIR}/xray"
chmod 700 "${DATA_DIR}/databases" "${DATA_DIR}/log" "${DATA_DIR}/xray"

# Preserve or migrate xray-rust binary into trusted INSTALL_DIR so upgrades never lose it.
if [[ -s "${INSTALL_DIR}/xray-rust" ]]; then
  chown root:root "${INSTALL_DIR}/xray-rust" || true
  chmod 755 "${INSTALL_DIR}/xray-rust"
  echo "[+] Preserved existing xray-rust in ${INSTALL_DIR}/xray-rust"
else
  for candidate_xray in \
    "${CURRENT_BACKUP}/xray-rust" \
    "${DATA_DIR}/xray/xray-rust" \
    "/opt/safing/portmaster/xray-rust" \
    "/opt/xray-rust/xray-rust" \
    "/usr/local/bin/xray-rust" \
    "/usr/bin/xray-rust"; do
    if [[ -f "${candidate_xray}" && -s "${candidate_xray}" && "${candidate_xray}" != "${INSTALL_DIR}/xray-rust" ]]; then
      cp -af "${candidate_xray}" "${INSTALL_DIR}/xray-rust"
      chown root:root "${INSTALL_DIR}/xray-rust" || true
      chmod 755 "${INSTALL_DIR}/xray-rust"
      echo "[+] Migrated xray-rust from ${candidate_xray} to ${INSTALL_DIR}/xray-rust"
      break
    fi
  done
fi

# Sanitize configuration only for the known old default. Do not silently
# rewrite a custom listen address or turn off the user's internet blocking.
if [[ -f "${DATA_DIR}/config.json" ]]; then
  if grep -q '"listenAddress": "127.0.0.1:8171"' "${DATA_DIR}/config.json"; then
    echo "[*] Replacing obsolete default listen address 127.0.0.1:8171 with 127.0.0.1:817..."
    cp -a "${DATA_DIR}/config.json" "${DATA_DIR}/config.json.bak"
    sed -i 's/"listenAddress": "127.0.0.1:8171"/"listenAddress": "127.0.0.1:817"/g' "${DATA_DIR}/config.json"
  fi
  if grep -q '"blockInternet": true' "${DATA_DIR}/config.json"; then
    echo "[!] Notice: keeping your existing \"blockInternet\": true setting." >&2
  fi
fi

# Restart Portmaster
if [[ ${SERVICE_WAS_ACTIVE} -eq 1 ]] || systemctl is-enabled --quiet portmaster 2>/dev/null; then
  echo "[*] Starting portmaster service..."
  if ! systemctl start portmaster; then
    echo "[!] Error: failed to start portmaster service. Check: journalctl -u portmaster -n 50" >&2
    exit 1
  fi
fi

if [[ -f "$CURRENT_BACKUP/.pm-snapshot" ]]; then
  rotate_snapshots
fi

# Relaunch tray UI under original desktop user session if it was running
if [[ "${WITH_ANGULAR}" -eq 0 && -x "${INSTALL_DIR}/portmaster-qt" ]]; then
  TRAY_LAUNCH_EXE="${INSTALL_DIR}/portmaster-qt"
fi
if [[ -n "${TRAY_USER}" && -n "${TRAY_LAUNCH_EXE}" && ${#TRAY_ENV_VARS[@]} -gt 0 ]]; then
  echo "[*] Relaunching tray UI (${TRAY_LAUNCH_EXE}) as ${TRAY_USER}..."
  tray_relaunched=0
  if command -v systemd-run >/dev/null 2>&1; then
    systemd_env_args=()
    for env_var in "${TRAY_ENV_VARS[@]}"; do
      systemd_env_args+=(--setenv="${env_var}")
    done
    if systemd-run --machine="${TRAY_USER}@.host" --user --collect --no-block "${systemd_env_args[@]}" "${TRAY_LAUNCH_EXE}" --background --with-prompts --with-notifications >/dev/null 2>&1; then
      tray_relaunched=1
    fi
  fi
  if [[ ${tray_relaunched} -eq 0 ]] && command -v runuser >/dev/null 2>&1; then
    runuser -u "${TRAY_USER}" -- env "${TRAY_ENV_VARS[@]}" setsid -f "${TRAY_LAUNCH_EXE}" --background --with-prompts --with-notifications >/dev/null 2>&1 || true
  fi
fi

TRAY_VERIFY="unknown"
if command -v strings >/dev/null 2>&1; then
  if strings "${INSTALL_DIR}/portmaster" 2>/dev/null | grep -q "Xray VPN"; then
    TRAY_VERIFY="verified Xray VPN tray (no Enable SPN)"
  else
    TRAY_VERIFY="warning: Xray VPN string not found in ${INSTALL_DIR}/portmaster"
  fi
fi

echo ""
echo "=========================================================="
echo " [✓] Portmaster patched successfully!"
echo "     Core binary: ${TARGET_BIN_PATH}"
echo "     Tray binary: ${INSTALL_DIR}/portmaster (${TRAY_VERIFY})"
echo "     UI archive:  ${INSTALL_DIR}/portmaster.zip"
echo "     Backup saved: ${CURRENT_BACKUP}"
echo "=========================================================="
