#!/usr/bin/env bash
#
# uninstall_linux_mint.sh — Clean, idempotent uninstaller for legion-ctl on Linux Mint.
#
# Usage:
#   sudo ./deploy/scripts/uninstall_linux_mint.sh [OPTIONS]
#
# Options:
#   --remove-dkms   Also remove legion-laptop/0.1.12 DKMS module and unload legion_laptop
#   --purge-config  Also remove /etc/legion-ctl and /var/lib/legion-ctl
#   -h, --help      Show this help message

set -euo pipefail

INSTALL_BIN_DIR="/usr/local/bin"
SYSTEMD_UNIT_DST="/etc/systemd/system/legion-daemon.service"
UDEV_RULE_DST="/etc/udev/rules.d/99-legion-ctl.rules"
GROUP_NAME="legion-ctl"
DKMS_PKG="legion-laptop"
DKMS_VER="0.1.12"
DKMS_SRC_DIR="/usr/src/${DKMS_PKG}-${DKMS_VER}"

OPT_REMOVE_DKMS=0
OPT_PURGE_CONFIG=0

log_info() { printf '[INFO] %s\n' "$*"; }
log_ok()   { printf '[ OK ] %s\n' "$*"; }
log_warn() { printf '[WARN] %s\n' "$*" >&2; }
log_err()  { printf '[ERR ] %s\n' "$*" >&2; }

usage() {
    cat <<'EOF'
Usage: sudo ./deploy/scripts/uninstall_linux_mint.sh [OPTIONS]

Cleanly stops and removes legion-ctl systemd service, udev rules, binaries,
and XDG autostart entry.

Options:
  --remove-dkms   Also remove the legion-laptop DKMS kernel module
  --purge-config  Also delete /etc/legion-ctl and /var/lib/legion-ctl
  -h, --help      Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --remove-dkms)
            OPT_REMOVE_DKMS=1
            shift
            ;;
        --purge-config)
            OPT_PURGE_CONFIG=1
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
    log_err "This uninstaller must be run with root privileges."
    log_err "Re-run with: sudo $0 $*"
    exit 1
fi

TARGET_USER="${SUDO_USER:-}"
TARGET_HOME=""
if [[ -n "$TARGET_USER" && "$TARGET_USER" != "root" ]]; then
    TARGET_HOME="$(getent passwd "$TARGET_USER" | cut -d: -f6 || true)"
fi

# 1. Stop & disable systemd service
if systemctl list-unit-files legion-daemon.service >/dev/null 2>&1; then
    log_info "Stopping and disabling legion-daemon.service..."
    systemctl stop legion-daemon.service 2>/dev/null || true
    systemctl disable legion-daemon.service 2>/dev/null || true
fi

if [[ -f "$SYSTEMD_UNIT_DST" ]]; then
    rm -f "$SYSTEMD_UNIT_DST"
    log_ok "Removed ${SYSTEMD_UNIT_DST}"
fi

systemctl daemon-reload 2>/dev/null || true

# 2. Remove udev rules & reload udev
if [[ -f "$UDEV_RULE_DST" ]]; then
    rm -f "$UDEV_RULE_DST"
    log_ok "Removed ${UDEV_RULE_DST}"
    udevadm control --reload-rules 2>/dev/null || true
    udevadm trigger --subsystem-match=backlight 2>/dev/null || true
fi

# 3. Remove installed binaries
for bin in legion-daemon legion-cli legion-gui; do
    dst="${INSTALL_BIN_DIR}/${bin}"
    if [[ -e "$dst" ]]; then
        rm -f "$dst"
        log_ok "Removed ${dst}"
    fi
done

# 4. Remove desktop entry, icons & XDG autostart entries
if [[ -f "/usr/share/applications/legion-ctl.desktop" ]]; then
    rm -f "/usr/share/applications/legion-ctl.desktop"
    log_ok "Removed /usr/share/applications/legion-ctl.desktop"
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
    fi
fi
removed_icon=0
for size in 32 128 256 512; do
    icon_dst="/usr/share/icons/hicolor/${size}x${size}/apps/legion-ctl.png"
    if [[ -f "$icon_dst" ]]; then
        rm -f "$icon_dst"
        log_ok "Removed ${icon_dst}"
        removed_icon=1
    fi
