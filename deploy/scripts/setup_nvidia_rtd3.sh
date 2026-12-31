#!/usr/bin/env bash
#
# setup_nvidia_rtd3.sh — Idempotent Step-1 setup for closed proprietary NVIDIA
# driver (580) with RTD3 fine-grained D3cold (~0.00 W idle) on Lenovo Legion
# laptops running Linux Mint / Ubuntu (verified on Y9000P IAH7H / 82RF, BIOS
# J2CN61WW, Kernel 7.0, RTX 3060 GA106M, PEG1 root port 0000:00:01.0).
#
# Keeps Intel i915 as the primary display driver via `prime-select on-demand`
# so eDP-1 never stripes and Thunderbolt 4 (DP-1/DP-2) always works.
#
# Usage:
#   sudo bash setup_nvidia_rtd3.sh
#   bash setup_nvidia_rtd3.sh --dry-run

set -euo pipefail

DRY_RUN=0
DRIVER_PKG="nvidia-driver-580"
PRIME_PKG="nvidia-prime"
REMOVE_NVIDIA_RULE="/etc/udev/rules.d/00-remove-nvidia.rules"
LEGACY_NOFREEZE_CONF="/etc/systemd/system/systemd-suspend.service.d/nvidia-nofreeze.conf"
NOFREEZE_CONF="/etc/systemd/system/systemd-suspend.service.d/legion-linux-toolkit-nofreeze.conf"
NVIDIA_MODPROBE_CONF="/etc/modprobe.d/legion-linux-toolkit-nvidia.conf"
NOUVEAU_BLACKLIST_LEGACY="/etc/modprobe.d/legion-ctl-blacklist-nouveau.conf"
EDID_PATH="/lib/firmware/edid/legion-edp.bin"
EDID_HOOK_PATH="/etc/initramfs-tools/hooks/legion-edid"
BACKUP_DIR="/var/lib/legion-linux-toolkit/backups"
PEG_PORT="0000:00:01.0"

INITRAMFS_NEEDED=0
SYSTEMD_RELOAD_NEEDED=0
UDEV_RELOAD_NEEDED=0

log_info() { printf '[INFO] %s\n' "$*"; }
log_ok()   { printf '[ OK ] %s\n' "$*"; }
log_warn() { printf '[WARN] %s\n' "$*" >&2; }
log_err()  { printf '[ERR ] %s\n' "$*" >&2; }
log_dry()  { printf '[DRY ] %s\n' "$*"; }

usage() {
    cat <<'EOF'
Usage: setup_nvidia_rtd3.sh [OPTIONS]

Configure closed proprietary NVIDIA driver (nvidia-driver-580) with RTD3
fine-grained D3cold (~0.00 W idle) and PRIME On-Demand so Intel i915 drives
eDP-1 and Thunderbolt 4 (DP-1/DP-2).

Options:
  --dry-run   Print planned actions and inspect current host state without
              requiring root or modifying any system files.
  -h, --help  Show this help message.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)
            DRY_RUN=1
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

if [[ "$DRY_RUN" -eq 0 && "${EUID}" -ne 0 ]]; then
    log_err "This script must be run as root (or pass --dry-run to preview)."
    log_err "Run: sudo bash $0"
    exit 1
fi

run_cmd() {
    if [[ "$DRY_RUN" -eq 1 ]]; then
        log_dry "Would run: $*"
    else
        "$@"
    fi
}

backup_and_remove() {
    local src="$1"
    local label="$2"
    if [[ -e "$src" || -L "$src" ]]; then
        local bak="${BACKUP_DIR}/$(basename "$src").bak"
        if [[ "$DRY_RUN" -eq 1 ]]; then
            log_dry "Would back up ${src} -> ${bak} and remove ${src} (${label})"
        else
            mkdir -p "${BACKUP_DIR}"
            cp -a "$src" "$bak"
            rm -f "$src"
            log_ok "Backed up ${src} -> ${bak} and removed (${label})"
        fi
        return 0
    else
        log_info "Not present (already clean): ${src}"
        return 1
    fi
}

write_file_if_changed() {
    local dest="$1"
    local mode="$2"
    local content="$3"
    local current=""
    if [[ -f "$dest" ]]; then
        current="$(cat "$dest")"
    fi
    if [[ "$current" == "$content" ]]; then
        log_info "Already up to date: ${dest}"
        return 1
    fi
    if [[ "$DRY_RUN" -eq 1 ]]; then
        log_dry "Would write ${dest} (mode ${mode}):"
        printf '%s\n' "$content" | sed 's/^/        /'
    else
        mkdir -p "$(dirname "$dest")"
        printf '%s\n' "$content" > "$dest"
        chmod "$mode" "$dest"
        log_ok "Wrote ${dest}"
    fi
    return 0
}

