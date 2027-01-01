#!/usr/bin/env bash
#
# build_deb.sh — Build a single all-in-one Debian package (.deb) for
# LegionLinuxToolkit without requiring root privileges (uses fakeroot + dpkg-deb).
#
# Output:
#   dist/legion-linux-toolkit_<version>_amd64.deb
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
PKG_NAME="legion-linux-toolkit"
ARCH="amd64"
DKMS_NAME="legion-laptop"
DKMS_VER="0.1.12"

log_info() { printf '[INFO] %s\n' "$*"; }
log_ok()   { printf '[ OK ] %s\n' "$*"; }
log_err()  { printf '[ERR ] %s\n' "$*" >&2; }

usage() {
    cat <<'EOF'
Usage: ./deploy/packaging/build_deb.sh [OPTIONS]

Build an all-in-one amd64 .deb package for LegionLinuxToolkit bundling
legion-toolkit-gui, legion-toolkit-daemon, legion-toolkit-cli, legion-gpu-run,
compatibility symlinks for legacy legion-ctl names, setup-nvidia-rtd3.sh,
systemd unit, udev rules, desktop/autostart entries, icons, and the
legion-laptop DKMS kernel module sources.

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

for bin in legion-gui legion-daemon legion-cli legion-gpu-run; do
    if [[ ! -x "${BIN_DIR}/${bin}" ]]; then
        log_err "Missing release binary: ${BIN_DIR}/${bin}"
        log_err "Build first: source ~/.local/legion-dev-env.sh && cargo build --release --workspace"
        exit 1
    fi
done

if [[ ! -f "${DEPLOY_DIR}/scripts/setup_nvidia_rtd3.sh" ]]; then
    log_err "Missing helper script: ${DEPLOY_DIR}/scripts/setup_nvidia_rtd3.sh"
    exit 1
fi

STAGE_ROOT="$(mktemp -d)"
trap 'rm -rf "${STAGE_ROOT}"' EXIT
PKG_DIR="${STAGE_ROOT}/${PKG_NAME}_${VERSION}_${ARCH}"

log_info "Staging ${PKG_NAME} ${VERSION} (${ARCH})..."

# 1. Binaries (/usr/bin) + legacy compatibility symlinks + helper script (/usr/libexec)
install -d "${PKG_DIR}/usr/bin"
strip_if_elf() {
    local target="$1"
    if command -v strip >/dev/null 2>&1; then
        if [[ "$(head -c 4 "$target" 2>/dev/null | od -An -tx1 | tr -d ' \n')" == "7f454c46" ]]; then
            strip --strip-unneeded "$target" 2>/dev/null || true
        fi
    fi
}

install -m 0755 "${BIN_DIR}/legion-daemon" "${PKG_DIR}/usr/bin/legion-toolkit-daemon"
strip_if_elf "${PKG_DIR}/usr/bin/legion-toolkit-daemon"

install -m 0755 "${BIN_DIR}/legion-gui" "${PKG_DIR}/usr/bin/legion-toolkit-gui"
strip_if_elf "${PKG_DIR}/usr/bin/legion-toolkit-gui"

install -m 0755 "${BIN_DIR}/legion-cli" "${PKG_DIR}/usr/bin/legion-toolkit-cli"
strip_if_elf "${PKG_DIR}/usr/bin/legion-toolkit-cli"

install -m 0755 "${BIN_DIR}/legion-gpu-run" "${PKG_DIR}/usr/bin/legion-gpu-run"
strip_if_elf "${PKG_DIR}/usr/bin/legion-gpu-run"

# Legacy command name symlinks
ln -s legion-toolkit-daemon "${PKG_DIR}/usr/bin/legion-daemon"
ln -s legion-toolkit-gui    "${PKG_DIR}/usr/bin/legion-gui"
ln -s legion-toolkit-cli    "${PKG_DIR}/usr/bin/legion-cli"

# Helper script for Step-1 NVIDIA closed 580 + RTD3 setup
install -D -m 0755 "${DEPLOY_DIR}/scripts/setup_nvidia_rtd3.sh" \
    "${PKG_DIR}/usr/libexec/legion-linux-toolkit/setup-nvidia-rtd3.sh"

# 2. Systemd service (with compatibility symlink) & udev rules
install -D -m 0644 "${DEPLOY_DIR}/systemd/legion-daemon.service" \
    "${PKG_DIR}/lib/systemd/system/legion-linux-toolkit-daemon.service"
ln -s legion-linux-toolkit-daemon.service \
    "${PKG_DIR}/lib/systemd/system/legion-daemon.service"

install -D -m 0644 "${DEPLOY_DIR}/udev/99-legion-ctl.rules" \
    "${PKG_DIR}/lib/udev/rules.d/99-legion-linux-toolkit.rules"

# 3. Desktop menu entry & XDG autostart entry
install -D -m 0644 "${DEPLOY_DIR}/desktop/legion-ctl.desktop" \
    "${PKG_DIR}/usr/share/applications/legion-linux-toolkit.desktop"
install -D -m 0644 "${DEPLOY_DIR}/autostart/legion-gui.desktop" \
    "${PKG_DIR}/etc/xdg/autostart/legion-linux-toolkit-gui.desktop"

# 4. Hicolor icons (PNGs + scalable SVG) + legacy legion-ctl icon symlinks
for size in 32 128 256 512; do
    src_icon="${SCRIPT_DIR}/icons/${size}x${size}.png"
    if [[ ! -f "$src_icon" ]]; then
        log_err "Missing icon: ${src_icon}"
        exit 1
    fi
    icon_dir="${PKG_DIR}/usr/share/icons/hicolor/${size}x${size}/apps"
    install -D -m 0644 "$src_icon" "${icon_dir}/legion-linux-toolkit.png"
    ln -s legion-linux-toolkit.png "${icon_dir}/legion-ctl.png"
done
svg_dir="${PKG_DIR}/usr/share/icons/hicolor/scalable/apps"
install -D -m 0644 "${SCRIPT_DIR}/legion-ctl.svg" "${svg_dir}/legion-linux-toolkit.svg"
ln -s legion-linux-toolkit.svg "${svg_dir}/legion-ctl.svg"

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
install -D -m 0644 "${REPO_ROOT}/README.md" \
    "${PKG_DIR}/usr/share/doc/${PKG_NAME}/README.md"
install -D -m 0644 "${DEPLOY_DIR}/README.md" \
    "${PKG_DIR}/usr/share/doc/${PKG_NAME}/DEPLOYMENT.md"

# 7. DEBIAN metadata
install -d -m 0755 "${PKG_DIR}/DEBIAN"
INSTALLED_SIZE_KB="$(du -sk "${PKG_DIR}" | awk '{print $1}')"

cat > "${PKG_DIR}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE_KB}
Replaces: legion-ctl
Conflicts: legion-ctl
Provides: legion-ctl
Maintainer: LegionLinuxToolkit Maintainers <legion-linux-toolkit@localhost>
Depends: libwebkit2gtk-4.1-0, libgtk-3-0, libayatana-appindicator3-1, x11-xserver-utils, libnotify-bin, systemd
Recommends: dkms, brightnessctl, wireplumber | pulseaudio-utils, network-manager, pciutils
Description: Lenovo Legion Hardware Control, GPU Switching & Power Optimizer
 LegionLinuxToolkit provides native Linux hardware control for Lenovo Legion
 laptops, including power modes, custom dual-fan curves, battery conservation
 and rapid charge, Zero-Leak 3-Mode GPU switching with RTD3 D3cold support,
 built-in TLP-replacing Power Optimizer, Thunderbolt 4 / Intel i915 EDID
 anti-striping protection, install-time hardware probing, and event-driven
 automation. Includes legion-toolkit-daemon, legion-toolkit-cli,
 legion-toolkit-gui, legion-gpu-run, setup-nvidia-rtd3.sh, udev rules,
 systemd unit, and bundled Kernel >= 6.14-patched legion-laptop DKMS sources.
EOF
chmod 0644 "${PKG_DIR}/DEBIAN/control"

cat > "${PKG_DIR}/DEBIAN/conffiles" <<'EOF'
/etc/xdg/autostart/legion-linux-toolkit-gui.desktop
EOF
chmod 0644 "${PKG_DIR}/DEBIAN/conffiles"

cat > "${PKG_DIR}/DEBIAN/postinst" <<'EOF'
#!/bin/bash
set -e

TAG="[legion-linux-toolkit]"
GROUP_NAME="legion-ctl"
DKMS_NAME="legion-laptop"
DKMS_VER="0.1.12"
NEW_ETC="/etc/legion-linux-toolkit"
OLD_ETC="/etc/legion-ctl"
STATE_DIR="/var/lib/legion-linux-toolkit"
BACKUP_DIR="${STATE_DIR}/backups"
RUN_DIR="/run/legion-linux-toolkit"
CONFLICTS_FILE="${STATE_DIR}/disabled-conflicts"
HARDWARE_PROFILE="${STATE_DIR}/hardware-profile.json"
INITRAMFS_NEEDED=0
GRUB_CHANGED=0
KVER="$(uname -r)"

write_if_changed() {
    local dest="$1"
    local mode="$2"
    local content="$3"
    local current=""
    if [ -f "$dest" ]; then
        current="$(cat "$dest")"
    fi
    if [ "$current" = "$content" ]; then
        return 1
    fi
    mkdir -p "$(dirname "$dest")"
    printf '%s\n' "$content" > "$dest"
    chmod "$mode" "$dest"
    return 0
}

validate_edid_file() {
    local path="$1"
    [ -f "$path" ] || return 1
    local size magic
    size="$(stat -c '%s' "$path" 2>/dev/null || echo 0)"
    [ "$size" -ge 128 ] || return 1
    magic="$(head -c 8 "$path" 2>/dev/null | od -An -tx1 | tr -d ' \n' || true)"
    [ "$magic" = "00ffffffffffff00" ] || return 1
    return 0
}

if [ "$1" = "configure" ] || [ "$1" = "triggered" ]; then
    # 1. Ensure system group exists and add SUDO_USER / local admin users (keeps group compat with udev rules)
    if ! getent group "${GROUP_NAME}" >/dev/null 2>&1; then
        groupadd --system "${GROUP_NAME}" || true
    fi

    install -d -m 0750 -o root -g "${GROUP_NAME}" "${NEW_ETC}" "${STATE_DIR}" "${RUN_DIR}" || true
    install -d -m 0700 -o root -g root "${BACKUP_DIR}" || true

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

    # 2. Migrate /etc/legion-ctl/config.toml -> /etc/legion-linux-toolkit/config.toml (preserve original backup)
    if [ -f "${OLD_ETC}/config.toml" ]; then
        if [ ! -f "${BACKUP_DIR}/legion-ctl-config.toml.bak" ]; then
            cp -a "${OLD_ETC}/config.toml" "${BACKUP_DIR}/legion-ctl-config.toml.bak"
        fi
        if [ ! -f "${NEW_ETC}/config.toml" ]; then
            cp -a "${OLD_ETC}/config.toml" "${NEW_ETC}/config.toml"
            chown root:"${GROUP_NAME}" "${NEW_ETC}/config.toml" 2>/dev/null || true
            chmod 0640 "${NEW_ETC}/config.toml" 2>/dev/null || true
            echo "${TAG} Migrated ${OLD_ETC}/config.toml -> ${NEW_ETC}/config.toml (backup preserved)."
        fi
    fi
    if [ -f "${OLD_ETC}/daemon.env" ] && [ ! -f "${NEW_ETC}/daemon.env" ]; then
        cp -a "${OLD_ETC}/daemon.env" "${NEW_ETC}/daemon.env"
        chown root:"${GROUP_NAME}" "${NEW_ETC}/daemon.env" 2>/dev/null || true
        chmod 0640 "${NEW_ETC}/daemon.env" 2>/dev/null || true
        echo "${TAG} Migrated ${OLD_ETC}/daemon.env -> ${NEW_ETC}/daemon.env."
    fi

    # 3. Backup & remove legacy /etc/udev/rules.d/00-remove-nvidia.rules if present
    REMOVE_NVIDIA_RULE="/etc/udev/rules.d/00-remove-nvidia.rules"
    if [ -e "${REMOVE_NVIDIA_RULE}" ] || [ -L "${REMOVE_NVIDIA_RULE}" ]; then
        cp -a "${REMOVE_NVIDIA_RULE}" "${BACKUP_DIR}/00-remove-nvidia.rules.bak"
        rm -f "${REMOVE_NVIDIA_RULE}"
        echo "${TAG} Backed up and removed ${REMOVE_NVIDIA_RULE} (replaced by safe RTD3 power/control=auto rules)."
    fi

    # Reload udev rules
    if command -v udevadm >/dev/null 2>&1; then
        udevadm control --reload-rules >/dev/null 2>&1 || true
        udevadm trigger --subsystem-match=backlight --subsystem-match=hidraw --subsystem-match=power_supply --subsystem-match=leds --subsystem-match=pci >/dev/null 2>&1 || true
    fi

    # 4. Non-fatal DKMS build/install of patched legion-laptop/0.1.12
    if command -v dkms >/dev/null 2>&1 && [ -d "/lib/modules/${KVER}/build" ] && [ -d "/usr/src/${DKMS_NAME}-${DKMS_VER}" ]; then
        if dkms status -m "${DKMS_NAME}" -v "0.1.11" 2>/dev/null | grep -q "${DKMS_NAME}"; then
            echo "${TAG} Removing previous ${DKMS_NAME}/0.1.11 DKMS entry..."
            dkms remove -m "${DKMS_NAME}" -v "0.1.11" --all >/dev/null 2>&1 || true
        fi
        if [ -e "/var/lib/dkms/${DKMS_NAME}/0.1.11" ] || [ -L "/var/lib/dkms/${DKMS_NAME}/0.1.11" ]; then
            rm -rf "/var/lib/dkms/${DKMS_NAME}/0.1.11"
        fi

        DKMS_READY=0
        DKMS_REBUILT=0
        if dkms status -m "${DKMS_NAME}" -v "${DKMS_VER}" -k "${KVER}" 2>/dev/null | grep -qE '(^|[[:space:]:])installed([[:space:]]|$)'; then
            echo "${TAG} DKMS module ${DKMS_NAME}/${DKMS_VER} is already installed for kernel ${KVER}; skipping rebuild."
            DKMS_READY=1
        else
            echo "${TAG} Attempting DKMS build/install for ${DKMS_NAME}/${DKMS_VER} (kernel ${KVER})..."
            if ! dkms status -m "${DKMS_NAME}" -v "${DKMS_VER}" 2>/dev/null | grep -q "${DKMS_NAME}"; then
                dkms add -m "${DKMS_NAME}" -v "${DKMS_VER}" || true
            fi
            if dkms build -m "${DKMS_NAME}" -v "${DKMS_VER}" --force && \
               dkms install -m "${DKMS_NAME}" -v "${DKMS_VER}" --force; then
                DKMS_READY=1
                DKMS_REBUILT=1
            else
                echo "${TAG} Warning: DKMS build for ${DKMS_NAME}/${DKMS_VER} did not succeed (non-fatal; mainline sysfs features still work)."
            fi
        fi

        if [ "${DKMS_READY}" -eq 1 ]; then
            mkdir -p /etc/modules-load.d
            printf '%s\n' "legion_laptop" > /etc/modules-load.d/legion_laptop.conf
            if ! lsmod 2>/dev/null | grep -q '^legion_laptop\b'; then
                if ! modprobe legion_laptop 2>/dev/null; then
                    echo "${TAG} Note: legion_laptop built via DKMS but could not be loaded immediately."
                    if command -v mokutil >/dev/null 2>&1 && mokutil --sb-state 2>/dev/null | grep -qi 'SecureBoot enabled'; then
                        echo "${TAG} Secure Boot is enabled. Enroll DKMS MOK key and reboot:"
                        echo "             sudo mokutil --import /var/lib/dkms/mok.pub"
                    fi
                fi
            elif [ "${DKMS_REBUILT}" -eq 1 ]; then
                echo "${TAG} Updated legion_laptop DKMS module installed. Reboot to load the patched kernel module."
            fi
        fi
    else
        echo "${TAG} Skipping DKMS build (install 'dkms' and 'linux-headers-${KVER}' to enable EC fan curves & extended WMI features)."
    fi

    # 5. Mask/disable conflicting services (reversible via postrm purge)
    record_conflict() {
        local svc="$1"
        mkdir -p "${STATE_DIR}"
        touch "${CONFLICTS_FILE}"
        if ! grep -qxF "$svc" "${CONFLICTS_FILE}" 2>/dev/null; then
            printf '%s\n' "$svc" >> "${CONFLICTS_FILE}"
        fi
    }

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
            record_conflict "$svc"
            if [ "$mode" = "mask" ]; then
                echo "${TAG} Masked conflicting service '${svc}' (${reason})."
                echo "${TAG} To re-enable later: sudo systemctl unmask ${svc} && sudo systemctl enable --now ${svc}"
            else
                echo "${TAG} Disabled conflicting service '${svc}' (${reason})."
                echo "${TAG} To re-enable later: sudo systemctl enable --now ${svc}"
            fi
        fi
    }

    # Back up /etc/tlp.d/99-legion-custom.conf before masking tlp
    if [ -f /etc/tlp.d/99-legion-custom.conf ]; then
        if [ ! -f "${BACKUP_DIR}/99-legion-custom.conf.bak" ]; then
            cp -a /etc/tlp.d/99-legion-custom.conf "${BACKUP_DIR}/99-legion-custom.conf.bak"
            echo "${TAG} Backed up /etc/tlp.d/99-legion-custom.conf -> ${BACKUP_DIR}/99-legion-custom.conf.bak"
        fi
    fi

    # Carry forward legacy disabled-conflicts entries when upgrading from legion-ctl
    if [ -f /var/lib/legion-ctl/disabled-conflicts ]; then
        while IFS= read -r old_svc || [ -n "$old_svc" ]; do
            case "$old_svc" in
                ''|\#*) continue ;;
            esac
            record_conflict "$old_svc"
        done < /var/lib/legion-ctl/disabled-conflicts
    fi

    resolve_conflict_service "tlp" "replaced by built-in LegionLinuxToolkit Power Optimizer" "mask"
    # tlp package ships /lib/udev/rules.d/85-tlp.rules which still fires `/usr/sbin/tlp auto`
    # on power_supply/usb udev events even when tlp.service is masked. Disable TLP execution
    # cleanly via drop-in and udev override (both removed on `apt purge`).
    if [ -d /etc/tlp.d ]; then
        printf '%s\n' \
            '# Managed by LegionLinuxToolkit: disables external TLP udev triggers while installed.' \
            'TLP_ENABLE="0"' \
            > /etc/tlp.d/99-zz-legion-disable-tlp.conf
    fi
    if [ -d /etc/udev/rules.d ]; then
        for tlp_rule in 85-tlp.rules 85-tlp-rdw.rules; do
            if [ -f "/lib/udev/rules.d/${tlp_rule}" ] && [ ! -e "/etc/udev/rules.d/${tlp_rule}" ]; then
                ln -s /dev/null "/etc/udev/rules.d/${tlp_rule}"
                echo "${TAG} Masked udev rule /lib/udev/rules.d/${tlp_rule} (replaced by built-in Power Optimizer)."
            fi
        done
    fi
    resolve_conflict_service "power-profiles-daemon" "writes /sys/class/platform-profile/platform-profile-0 and is D-Bus-activated by Cinnamon unless masked" "mask"
    resolve_conflict_service "nvidia-persistenced" "holds the NVIDIA dGPU awake in D0 24/7, preventing D3cold battery sleep" "mask"
    resolve_conflict_service "nvidia-powerd" "opens /dev/nvidia* as root on AC boot and prevents the RTX dGPU from staying asleep in IntegratedOnly mode" "mask"

    if command -v dpkg-query >/dev/null 2>&1; then
        thermald_info="$(dpkg-query -W -f='${Status}\t${Version}' thermald 2>/dev/null || true)"
        if [[ "$thermald_info" == "install ok installed"$'\t'* ]]; then
            thermald_ver="${thermald_info#*$'\t'}"
            if [ -n "$thermald_ver" ] && dpkg --compare-versions "$thermald_ver" lt "2.5.14"; then
                resolve_conflict_service "thermald" "version ${thermald_ver} (< 2.5.14) conflicts with RAPL/DPTF power limits on BIOS J2CN" "disable"
            fi
        fi
    fi

    # Stop/disable old standalone legion-daemon.service if left over from legion-ctl
    if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
        if [ -f /etc/systemd/system/legion-daemon.service ] && [ ! -L /etc/systemd/system/legion-daemon.service ]; then
            systemctl stop legion-daemon.service >/dev/null 2>&1 || true
            systemctl disable legion-daemon.service >/dev/null 2>&1 || true
            mv /etc/systemd/system/legion-daemon.service "${BACKUP_DIR}/legion-daemon.service.bak"
            echo "${TAG} Migrated legacy /etc/systemd/system/legion-daemon.service to backup."
        elif [ -L /etc/systemd/system/multi-user.target.wants/legion-daemon.service ]; then
            systemctl stop legion-daemon.service >/dev/null 2>&1 || true
            rm -f /etc/systemd/system/multi-user.target.wants/legion-daemon.service
            echo "${TAG} Disabled legacy legion-daemon.service enablement symlink."
        fi
    fi

    # 6. Configure NVIDIA RTD3 modprobe + systemd-suspend nofreeze drop-in + nvidia suspend/resume/hibernate
    MODPROBE_CONTENT="# Managed by LegionLinuxToolkit (v2.1.1)
