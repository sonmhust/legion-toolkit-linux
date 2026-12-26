#!/usr/bin/env bash
#
# build_deb.sh — Build a single all-in-one Debian package (.deb) for legion-ctl
# without requiring root privileges (uses fakeroot + dpkg-deb).
#
# Output:
#   dist/legion-ctl_<version>_amd64.deb
#
# Usage:
#   ./deploy/packaging/build_deb.sh [--bin-dir DIR] [--out-dir DIR] [--version VER]

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEPLOY_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${DEPLOY_DIR}/.." && pwd)"

BIN_DIR="${REPO_ROOT}/target/release"
OUT_DIR="${REPO_ROOT}/dist"
VERSION=""
ARCH="amd64"
DKMS_NAME="legion-laptop"
DKMS_VER="0.1.12"

log_info() { printf '[INFO] %s\n' "$*"; }
log_ok()   { printf '[ OK ] %s\n' "$*"; }
log_err()  { printf '[ERR ] %s\n' "$*" >&2; }

usage() {
    cat <<'EOF'
Usage: ./deploy/packaging/build_deb.sh [OPTIONS]

Build an all-in-one amd64 .deb package bundling legion-gui, legion-daemon,
legion-cli, systemd unit, udev rules, desktop/autostart entries, icons, and
the legion-laptop DKMS kernel module sources.

Options:
  --bin-dir DIR   Directory containing compiled binaries (default: target/release)
  --out-dir DIR   Output directory for the .deb (default: dist)
  --version VER   Override package version (default: parsed from Cargo.toml)
  -h, --help      Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bin-dir)
            [[ $# -lt 2 ]] && { log_err "--bin-dir requires an argument"; exit 1; }
            BIN_DIR="$2"
            shift 2
            ;;
        --out-dir)
            [[ $# -lt 2 ]] && { log_err "--out-dir requires an argument"; exit 1; }
            OUT_DIR="$2"
            shift 2
            ;;
        --version)
            [[ $# -lt 2 ]] && { log_err "--version requires an argument"; exit 1; }
            VERSION="$2"
            shift 2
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

# Parse version from workspace Cargo.toml if not provided
if [[ -z "$VERSION" ]]; then
    VERSION="$(awk '
        /^\[workspace\.package\]/ { in_ws=1; next }
        /^\[/ { in_ws=0 }
        in_ws && /^version[[:space:]]*=/ {
            gsub(/.*=[[:space:]]*"/, "")
            gsub(/".*/, "")
            print
            exit
        }
    ' "${REPO_ROOT}/Cargo.toml")"
fi

if [[ -z "$VERSION" ]]; then
    log_err "Could not determine workspace version from ${REPO_ROOT}/Cargo.toml."
    exit 1
fi

for tool in fakeroot dpkg-deb; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        log_err "Required tool not found: ${tool}"
        exit 1
    fi
done

for bin in legion-gui legion-daemon legion-cli; do
    if [[ ! -x "${BIN_DIR}/${bin}" ]]; then
        log_err "Missing release binary: ${BIN_DIR}/${bin}"
        log_err "Build first: source ~/.local/legion-dev-env.sh && cargo build --release --workspace"
        exit 1
    fi
done

STAGE_ROOT="$(mktemp -d)"
trap 'rm -rf "${STAGE_ROOT}"' EXIT
PKG_DIR="${STAGE_ROOT}/legion-ctl_${VERSION}_${ARCH}"

log_info "Staging legion-ctl ${VERSION} (${ARCH})..."

# 1. Binaries (/usr/bin)
install -d "${PKG_DIR}/usr/bin"
for bin in legion-gui legion-daemon legion-cli; do
    install -m 0755 "${BIN_DIR}/${bin}" "${PKG_DIR}/usr/bin/${bin}"
    if command -v strip >/dev/null 2>&1; then
        strip --strip-unneeded "${PKG_DIR}/usr/bin/${bin}" 2>/dev/null || true
    fi
done

# 2. Systemd service & udev rules
install -D -m 0644 "${DEPLOY_DIR}/systemd/legion-daemon.service" \
    "${PKG_DIR}/lib/systemd/system/legion-daemon.service"
install -D -m 0644 "${DEPLOY_DIR}/udev/99-legion-ctl.rules" \
    "${PKG_DIR}/lib/udev/rules.d/99-legion-ctl.rules"

# 3. Desktop menu entry & XDG autostart entry
install -D -m 0644 "${DEPLOY_DIR}/desktop/legion-ctl.desktop" \
    "${PKG_DIR}/usr/share/applications/legion-ctl.desktop"
install -D -m 0644 "${DEPLOY_DIR}/autostart/legion-gui.desktop" \
    "${PKG_DIR}/etc/xdg/autostart/legion-gui.desktop"

# 4. Hicolor icons (PNGs + scalable SVG)
for size in 32 128 256 512; do
    src_icon="${SCRIPT_DIR}/icons/${size}x${size}.png"
    if [[ ! -f "$src_icon" ]]; then
        log_err "Missing icon: ${src_icon}"
        exit 1
    fi
    install -D -m 0644 "$src_icon" \
        "${PKG_DIR}/usr/share/icons/hicolor/${size}x${size}/apps/legion-ctl.png"
done
install -D -m 0644 "${SCRIPT_DIR}/legion-ctl.svg" \
    "${PKG_DIR}/usr/share/icons/hicolor/scalable/apps/legion-ctl.svg"

# 5. Bundled legion-laptop DKMS kernel module sources (/usr/src/legion-laptop-0.1.12)
KMOD_SRC="${REPO_ROOT}/LLLRefs/kernel_module"
DKMS_STAGE="${PKG_DIR}/usr/src/${DKMS_NAME}-${DKMS_VER}"
install -d "${DKMS_STAGE}"
for f in legion-laptop.c Makefile dkms.conf issue-warning.sh; do
    if [[ ! -f "${KMOD_SRC}/${f}" ]]; then
        log_err "Missing kernel module source file: ${KMOD_SRC}/${f}"
        exit 1
    fi
    install -m 0644 "${KMOD_SRC}/${f}" "${DKMS_STAGE}/${f}"
done
chmod 0755 "${DKMS_STAGE}/issue-warning.sh"
# Normalize CRLF -> LF across all staged DKMS files and set exact package name & version in dkms.conf
sed -i 's/\r$//' \
    "${DKMS_STAGE}/legion-laptop.c" \
    "${DKMS_STAGE}/Makefile" \
    "${DKMS_STAGE}/dkms.conf" \
    "${DKMS_STAGE}/issue-warning.sh"
sed -i \
    -e "s/^PACKAGE_NAME=.*/PACKAGE_NAME=\"${DKMS_NAME}\"/" \
    -e "s/^PACKAGE_VERSION=.*/PACKAGE_VERSION=\"${DKMS_VER}\"/" \
    "${DKMS_STAGE}/dkms.conf"
# Patch upstream NULL-pointer dereference in legion_laptop on Kernel >= 6.14 when
# mainline lenovo-wmi-gamezone owns platform_profile (priv->ppdev == NULL).
python3 - "${DKMS_STAGE}/legion-laptop.c" <<'PY'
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
log_ok "Patched legion-laptop.c (NULL-safe platform_profile_notify for Kernel >= 6.14)"

# 6. Documentation
install -D -m 0644 "${DEPLOY_DIR}/README.md" \
    "${PKG_DIR}/usr/share/doc/legion-ctl/README.md"

# 7. DEBIAN metadata
install -d -m 0755 "${PKG_DIR}/DEBIAN"
INSTALLED_SIZE_KB="$(du -sk "${PKG_DIR}" | awk '{print $1}')"

cat > "${PKG_DIR}/DEBIAN/control" <<EOF
Package: legion-ctl
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE_KB}
Maintainer: Legion Ctl Maintainers <legion-ctl@localhost>
Depends: libwebkit2gtk-4.1-0, libgtk-3-0, libayatana-appindicator3-1, x11-xserver-utils, libnotify-bin, systemd
Recommends: dkms, brightnessctl, wireplumber | pulseaudio-utils, network-manager
Description: Lenovo Legion Hardware Control & Automation
 Legion Ctl provides native Linux hardware control for Lenovo Legion laptops,
 including power modes, custom fan curves, battery conservation and rapid
 charge, dGPU status and deactivation, display controls, keyboard lighting,
 and event-driven automation. Includes legion-daemon, legion-cli, legion-gui,
 udev rules, systemd service, and bundled legion-laptop DKMS module sources.
EOF
chmod 0644 "${PKG_DIR}/DEBIAN/control"

cat > "${PKG_DIR}/DEBIAN/conffiles" <<'EOF'
/etc/xdg/autostart/legion-gui.desktop
EOF
chmod 0644 "${PKG_DIR}/DEBIAN/conffiles"

cat > "${PKG_DIR}/DEBIAN/postinst" <<'EOF'
#!/bin/bash
set -e

GROUP_NAME="legion-ctl"
DKMS_NAME="legion-laptop"
DKMS_VER="0.1.12"

if [ "$1" = "configure" ] || [ "$1" = "triggered" ]; then
    # 1. Ensure system group exists
    if ! getent group "${GROUP_NAME}" >/dev/null 2>&1; then
        groupadd --system "${GROUP_NAME}" || true
    fi

    # 2. Add SUDO_USER and local admin users (sudo/adm, UID >= 1000) to legion-ctl
    ADDED_USERS=""
    add_user_to_group() {
        local u="$1"
        [ -z "$u" ] || [ "$u" = "root" ] && return 0
        if id "$u" >/dev/null 2>&1; then
            if ! id -nG "$u" 2>/dev/null | tr ' ' '\n' | grep -qx "${GROUP_NAME}"; then
                if usermod -aG "${GROUP_NAME}" "$u" 2>/dev/null; then
                    ADDED_USERS="${ADDED_USERS} ${u}"
                fi
            fi
        fi
    }

    if [ -n "${SUDO_USER:-}" ]; then
        add_user_to_group "${SUDO_USER}"
    fi

    for admin_grp in sudo adm; do
        members="$(getent group "$admin_grp" 2>/dev/null | awk -F: '{print $4}' | tr ',' ' ' || true)"
        for u in $members; do
            uid="$(id -u "$u" 2>/dev/null || echo 0)"
            if [ "$uid" -ge 1000 ] && [ "$uid" -lt 65534 ]; then
                add_user_to_group "$u"
            fi
        done
    done

    # 3. Reload udev rules
    if command -v udevadm >/dev/null 2>&1; then
        udevadm control --reload-rules >/dev/null 2>&1 || true
        udevadm trigger --subsystem-match=backlight --subsystem-match=hidraw --subsystem-match=power_supply --subsystem-match=leds >/dev/null 2>&1 || true
    fi

    # 4. Non-fatal DKMS build/install of patched legion-laptop/0.1.12 (runs before daemon start/restart)
    KVER="$(uname -r)"
    if command -v dkms >/dev/null 2>&1 && [ -d "/lib/modules/${KVER}/build" ] && [ -d "/usr/src/${DKMS_NAME}-${DKMS_VER}" ]; then
        # Clean up older 0.1.11 DKMS registration (or orphaned metadata) when upgrading from legion-ctl 0.1.0
        if dkms status -m "${DKMS_NAME}" -v "0.1.11" 2>/dev/null | grep -q "${DKMS_NAME}"; then
            echo "[legion-ctl] Removing previous ${DKMS_NAME}/0.1.11 DKMS entry..."
            dkms remove -m "${DKMS_NAME}" -v "0.1.11" --all >/dev/null 2>&1 || true
        fi
        if [ -e "/var/lib/dkms/${DKMS_NAME}/0.1.11" ] || [ -L "/var/lib/dkms/${DKMS_NAME}/0.1.11" ]; then
            echo "[legion-ctl] Cleaning up orphaned /var/lib/dkms/${DKMS_NAME}/0.1.11 metadata..."
            rm -rf "/var/lib/dkms/${DKMS_NAME}/0.1.11"
        fi

        DKMS_READY=0
        DKMS_REBUILT=0
        if dkms status -m "${DKMS_NAME}" -v "${DKMS_VER}" -k "${KVER}" 2>/dev/null | grep -qE '(^|[[:space:]:])installed([[:space:]]|$)'; then
            echo "[legion-ctl] DKMS module ${DKMS_NAME}/${DKMS_VER} is already installed for kernel ${KVER}; skipping rebuild."
            DKMS_READY=1
        else
            echo "[legion-ctl] Attempting DKMS build/install for ${DKMS_NAME}/${DKMS_VER} (kernel ${KVER})..."
            if ! dkms status -m "${DKMS_NAME}" -v "${DKMS_VER}" 2>/dev/null | grep -q "${DKMS_NAME}"; then
                dkms add -m "${DKMS_NAME}" -v "${DKMS_VER}" || true
            fi
            if dkms build -m "${DKMS_NAME}" -v "${DKMS_VER}" --force && \
               dkms install -m "${DKMS_NAME}" -v "${DKMS_VER}" --force; then
                DKMS_READY=1
                DKMS_REBUILT=1
            else
                echo "[legion-ctl] Warning: DKMS build for ${DKMS_NAME}/${DKMS_VER} did not succeed (non-fatal; mainline sysfs features still work)."
            fi
        fi

        if [ "${DKMS_READY}" -eq 1 ]; then
            mkdir -p /etc/modules-load.d
            printf '%s\n' "legion_laptop" > /etc/modules-load.d/legion_laptop.conf
            if ! lsmod 2>/dev/null | grep -q '^legion_laptop\b'; then
                if ! modprobe legion_laptop 2>/dev/null; then
                    echo "[legion-ctl] Note: legion_laptop built via DKMS but could not be loaded immediately."
                    if command -v mokutil >/dev/null 2>&1 && mokutil --sb-state 2>/dev/null | grep -qi 'SecureBoot enabled'; then
                        echo "[legion-ctl] Secure Boot is enabled. Enroll DKMS MOK key and reboot:"
                        echo "             sudo mokutil --import /var/lib/dkms/mok.pub"
                    fi
                fi
            elif [ "${DKMS_REBUILT}" -eq 1 ]; then
                echo "[legion-ctl] Updated legion_laptop DKMS module installed. Reboot to load the patched kernel module."
            fi
        fi
    else
        echo "[legion-ctl] Skipping DKMS build (install 'dkms' and 'linux-headers-${KVER}' to enable EC fan curves & extended WMI features)."
    fi

    # 5. Resolve known conflicting services (non-fatal, reversible)
    CONFLICTS_FILE="/var/lib/legion-ctl/disabled-conflicts"
    resolve_conflict_service() {
        local svc="$1"
        local reason="$2"
        local mode="${3:-disable}"
        if [ ! -d /run/systemd/system ] || ! command -v systemctl >/dev/null 2>&1; then
            return 0
        fi
        local svc_enabled svc_active need_action=0
        svc_enabled="$(systemctl is-enabled "${svc}.service" 2>/dev/null || true)"
        svc_active="$(systemctl is-active "${svc}.service" 2>/dev/null || true)"
        if [ "$mode" = "mask" ]; then
            if [ "$svc_enabled" != "masked" ] && [ "$svc_enabled" != "masked-runtime" ]; then
                case "$svc_enabled" in
                    enabled|enabled-runtime|disabled|static|indirect|alias) need_action=1 ;;
                esac
                case "$svc_active" in
                    active|activating|reloading) need_action=1 ;;
                esac
            fi
        else
            case "$svc_enabled" in
                enabled|enabled-runtime) need_action=1 ;;
            esac
            case "$svc_active" in
                active|activating|reloading) need_action=1 ;;
            esac
        fi
        if [ "$need_action" -eq 1 ]; then
            if [ "$mode" = "mask" ]; then
                systemctl mask --now "${svc}.service" >/dev/null 2>&1 || true
            else
                systemctl disable --now "${svc}.service" >/dev/null 2>&1 || true
            fi
            mkdir -p /var/lib/legion-ctl
            touch "$CONFLICTS_FILE"
            if ! grep -qxF "$svc" "$CONFLICTS_FILE" 2>/dev/null; then
                printf '%s\n' "$svc" >> "$CONFLICTS_FILE"
            fi
            if [ "$mode" = "mask" ]; then
                echo "[legion-ctl] Masked conflicting service '${svc}' (${reason})."
                echo "[legion-ctl] To re-enable later: sudo systemctl unmask ${svc} && sudo systemctl enable --now ${svc}"
            else
                echo "[legion-ctl] Disabled conflicting service '${svc}' (${reason})."
                echo "[legion-ctl] To re-enable later: sudo systemctl enable --now ${svc}"
            fi
        fi
    }

    if command -v dpkg-query >/dev/null 2>&1; then
        thermald_info="$(dpkg-query -W -f='${Status}\t${Version}' thermald 2>/dev/null || true)"
        if [[ "$thermald_info" == "install ok installed"$'\t'* ]]; then
            thermald_ver="${thermald_info#*$'\t'}"
            if [ -n "$thermald_ver" ] && dpkg --compare-versions "$thermald_ver" lt "2.5.14"; then
                resolve_conflict_service "thermald" "version ${thermald_ver} (< 2.5.14) conflicts with RAPL/DPTF power limits on BIOS J2CN" "disable"
            fi
        fi
    fi

    resolve_conflict_service "power-profiles-daemon" "writes /sys/class/platform-profile/platform-profile-0 and is D-Bus-activated by Cinnamon unless masked" "mask"
    resolve_conflict_service "nvidia-persistenced" "holds the NVIDIA dGPU awake in D0 24/7, preventing D3cold battery sleep" "mask"

    # 5b. Blacklist broken nouveau on RTX GPUs when no proprietary NVIDIA driver is installed
    #     (prevents tu102_gsp_fini -110 boot crash, 45W D0 drain, and suspend/resume freeze).
    NOUVEAU_BL="/etc/modprobe.d/legion-ctl-blacklist-nouveau.conf"
    HAS_NVIDIA_DRV=0
    if command -v dpkg-query >/dev/null 2>&1; then
        if dpkg-query -W -f='${Status}\n' 'nvidia-kernel-dkms' 'nvidia-driver-*' 'nvidia-dkms-*' 2>/dev/null | grep -q '^install ok installed$'; then
            HAS_NVIDIA_DRV=1
        fi
    fi
    if [ "$HAS_NVIDIA_DRV" -eq 0 ] && command -v lspci >/dev/null 2>&1 && lspci -n 2>/dev/null | grep -qi '10de:'; then
        if [ ! -f "$NOUVEAU_BL" ]; then
            cat > "$NOUVEAU_BL" <<'BL_EOF'
# Managed by legion-ctl: prevents nouveau probe crash, 45W idle drain, and
# suspend/resume hangs on NVIDIA RTX laptops when no proprietary driver is installed.
# To undo: sudo rm -f /etc/modprobe.d/legion-ctl-blacklist-nouveau.conf && sudo update-initramfs -u
blacklist nouveau
options nouveau modeset=0
BL_EOF
            echo "[legion-ctl] Blacklisted 'nouveau' in ${NOUVEAU_BL} (prevents suspend/resume freeze & dGPU drain)."
            if command -v update-initramfs >/dev/null 2>&1; then
                update-initramfs -u -k "${KVER}" >/dev/null 2>&1 || true
            fi
        fi
    fi

    # 6. Enable & start/restart legion-daemon.service
    if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
        systemctl daemon-reload >/dev/null 2>&1 || true
        systemctl enable legion-daemon.service >/dev/null 2>&1 || true
        if systemctl is-active --quiet legion-daemon.service 2>/dev/null; then
            systemctl restart legion-daemon.service >/dev/null 2>&1 || true
        else
            systemctl start legion-daemon.service >/dev/null 2>&1 || true
        fi
    fi

    # 7. Refresh desktop database & icon cache
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
    fi

    # 8. Next-step notice
    echo "[legion-ctl] Installation complete."
    if [ -n "${ADDED_USERS}" ]; then
        echo "[legion-ctl] Added user(s) to '${GROUP_NAME}':${ADDED_USERS}"
        echo "[legion-ctl] IMPORTANT: Log out and log back in (or run 'newgrp ${GROUP_NAME}') so your session picks up group membership."
    fi
fi

exit 0
EOF
chmod 0755 "${PKG_DIR}/DEBIAN/postinst"

cat > "${PKG_DIR}/DEBIAN/prerm" <<'EOF'
#!/bin/bash
set -e

DKMS_NAME="legion-laptop"
DKMS_VER="0.1.12"

case "$1" in
    remove|deconfigure|purge)
        if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
            systemctl stop legion-daemon.service >/dev/null 2>&1 || true
            systemctl disable legion-daemon.service >/dev/null 2>&1 || true
        fi
        ;;
esac

case "$1" in
    remove|purge)
        if lsmod 2>/dev/null | grep -q '^legion_laptop\b'; then
            modprobe -r legion_laptop >/dev/null 2>&1 || true
        fi
        if command -v dkms >/dev/null 2>&1; then
            if dkms status -m "${DKMS_NAME}" -v "${DKMS_VER}" 2>/dev/null | grep -q "${DKMS_NAME}"; then
                dkms remove -m "${DKMS_NAME}" -v "${DKMS_VER}" --all >/dev/null 2>&1 || true
            fi
        fi
        rm -f /etc/modules-load.d/legion_laptop.conf
        ;;