validate_edid() {
    local path="$1"
    if [[ ! -f "$path" ]]; then
        return 1
    fi
    local size magic
    size="$(stat -c '%s' "$path" 2>/dev/null || echo 0)"
    if [[ "$size" -lt 128 ]]; then
        return 2
    fi
    magic="$(head -c 8 "$path" 2>/dev/null | od -An -tx1 | tr -d ' \n' || true)"
    if [[ "$magic" != "00ffffffffffff00" ]]; then
        return 3
    fi
    return 0
}

log_info "=== LegionLinuxToolkit v1.1.0: NVIDIA RTD3 / D3cold Setup ==="
if [[ "$DRY_RUN" -eq 1 ]]; then
    log_info "Running in DRY-RUN mode (no changes will be made)."
fi

# 1. Back up & remove legacy 00-remove-nvidia.rules
log_info "Step 1/8: Checking legacy PCI removal rule (${REMOVE_NVIDIA_RULE})..."
if backup_and_remove "${REMOVE_NVIDIA_RULE}" "legacy NVIDIA PCI removal rule"; then
    UDEV_RELOAD_NEEDED=1
fi
if [[ "$UDEV_RELOAD_NEEDED" -eq 1 ]]; then
    if command -v udevadm >/dev/null 2>&1; then
        run_cmd udevadm control --reload-rules
    fi
fi

# 2. Ensure BIOS igpumode=0 (Hybrid, keeping gsync=1 for Intel i915 on eDP-1 & TB4),
#    then rescan PCIe root port 0000:00:01.0 (PEG1) and verify NVIDIA GPU (10de).
IGPU_MODE_PATH=""
for candidate in /sys/bus/platform/devices/legion/igpumode /sys/bus/platform/drivers/legion/legion/igpumode; do
    if [[ -f "$candidate" ]]; then
        IGPU_MODE_PATH="$candidate"
        break
    fi
done
if [[ -n "$IGPU_MODE_PATH" ]]; then
    CUR_IGPU_MODE="$(cat "$IGPU_MODE_PATH" 2>/dev/null || true)"
    if [[ "$CUR_IGPU_MODE" == "1" ]]; then
        log_warn "BIOS igpumode is 1 (Hybrid iGPU-Only hides RTX dGPU at POST)."
        if [[ "$DRY_RUN" -eq 1 ]]; then
            log_dry "Would write 0 > ${IGPU_MODE_PATH} (keeps gsync=1 so Intel i915 owns eDP-1 & TB4; reboot needed if 01:00.0 stays absent)"
        else
            echo 0 > "$IGPU_MODE_PATH"
            log_ok "Set ${IGPU_MODE_PATH} = 0 (BIOS Hybrid mode; gsync=1 preserved for Intel i915 on eDP-1 & TB4)."
        fi
    else
        log_info "BIOS igpumode is ${CUR_IGPU_MODE:-unknown} (OK)."
    fi
fi

log_info "Step 2/8: Rescanning PCIe root port ${PEG_PORT}..."
if [[ -w "/sys/bus/pci/devices/${PEG_PORT}/rescan" || "$DRY_RUN" -eq 1 ]]; then
    if [[ "$DRY_RUN" -eq 1 ]]; then
        log_dry "Would write 1 > /sys/bus/pci/devices/${PEG_PORT}/rescan (fallback: /sys/bus/pci/rescan)"
    else
        echo 1 > "/sys/bus/pci/devices/${PEG_PORT}/rescan"
        sleep 1
    fi
elif [[ -w "/sys/bus/pci/rescan" ]]; then
    echo 1 > /sys/bus/pci/rescan
    sleep 1
else
    log_warn "Neither /sys/bus/pci/devices/${PEG_PORT}/rescan nor /sys/bus/pci/rescan is writable."
fi

if command -v lspci >/dev/null 2>&1; then
    NVIDIA_PCI="$(lspci -nn | grep -i '10de' || true)"
    if [[ -n "$NVIDIA_PCI" ]]; then
        log_ok "Detected NVIDIA PCI device(s):"
        printf '%s\n' "$NVIDIA_PCI" | sed 's/^/        /'
    else
        if [[ "$DRY_RUN" -eq 1 ]]; then
            log_warn "No NVIDIA (10de) PCI device currently visible (expected if 00-remove-nvidia.rules is still active)."
        else
            log_warn "No NVIDIA (10de) PCI device visible after rescan."
            log_warn "Continuing configuration; a reboot may be required before the dGPU re-enumerates."
        fi
    fi
else
    log_warn "lspci not found (install 'pciutils' to verify PCI enumeration)."
fi