# Enable RTD3 fine-grained dynamic power management (D3cold ~0.00 W idle)
# and preserve video memory across suspend/resume.
options nvidia NVreg_DynamicPowerManagement=0x02 NVreg_DynamicPowerManagementVideoMemoryThreshold=0"
    if write_if_changed "/etc/modprobe.d/legion-linux-toolkit-nvidia.conf" "0644" "${MODPROBE_CONTENT}"; then
        echo "${TAG} Wrote /etc/modprobe.d/legion-linux-toolkit-nvidia.conf (RTD3 D3cold)."
        if [ -d "/lib/modules/${KVER}" ] && find "/lib/modules/${KVER}" -name 'nvidia*.ko*' 2>/dev/null | grep -q .; then
            INITRAMFS_NEEDED=1
        fi
    fi

    LEGACY_NOFREEZE="/etc/systemd/system/systemd-suspend.service.d/nvidia-nofreeze.conf"
    if [ -e "${LEGACY_NOFREEZE}" ] || [ -L "${LEGACY_NOFREEZE}" ]; then
        cp -a "${LEGACY_NOFREEZE}" "${BACKUP_DIR}/nvidia-nofreeze.conf.bak"
        rm -f "${LEGACY_NOFREEZE}"
        echo "${TAG} Backed up and replaced legacy ${LEGACY_NOFREEZE}."
    fi

    NOFREEZE_CONTENT='[Service]