esac

exit 0
EOF
chmod 0755 "${PKG_DIR}/DEBIAN/prerm"

cat > "${PKG_DIR}/DEBIAN/postrm" <<'EOF'
#!/bin/bash
set -e

if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload >/dev/null 2>&1 || true
fi

if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload-rules >/dev/null 2>&1 || true
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
fi

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi

if [ "$1" = "purge" ]; then
    if [ -f /var/lib/legion-ctl/disabled-conflicts ] && [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
        while IFS= read -r svc || [ -n "$svc" ]; do
            case "$svc" in
                ''|\#*) continue ;;
            esac
            systemctl unmask "${svc}.service" >/dev/null 2>&1 || true
            systemctl enable --now "${svc}.service" >/dev/null 2>&1 || true
            echo "[legion-ctl] Restored previously disabled service '${svc}'."
        done < /var/lib/legion-ctl/disabled-conflicts
    fi
    rm -rf /etc/legion-ctl /var/lib/legion-ctl /run/legion-ctl
    if [ -f /etc/modprobe.d/legion-ctl-blacklist-nouveau.conf ]; then
        rm -f /etc/modprobe.d/legion-ctl-blacklist-nouveau.conf
        if command -v update-initramfs >/dev/null 2>&1; then
            update-initramfs -u -k "$(uname -r)" >/dev/null 2>&1 || true
        fi
        echo "[legion-ctl] Removed nouveau blacklist."
    fi
fi

exit 0
EOF
chmod 0755 "${PKG_DIR}/DEBIAN/postrm"

mkdir -p "${OUT_DIR}"
DEB_PATH="${OUT_DIR}/legion-ctl_${VERSION}_${ARCH}.deb"
log_info "Building ${DEB_PATH}..."
fakeroot dpkg-deb --build --root-owner-group "${PKG_DIR}" "${DEB_PATH}"
log_ok "Built ${DEB_PATH} ($(du -h "${DEB_PATH}" | awk '{print $1}'))"

log_info "Validating package metadata (dpkg-deb --info)..."
dpkg-deb --info "${DEB_PATH}"
log_info "Validating package contents (dpkg-deb --contents)..."
dpkg-deb --contents "${DEB_PATH}"
