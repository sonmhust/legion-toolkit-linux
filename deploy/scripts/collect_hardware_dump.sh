#!/usr/bin/env bash
#
# collect_hardware_dump.sh — Strictly READ-ONLY hardware & sysfs diagnostic dump
# for Lenovo Legion 5 Pro 16IAH7H / Legion Y9000P IAH7H (82RF / BIOS J2CN)
# on Linux Mint / Kernel 7.0+.
#
# SAFETY GUARANTEES:
#   - NEVER writes to /sys, /proc, /dev, EC, or any system configuration file.
#   - NEVER invokes nvidia-smi unless an NVIDIA PCI dGPU is present AND its
#     power/runtime_status is explicitly "active" (protects D3cold sleep).
#   - Safe to run as a normal non-root user (gracefully notes root-only files).
#
# Usage:
#   ./collect_hardware_dump.sh [output_file]
#   Default output_file: ./hardware_dump_16IAH7H.txt

set -u

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
    cat <<'EOF'
Usage: collect_hardware_dump.sh [OUTPUT_FILE]

Strictly read-only diagnostic dump for legion-ctl on Lenovo Legion laptops
(specifically verified for Legion 5 Pro 16IAH7H / Y9000P IAH7H, 82RF, J2CN,
Linux Mint / Kernel 7.0+).

Arguments:
  OUTPUT_FILE   Destination text file (default: ./hardware_dump_16IAH7H.txt)
EOF
    exit 0
fi

OUT_FILE="${1:-hardware_dump_16IAH7H.txt}"
OUT_DIR="$(dirname "$OUT_FILE")"
if [[ ! -d "$OUT_DIR" ]]; then
    mkdir -p "$OUT_DIR"
fi

# Capture all output into OUT_FILE while keeping stdout clean on completion.
exec 3>&1
exec >"$OUT_FILE" 2>&1

section() {
    printf '\n========================================================================\n'
    printf '== %s\n' "$1"
    printf '========================================================================\n'
}

subsection() {
    printf '\n--- %s ---\n' "$1"
}

# Safely read a single sysfs/proc file without errors on root-only or write-only files.
read_sysfs_file() {
    local path="$1"
    local label="${2:-$path}"
    local mode=""

    if [[ ! -e "$path" ]]; then
        printf '%-48s : <absent>\n' "$label"
        return 0
    fi

    mode="$(stat -L -c '%a' "$path" 2>/dev/null || echo '???')"

    if [[ ! -r "$path" ]]; then
        if [[ "$mode" == "200" || "$mode" == "220" || "$mode" == "222" ]]; then
            printf '%-48s : <write-only, mode %s>\n' "$label" "$mode"
        else
            printf '%-48s : <unreadable without root, mode %s>\n' "$label" "$mode"
        fi
        return 0
    fi

    local content=""
    if ! content="$(cat "$path" 2>/dev/null)"; then
        printf '%-48s : <read error / unavailable, mode %s>\n' "$label" "$mode"
        return 0
    fi

    # Format single-line vs multi-line values cleanly.
    if [[ "$content" == *$'\n'* ]]; then
        printf '%s (mode %s):\n' "$label" "$mode"
        while IFS= read -r line; do
            printf '    %s\n' "$line"
        done <<< "$content"
    else
        printf '%-48s : %s  (mode %s)\n' "$label" "${content:-<empty>}" "$mode"
    fi
}

