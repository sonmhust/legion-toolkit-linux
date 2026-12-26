#!/usr/bin/env bash
#
# install_linux_mint.sh — Safe, idempotent installer for legion-ctl on Linux Mint
# (verified against Linux Mint 27 / Kernel 7.0, Legion Y9000P / 5 Pro 16IAH7H / 82RF / J2CN).
#
# Usage:
#   sudo ./deploy/scripts/install_linux_mint.sh [OPTIONS]
#
# Options:
#   --with-dkms                     Build & install legion_laptop DKMS module from LLLRefs/kernel_module
#   --skip-dkms                     Skip DKMS installation (default if neither flag is passed)
#   --disable-conflicting-services  Stop & disable conflicting services (thermald < 2.5.14, power-profiles-daemon, legiond)
#   --bin-dir DIR                   Directory containing built binaries (default: auto-detect target/release or target/debug)
#   --no-start                      Install & enable legion-daemon.service without starting it immediately
#   -h, --help                      Show this help message

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEPLOY_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${DEPLOY_DIR}/.." && pwd)"

INSTALL_BIN_DIR="/usr/local/bin"
SYSTEMD_UNIT_DST="/etc/systemd/system/legion-daemon.service"
UDEV_RULE_DST="/etc/udev/rules.d/99-legion-ctl.rules"
GROUP_NAME="legion-ctl"
DKMS_PKG="legion-laptop"
DKMS_VER="0.1.12"
DKMS_SRC_DIR="/usr/src/${DKMS_PKG}-${DKMS_VER}"

OPT_DKMS="auto"
OPT_DISABLE_CONFLICTS=0
OPT_NO_START=0
OPT_BIN_DIR=""

log_info() { printf '[INFO] %s\n' "$*"; }
log_ok()   { printf '[ OK ] %s\n' "$*"; }
log_warn() { printf '[WARN] %s\n' "$*" >&2; }
log_err()  { printf '[ERR ] %s\n' "$*" >&2; }

