# Linux Mint Deployment Guide (`legion-ctl`)

Production system integration files for running **`legion-ctl`** (`legion-daemon`, `legion-cli`, and `legion-gui`) on **Linux Mint** (verified against **Linux Mint 27 / Kernel 7.0** on **Lenovo Legion 5 Pro 16IAH7H / Legion Y9000P IAH7H**, model `82RF`, BIOS `J2CN61WW`).

## Directory Layout

| Path | Purpose |
|---|---|
| `deploy/packaging/build_deb.sh` | Zero-`sudo` all-in-one `.deb` builder (`fakeroot dpkg-deb --build`) bundling binaries, systemd, udev, desktop/autostart entries, icons, and `legion-laptop` DKMS sources |
| `deploy/packaging/legion-ctl.svg` | Scalable vector application icon (also pre-rendered PNGs/ICO in `deploy/packaging/icons/` and `apps/legion-gui/src-tauri/icons/`) |
| `deploy/systemd/legion-daemon.service` | Root systemd unit running `/usr/bin/legion-daemon` with group `legion-ctl`, `/run/legion-ctl/daemon.sock` (`0750` dir / `0660` socket), `/etc/legion-ctl/config.toml`, graceful `SIGTERM`, and sysfs/hidraw/efivarfs-safe hardening |
| `deploy/udev/99-legion-ctl.rules` | Grants `legion-ctl` group write access to panel backlight, `platform::kbd_backlight`, ITE `048d` `hidraw`, and battery `charge_types` |
| `deploy/desktop/legion-ctl.desktop` | XDG application menu entry with Quiet/Balanced/Performance desktop actions |
| `deploy/autostart/legion-gui.desktop` | XDG autostart entry launching `/usr/bin/legion-gui --minimized` into the Cinnamon/GNOME/XFCE/MATE/KDE system tray |
| `deploy/scripts/collect_hardware_dump.sh` | Strictly **read-only**, D3cold-safe hardware diagnostic dump (`hardware_dump_16IAH7H.txt`) |
| `deploy/scripts/install_linux_mint.sh` | Safe, idempotent script installer (to `/usr/local/bin`) supporting DKMS, udev, systemd, desktop/icons, autostart, and service conflict checks |
| `deploy/scripts/uninstall_linux_mint.sh` | Clean uninstaller with optional `--remove-dkms` and `--purge-config` |

---

## 1. Build Binaries First

Build the frontend and Rust workspace as your normal user (not `root`):

```bash
# 1. Build Tauri frontend assets
cd apps/legion-gui
npm install
npm run build

# 2. Build Rust workspace (legion-daemon, legion-cli, legion-gui)
cd ../..
cargo build --release --workspace
```

Compiled binaries are placed in `target/release/`.

---

## 2. Install on Linux Mint

### Option A: All-in-One `.deb` Package (Recommended)

Build the single `.deb` package (no `sudo` required; requires `fakeroot` and `dpkg-deb`):

```bash
./deploy/packaging/build_deb.sh
```

Install the generated package (either double-click `dist/legion-ctl_*.deb` in your file manager to open **GDebi / Software Installer**, or install from a terminal):

```bash
sudo apt install ./dist/legion-ctl_*.deb
```

The `.deb` installs `/usr/bin/{legion-gui,legion-daemon,legion-cli}`, systemd unit (`/lib/systemd/system/legion-daemon.service`), udev rules (`/lib/udev/rules.d/99-legion-ctl.rules`), menu & autostart entries, hicolor icons, and bundled `legion-laptop` DKMS sources (`/usr/src/legion-laptop-0.1.11/`). It creates the `legion-ctl` group, adds `$SUDO_USER` (and local `sudo`/`adm` accounts), enables/starts `legion-daemon.service`, and non-fatally attempts DKMS build/install if `dkms` and matching kernel headers are installed.

To uninstall the `.deb`:

```bash
sudo apt remove legion-ctl
# Or also purge /etc/legion-ctl and /var/lib/legion-ctl:
sudo apt purge legion-ctl
```

### Option B: Script Installer (`/usr/local/bin`)

Run the idempotent installer with `sudo`:

```bash
# Standard install (binaries, group, udev, systemd, autostart, conflict audit)
sudo ./deploy/scripts/install_linux_mint.sh

# Full install including the legion_laptop DKMS driver from LLLRefs/kernel_module
sudo ./deploy/scripts/install_linux_mint.sh --with-dkms

# Also stop/disable/mask conflicting services (thermald < 2.5.14, power-profiles-daemon, legiond)
sudo ./deploy/scripts/install_linux_mint.sh --with-dkms --disable-conflicting-services
```

Available flags:

