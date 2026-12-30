# Legion Ctl (Legion Toolkit for Linux)

Native Linux hardware control, fan-curve tuning, battery optimization, and automation for Lenovo Legion laptops — built with Rust (`legion-core`, `legion-daemon`, `legion-cli`) and Tauri v2 (`legion-gui`).

## Features
- **Power Modes & Charger Presets:** Quiet, Balanced, Performance, and Custom modes with 5 charger presets (`300W`, `C245`, `170W`, `C140`, `Battery Saver`), Intel RAPL CPU PL1/PL2 soft limits (down to 5 W), and Thermal Guard.
- **Custom Dual-Fan Curves:** Interactive 1–10 point fan curve editor (`Fan 1` / `Fan 2`, CPU/GPU/IC thresholds & hysteresis) with debounced re-apply after mode switches and automatic EC factory reset on Linux shutdown/reboot for safe Windows dual-boot.
- **Battery Optimizer & Automation:** Zero-lag battery tweaks (P-core max frequency cap to 2.0 GHz on battery, EPP `power`, `hwp_dynamic_boost=0`, `nmi_watchdog=0`, `dirty_writeback_centisecs=1500`), event-driven Automation rules (AC/Battery, display resolution/Hz/scale/brightness, external monitor hotplug restore, hardware toggles, safe dGPU sleep).
- **System Tray & Autostart:** Background tray app with close-to-tray, Quick Actions, desktop notifications, and full CLI (`legion-cli`).

## Installation (Debian / Ubuntu / Linux Mint)

Download the latest `.deb` from [Releases](https://github.com/sonmhust/legion-toolkit-linux/releases) and install:

```bash
sudo apt install ./legion-ctl_0.1.17_amd64.deb
```

The package installs `legion-daemon` (systemd service), `legion-cli`, `legion-gui`, udev rules, desktop/autostart entries, and the patched `legion-laptop` DKMS module.

## Quick CLI Usage

```bash
legion-cli status
legion-cli mode set balanced
legion-cli preset apply battery
legion-cli toggle set conservation on
```

## Building from Source

```bash
cd apps/legion-gui && npm ci && npm run build && cd ../..
cargo build --release --workspace
bash deploy/packaging/build_deb.sh
```

See [deploy/README.md](deploy/README.md) for detailed installation, systemd, udev, and DKMS notes.

## License

GPL-3.0-or-later