# Safely dump all readable regular attributes in a platform/sysfs directory.
dump_sysfs_dir() {
    local dir="$1"
    if [[ ! -d "$dir" ]]; then
        printf 'Directory not present: %s\n' "$dir"
        return 0
    fi

    printf 'Path: %s' "$dir"
    if [[ -L "$dir" ]]; then
        printf ' -> %s' "$(readlink -f "$dir" 2>/dev/null || true)"
    fi
    printf '\n'

    local entry name
    shopt -s nullglob
    for entry in "$dir"/*; do
        name="$(basename "$entry")"
        # Skip subdirectories, symlinks to other devices, and noisy/binary nodes.
        if [[ -d "$entry" || -L "$entry" ]]; then
            continue
        fi
        if [[ ! -f "$entry" ]]; then
            continue
        fi
        case "$name" in
            config|rom|resource|resource[0-9]*|vpd|reset|remove|rescan)
                continue
                ;;
        esac
        read_sysfs_file "$entry" "$name"
    done
    shopt -u nullglob
}

printf 'legion-ctl Hardware Diagnostic Dump (READ-ONLY)\n'
printf 'Generated (UTC) : %s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
printf 'Running User    : %s (uid=%s, groups=%s)\n' "$(id -un 2>/dev/null || echo unknown)" "$(id -u)" "$(id -Gn 2>/dev/null || echo unknown)"
if [[ "$(id -u)" -ne 0 ]]; then
    printf 'Privilege Note  : Running as non-root. Root-only files (e.g., RAPL energy_uj, dmidecode) will be noted gracefully.\n'
fi

# ----------------------------------------------------------------------------
section "1. OS, Kernel & Session"
# ----------------------------------------------------------------------------
read_sysfs_file "/etc/os-release" "/etc/os-release"
printf '\nuname -a: %s\n' "$(uname -a)"
printf 'XDG_CURRENT_DESKTOP : %s\n' "${XDG_CURRENT_DESKTOP:-<unset>}"
printf 'XDG_SESSION_TYPE    : %s\n' "${XDG_SESSION_TYPE:-<unset>}"
printf 'DISPLAY             : %s\n' "${DISPLAY:-<unset>}"
printf 'WAYLAND_DISPLAY     : %s\n' "${WAYLAND_DISPLAY:-<unset>}"

# ----------------------------------------------------------------------------
section "2. DMI & CPU Identity"
# ----------------------------------------------------------------------------
DMI_BASE="/sys/devices/virtual/dmi/id"
for attr in sys_vendor product_version product_name bios_version bios_date board_name chassis_type; do
    read_sysfs_file "${DMI_BASE}/${attr}" "dmi/${attr}"
done

subsection "dmidecode (BIOS / System)"
if command -v dmidecode >/dev/null 2>&1; then
    if [[ "$(id -u)" -eq 0 ]]; then
        printf 'bios-version        : %s\n' "$(dmidecode -s bios-version 2>/dev/null || echo '<failed>')"
        printf 'bios-release-date   : %s\n' "$(dmidecode -s bios-release-date 2>/dev/null || echo '<failed>')"
        printf 'system-product-name : %s\n' "$(dmidecode -s system-product-name 2>/dev/null || echo '<failed>')"
        printf 'system-version      : %s\n' "$(dmidecode -s system-version 2>/dev/null || echo '<failed>')"
    else
        printf 'dmidecode skipped (requires root; sysfs DMI values captured above).\n'
    fi
else
    printf 'dmidecode: <not installed>\n'
fi

subsection "CPU & Scaling Driver"
if [[ -r /proc/cpuinfo ]]; then
    grep -m1 '^model name' /proc/cpuinfo || true
    printf 'Logical CPUs        : %s\n' "$(nproc 2>/dev/null || grep -c '^processor' /proc/cpuinfo)"
fi
for attr in scaling_driver scaling_governor energy_performance_preference energy_performance_available_preferences; do
    read_sysfs_file "/sys/devices/system/cpu/cpufreq/policy0/${attr}" "policy0/${attr}"
done

# ----------------------------------------------------------------------------
section "3. Kernel Modules, DKMS & Secure Boot"
# ----------------------------------------------------------------------------
subsection "Loaded Lenovo / GPU / Thermal / WMI Modules"
if command -v lsmod >/dev/null 2>&1; then
    lsmod | grep -iE '^(legion|ideapad|lenovo|nvidia|nouveau|i915|xe|wmi|intel_rapl|rapl|int340|processor_thermal|firmware_attributes)' || printf '<no matching modules loaded>\n'
else
    printf 'lsmod: <not found>\n'
fi

subsection "DKMS Status"
if command -v dkms >/dev/null 2>&1; then
    dkms_out="$(dkms status 2>&1 || true)"
    printf '%s\n' "${dkms_out:-<empty>}"
else
    printf 'dkms: <not installed>\n'
fi

subsection "modinfo legion_laptop"
if command -v modinfo >/dev/null 2>&1; then
    if modinfo legion_laptop >/dev/null 2>&1; then
        modinfo legion_laptop 2>/dev/null | grep -E '^(filename|version|description|srcversion|vermagic|signer|sig_key|depends):' || true
    elif modinfo legion-laptop >/dev/null 2>&1; then
        modinfo legion-laptop 2>/dev/null | grep -E '^(filename|version|description|srcversion|vermagic|signer|sig_key|depends):' || true
    else
        printf 'legion_laptop module not installed for kernel %s\n' "$(uname -r)"
    fi
else
    printf 'modinfo: <not found>\n'
fi

subsection "Secure Boot Status"
if command -v mokutil >/dev/null 2>&1; then
    mokutil --sb-state 2>&1 || true
else
    printf 'mokutil: <not installed>\n'
fi

# ----------------------------------------------------------------------------
section "4. Platform Devices (legion, PNP0C09:00, VPC2004:00) & WMI"
# ----------------------------------------------------------------------------
for dev in legion PNP0C09:00 VPC2004:00; do
    subsection "/sys/bus/platform/devices/${dev}"
    dump_sysfs_dir "/sys/bus/platform/devices/${dev}"
done

subsection "/sys/class/firmware-attributes"
if [[ -d /sys/class/firmware-attributes ]]; then
    fw_entries="$(ls -A /sys/class/firmware-attributes 2>/dev/null || true)"
    if [[ -n "$fw_entries" ]]; then
        ls -la /sys/class/firmware-attributes
    else
        printf '<empty>\n'
    fi
else
    printf '<directory absent>\n'
fi

subsection "/sys/bus/wmi/devices (Lenovo / GameZone GUIDs)"
if [[ -d /sys/bus/wmi/devices ]]; then
    ls -1 /sys/bus/wmi/devices 2>/dev/null || true
else
    printf '<directory absent>\n'
fi

# ----------------------------------------------------------------------------
section "5. Platform Profile (Kernel 7.0+ Class & Legacy ACPI)"
# ----------------------------------------------------------------------------
subsection "/sys/class/platform-profile/*"
shopt -s nullglob
pp_dirs=(/sys/class/platform-profile/*)
shopt -u nullglob
if [[ ${#pp_dirs[@]} -eq 0 ]]; then
    printf '<no entries in /sys/class/platform-profile/>\n'
else
    for pp in "${pp_dirs[@]}"; do
        printf '[%s]\n' "$(basename "$pp")"
        for attr in name choices profile; do
            read_sysfs_file "${pp}/${attr}" "  ${attr}"
        done
    done
fi

subsection "/sys/firmware/acpi/platform_profile* (legacy <= 6.x)"
shopt -s nullglob
acpi_pp=(/sys/firmware/acpi/platform_profile*)
shopt -u nullglob
if [[ ${#acpi_pp[@]} -eq 0 ]]; then
    printf '<absent — expected on Kernel 7.0+ where /sys/class/platform-profile/* is used>\n'
else
    for f in "${acpi_pp[@]}"; do
        read_sysfs_file "$f" "$(basename "$f")"
    done
fi

# ----------------------------------------------------------------------------
section "6. Hwmon Sensors, Fans, Fan Curves & Thermal Zones"
# ----------------------------------------------------------------------------
subsection "/sys/class/hwmon/hwmon*"
shopt -s nullglob
hwmon_dirs=(/sys/class/hwmon/hwmon*)
shopt -u nullglob
if [[ ${#hwmon_dirs[@]} -eq 0 ]]; then
    printf '<no hwmon devices found>\n'
else
    for hw in "${hwmon_dirs[@]}"; do
        hw_id="$(basename "$hw")"
        hw_name="$(cat "${hw}/name" 2>/dev/null || echo '<unknown>')"
        printf '\n[%s] name=%s\n' "$hw_id" "$hw_name"
        shopt -s nullglob
        for f in \
            "${hw}"/temp*_label "${hw}"/temp*_input \
            "${hw}"/fan*_label "${hw}"/fan*_input "${hw}"/fan*_target "${hw}"/fan*_max \
            "${hw}"/pwm* "${hw}"/auto_points_size "${hw}"/minifancurve \
            "${hw}"/in*_input "${hw}"/power*_input; do
            if [[ -f "$f" ]]; then
                read_sysfs_file "$f" "  $(basename "$f")"
            fi
        done
        shopt -u nullglob
    done
fi

subsection "/sys/class/thermal/thermal_zone*"
shopt -s nullglob
tz_dirs=(/sys/class/thermal/thermal_zone*)
shopt -u nullglob
for tz in "${tz_dirs[@]}"; do
    tz_id="$(basename "$tz")"
    tz_type="$(cat "${tz}/type" 2>/dev/null || echo '<unknown>')"
    tz_temp="$(cat "${tz}/temp" 2>/dev/null || echo '<unreadable>')"
    printf '%-18s type=%-24s temp=%s\n' "$tz_id" "$tz_type" "$tz_temp"
done

# ----------------------------------------------------------------------------
section "7. Power Supply (/sys/class/power_supply/*)"
# ----------------------------------------------------------------------------
shopt -s nullglob
ps_dirs=(/sys/class/power_supply/*)
shopt -u nullglob
if [[ ${#ps_dirs[@]} -eq 0 ]]; then
    printf '<no power_supply entries found>\n'
else
    for ps in "${ps_dirs[@]}"; do
        printf '\n[%s]\n' "$(basename "$ps")"
        for attr in \
            type online status capacity \
            energy_now energy_full energy_full_design \
            charge_now charge_full charge_full_design \
            power_now current_now voltage_now voltage_min_design \
            cycle_count manufacturer model_name technology \
            charge_behaviour charge_types charge_control_start_threshold charge_control_end_threshold; do
            if [[ -e "${ps}/${attr}" ]]; then
                read_sysfs_file "${ps}/${attr}" "  ${attr}"
            fi
        done
    done
fi

# ----------------------------------------------------------------------------
section "8. Intel RAPL Powercap (/sys/class/powercap/intel-rapl*)"
# ----------------------------------------------------------------------------
shopt -s nullglob
rapl_dirs=(/sys/class/powercap/intel-rapl*)
shopt -u nullglob
if [[ ${#rapl_dirs[@]} -eq 0 ]]; then
    printf '<no intel-rapl powercap zones found>\n'
else
    for rdir in "${rapl_dirs[@]}"; do
        [[ -d "$rdir" ]] || continue
        printf '\n[%s]\n' "$(basename "$rdir")"
        for attr in name enabled energy_uj max_energy_range_uj; do
            if [[ -e "${rdir}/${attr}" ]]; then
                read_sysfs_file "${rdir}/${attr}" "  ${attr}"
            fi
        done
        shopt -s nullglob
        for cf in "${rdir}"/constraint_*_name "${rdir}"/constraint_*_power_limit_uw "${rdir}"/constraint_*_max_power_uw "${rdir}"/constraint_*_time_window_us; do
            if [[ -f "$cf" ]]; then
                read_sysfs_file "$cf" "  $(basename "$cf")"
            fi
        done
        shopt -u nullglob
    done
fi

# ----------------------------------------------------------------------------
section "9. PCI GPU Devices & D3cold-Safe NVIDIA Check"
# ----------------------------------------------------------------------------
subsection "lspci -nnk (VGA / 3D / Display)"
if command -v lspci >/dev/null 2>&1; then
    lspci -nnk | awk '
        /^[0-9a-fA-F]{2}:[0-9a-fA-F]{2}\.[0-9a-fA-F]/ {
            show = ($0 ~ /VGA compatible controller|3D controller|Display controller/)
        }
        show { print }
    '
else
    printf 'lspci: <not installed>\n'
fi

subsection "PCI Display Devices Runtime Power Status"
nvidia_present=0
nvidia_active=0
nvidia_slots=()

shopt -s nullglob
for pci in /sys/bus/pci/devices/*; do
    [[ -r "${pci}/class" ]] || continue
    pci_class="$(cat "${pci}/class" 2>/dev/null || true)"
    case "$pci_class" in
        0x03*)
            slot="$(basename "$pci")"
            vendor="$(cat "${pci}/vendor" 2>/dev/null || echo '????')"
            device="$(cat "${pci}/device" 2>/dev/null || echo '????')"
            rstatus="$(cat "${pci}/power/runtime_status" 2>/dev/null || echo '<unknown>')"
            pstate="$(cat "${pci}/power_state" 2>/dev/null || echo '<unknown>')"
            pctrl="$(cat "${pci}/power/control" 2>/dev/null || echo '<unknown>')"
            drv="$(basename "$(readlink -f "${pci}/driver" 2>/dev/null || echo none)")"
            printf 'PCI %s  vendor=%s device=%s class=%s driver=%s runtime_status=%s power_state=%s control=%s\n' \
                "$slot" "$vendor" "$device" "$pci_class" "$drv" "$rstatus" "$pstate" "$pctrl"
            if [[ "$vendor" == "0x10de" ]]; then
                nvidia_present=1
                nvidia_slots+=("${slot}:${rstatus}")
                if [[ "$rstatus" == "active" ]]; then
                    nvidia_active=1
                fi
            fi
            ;;
    esac
done
shopt -u nullglob

subsection "nvidia-smi Power Query (D3cold-Safe Guard)"
if [[ "$nvidia_present" -eq 0 ]]; then
    printf 'No NVIDIA PCI GPU detected (likely disabled in Hybrid-iGPU-Only BIOS/EC mode). Skipping nvidia-smi.\n'
elif [[ "$nvidia_active" -eq 0 ]]; then
    printf 'D3cold SAFETY GUARD: NVIDIA dGPU is NOT active (%s). Skipping nvidia-smi to avoid waking dGPU from D3cold/suspended sleep.\n' "${nvidia_slots[*]}"
elif ! command -v nvidia-smi >/dev/null 2>&1; then
    printf 'NVIDIA dGPU is active (%s), but nvidia-smi is not installed.\n' "${nvidia_slots[*]}"
else
    printf 'NVIDIA dGPU runtime_status == active (%s); running read-only nvidia-smi -q -d POWER:\n' "${nvidia_slots[*]}"
    nvidia-smi -q -d POWER 2>&1 || true
fi

# ----------------------------------------------------------------------------
section "10. LEDs & Backlight (/sys/class/leds & /sys/class/backlight)"
# ----------------------------------------------------------------------------
subsection "/sys/class/leds/*"
shopt -s nullglob
led_dirs=(/sys/class/leds/*)
shopt -u nullglob
for led in "${led_dirs[@]}"; do
    lname="$(basename "$led")"
    bval="$(cat "${led}/brightness" 2>/dev/null || echo '<unreadable>')"
    bmax="$(cat "${led}/max_brightness" 2>/dev/null || echo '<unreadable>')"
    bmode="$(stat -c '%a' "${led}/brightness" 2>/dev/null || echo '???')"
    bgrp="$(stat -c '%G' "${led}/brightness" 2>/dev/null || echo '?')"
    printf '%-34s brightness=%-4s max=%-4s mode=%s group=%s\n' "$lname" "$bval" "$bmax" "$bmode" "$bgrp"
done

subsection "/sys/class/backlight/*"
shopt -s nullglob
bl_dirs=(/sys/class/backlight/*)
shopt -u nullglob
if [[ ${#bl_dirs[@]} -eq 0 ]]; then
    printf '<no backlight devices found>\n'
else
    for bl in "${bl_dirs[@]}"; do
        printf '\n[%s]\n' "$(basename "$bl")"
        for attr in type brightness actual_brightness max_brightness; do
            if [[ -e "${bl}/${attr}" ]]; then
                read_sysfs_file "${bl}/${attr}" "  ${attr}"
            fi
        done
        if [[ -e "${bl}/brightness" ]]; then
            printf '  %-46s : %s\n' "brightness owner:group" "$(stat -c '%U:%G (%a)' "${bl}/brightness" 2>/dev/null || echo '?')"
        fi
    done
fi

# ----------------------------------------------------------------------------
section "11. Display Outputs (DRM Connectors & xrandr)"
# ----------------------------------------------------------------------------
subsection "/sys/class/drm/card*-*"
shopt -s nullglob
drm_conns=(/sys/class/drm/card*-*)
shopt -u nullglob
for conn in "${drm_conns[@]}"; do
    [[ -e "${conn}/status" ]] || continue
    cname="$(basename "$conn")"
    cstatus="$(cat "${conn}/status" 2>/dev/null || echo '<unknown>')"
    cenabled="$(cat "${conn}/enabled" 2>/dev/null || echo '<unknown>')"
    printf '[%s] status=%s enabled=%s\n' "$cname" "$cstatus" "$cenabled"
    if [[ "$cstatus" == "connected" && -r "${conn}/modes" ]]; then
        printf '  modes: '
        head -n 10 "${conn}/modes" 2>/dev/null | tr '\n' ' '
        printf '\n'
    fi
done

subsection "xrandr --query"
if [[ -z "${DISPLAY:-}" ]]; then
    printf 'DISPLAY is unset; skipping xrandr --query (run inside an active X11 desktop session to capture refresh rates).\n'
elif ! command -v xrandr >/dev/null 2>&1; then
    printf 'xrandr: <not installed>\n'
else
    if ! xrandr --query 2>&1; then
        printf 'xrandr --query failed to connect to DISPLAY=%s.\n' "$DISPLAY"
    fi
fi

# ----------------------------------------------------------------------------
section "12. Audio, Display, GPU & System CLI Tools"
# ----------------------------------------------------------------------------
for tool in xrandr brightnessctl xbacklight envycontrol prime-select supergfxctl pactl wpctl upower udevadm pkexec dmidecode sensors dkms mokutil nvidia-smi; do
    if path="$(command -v "$tool" 2>/dev/null)"; then
        printf '%-18s : %s\n' "$tool" "$path"
    else
        printf '%-18s : <not installed>\n' "$tool"
    fi
done

# ----------------------------------------------------------------------------
section "13. Power, Thermal & Legion Services (Conflict Check)"
# ----------------------------------------------------------------------------
check_service() {
    local svc="$1"
    local pkg="${2:-$1}"
    local ver="<not installed>"
    local enabled="<unknown>"
    local active="<unknown>"

    if command -v dpkg-query >/dev/null 2>&1; then
        local dpkg_info=""
        dpkg_info="$(dpkg-query -W -f='${Status}\t${Version}' "$pkg" 2>/dev/null || true)"
        if [[ "$dpkg_info" == "install ok installed"$'\t'* ]]; then
            ver="${dpkg_info#*$'\t'}"
            [[ -z "$ver" ]] && ver="<installed>"
        else
            ver="<not installed>"
        fi
    fi

    if command -v systemctl >/dev/null 2>&1; then
        enabled="$(systemctl is-enabled "$svc" 2>/dev/null || true)"
        [[ -z "$enabled" ]] && enabled="<unavailable>"
        active="$(systemctl is-active "$svc" 2>/dev/null || true)"
        [[ -z "$active" ]] && active="<unavailable/no-dbus>"
    fi

    printf '%-24s pkg_ver=%-22s enabled=%-16s active=%s\n' "$svc" "$ver" "$enabled" "$active"

    if [[ "$svc" == "thermald" && "$ver" != "<not installed>" ]] && command -v dpkg >/dev/null 2>&1; then
        if dpkg --compare-versions "$ver" lt "2.5.14"; then
            printf '  [WARNING] thermald %s is < 2.5.14 (known RAPL/DPTF conflict on J2CN, e.g. 2.5.11).\n' "$ver"
        fi
    fi
}

check_service "thermald" "thermald"
check_service "power-profiles-daemon" "power-profiles-daemon"
check_service "tlp" "tlp"
check_service "legiond" "legiond"
check_service "legion-daemon" "legion-ctl"
check_service "auto-cpufreq" "auto-cpufreq"
check_service "tuned" "tuned"
check_service "nvidia-powerd" "nvidia-utils"
check_service "supergfxd" "supergfxctl"

printf '\n=== End of hardware dump ===\n'

# Restore stdout and print a concise confirmation.
exec 1>&3 3>&-
printf 'Read-only hardware dump written to: %s\n' "$OUT_FILE"
