#!/usr/bin/env bash
# Exercise the patcher's file operations in a throwaway install without root.
set -euo pipefail
patcher="$(dirname "$0")/patch-portmaster.sh"
bash -n "$patcher"
bash "$patcher" --compact --keep-backups 2 --help >/dev/null
if bash "$patcher" --keep-backups 0 --help >/dev/null 2>&1; then exit 1; fi
# The distributed patcher is a single script, also used via curl | bash.
source <(sed -n '/^managed_snapshots()/,/^# Detect install directory/p' "$patcher")
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
INSTALL_DIR="$tmp/install"
BACKUP_DIR="$tmp/backups"
mkdir "$INSTALL_DIR" "$BACKUP_DIR"
DATA_DIR="$tmp/state"
COMPACT=0
WITH_ANGULAR=0
if want_ui angular; then exit 1; fi
want_ui rust-wasm || exit 1
WITH_ANGULAR=1
want_ui angular && want_ui rust-wasm || exit 1
WITH_ANGULAR=0
COMPACT=1
if want_ui rust-wasm; then exit 1; fi
COMPACT=0
touch "$INSTALL_DIR/portmaster-core"
if want_ui angular || want_ui rust-wasm; then exit 1; fi
mkdir -p "$DATA_DIR/ui-disabled" "$INSTALL_DIR/rust-ui"
touch "$INSTALL_DIR/portmaster.zip" "$INSTALL_DIR/rust-ui/index.html"
want_ui angular && want_ui rust-wasm || exit 1
touch "$DATA_DIR/ui-disabled/angular" "$DATA_DIR/ui-disabled/rust-wasm"
if want_ui angular || want_ui rust-wasm; then exit 1; fi
unlink "$DATA_DIR/ui-disabled/angular"
want_ui angular
if want_ui rust-wasm; then exit 1; fi
KEEP_BACKUPS=2
for n in 1 2 3 4 5; do
  dir="$BACKUP_DIR/20261201-12000$n"
  mkdir "$dir"
  echo "old-$n" > "$dir/portmaster-core"
  if (( n < 5 )); then touch "$dir/.pm-snapshot"; fi
done
CURRENT_BACKUP="$BACKUP_DIR/20261201-120004"
ln -s "$CURRENT_BACKUP" "$BACKUP_DIR/20261201-120006"
mkdir "$BACKUP_DIR/20261201-120007"
touch "$BACKUP_DIR/20261201-120007/.pm-snapshot"
mkdir "$BACKUP_DIR/manual"
rotate_snapshots
[[ $(managed_snapshots | wc -l) == 2 ]]
for n in 3 4 5 6 7; do [[ -d "$BACKUP_DIR/20261201-12000$n" ]]; done
[[ -d "$BACKUP_DIR/manual" && ! -d "$BACKUP_DIR/20261201-120001" ]]
ln "$CURRENT_BACKUP/portmaster-core" "$CURRENT_BACKUP/portmaster-core-rs"
echo go > "$CURRENT_BACKUP/portmaster-core-go"
restore_cores "$CURRENT_BACKUP"
[[ -L "$INSTALL_DIR/portmaster-core" && -x "$INSTALL_DIR/portmaster-core" ]]
[[ $(cat "$INSTALL_DIR/portmaster-core") == old-4 ]]
link_core portmaster-core-go
[[ $(cat "$INSTALL_DIR/portmaster-core") == go ]]
install_binary "$CURRENT_BACKUP/portmaster-core" "$INSTALL_DIR/portmaster-core"
[[ $(cat "$INSTALL_DIR/portmaster-core-go") == go ]]
if [[ -n "${1:-}" ]]; then
  install_binary "$1" "$INSTALL_DIR/portmaster-core-rs"
  install_binary "$1" "$INSTALL_DIR/portmaster-core"
  before=$(du -s -B1 "$INSTALL_DIR" | cut -f1)
  link_core portmaster-core-rs
  after=$(du -s -B1 "$INSTALL_DIR" | cut -f1)
  cmp "$INSTALL_DIR/portmaster-core" "$1"
  echo "Saved $((before - after)) bytes in the install directory"
fi
echo 'Snapshot rotation, core switching and restore passed'