- `--with-dkms` — Builds and installs `legion_laptop` via DKMS (needed for EC fan curves, fan RPM, EC CPU/GPU/IC sensors, OverDrive, Rapid Charge, and WMI hardware toggles).
- `--skip-dkms` — Explicitly skips DKMS installation.
- `--disable-conflicting-services` — Stops, disables, and masks conflicting services (`thermald` if `< 2.5.14`, `power-profiles-daemon`, and legacy `legiond*`).
- `--bin-dir <DIR>` — Install binaries from a custom directory instead of auto-detecting `target/release` or `target/debug`.
- `--no-start` — Enable `legion-daemon.service` without starting it immediately.

### Post-Install Verification

Log out and log back in (or run `newgrp legion-ctl` in your current shell) so your user session picks up membership in the `legion-ctl` group, then verify:

```bash
# 1. Daemon running cleanly
systemctl status legion-daemon.service

# 2. Unix socket permissions (root:legion-ctl, 0660)
ls -la /run/legion-ctl/daemon.sock

# 3. Backlight write permission (group legion-ctl, 0664)
ls -la /sys/class/backlight/*/brightness

# 4. Quick CLI connectivity check
legion-cli status
```

### Overriding Daemon Flags or Binary Path

Do not edit `/etc/systemd/system/legion-daemon.service` directly; create a systemd drop-in instead:

```bash
sudo systemctl edit legion-daemon.service
```

Example drop-in:

```ini
[Service]
ExecStart=
ExecStart=/usr/local/bin/legion-daemon --config /etc/legion-ctl/config.toml
```

---

## 3. `legion_laptop` DKMS & Secure Boot (MOK)

On **Kernel 7.0+**, mainline `lenovo_wmi_gamezone` owns `/sys/class/platform-profile/platform-profile-0`, while `ideapad_laptop` (`VPC2004:00`) provides `conservation_mode`, `fn_lock`, `usb_charging`, `camera_power`, and `platform::kbd_backlight`. Installing the out-of-tree `legion_laptop` DKMS module from `LLLRefs/kernel_module` coexists cleanly with mainline `lenovo_wmi_gamezone` and adds:

- `/sys/bus/platform/devices/legion` (`powermode`, `rapidcharge`, `battery_conservation`, `overdrive`, `fan_fullspeed`, `winkey`, `touchpad`, `gsync`, `igpumode`, WMI power limits)
- `legion_hwmon` (`temp1..3` CPU/GPU/IC temps, `fan1..2` RPM, 10-point EC fan curve, `minifancurve`)
- Optional `platform::ylogo` lid logo LED

### Prerequisites

```bash
sudo apt update
sudo apt install -y dkms build-essential linux-headers-$(uname -r) mokutil openssl
```

### Secure Boot MOK Enrollment

Check whether Secure Boot is active:

```bash
mokutil --sb-state
```

If **SecureBoot enabled** is reported, unsigned or un-enrolled out-of-tree modules will be rejected by `modprobe legion_laptop` with `Required key not available`. Enroll DKMS's Machine Owner Key (one-time per machine):

```bash
# 1. Build & sign module via DKMS (generates /var/lib/dkms/mok.pub if not present)
sudo ./deploy/scripts/install_linux_mint.sh --with-dkms

# 2. Import DKMS public key into MOK (you will be prompted to set a one-time password)
sudo mokutil --import /var/lib/dkms/mok.pub

# 3. Reboot; in the blue "Perform MOK management" screen choose:
#    Enroll MOK -> Continue -> Yes -> enter your one-time password -> Reboot

# 4. After reboot, verify the module is loaded
lsmod | grep legion_laptop
ls -la /sys/bus/platform/devices/legion
```

---

## 4. Conflicting Services (`thermald`, `power-profiles-daemon`, `legiond`)

| Service | Issue on `16IAH7H` / BIOS `J2CN` | Recommendation |
|---|---|---|
| **`thermald` (`< 2.5.14`, e.g. `2.5.11` on Linux Mint 27)** | Continuously writes Intel RAPL/DPTF power limits and fights `legion-daemon` soft CPU limits (`PL1`/`PL2`). `LenovoLegionLinux` specifically notes J2CN requires `thermald >= 2.5.14` for adaptive DPTF without conflict. | Stop/disable/mask `thermald` (`--disable-conflicting-services`) OR upgrade `thermald` to `>= 2.5.14` and leave soft CPU limits on Firmware Default. |
| **`power-profiles-daemon`** | Writes `/sys/class/platform-profile/platform-profile-0/profile` on desktop power changes, potentially overriding `legion-daemon` modes or bypassing `PolicyEngine` battery safety guards. | Stop/disable/mask `power-profiles-daemon` so `legion-daemon` is the sole owner of platform profiles. |
| **`legiond` (`legiond-onresume`, `legiond-cpuset`)** | Legacy daemon from `LenovoLegionLinux`; running both daemons causes concurrent EC/sysfs writes. | Ensure `legiond` is disabled/uninstalled when using `legion-daemon`. |
| **`tlp`** | May adjust CPU EPP, PCI power, or battery thresholds independently. | Not installed by default on Mint; disable or exclude overlapping settings if used. |

