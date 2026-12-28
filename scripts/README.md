# Installer & Patcher Scripts (`scripts/`)

Scripts to install, upgrade, roll back, or uninstall the Rust core (`portmaster-core-rs`) and desktop UIs from GitHub releases.

| File | Platform | Description |
|---|---|---|
| `patch-portmaster.sh` | Linux | Downloads and installs the latest release, manages backups, and restarts the systemd service. |
| `patch-portmaster.ps1` | Windows | Downloads and installs the latest Windows release, configures the service, and manages backups. |
| `test-patch-portmaster.sh` | Linux | Automated unit/retention tests for the Linux patcher script. |
| `test-patch-portmaster.ps1` | Windows | Automated tests for the Windows patcher script. |

## Quick Usage

Linux:
```bash
sudo ./scripts/patch-portmaster.sh [--tag latest|<version>] [--compact] [--with-angular] [--restore|--uninstall]
```

Windows (elevated PowerShell):
```powershell
.\scripts\patch-portmaster.ps1
```