usage() {
    cat <<'EOF'
Usage: sudo ./deploy/scripts/install_linux_mint.sh [OPTIONS]

Safe, idempotent Linux Mint system installer for legion-ctl.

Options:
  --with-dkms                     Build & install the legion_laptop DKMS driver from LLLRefs/kernel_module
  --skip-dkms                     Explicitly skip DKMS installation (default)
  --disable-conflicting-services  Stop & disable conflicting services (thermald < 2.5.14, power-profiles-daemon, legiond)
  --bin-dir DIR                   Path to compiled legion-daemon / legion-cli / legion-gui binaries
  --no-start                      Enable legion-daemon.service without starting it now
  -h, --help                      Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --with-dkms)
            OPT_DKMS="yes"
            shift
            ;;
        --skip-dkms)
            OPT_DKMS="no"
            shift
            ;;
        --disable-conflicting-services)
            OPT_DISABLE_CONFLICTS=1
            shift
            ;;
        --bin-dir)
            if [[ $# -lt 2 ]]; then
                log_err "--bin-dir requires a directory argument."
                exit 1
            fi
            OPT_BIN_DIR="$2"
            shift 2
            ;;
        --no-start)
            OPT_NO_START=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            log_err "Unknown option: $1"
            usage
            exit 1
            ;;
    esac
done

if [[ "${EUID}" -ne 0 ]]; then
    log_err "This installer must be run with root privileges."
    log_err "Re-run with: sudo $0 $*"
    exit 1
fi

TARGET_USER="${SUDO_USER:-}"
TARGET_HOME=""
if [[ -n "$TARGET_USER" && "$TARGET_USER" != "root" ]]; then
    TARGET_HOME="$(getent passwd "$TARGET_USER" | cut -d: -f6 || true)"
fi

# ----------------------------------------------------------------------------
# 1. Detect Secure Boot status (important for out-of-tree DKMS signing)
# ----------------------------------------------------------------------------
is_secure_boot_enabled() {
    if command -v mokutil >/dev/null 2>&1; then
        if mokutil --sb-state 2>/dev/null | grep -qi 'SecureBoot enabled'; then
            return 0
        fi
        return 1
    fi
    return 1
}

# ----------------------------------------------------------------------------
# 2. Optional DKMS installation of legion_laptop
# ----------------------------------------------------------------------------
install_dkms_module() {
    local kmod_src="${REPO_ROOT}/LLLRefs/kernel_module"
    local kver
    kver="$(uname -r)"

    if [[ ! -d "$kmod_src" || ! -f "${kmod_src}/legion-laptop.c" ]]; then
        log_err "Kernel module sources not found at ${kmod_src}."
        exit 1
    fi

    if ! command -v dkms >/dev/null 2>&1; then
        log_err "dkms is not installed. Install prerequisites first:"
        log_err "  sudo apt update && sudo apt install -y dkms build-essential linux-headers-${kver} mokutil openssl"
        exit 1
    fi

    if [[ ! -d "/lib/modules/${kver}/build" ]]; then
        log_err "Kernel headers missing at /lib/modules/${kver}/build."
        log_err "Install with: sudo apt update && sudo apt install -y linux-headers-${kver}"
        exit 1
    fi

    if is_secure_boot_enabled; then
        log_warn "Secure Boot is ENABLED on this machine!"
        log_warn "DKMS signs out-of-tree modules using its Machine Owner Key (/var/lib/dkms/mok.pub)."
        log_warn "If you have not enrolled DKMS's MOK yet, run:"
        log_warn "  sudo mokutil --import /var/lib/dkms/mok.pub"
        log_warn "and reboot to complete MOK enrollment before 'modprobe legion_laptop' can load."
    fi

    log_info "Preparing DKMS source tree at ${DKMS_SRC_DIR}..."
    mkdir -p "${DKMS_SRC_DIR}"
    rm -rf "${DKMS_SRC_DIR:?}/"*
    cp -a "${kmod_src}/Makefile" "${kmod_src}/dkms.conf" "${kmod_src}/legion-laptop.c" "${kmod_src}/issue-warning.sh" "${DKMS_SRC_DIR}/"
    # Normalize CRLF -> LF across all copied DKMS files and align dkms.conf with DKMS_PKG/DKMS_VER.
    sed -i 's/\r$//' \
        "${DKMS_SRC_DIR}/legion-laptop.c" \
        "${DKMS_SRC_DIR}/Makefile" \
        "${DKMS_SRC_DIR}/dkms.conf" \
        "${DKMS_SRC_DIR}/issue-warning.sh"
    sed -i \
        -e "s/^PACKAGE_NAME=.*/PACKAGE_NAME=\"${DKMS_PKG}\"/" \
        -e "s/^PACKAGE_VERSION=.*/PACKAGE_VERSION=\"${DKMS_VER}\"/" \
        "${DKMS_SRC_DIR}/dkms.conf"
    # Patch upstream NULL-pointer dereference in legion_laptop on Kernel >= 6.14 when
    # mainline lenovo-wmi-gamezone owns platform_profile (priv->ppdev == NULL).
    python3 - "${DKMS_SRC_DIR}/legion-laptop.c" <<'PY'
import sys
path = sys.argv[1]
src = open(path, "r", encoding="utf-8").read()

old_store = """#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 14, 0)
\tlegion_platform_profile_notify(priv->ppdev);
#else
\tlegion_platform_profile_notify();
#endif"""
new_store = """#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 14, 0)
\tif (priv->platform_profile_registered && priv->ppdev)
\t\tlegion_platform_profile_notify(priv->ppdev);
#else
\tif (priv->platform_profile_registered)
\t\tlegion_platform_profile_notify();
#endif"""

old_notify = """#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 14, 0)
\tplatform_profile_notify(dev);
#else"""
new_notify = """#if LINUX_VERSION_CODE >= KERNEL_VERSION(6, 14, 0)
\tif (!dev)
\t\treturn;
\tplatform_profile_notify(dev);
#else"""

assert src.count(old_store) == 1, f"expected 1 powermode_store notify call, found {src.count(old_store)}"
assert src.count(old_notify) == 1, f"expected 1 platform_profile_notify call, found {src.count(old_notify)}"
src = src.replace(old_store, new_store, 1).replace(old_notify, new_notify, 1)
open(path, "w", encoding="utf-8").write(src)
PY

    if ! dkms status -m "${DKMS_PKG}" -v "${DKMS_VER}" 2>/dev/null | grep -q "${DKMS_PKG}"; then
        log_info "Adding ${DKMS_PKG}/${DKMS_VER} to DKMS..."
        dkms add -m "${DKMS_PKG}" -v "${DKMS_VER}"
    else
        log_info "${DKMS_PKG}/${DKMS_VER} already registered in DKMS; rebuilding..."
    fi

    dkms build -m "${DKMS_PKG}" -v "${DKMS_VER}" --force
    dkms install -m "${DKMS_PKG}" -v "${DKMS_VER}" --force
    log_ok "DKMS module ${DKMS_PKG}/${DKMS_VER} built and installed."

    log_info "Loading legion_laptop kernel module..."
    if modprobe legion_laptop 2>/dev/null; then
        log_ok "legion_laptop module loaded successfully."
    else
        if is_secure_boot_enabled; then
            log_warn "modprobe legion_laptop failed (likely Secure Boot MOK not enrolled yet)."
            log_warn "Enroll /var/lib/dkms/mok.pub with 'sudo mokutil --import /var/lib/dkms/mok.pub' and reboot."
        else
            log_warn "modprobe legion_laptop did not succeed; inspect 'dmesg | grep -i legion' for details."
        fi
    fi
}

if [[ "$OPT_DKMS" == "yes" ]]; then
    install_dkms_module
elif [[ "$OPT_DKMS" == "no" ]]; then
    log_info "Skipping legion_laptop DKMS installation (--skip-dkms)."
else
    if lsmod | grep -q '^legion_laptop\b'; then
        log_ok "legion_laptop kernel module is already loaded."
    elif command -v dkms >/dev/null 2>&1 && dkms status 2>/dev/null | grep -q "${DKMS_PKG}"; then
        log_ok "${DKMS_PKG} DKMS module is already registered."
    else
        log_info "Skipping DKMS install by default. Re-run with '--with-dkms' to install legion_laptop (required for fan curves, EC sensors, overdrive, rapidcharge)."
    fi
fi

# ----------------------------------------------------------------------------
# 3. Create legion-ctl group & add invoking user
# ----------------------------------------------------------------------------
if getent group "${GROUP_NAME}" >/dev/null 2>&1; then
    log_ok "System group '${GROUP_NAME}' already exists."
else
    log_info "Creating system group '${GROUP_NAME}'..."
    groupadd --system "${GROUP_NAME}"
    log_ok "Created system group '${GROUP_NAME}'."
fi

if [[ -n "$TARGET_USER" && "$TARGET_USER" != "root" ]]; then
    if id -nG "$TARGET_USER" | tr ' ' '\n' | grep -qx "${GROUP_NAME}"; then
        log_ok "User '${TARGET_USER}' is already in group '${GROUP_NAME}'."
    else
        log_info "Adding user '${TARGET_USER}' to group '${GROUP_NAME}'..."
        usermod -aG "${GROUP_NAME}" "$TARGET_USER"
        log_ok "Added '${TARGET_USER}' to '${GROUP_NAME}' (log out and back in for group change to take effect)."
    fi
else
    log_warn "SUDO_USER is not set; remember to add your desktop user to '${GROUP_NAME}': sudo usermod -aG ${GROUP_NAME} <username>"
fi

# ----------------------------------------------------------------------------
# 4. Locate & install compiled binaries
# ----------------------------------------------------------------------------
resolve_bin_dir() {
    if [[ -n "$OPT_BIN_DIR" ]]; then
        printf '%s' "$OPT_BIN_DIR"
        return 0
    fi
    if [[ -x "${REPO_ROOT}/target/release/legion-daemon" ]]; then
        printf '%s' "${REPO_ROOT}/target/release"
        return 0
    fi
    if [[ -x "${REPO_ROOT}/target/debug/legion-daemon" ]]; then
        printf '%s' "${REPO_ROOT}/target/debug"
        return 0
    fi
    printf '%s' "${REPO_ROOT}/target/release"
}

BIN_SRC_DIR="$(resolve_bin_dir)"
log_info "Looking for built binaries in ${BIN_SRC_DIR}..."

installed_daemon=0
installed_any=0

for bin in legion-daemon legion-cli legion-gui; do
    src_path="${BIN_SRC_DIR}/${bin}"
    dst_path="${INSTALL_BIN_DIR}/${bin}"
    if [[ -x "$src_path" ]]; then
        # Stop daemon temporarily before replacing its binary if running.
        if [[ "$bin" == "legion-daemon" ]] && systemctl is-active --quiet legion-daemon.service 2>/dev/null; then
            log_info "Stopping running legion-daemon.service before updating binary..."
            systemctl stop legion-daemon.service || true
        fi
        install -D -m 0755 "$src_path" "$dst_path"
        log_ok "Installed ${bin} -> ${dst_path}"
        installed_any=1
        [[ "$bin" == "legion-daemon" ]] && installed_daemon=1
    else
        log_warn "Binary not found: ${src_path} (skipping ${bin})"
    fi
done

if [[ "$installed_any" -eq 0 ]]; then
    log_err "No compiled binaries found in ${BIN_SRC_DIR}."
    log_err "Build the workspace first (as your regular user, not root):"
    log_err "  cd ${REPO_ROOT}/apps/legion-gui && npm install && npm run build"
    log_err "  cd ${REPO_ROOT} && cargo build --release --workspace"
    exit 1
fi

# ----------------------------------------------------------------------------
# 5. Install systemd unit & udev rules
# ----------------------------------------------------------------------------
log_info "Installing systemd service -> ${SYSTEMD_UNIT_DST}"
install -D -m 0644 "${DEPLOY_DIR}/systemd/legion-daemon.service" "${SYSTEMD_UNIT_DST}"
# Align ExecStart with INSTALL_BIN_DIR (/usr/local/bin) when installed by script
sed -i "s|^ExecStart=/usr/bin/legion-daemon$|ExecStart=${INSTALL_BIN_DIR}/legion-daemon|" "${SYSTEMD_UNIT_DST}"

log_info "Installing udev rules -> ${UDEV_RULE_DST}"
install -D -m 0644 "${DEPLOY_DIR}/udev/99-legion-ctl.rules" "${UDEV_RULE_DST}"

log_info "Reloading udev rules and triggering backlight/leds/hidraw/power_supply subsystems..."
udevadm control --reload-rules
udevadm trigger --subsystem-match=backlight --subsystem-match=leds --subsystem-match=hidraw --subsystem-match=power_supply || true
log_ok "udev rules reloaded."

log_info "Reloading systemd manager configuration..."
systemctl daemon-reload

if [[ "$installed_daemon" -eq 1 ]]; then
    if [[ "$OPT_NO_START" -eq 1 ]]; then
        systemctl enable legion-daemon.service
        log_ok "Enabled legion-daemon.service (--no-start: not started)."
    else
        systemctl enable --now legion-daemon.service
        log_ok "Enabled and started legion-daemon.service."
    fi
else
    log_warn "legion-daemon binary was not installed; skipping 'systemctl enable --now legion-daemon.service'."
fi

# ----------------------------------------------------------------------------
# 6. Install hicolor icons, desktop menu entry & XDG autostart entry
# ----------------------------------------------------------------------------
for size in 32 128 256 512; do
    icon_src="${DEPLOY_DIR}/packaging/icons/${size}x${size}.png"
    if [[ -f "$icon_src" ]]; then
        install -D -m 0644 "$icon_src" "/usr/share/icons/hicolor/${size}x${size}/apps/legion-ctl.png"
    fi
done
if [[ -f "${DEPLOY_DIR}/packaging/legion-ctl.svg" ]]; then
    install -D -m 0644 "${DEPLOY_DIR}/packaging/legion-ctl.svg" "/usr/share/icons/hicolor/scalable/apps/legion-ctl.svg"
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi

if [[ -f "${DEPLOY_DIR}/desktop/legion-ctl.desktop" ]]; then
    DESKTOP_DST="/usr/share/applications/legion-ctl.desktop"
    install -D -m 0644 "${DEPLOY_DIR}/desktop/legion-ctl.desktop" "${DESKTOP_DST}"
    sed -i \
        -e "s|/usr/bin/legion-gui|${INSTALL_BIN_DIR}/legion-gui|g" \
        -e "s|/usr/bin/legion-cli|${INSTALL_BIN_DIR}/legion-cli|g" \
        "${DESKTOP_DST}"
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
    fi
    log_ok "Installed desktop entry -> ${DESKTOP_DST}"
fi

if [[ -n "$TARGET_HOME" && -d "$TARGET_HOME" ]]; then
    AUTOSTART_DIR="${TARGET_HOME}/.config/autostart"
    AUTOSTART_DST="${AUTOSTART_DIR}/legion-gui.desktop"
    mkdir -p "$AUTOSTART_DIR"
    install -m 0644 "${DEPLOY_DIR}/autostart/legion-gui.desktop" "$AUTOSTART_DST"
    sed -i "s|/usr/bin/legion-gui|${INSTALL_BIN_DIR}/legion-gui|g" "$AUTOSTART_DST"
    chown "${TARGET_USER}:$(id -gn "$TARGET_USER")" "$AUTOSTART_DIR" "$AUTOSTART_DST"
    log_ok "Installed XDG autostart entry -> ${AUTOSTART_DST}"
else
    log_warn "Skipping user autostart entry (no non-root SUDO_USER home detected)."
    log_warn "Copy ${DEPLOY_DIR}/autostart/legion-gui.desktop to ~/.config/autostart/ manually."
fi

# ----------------------------------------------------------------------------
# 7. Check for conflicting power/thermal services
# ----------------------------------------------------------------------------
handle_conflict() {
    local svc="$1"
    local reason="$2"
    local do_disable="${3:-1}"

    local state_enabled state_active
    state_enabled="$(systemctl is-enabled "$svc" 2>/dev/null || echo 'not-found')"
    state_active="$(systemctl is-active "$svc" 2>/dev/null || echo 'inactive')"

    if [[ "$state_enabled" == "not-found" && "$state_active" == "inactive" ]]; then
        return 0
    fi
    if [[ "$state_enabled" == "disabled" || "$state_enabled" == "masked" ]] && [[ "$state_active" != "active" ]]; then
        return 0
    fi

    log_warn "Conflicting service detected: ${svc} (enabled=${state_enabled}, active=${state_active})"
    log_warn "  Reason: ${reason}"

    if [[ "$OPT_DISABLE_CONFLICTS" -eq 1 && "$do_disable" -eq 1 ]]; then
        log_info "Stopping and disabling ${svc} (--disable-conflicting-services)..."
        systemctl stop "$svc" 2>/dev/null || true
        systemctl disable "$svc" 2>/dev/null || true
        systemctl mask "$svc" 2>/dev/null || true
        log_ok "Stopped, disabled, and masked ${svc}."
    else
        log_warn "  To disable automatically, re-run with --disable-conflicting-services, or run:"
        log_warn "    sudo systemctl disable --now ${svc}"
    fi
}

log_info "Checking for conflicting services (thermald, power-profiles-daemon, legiond, tlp)..."

# Check thermald version specifically (< 2.5.14, e.g., 2.5.11 conflicts with J2CN RAPL/DPTF)
if command -v dpkg-query >/dev/null 2>&1; then
    thermald_info="$(dpkg-query -W -f='${Status}\t${Version}' thermald 2>/dev/null || true)"
    if [[ "$thermald_info" == "install ok installed"$'\t'* ]]; then
        thermald_ver="${thermald_info#*$'\t'}"
        if [[ -n "$thermald_ver" ]] && dpkg --compare-versions "$thermald_ver" lt "2.5.14"; then
            handle_conflict "thermald.service" \
                "thermald ${thermald_ver} (< 2.5.14, e.g., 2.5.11 on Linux Mint 27) fights RAPL/DPTF power limits on BIOS J2CN." \
                1
        else
            log_info "thermald ${thermald_ver} (>= 2.5.14) detected; coordinate soft CPU limits if needed."
        fi
    fi
fi

handle_conflict "power-profiles-daemon.service" \
    "power-profiles-daemon writes /sys/class/platform-profile/platform-profile-0 and can override legion-daemon power modes." \
    1

for lsvc in legiond.service legiond-onresume.service legiond-cpuset.service; do
    handle_conflict "$lsvc" \
        "LenovoLegionLinux's legacy legiond conflicts with legion-daemon on EC/sysfs writes." \
        1
done

handle_conflict "tlp.service" \
    "TLP manages CPU/PCI/battery settings that may overlap with legion-daemon automation." \
    0

# ----------------------------------------------------------------------------
# Summary
# ----------------------------------------------------------------------------
printf '\n'
log_ok "legion-ctl installation complete!"
printf 'Next steps:\n'
if [[ -n "$TARGET_USER" && "$TARGET_USER" != "root" ]]; then
    printf '  1. Log out and back in (or run: newgrp %s) so your session picks up group membership.\n' "${GROUP_NAME}"
fi
printf '  2. Verify daemon status : systemctl status legion-daemon.service\n'
printf '  3. Verify socket perms  : ls -la /run/legion-ctl/daemon.sock\n'
printf '  4. Verify backlight rule: ls -la /sys/class/backlight/*/brightness\n'