Environment="SYSTEMD_SLEEP_FREEZE_USER_SESSIONS=false"'
    if write_if_changed "/etc/systemd/system/systemd-suspend.service.d/legion-linux-toolkit-nofreeze.conf" "0644" "${NOFREEZE_CONTENT}"; then
        echo "${TAG} Wrote /etc/systemd/system/systemd-suspend.service.d/legion-linux-toolkit-nofreeze.conf."
    fi

    if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
        for svc in nvidia-suspend.service nvidia-resume.service nvidia-hibernate.service; do
            if systemctl list-unit-files "$svc" 2>/dev/null | grep -q "^${svc}"; then
                systemctl unmask "$svc" >/dev/null 2>&1 || true
                systemctl enable "$svc" >/dev/null 2>&1 || true
            fi
        done
    fi

    # Blacklist broken nouveau on RTX GPUs only when no proprietary NVIDIA driver is installed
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
# Managed by LegionLinuxToolkit: prevents nouveau probe crash, 45W idle drain, and
# suspend/resume hangs on NVIDIA RTX laptops when no proprietary driver is installed.
# To undo: sudo rm -f /etc/modprobe.d/legion-ctl-blacklist-nouveau.conf && sudo update-initramfs -u
blacklist nouveau
options nouveau modeset=0
BL_EOF
            INITRAMFS_NEEDED=1
            echo "${TAG} Blacklisted 'nouveau' in ${NOUVEAU_BL} (prevents suspend/resume freeze & dGPU drain)."
        fi
    fi

    # 7. Anti-striping guard: validate/extract eDP-1 EDID, install initramfs hook & GRUB drop-in
    EDID_FILE="/lib/firmware/edid/legion-edp.bin"
    EDID_VALID=0
    if validate_edid_file "${EDID_FILE}"; then
        EDID_VALID=1
    else
        for sys_edid in /sys/class/drm/card*-eDP-1/edid; do
            [ -r "$sys_edid" ] || continue
            tmp_edid="$(mktemp)"
            if cp "$sys_edid" "$tmp_edid" 2>/dev/null && validate_edid_file "$tmp_edid"; then
                mkdir -p /lib/firmware/edid
                install -m 0644 "$tmp_edid" "${EDID_FILE}"
                rm -f "$tmp_edid"
                EDID_VALID=1
                INITRAMFS_NEEDED=1
                echo "${TAG} Extracted valid eDP-1 EDID from ${sys_edid} -> ${EDID_FILE}."
                break
            fi
            rm -f "$tmp_edid"
        done
    fi

    if [ "$EDID_VALID" -eq 1 ]; then
        EDID_HOOK_CONTENT='#!/bin/sh