done
if [[ -f "/usr/share/icons/hicolor/scalable/apps/legion-ctl.svg" ]]; then
    rm -f "/usr/share/icons/hicolor/scalable/apps/legion-ctl.svg"
    log_ok "Removed /usr/share/icons/hicolor/scalable/apps/legion-ctl.svg"
    removed_icon=1
fi
if [[ "$removed_icon" -eq 1 ]] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
if [[ -n "$TARGET_HOME" && -f "${TARGET_HOME}/.config/autostart/legion-gui.desktop" ]]; then
    rm -f "${TARGET_HOME}/.config/autostart/legion-gui.desktop"
    log_ok "Removed ${TARGET_HOME}/.config/autostart/legion-gui.desktop"
fi
if [[ -f "/etc/xdg/autostart/legion-gui.desktop" ]]; then
    rm -f "/etc/xdg/autostart/legion-gui.desktop"
    log_ok "Removed /etc/xdg/autostart/legion-gui.desktop"
fi

# 5. Clean runtime socket directory
if [[ -d "/run/legion-ctl" ]]; then
    rm -rf "/run/legion-ctl"
    log_ok "Removed /run/legion-ctl"
fi

# 6. Optional config/state purge (restore any conflicts recorded by .deb postinst first)
if [[ "$OPT_PURGE_CONFIG" -eq 1 ]]; then
    if [[ -f /var/lib/legion-ctl/disabled-conflicts ]] && [[ -d /run/systemd/system ]] && command -v systemctl >/dev/null 2>&1; then
        while IFS= read -r svc || [[ -n "$svc" ]]; do
            case "$svc" in
                ''|\#*) continue ;;
            esac
            systemctl unmask "${svc}.service" >/dev/null 2>&1 || true
            systemctl enable --now "${svc}.service" >/dev/null 2>&1 || true
            log_ok "Restored previously disabled service: ${svc}"
        done < /var/lib/legion-ctl/disabled-conflicts
    fi
    rm -rf /etc/legion-ctl /var/lib/legion-ctl
    log_ok "Purged /etc/legion-ctl and /var/lib/legion-ctl"
else
    log_info "Preserved /etc/legion-ctl and /var/lib/legion-ctl (use --purge-config to delete them)."
fi

# 7. Optional DKMS removal
if [[ "$OPT_REMOVE_DKMS" -eq 1 ]]; then
    if lsmod | grep -q '^legion_laptop\b'; then
        log_info "Unloading legion_laptop kernel module..."
        modprobe -r legion_laptop 2>/dev/null || rmmod legion_laptop 2>/dev/null || log_warn "Could not unload legion_laptop immediately; a reboot will clear it."
    fi
    if command -v dkms >/dev/null 2>&1 && dkms status -m "${DKMS_PKG}" -v "${DKMS_VER}" 2>/dev/null | grep -q "${DKMS_PKG}"; then
        log_info "Removing ${DKMS_PKG}/${DKMS_VER} from DKMS..."
        dkms remove -m "${DKMS_PKG}" -v "${DKMS_VER}" --all
        log_ok "Removed ${DKMS_PKG}/${DKMS_VER} from DKMS."
    else
        log_info "${DKMS_PKG}/${DKMS_VER} is not registered in DKMS."
    fi
    if [[ -d "${DKMS_SRC_DIR}" ]]; then
        rm -rf "${DKMS_SRC_DIR}"
        log_ok "Removed ${DKMS_SRC_DIR}"
    fi
fi

printf '\n'
log_ok "legion-ctl uninstall complete."
printf 'Notes:\n'
printf '  - System group "%s" was preserved. Remove manually if unused: sudo groupdel %s\n' "${GROUP_NAME}" "${GROUP_NAME}"
printf '  - If you previously disabled system services with --disable-conflicting-services,\n'
printf '    you can re-enable them with:\n'
printf '      sudo systemctl unmask thermald power-profiles-daemon\n'
printf '      sudo systemctl enable --now thermald power-profiles-daemon\n'