# 3. Verify closed proprietary nvidia-driver-580 candidate (avoid -open!) and install + nvidia-prime
log_info "Step 3/8: Checking APT candidate for ${DRIVER_PKG} (closed proprietary) and ${PRIME_PKG}..."
if ! command -v apt-cache >/dev/null 2>&1; then
    log_err "apt-cache not found; this script supports Debian/Ubuntu/Linux Mint systems."
    exit 1
fi

if dpkg-query -W -f='${Status}\n' nvidia-driver-580-open 2>/dev/null | grep -q '^install ok installed$'; then
    log_warn "nvidia-driver-580-open is currently installed; the -open module previously froze lockscreen on resume."
    log_warn "Replacing with closed proprietary ${DRIVER_PKG} is strongly recommended."
fi

CANDIDATE="$(apt-cache policy "${DRIVER_PKG}" 2>/dev/null | awk '/Candidate:/ {print $2; exit}' || true)"
if [[ -z "$CANDIDATE" || "$CANDIDATE" == "(none)" ]]; then
    log_err "Package ${DRIVER_PKG} has no installation candidate in APT."
    log_err "Run 'sudo apt-get update' and ensure the 'restricted' repository is enabled."
    exit 1
fi
log_ok "Found closed proprietary candidate: ${DRIVER_PKG} (${CANDIDATE})"

PRIME_CANDIDATE="$(apt-cache policy "${PRIME_PKG}" 2>/dev/null | awk '/Candidate:/ {print $2; exit}' || true)"
if [[ -z "$PRIME_CANDIDATE" || "$PRIME_CANDIDATE" == "(none)" ]]; then
    log_err "Package ${PRIME_PKG} has no installation candidate in APT."
    exit 1
fi
log_ok "Found candidate: ${PRIME_PKG} (${PRIME_CANDIDATE})"

NEED_INSTALL=0
for pkg in "${DRIVER_PKG}" "${PRIME_PKG}"; do
    if ! dpkg-query -W -f='${Status}\n' "$pkg" 2>/dev/null | grep -q '^install ok installed$'; then
        NEED_INSTALL=1
    fi
done

if [[ "$NEED_INSTALL" -eq 1 ]]; then
    if [[ "$DRY_RUN" -eq 1 ]]; then
        log_dry "Would run: DEBIAN_FRONTEND=noninteractive apt-get install -y ${DRIVER_PKG} ${PRIME_PKG}"
    else
        DEBIAN_FRONTEND=noninteractive apt-get install -y "${DRIVER_PKG}" "${PRIME_PKG}"
        INITRAMFS_NEEDED=1
        log_ok "Installed ${DRIVER_PKG} and ${PRIME_PKG}"
    fi
else
    log_info "${DRIVER_PKG} and ${PRIME_PKG} are already installed."
fi

# 4. Set prime-select on-demand (Intel i915 primary for eDP-1 + TB4 DP-1/DP-2)
log_info "Step 4/8: Configuring PRIME mode (on-demand)..."
if command -v prime-select >/dev/null 2>&1; then
    CUR_PRIME="$(prime-select query 2>/dev/null || echo unknown)"
    if [[ "$CUR_PRIME" == "on-demand" ]]; then
        log_info "prime-select is already set to 'on-demand'."
    else
        run_cmd prime-select on-demand
        if [[ "$DRY_RUN" -eq 0 ]]; then
            log_ok "Set prime-select to 'on-demand' (i915 primary, TB4 preserved)."
        fi
    fi
else
    if [[ "$DRY_RUN" -eq 1 ]]; then
        log_dry "Would run: prime-select on-demand (after installing ${PRIME_PKG})"
    else
        log_warn "prime-select not found after installing ${PRIME_PKG}."
    fi
fi

# 5. Mask nvidia-persistenced & unmask/enable nvidia-suspend/resume/hibernate
log_info "Step 5/8: Configuring NVIDIA systemd power services..."
if command -v systemctl >/dev/null 2>&1; then
    PERSIST_STATE="$(systemctl is-enabled nvidia-persistenced.service 2>/dev/null || echo missing)"
    if [[ "$PERSIST_STATE" == "masked" ]]; then
        log_info "nvidia-persistenced.service is already masked."
    else
        run_cmd systemctl mask --now nvidia-persistenced.service
    fi
    for svc in nvidia-suspend.service nvidia-resume.service nvidia-hibernate.service; do
        if [[ "$DRY_RUN" -eq 1 ]]; then
            log_dry "Would unmask & enable ${svc} (if installed)"
        elif systemctl list-unit-files "$svc" >/dev/null 2>&1 && \
             systemctl list-unit-files "$svc" 2>/dev/null | grep -q "^${svc}"; then
            systemctl unmask "$svc" >/dev/null 2>&1 || true
            systemctl enable "$svc" >/dev/null 2>&1 || true
            log_ok "Unmasked & enabled ${svc}"
        else
            log_info "Unit not present yet (will be provided by ${DRIVER_PKG}): ${svc}"
        fi
    done