# Managed by LegionLinuxToolkit (v2.1.1)
PREREQ=""
prereqs() { echo "$PREREQ"; }
case "$1" in prereqs) prereqs; exit 0 ;; esac
. /usr/share/initramfs-tools/hook-functions
if [ -f /lib/firmware/edid/legion-edp.bin ]; then
    mkdir -p "${DESTDIR}/lib/firmware/edid"
    cp -p /lib/firmware/edid/legion-edp.bin "${DESTDIR}/lib/firmware/edid/legion-edp.bin"
fi'
        if write_if_changed "/etc/initramfs-tools/hooks/legion-edid" "0755" "${EDID_HOOK_CONTENT}"; then
            INITRAMFS_NEEDED=1
            echo "${TAG} Installed /etc/initramfs-tools/hooks/legion-edid."
        fi
    else
        echo "${TAG} Warning: No valid eDP-1 EDID found (>= 128 bytes, magic 00ffffffffffff00); skipping drm.edid_firmware."
    fi

    if [ -d /etc/default/grub.d ]; then
        GRUB_FLAGS="i915.enable_psr=1 i915.enable_fbc=1 i915.enable_dpcd_backlight=0 pcie_aspm=force"
        if [ "$EDID_VALID" -eq 1 ]; then
            GRUB_FLAGS="${GRUB_FLAGS} drm.edid_firmware=eDP-1:edid/legion-edp.bin"
        fi
        GRUB_DROPIN_CONTENT="# Managed by LegionLinuxToolkit (v2.1.1)