To re-enable system services later:

```bash
sudo systemctl unmask thermald power-profiles-daemon
sudo systemctl enable --now thermald power-profiles-daemon
```

---

## 5. Collecting a Read-Only Hardware Dump

Before debugging hardware behavior or reporting an issue, capture a strictly read-only snapshot of sysfs, hwmon, RAPL, power supplies, PCI GPUs, DRM/xrandr, LEDs, backlight, and services:

```bash
./deploy/scripts/collect_hardware_dump.sh
# Or write to a custom path:
./deploy/scripts/collect_hardware_dump.sh /tmp/hardware_dump_16IAH7H.txt
```

- Runs cleanly without `sudo` (root-only nodes like RAPL `energy_uj` and `dmidecode` are noted gracefully).
- **D3cold-safe**: `nvidia-smi -q -d POWER` is invoked **only** if an NVIDIA PCI GPU is present and its `power/runtime_status` is `active`, preventing accidental wakeups from D3cold sleep.

---

## 6. Linux Mint Cinnamon Keyboard Shortcuts (`legion-cli`)

Cinnamon lets you bind custom hotkeys directly to `legion-cli` without X11 global-grab quirks.

1. Open **System Settings → Keyboard → Shortcuts → Custom Shortcuts**.
2. Click **Add custom shortcut**.
3. Enter a **Name** and **Command** from the recipes below, then bind a **Keyboard binding**.

### Ready-to-Use Recipes

> **Note:** Examples use `legion-cli` on `$PATH` (installed to `/usr/bin/legion-cli` by the `.deb` package, or `/usr/local/bin/legion-cli` by `install_linux_mint.sh`).

| Shortcut Purpose | Suggested Binding | Command |
|---|---|---|
| **Cycle Power Mode** (`Quiet → Balanced → Performance`, J2CN battery-safe) | `Ctrl+Alt+P` (or `Fn+Q` override) | `legion-cli power-mode cycle` |
| **Set Quiet Mode** | `Ctrl+Alt+1` | `legion-cli power-mode set quiet` |
| **Set Balanced Mode** | `Ctrl+Alt+2` | `legion-cli power-mode set balanced` |
| **Set Performance Mode** | `Ctrl+Alt+3` | `legion-cli power-mode set performance` |
| **Cycle Refresh Rate (`Fn+R` equivalent: 165 Hz ↔ 60 Hz on `eDP-1`)** | `Super+R` (or `Ctrl+Alt+R`) | `bash -c 'cur=$(xrandr --query | awk "/^eDP-1 connected/{f=1;next} f && /\*/{for(i=2;i<=NF;i++) if(\$i~/\*/){gsub(/[*+]/,\"\",\$i); print int(\$i); exit}}"); target=$([ "${cur:-60}" -gt 100 ] && echo 60 || echo 165); xrandr --output eDP-1 --rate "$target" && notify-send "Legion Ctl" "Display refresh rate: ${target} Hz"'` |
| **Toggle Panel OverDrive** | `Ctrl+Alt+O` | `legion-cli toggle set overdrive toggle` |
| **Toggle Touchpad Lock** | `Ctrl+Alt+T` | `legion-cli toggle set touchpad-lock toggle` |
| **Toggle WinKey Lock** | `Ctrl+Alt+W` | `legion-cli toggle set win-key-lock toggle` |
| **Cycle White Keyboard Backlight (`Off → Low → High`)** | `Ctrl+Alt+K` | `legion-cli kbd-light cycle` |
| **Toggle Battery Conservation Mode (~60% cap)** | `Ctrl+Alt+B` | `legion-cli toggle set conservation toggle` |
| **Toggle Fan Full Speed** | `Ctrl+Alt+F` | `legion-cli toggle set fan-full-speed toggle` |
| **Run Quick Action: Silent Battery** | `Ctrl+Alt+S` | `legion-cli quick-action run silent-battery` |
| **Run Quick Action: Gaming Prep** | `Ctrl+Alt+G` | `legion-cli quick-action run gaming-prep` |
| **Deactivate dGPU (kill lingering GPU processes)** | `Ctrl+Alt+D` | `legion-cli gpu deactivate` |

> **Tip:** Run `legion-cli --help` (and `legion-cli <subcommand> --help`) to inspect all available flags, JSON output options (`--json`), and custom `--socket` overrides supported by your installed build.

---

## 7. Uninstall

```bash
# Remove binaries, systemd unit, udev rules, and autostart entry (preserves /etc/legion-ctl)
sudo ./deploy/scripts/uninstall_linux_mint.sh

# Also remove the LenovoLegionLinux DKMS kernel module and purge config/state
sudo ./deploy/scripts/uninstall_linux_mint.sh --remove-dkms --purge-config
```