else
    log_warn "systemctl not found; skipping systemd unit configuration."
fi

# 6. Write NVIDIA RTD3 modprobe config
log_info "Step 6/8: Writing NVIDIA RTD3 modprobe configuration..."
MODPROBE_CONTENT="# Managed by LegionLinuxToolkit (v1.1.0)
# Enable RTD3 fine-grained dynamic power management (D3cold ~0.00 W idle)
# and preserve video memory across suspend/resume.
options nvidia NVreg_DynamicPowerManagement=0x02 NVreg_DynamicPowerManagementVideoMemoryThreshold=0"

if write_file_if_changed "${NVIDIA_MODPROBE_CONF}" "0644" "${MODPROBE_CONTENT}"; then
    INITRAMFS_NEEDED=1
fi

if [[ -f "${NOUVEAU_BLACKLIST_LEGACY}" ]]; then
    log_info "Note: legacy nouveau blacklist present at ${NOUVEAU_BLACKLIST_LEGACY} (harmless with proprietary driver)."
fi

# 7. Write systemd-suspend nofreeze drop-in & remove legacy nvidia-nofreeze.conf
log_info "Step 7/8: Configuring systemd-suspend nofreeze drop-in..."
NOFREEZE_CONTENT='[Service]
Environment="SYSTEMD_SLEEP_FREEZE_USER_SESSIONS=false"'

if backup_and_remove "${LEGACY_NOFREEZE_CONF}" "legacy systemd-suspend nofreeze drop-in"; then
    SYSTEMD_RELOAD_NEEDED=1
fi
if write_file_if_changed "${NOFREEZE_CONF}" "0644" "${NOFREEZE_CONTENT}"; then
    SYSTEMD_RELOAD_NEEDED=1
fi

# 8. Validate eDP-1 firmware EDID
log_info "Step 8/8: Validating eDP-1 EDID (${EDID_PATH})..."
if validate_edid "${EDID_PATH}"; then
    EDID_SIZE="$(stat -c '%s' "${EDID_PATH}")"
    log_ok "Valid EDID found: ${EDID_PATH} (${EDID_SIZE} bytes, magic 00ffffffffffff00)."
else
    rc=$?
    case "$rc" in
        1) log_warn "EDID file missing: ${EDID_PATH}" ;;
        2) log_warn "EDID file too small (< 128 bytes): ${EDID_PATH}" ;;
        3) log_warn "EDID file has invalid header magic (expected 00ffffffffffff00): ${EDID_PATH}" ;;
    esac
    log_warn "Install/reconfigure the legion-linux-toolkit package to extract and validate the EDID."
fi

if [[ -x "${EDID_HOOK_PATH}" ]]; then
    log_ok "initramfs EDID hook present: ${EDID_HOOK_PATH}"
else
    log_warn "initramfs EDID hook missing: ${EDID_HOOK_PATH}"
fi

# Apply deferred reloads/rebuilds
if [[ "$SYSTEMD_RELOAD_NEEDED" -eq 1 ]] && command -v systemctl >/dev/null 2>&1; then
    run_cmd systemctl daemon-reload
fi

if [[ "$INITRAMFS_NEEDED" -eq 1 ]] && command -v update-initramfs >/dev/null 2>&1; then
    run_cmd update-initramfs -u -k "$(uname -r)"
    if [[ "$DRY_RUN" -eq 0 ]]; then
        log_ok "Updated initramfs for kernel $(uname -r)."
    fi
elif [[ "$INITRAMFS_NEEDED" -eq 0 ]]; then
    log_info "initramfs rebuild not needed (no relevant config changes)."
fi

cat <<'EOF'

========================================================================
Next steps — Reboot & verify NVIDIA RTD3 / D3cold (~0.00 W idle)
========================================================================
1. Reboot the laptop so the PCIe bridge and proprietary 580 module load cleanly:
     sudo reboot

2. After login (keep the dGPU idle for ~10s; do NOT run nvidia-smi first,
   because nvidia-smi wakes the dGPU back to D0):
     lspci -nn | grep -i 10de
     prime-select query                                               # expect: on-demand
     cat /sys/bus/pci/devices/0000:01:00.0/power/runtime_status       # expect: suspended
     cat /sys/bus/pci/devices/0000:01:00.0/power_state                # expect: D3cold
     cat /sys/bus/pci/devices/0000:00:01.0/power/runtime_status       # PEG1 root port status
     cat /proc/driver/nvidia/params | grep DynamicPowerManagement     # expect: 0x2 / 0
     legion-toolkit-cli gpu status

3. Verify battery draw drops to idle baseline (~0.00 W dGPU draw) and
   test Thunderbolt 4 external display output (DP-1/DP-2) + suspend/resume.
========================================================================
EOF