# Intel i915 PSR/FBC/backlight, PCIe ASPM, and validated eDP-1 EDID anti-striping.
GRUB_CMDLINE_LINUX_DEFAULT=\"\${GRUB_CMDLINE_LINUX_DEFAULT} ${GRUB_FLAGS}\""
        if write_if_changed "/etc/default/grub.d/90-legion-linux-toolkit.cfg" "0644" "${GRUB_DROPIN_CONTENT}"; then
            GRUB_CHANGED=1
            echo "${TAG} Installed /etc/default/grub.d/90-legion-linux-toolkit.cfg."
        fi

        # Deduplicate conflicting flags in /etc/default/grub ONLY when present
        if [ -f /etc/default/grub ] && command -v python3 >/dev/null 2>&1; then
            DEDUP_OUT="$(python3 - /etc/default/grub "$EDID_VALID" "${BACKUP_DIR}/grub.bak" <<'PY'
import os, re, shutil, sys

grub_path, edid_valid, bak_path = sys.argv[1], sys.argv[2] == "1", sys.argv[3]
src = open(grub_path, "r", encoding="utf-8").read()

prefixes = (
    "i915.enable_psr=",
    "i915.enable_fbc=",
    "i915.enable_dpcd_backlight=",
    "pcie_aspm=",
)
if edid_valid:
    prefixes = prefixes + ("drm.edid_firmware=eDP-1:",)

