# LegionLinuxToolkit

Hardware control, GPU switching, power saving, fan curves, and automation for Lenovo Legion laptops on Linux. Built with Rust and Tauri v2.

Tested on Lenovo Legion Y9000P IAH7H / 5 Pro 16IAH7H (`82RF`, BIOS `J2CN61WW`) running Linux Mint 27 / Ubuntu 26.04, Kernel `7.0.0-56-generic`, Intel `i915` + NVIDIA RTX 3060.

## What it does

- Switches between Quiet, Balanced, Performance, and Custom power modes with 5 charger presets (`300W`, `245W`, `170W`, `140W USB-C`, `Battery Saver`).
- Replaces external `tlp` and `power-profiles-daemon` with built-in AC/Battery tuning for CPU EPP, Turbo Boost, max perf %, P-Core clock cap, PCIe ASPM, Wi-Fi, USB autosuspend, and RAPL limits.
- Switches GPU mode (`Integrated Only`, `Auto by App`, `Discrete GPU`) without rebooting. The built-in `eDP-1` panel and Thunderbolt 4 outputs stay on Intel `i915`, so the NVIDIA card sleeps at `0 W` when idle.
- Edits 1–10 point dual fan curves with Thermal Guard step-downs and a patched `legion-laptop` DKMS module (`0.1.12`) for Kernel >= 6.14, plus EC reset on shutdown for Windows dual-boot.
- Controls battery conservation, rapid charge, Fn lock, keyboard backlight, display resolution/Hz/scale/brightness, and event-driven automation rules.
- Ships a compact bilingual desktop app (Vietnamese / English) with system tray support and a CLI (`legion-toolkit-cli`).

## Install

Download the `.deb` from Releases and install it with `apt`:

```bash
sudo apt install ./legion-linux-toolkit_2.1.4_amd64.deb
```

Upgrading from `legion-ctl` migrates `/etc/legion-ctl/config.toml` automatically. During setup, `postinst` masks conflicting power services (`tlp`, `power-profiles-daemon`, `nvidia-persistenced`, `nvidia-powerd`), installs the `eDP-1` EDID anti-striping config, probes supported hardware features, and starts `legion-linux-toolkit-daemon`. Running `sudo apt purge legion-linux-toolkit` restores those services and removes managed drop-ins.

## Optional: NVIDIA sleep setup

To configure the proprietary `nvidia-driver-580` with RTD3 D3cold sleep and Intel `i915` PRIME On-Demand:

```bash
/usr/libexec/legion-linux-toolkit/setup-nvidia-rtd3.sh --dry-run
sudo /usr/libexec/legion-linux-toolkit/setup-nvidia-rtd3.sh
sudo reboot
```

After reboot, wait ~10 seconds idle and check:

```bash
legion-toolkit-cli gpu status
```

## CLI

```bash
legion-toolkit-cli status
legion-toolkit-cli power-mode set balanced
legion-toolkit-cli preset apply battery
legion-toolkit-cli toggle set conservation on
legion-gpu-run <command> [args...]
```

Legacy command names (`legion-daemon`, `legion-gui`, `legion-cli`) remain symlinked.

## Build from source

```bash
cd apps/legion-gui && npm ci && npm run build && cd ../..
cargo build --release --workspace
bash deploy/packaging/build_deb.sh
```

Output: `dist/legion-linux-toolkit_2.1.4_amd64.deb`. See [deploy/README.md](deploy/README.md) for systemd, udev, and DKMS details.

## License

GPL-3.0-or-later
