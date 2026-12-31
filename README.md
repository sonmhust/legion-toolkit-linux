# LegionLinuxToolkit v1.1.0

Native Linux hardware control, Zero-Leak 3-Mode GPU switching, built-in Power Optimizer, fan-curve tuning, and automation for Lenovo Legion laptops — built with Rust (`legion-core`, `legion-daemon`, `legion-cli`) and Tauri v2 (`legion-gui`).

Verified on **Lenovo Legion Y9000P IAH7H / 5 Pro 16IAH7H (`82RF`, BIOS `J2CN61WW`)** running **Linux Mint 27 / Ubuntu 26.04 (`resolute`), Kernel `7.0.0-56-generic`, Intel i915 + NVIDIA RTX 3060 `GA106M` (`0000:00:01.0` `\_SB_.PC00.PEG1`, `LNXPOWER:00`)**.

## Features

- **Zero-Leak 3-Mode GPU Switching (RTD3 / D3cold):** Keeps Intel `i915` as the primary display driver via `prime-select on-demand`, so the internal `eDP-1` panel never stripes and **Thunderbolt 4 (`DP-1`/`DP-2`)** always works. Launches discrete-GPU workloads cleanly via `legion-gpu-run` with explicit dGPU leases, while idling at **~0.00 W (`D3cold`)** without removing the card from PCIe (`0000:00:01.0` + `0x10de` use safe `power/control="auto"`).
- **Built-in TLP-Replacing Power Optimizer:** Replaces external `tlp` and `power-profiles-daemon` configs inside `legion-toolkit-daemon` — AC/Battery CPU EPP, boost, Intel RAPL PL1/PL2 soft limits (down to 5 W), PCIe ASPM, Wi-Fi and audio power saving, `nmi_watchdog=0`, and `dirty_writeback_centisecs=1500`.
- **Anti-Striping EDID & GRUB Management:** Automatically validates `/lib/firmware/edid/legion-edp.bin` (`>= 128` bytes and `00ffffffffffff00` magic header; extracts from `/sys/class/drm/card*-eDP-1/edid` if needed), installs `/etc/initramfs-tools/hooks/legion-edid`, and manages `/etc/default/grub.d/90-legion-linux-toolkit.cfg` (`i915.enable_psr=1`, `i915.enable_fbc=1`, `i915.enable_dpcd_backlight=0`, `pcie_aspm=force`, and validated `drm.edid_firmware=eDP-1:edid/legion-edp.bin`).
- **Install-Time Hardware & BIOS Probe:** Runs `/usr/bin/legion-toolkit-daemon --probe-hardware --output /var/lib/legion-linux-toolkit/hardware-profile.json` during `.deb` installation before starting the daemon so hardware capabilities, BIOS interfaces, battery, panel, and storage topology are detected automatically.
- **Power Modes, Fan Curves & Dual-Boot Safety:** Quiet, Balanced, Performance, and Custom modes with 5 charger presets (`300W`, `C245`, `170W`, `C140`, `Battery Saver`), Thermal Guard, interactive 1–10 point dual-fan curves (`Fan 1` / `Fan 2`), Kernel >= 6.14 NULL-safe patched `legion-laptop` DKMS module (`0.1.12`), and automatic EC factory reset on shutdown/reboot for Windows dual-boot.
- **Automation, Tray & CLI:** Event-driven rules (AC/Battery, display resolution/Hz/scale/brightness, external monitor hotplug restore, hardware toggles), close-to-tray desktop app (`legion-toolkit-gui`), and CLI (`legion-toolkit-cli`). Legacy command names (`legion-daemon`, `legion-gui`, `legion-cli`) remain symlinked for compatibility.

## Installation & Upgrade from `legion-ctl` (`.deb`)

`legion-linux-toolkit` declares `Replaces: legion-ctl`, `Conflicts: legion-ctl`, and `Provides: legion-ctl`, so installing v1.1.0 upgrades cleanly:

```bash
sudo apt install ./dist/legion-linux-toolkit_1.1.0_amd64.deb
```

During installation, `postinst` automatically:
1. Migrates `/etc/legion-ctl/config.toml` → `/etc/legion-linux-toolkit/config.toml` (keeping a backup in `/var/lib/legion-linux-toolkit/backups/`).
2. Backs up and removes legacy `/etc/udev/rules.d/00-remove-nvidia.rules`.
3. Backs up `/etc/tlp.d/99-legion-custom.conf` and masks conflicting services (`tlp`, `power-profiles-daemon`, `nvidia-persistenced`), disables `thermald` `< 2.5.14`, and cleans up standalone legacy `legion-daemon.service`.
4. Configures RTD3 modprobe (`/etc/modprobe.d/legion-linux-toolkit-nvidia.conf`) and `systemd-suspend` nofreeze drop-in (`/etc/systemd/system/systemd-suspend.service.d/legion-linux-toolkit-nofreeze.conf`).
5. Validates the `eDP-1` EDID, installs the `legion-edid` initramfs hook and `/etc/default/grub.d/90-legion-linux-toolkit.cfg`, and deduplicates conflicting flags in `/etc/default/grub` only when present.
6. Builds/installs the Kernel >= 6.14-patched `legion-laptop/0.1.12` DKMS module (non-fatal).
7. Runs the install-time hardware probe (`hardware-profile.json`) and starts `legion-linux-toolkit-daemon.service`.

Purging (`sudo apt purge legion-linux-toolkit`) restores masked/disabled services (including `tlp`), restores `/etc/tlp.d/99-legion-custom.conf` if missing, and removes managed drop-ins.

## Step 1: NVIDIA Closed 580 + RTD3 Setup

To enable the closed proprietary **`nvidia-driver-580`** (avoiding `-open`, which previously froze lockscreen on resume) with fine-grained D3cold sleep and Intel `i915` PRIME On-Demand:

```bash
# Preview planned changes without modifying the system (no root required)
/usr/libexec/legion-linux-toolkit/setup-nvidia-rtd3.sh --dry-run

# Apply configuration
sudo /usr/libexec/legion-linux-toolkit/setup-nvidia-rtd3.sh
sudo reboot
```

After reboot, wait ~10s idle (do **not** run `nvidia-smi` first, as it wakes the dGPU) and verify:

```bash
lspci -nn | grep -i 10de
prime-select query                                               # on-demand
cat /sys/bus/pci/devices/0000:01:00.0/power/runtime_status       # suspended
cat /sys/bus/pci/devices/0000:01:00.0/power_state                # D3cold
legion-toolkit-cli gpu status
```

## Quick CLI Usage

```bash
legion-toolkit-cli status
legion-toolkit-cli power-mode set balanced
legion-toolkit-cli preset apply battery
legion-toolkit-cli toggle set conservation on
legion-toolkit-cli gpu status
legion-gpu-run <command> [args...]
```

## Thunderbolt 4 Support

Because `prime-select on-demand` keeps Intel `i915` (`card1`) as the primary display driver for both `eDP-1` and the left Thunderbolt 4 outputs (`DP-1` / `DP-2`), external Thunderbolt 4 monitors continue to work normally even while the NVIDIA dGPU is asleep in `D3cold`.

## Building from Source

```bash
cd apps/legion-gui && npm ci && npm run build && cd ../..
cargo build --release --workspace
bash deploy/packaging/build_deb.sh
```

This outputs `dist/legion-linux-toolkit_1.1.0_amd64.deb`. See [deploy/README.md](deploy/README.md) for additional systemd, udev, and DKMS details.

## License

GPL-3.0-or-later