changed = False

def repl(match):
    global changed
    quote = match.group(1)
    body = match.group(2)
    tokens = body.split()
    kept = [t for t in tokens if not any(t.startswith(p) for p in prefixes)]
    if kept != tokens:
        changed = True
        return f'GRUB_CMDLINE_LINUX_DEFAULT={quote}{" ".join(kept)}{quote}'
    return match.group(0)

new_src = re.sub(r'(?m)^GRUB_CMDLINE_LINUX_DEFAULT=(["\'])(.*?)\1', repl, src)
if changed:
    if not os.path.exists(bak_path):
        shutil.copy2(grub_path, bak_path)
    open(grub_path, "w", encoding="utf-8").write(new_src)
    print("CHANGED")
else:
    print("UNCHANGED")
PY
)"
            if [ "${DEDUP_OUT}" = "CHANGED" ]; then
                GRUB_CHANGED=1
                echo "${TAG} Deduplicated conflicting flags from /etc/default/grub (backup at ${BACKUP_DIR}/grub.bak)."
            fi
        fi
    fi

    if [ "${GRUB_CHANGED}" -eq 1 ] && command -v update-grub >/dev/null 2>&1; then
        echo "${TAG} Updating GRUB configuration..."
        update-grub >/dev/null 2>&1 || echo "${TAG} Warning: update-grub returned non-zero status (check manually)."
    fi

    if [ "${INITRAMFS_NEEDED}" -eq 1 ] && command -v update-initramfs >/dev/null 2>&1; then
        echo "${TAG} Updating initramfs for kernel ${KVER}..."
        update-initramfs -u -k "${KVER}" >/dev/null 2>&1 || echo "${TAG} Warning: update-initramfs returned non-zero status (check manually)."
    fi

    # 8. Install-time hardware & BIOS probe + sync early boot GPU lock sentinel BEFORE starting daemon
    if [ -x /usr/bin/legion-toolkit-daemon ]; then
        echo "${TAG} Syncing early boot GPU lock sentinel..."
        /usr/bin/legion-toolkit-daemon --early-gpu-lock >/dev/null 2>&1 || true
        echo "${TAG} Running install-time hardware & BIOS probe..."
        if /usr/bin/legion-toolkit-daemon --probe-hardware --output "${HARDWARE_PROFILE}"; then
            chown root:"${GROUP_NAME}" "${HARDWARE_PROFILE}" 2>/dev/null || true
            chmod 0640 "${HARDWARE_PROFILE}" 2>/dev/null || true
            echo "${TAG} Wrote hardware profile to ${HARDWARE_PROFILE}."
        else
            echo "${TAG} Warning: Hardware probe did not succeed (non-fatal; daemon will still start)."
        fi
    fi

    # 9. Enable & start/restart legion-linux-toolkit-daemon.service
    if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
        systemctl daemon-reload >/dev/null 2>&1 || true
        systemctl enable legion-linux-toolkit-daemon.service >/dev/null 2>&1 || true
        if systemctl is-active --quiet legion-linux-toolkit-daemon.service 2>/dev/null; then
            systemctl restart legion-linux-toolkit-daemon.service >/dev/null 2>&1 || true
        else
            systemctl start legion-linux-toolkit-daemon.service >/dev/null 2>&1 || true
        fi
    fi

    # Remove stale legacy autostart entry to avoid launching two GUI instances at login
    if [ -e /etc/xdg/autostart/legion-gui.desktop ] || [ -L /etc/xdg/autostart/legion-gui.desktop ]; then
        cp -a /etc/xdg/autostart/legion-gui.desktop "${BACKUP_DIR}/legion-gui.desktop.bak"
        rm -f /etc/xdg/autostart/legion-gui.desktop
        echo "${TAG} Backed up and removed stale /etc/xdg/autostart/legion-gui.desktop."
    fi

    # 10. Refresh desktop database & icon cache
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
    fi

    # 11. Next-step notice
    echo "${TAG} Installation complete."
    if [ -n "${ADDED_USERS}" ]; then
        echo "${TAG} Added user(s) to '${GROUP_NAME}':${ADDED_USERS}"
        echo "${TAG} IMPORTANT: Log out and log back in (or run 'newgrp ${GROUP_NAME}') so your session picks up group membership."
    fi
    if [ "$HAS_NVIDIA_DRV" -eq 0 ]; then
        echo "${TAG} Next step (optional NVIDIA RTD3 D3cold setup):"
        echo "             sudo /usr/libexec/legion-linux-toolkit/setup-nvidia-rtd3.sh"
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
            systemctl stop legion-linux-toolkit-daemon.service >/dev/null 2>&1 || true
            systemctl disable legion-linux-toolkit-daemon.service >/dev/null 2>&1 || true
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

TAG="[legion-linux-toolkit]"
STATE_DIR="/var/lib/legion-linux-toolkit"
BACKUP_DIR="${STATE_DIR}/backups"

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
    # Restore masked/disabled services recorded by postinst (including tlp)
    if [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
        for conflict_file in "${STATE_DIR}/disabled-conflicts" /var/lib/legion-ctl/disabled-conflicts; do
            [ -f "$conflict_file" ] || continue
            while IFS= read -r svc || [ -n "$svc" ]; do
                case "$svc" in
                    ''|\#*) continue ;;
                esac
                systemctl unmask "${svc}.service" >/dev/null 2>&1 || true
                systemctl enable --now "${svc}.service" >/dev/null 2>&1 || true
                echo "${TAG} Restored previously masked/disabled service '${svc}'."
            done < "$conflict_file"
        done
    fi

    # Remove TLP udev masks & disable drop-in installed by postinst
    rm -f /etc/tlp.d/99-zz-legion-disable-tlp.conf
    for tlp_rule in 85-tlp.rules 85-tlp-rdw.rules; do
        if [ -L "/etc/udev/rules.d/${tlp_rule}" ] && [ "$(readlink "/etc/udev/rules.d/${tlp_rule}")" = "/dev/null" ]; then
            rm -f "/etc/udev/rules.d/${tlp_rule}"
        fi
    done

    # Restore backed-up TLP drop-in if it was removed or missing
    if [ -f "${BACKUP_DIR}/99-legion-custom.conf.bak" ] && [ -d /etc/tlp.d ] && [ ! -f /etc/tlp.d/99-legion-custom.conf ]; then
        cp -a "${BACKUP_DIR}/99-legion-custom.conf.bak" /etc/tlp.d/99-legion-custom.conf
        echo "${TAG} Restored /etc/tlp.d/99-legion-custom.conf from backup."
    fi

    # Remove managed drop-ins and configuration files
    INITRAMFS_NEEDED=0
    GRUB_NEEDED=0

    rm -f /etc/systemd/system/systemd-suspend.service.d/legion-linux-toolkit-nofreeze.conf

    for mf in /etc/modprobe.d/legion-linux-toolkit-nvidia.conf \
              /etc/modprobe.d/legion-ctl-blacklist-nouveau.conf \
              /etc/initramfs-tools/hooks/legion-edid; do
        if [ -f "$mf" ]; then
            rm -f "$mf"
            INITRAMFS_NEEDED=1
        fi
    done

    if [ -f /etc/default/grub.d/90-legion-linux-toolkit.cfg ]; then
        rm -f /etc/default/grub.d/90-legion-linux-toolkit.cfg
        GRUB_NEEDED=1
    fi

    if [ "${GRUB_NEEDED}" -eq 1 ] && command -v update-grub >/dev/null 2>&1; then
        update-grub >/dev/null 2>&1 || true
        echo "${TAG} Removed GRUB drop-in and updated GRUB."
    fi

    if [ "${INITRAMFS_NEEDED}" -eq 1 ] && command -v update-initramfs >/dev/null 2>&1; then
        update-initramfs -u -k "$(uname -r)" >/dev/null 2>&1 || true
        echo "${TAG} Removed managed modprobe/initramfs hook files and updated initramfs."
    fi

    rm -rf /etc/legion-linux-toolkit "${STATE_DIR}" /run/legion-linux-toolkit
fi

exit 0
EOF
chmod 0755 "${PKG_DIR}/DEBIAN/postrm"

mkdir -p "${OUT_DIR}"
DEB_PATH="${OUT_DIR}/${PKG_NAME}_${VERSION}_${ARCH}.deb"
log_info "Building ${DEB_PATH}..."
fakeroot dpkg-deb --build --root-owner-group "${PKG_DIR}" "${DEB_PATH}"
log_ok "Built ${DEB_PATH} ($(du -h "${DEB_PATH}" | awk '{print $1}'))"

log_info "Validating package metadata (dpkg-deb --info)..."
dpkg-deb --info "${DEB_PATH}"
log_info "Validating package contents (dpkg-deb --contents)..."
dpkg-deb --contents "${DEB_PATH}"
