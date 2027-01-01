use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use legion_core::{
    BatteryHardwareInfo, BiosInterfaceReport, FeatureAvailability, HardwareProfile,
    PanelHardwareInfo, StorageDriveInfo,
};

const EDID_MAGIC: [u8; 8] = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];

fn join_root(root: &Path, abs: &str) -> PathBuf {
    root.join(abs.trim_start_matches('/'))
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trimmed(path)?.parse::<u64>().ok()
}

fn read_u32(path: &Path) -> Option<u32> {
    read_trimmed(path)?.parse::<u32>().ok()
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    entries
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_cpu_list_count(spec: &str) -> u32 {
    let mut count: u32 = 0;
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = part.split_once('-') {
            if let (Ok(start), Ok(end)) = (start_s.trim().parse::<u32>(), end_s.trim().parse::<u32>())
            {
                if end >= start && end.saturating_sub(start) < 2048 {
                    count = count.saturating_add(end - start + 1);
                }
            }
        } else if part.parse::<u32>().is_ok() {
            count = count.saturating_add(1);
        }
    }
    count
}

fn read_dmi_field(root: &Path, name: &str) -> String {
    read_trimmed(&join_root(root, &format!("/sys/class/dmi/id/{name}")))
        .or_else(|| read_trimmed(&join_root(root, &format!("/sys/devices/virtual/dmi/id/{name}"))))
        .unwrap_or_default()
}

fn has_valid_edid(bytes: &[u8]) -> bool {
    bytes.len() >= 128 && bytes[..8] == EDID_MAGIC
}

fn probe_secure_boot(root: &Path, allow_external_commands: bool) -> Option<bool> {
    let efivars = join_root(root, "/sys/firmware/efi/efivars");
    for entry in sorted_entries(&efivars) {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("SecureBoot-") {
            if let Ok(bytes) = fs::read(&entry) {
                // EFI variable format: 4-byte attributes followed by 1-byte boolean value.
                if let Some(&flag) = bytes.last() {
                    if !bytes.is_empty() {
                        return Some(flag == 1);
                    }
                }
            }
        }
    }

    if allow_external_commands {
        if let Ok(out) = Command::new("mokutil").arg("--sb-state").output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
                if text.contains("secureboot enabled") {
                    return Some(true);
                }
                if text.contains("secureboot disabled") {
                    return Some(false);
                }
            }
        }
    }

    None
}

fn probe_cpuinfo(root: &Path) -> (String, u32) {
    let mut model = String::new();
    let mut logical_cores: u32 = 0;

    if let Ok(text) = fs::read_to_string(join_root(root, "/proc/cpuinfo")) {
        for line in text.lines() {
            if let Some((key, val)) = line.split_once(':') {
                let key = key.trim();
                let val = val.trim();
                if key == "processor" {
                    logical_cores = logical_cores.saturating_add(1);
                } else if model.is_empty() && key == "model name" {
                    model = val.to_string();
                }
            }
        }
    }

    if logical_cores == 0 {
        for entry in sorted_entries(&join_root(root, "/sys/devices/system/cpu")) {
            let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(rest) = name.strip_prefix("cpu") {
                if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                    logical_cores = logical_cores.saturating_add(1);
                }
            }
        }
    }

    (model, logical_cores)
}

fn probe_cpufreq_driver(root: &Path) -> Option<String> {
    let policy0 = join_root(root, "/sys/devices/system/cpu/cpufreq/policy0/scaling_driver");
    if let Some(drv) = read_trimmed(&policy0) {
        return Some(drv);
    }
    for entry in sorted_entries(&join_root(root, "/sys/devices/system/cpu/cpufreq")) {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("policy") {
            if let Some(drv) = read_trimmed(&entry.join("scaling_driver")) {
                return Some(drv);
            }
        }
    }
    read_trimmed(&join_root(
        root,
        "/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver",
    ))
}

fn probe_ram_total_mb(root: &Path) -> u32 {
    let Ok(text) = fs::read_to_string(join_root(root, "/proc/meminfo")) else {
        return 0;
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            if let Some(kb) = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok()) {
                return (kb / 1024) as u32;
            }
        }
    }
    0
}

fn probe_ram_modules(allow_external_commands: bool) -> Vec<String> {
    if !allow_external_commands {
        return Vec::new();
    }
    let Ok(out) = Command::new("dmidecode").args(["-t", "memory"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let mut modules = Vec::new();
    for block in text.split("Memory Device") {
        let mut size = None;
        let mut mem_type = None;
        let mut speed = None;
        let mut mfr = None;

        for line in block.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("Size:") {
                let v = val.trim();
                if v != "No Module Installed" && !v.is_empty() {
                    size = Some(v.to_string());
                }
            } else if let Some(val) = trimmed.strip_prefix("Type:") {
                let v = val.trim();
                if v != "Unknown" && !v.is_empty() {
                    mem_type = Some(v.to_string());
                }
            } else if let Some(val) = trimmed.strip_prefix("Configured Memory Speed:") {
                let v = val.trim();
                if v != "Unknown" && !v.is_empty() {
                    speed = Some(v.to_string());
                }
            } else if speed.is_none() {
                if let Some(val) = trimmed.strip_prefix("Speed:") {
                    let v = val.trim();
                    if v != "Unknown" && !v.is_empty() {
                        speed = Some(v.to_string());
                    }
                }
            }
            if let Some(val) = trimmed.strip_prefix("Manufacturer:") {
                let v = val.trim();
                if v != "Unknown" && v != "NO DIMM" && !v.is_empty() {
                    mfr = Some(v.to_string());
                }
            }
        }

        if let Some(sz) = size {
            let mut parts = vec![sz];
            if let Some(t) = mem_type {
                parts.push(t);
            }
            if let Some(sp) = speed {
                parts.push(sp);
            }
            if let Some(m) = mfr {
                parts.push(m);
            }
            modules.push(parts.join(" "));
        }
    }
    modules
}

fn dir_has_hwmon_temp(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    sorted_entries(dir)
        .into_iter()
        .any(|h| h.join("temp1_input").exists())
}

fn probe_storage_drives(root: &Path) -> Vec<StorageDriveInfo> {
    let mut drives = Vec::new();
    let hwmon_names: Vec<(String, bool)> = sorted_entries(&join_root(root, "/sys/class/hwmon"))
        .into_iter()
        .filter_map(|h| {
            let name = read_trimmed(&h.join("name"))?;
            let has_temp = h.join("temp1_input").exists();
            Some((name, has_temp))
        })
        .collect();
    let has_nvme_hwmon_global = hwmon_names.iter().any(|(n, t)| n == "nvme" && *t);
    let has_drivetemp_global = hwmon_names.iter().any(|(n, t)| n == "drivetemp" && *t);

    for entry in sorted_entries(&join_root(root, "/sys/block")) {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("nvme") && !name.starts_with("sd") {
            continue;
        }
        let dev_dir = entry.join("device");
        let model = read_trimmed(&dev_dir.join("model")).unwrap_or_else(|| name.to_string());
        let transport = if name.starts_with("nvme") {
            "nvme".to_string()
        } else {
            read_trimmed(&dev_dir.join("transport")).unwrap_or_else(|| {
                fs::read_link(&entry)
                    .ok()
                    .map(|p| {
                        let s = p.to_string_lossy().to_ascii_lowercase();
                        if s.contains("usb") {
                            "usb".to_string()
                        } else {
                            "sata".to_string()
                        }
                    })
                    .unwrap_or_else(|| "sata".to_string())
            })
        };
        let sectors = read_u64(&entry.join("size")).unwrap_or(0);
        let size_gb = ((sectors as u128 * 512) / 1_000_000_000) as u64;

        let local_hwmon = dir_has_hwmon_temp(&dev_dir.join("hwmon"))
            || dir_has_hwmon_temp(&entry.join("hwmon"))
            || dev_dir.join("temp1_input").exists();
        let has_temp_sensor = local_hwmon
            || (name.starts_with("nvme") && has_nvme_hwmon_global)
            || (name.starts_with("sd") && has_drivetemp_global);

        drives.push(StorageDriveInfo {
            name: name.to_string(),
            model,
            transport,
            size_gb,
            has_temp_sensor,
        });
    }

    drives
}

fn probe_battery_info(root: &Path) -> Option<BatteryHardwareInfo> {
    let mut ac_online = None;
    let mut battery_dir = None;

    for entry in sorted_entries(&join_root(root, "/sys/class/power_supply")) {
        let Some(kind) = read_trimmed(&entry.join("type")) else {
            continue;
        };
        match kind.as_str() {
            "Mains" if ac_online.is_none() => {
                ac_online = read_u32(&entry.join("online")).map(|v| v != 0);
            }
            "Battery" if battery_dir.is_none() => {
                battery_dir = Some(entry);
            }
            _ => {}
        }
    }

    let bat = battery_dir?;
    let voltage_uv = read_u64(&bat.join("voltage_now"));
    let design_uwh = read_u64(&bat.join("energy_full_design")).or_else(|| {
        let charge_uah = read_u64(&bat.join("charge_full_design"))?;
        let v_uv = voltage_uv?;
        Some((charge_uah as u128 * v_uv as u128 / 1_000_000) as u64)
    });
    let full_uwh = read_u64(&bat.join("energy_full")).or_else(|| {
        let charge_uah = read_u64(&bat.join("charge_full"))?;
        let v_uv = voltage_uv?;
        Some((charge_uah as u128 * v_uv as u128 / 1_000_000) as u64)
    });

    let design_wh = design_uwh.map(|u| ((u as f64 / 1_000_000.0) * 100.0).round() as f32 / 100.0);
    let full_wh = full_uwh.map(|u| ((u as f64 / 1_000_000.0) * 100.0).round() as f32 / 100.0);
    let health_percent = match (full_wh, design_wh) {
        (Some(full), Some(design)) if design > 0.0 => {
            Some((((full / design) * 100.0).clamp(0.0, 120.0) * 10.0).round() / 10.0)
        }
        _ => None,
    };

    let charge_types = read_trimmed(&bat.join("charge_types"))
        .map(|s| {
            s.split_whitespace()
                .map(|tok| tok.trim_matches(|c| c == '[' || c == ']').to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();

    Some(BatteryHardwareInfo {
        manufacturer: read_trimmed(&bat.join("manufacturer")),
        model_name: read_trimmed(&bat.join("model_name")),
        technology: read_trimmed(&bat.join("technology")),
        design_wh,
        full_wh,
        health_percent,
        cycle_count: read_u32(&bat.join("cycle_count")),
        charge_types,
        ac_adapter_online: ac_online,
    })
}

fn is_pci_suspended(dir: &Path) -> bool {
    read_trimmed(&dir.join("power/runtime_status")).as_deref() == Some("suspended")
}

fn lookup_pci_ids_name(root: &Path, vendor_hex: &str, device_hex: &str) -> Option<String> {
    let vendor = vendor_hex
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_lowercase();
    let device = device_hex
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_ascii_lowercase();
    if vendor.is_empty() || device.is_empty() {
        return None;
    }

    let candidates = [
        join_root(root, "/usr/share/misc/pci.ids"),
        join_root(root, "/usr/share/hwdata/pci.ids"),
    ];
    let text = candidates
        .iter()
        .find_map(|path| fs::read_to_string(path).ok())?;

    let mut in_vendor = false;
    let mut vendor_name = String::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with("C ") || line.starts_with("C\t") {
            break;
        }
        if !line.starts_with(char::is_whitespace) {
            if in_vendor {
                return None;
            }
            let Some((vid, rest)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            if vid.eq_ignore_ascii_case(&vendor) {
                in_vendor = true;
                vendor_name = rest.trim().to_string();
            }
            continue;
        }
        if in_vendor && line.starts_with('\t') && !line.starts_with("\t\t") {
            let trimmed = &line[1..];
            let Some((did, rest)) = trimmed.split_once(char::is_whitespace) else {
                continue;
            };
            if did.eq_ignore_ascii_case(&device) {
                let dev_name = rest.trim();
                if vendor_name.is_empty() {
                    return Some(dev_name.to_string()).filter(|s| !s.is_empty());
                }
                return Some(format!("{vendor_name} {dev_name}"));
            }
        }
    }
    None
}

fn lspci_device_name(slot: &str, allow_external_commands: bool) -> Option<String> {
    if !allow_external_commands {
        return None;
    }
    let out = Command::new("lspci").args(["-s", slot]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .to_string();
    let (_, desc) = line.split_once(": ")?;
    Some(desc.trim().to_string()).filter(|s| !s.is_empty())
}

fn detect_pci_parent_slot(pci_dir: &Path) -> Option<String> {
    let real = fs::canonicalize(pci_dir).ok()?;
    let parent = real.parent()?;
    if parent.join("vendor").exists() {
        return parent
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string);
    }
    None
}

struct GpuProbeResult {
    igpu_model: Option<String>,
    dgpu_model: Option<String>,
    dgpu_pci_slot: Option<String>,
    dgpu_root_port: Option<String>,
    nvidia_driver_version: Option<String>,
    dgpu_dir: Option<PathBuf>,
}

fn probe_gpus(root: &Path, allow_external_commands: bool) -> GpuProbeResult {
    let mut igpu_model = None;
    let mut dgpu_model = None;
    let mut dgpu_pci_slot = None;
    let mut dgpu_root_port = None;
    let mut dgpu_dir = None;

    for dir in sorted_entries(&join_root(root, "/sys/bus/pci/devices")) {
        let vendor = read_trimmed(&dir.join("vendor")).map(|v| v.to_ascii_lowercase());
        let class = read_trimmed(&dir.join("class")).map(|c| c.to_ascii_lowercase());
        let slot = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();

        if igpu_model.is_none()
            && vendor.as_deref() == Some("0x8086")
            && class.as_deref().is_some_and(|c| c.starts_with("0x0300"))
        {
            let dev_id = read_trimmed(&dir.join("device")).unwrap_or_default();
            igpu_model = lookup_pci_ids_name(root, "0x8086", &dev_id)
                .or_else(|| {
                    if !is_pci_suspended(&dir) {
                        lspci_device_name(&slot, allow_external_commands)
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    if dev_id.is_empty() {
                        Some("Intel Integrated GPU".to_string())
                    } else {
                        Some(format!("Intel Integrated GPU ({dev_id})"))
                    }
                });
        }

        if dgpu_dir.is_none()
            && vendor.as_deref() == Some("0x10de")
            && class
                .as_deref()
                .is_some_and(|c| c.starts_with("0x0300") || c.starts_with("0x0302"))
        {
            let dev_id = read_trimmed(&dir.join("device")).unwrap_or_default();
            // Never call `lspci` on NVIDIA dGPUs: reading PCI config space wakes D3cold.
            dgpu_model = lookup_pci_ids_name(root, "0x10de", &dev_id).or_else(|| {
                if dev_id.is_empty() {
                    Some("NVIDIA Discrete GPU".to_string())
                } else {
                    Some(format!("NVIDIA Discrete GPU ({dev_id})"))
                }
            });
            dgpu_pci_slot = (!slot.is_empty()).then_some(slot);
            dgpu_root_port = detect_pci_parent_slot(&dir);
            dgpu_dir = Some(dir);
        }
    }

    let nvidia_driver_version = read_trimmed(&join_root(root, "/sys/module/nvidia/version"));
    GpuProbeResult {
        igpu_model,
        dgpu_model,
        dgpu_pci_slot,
        dgpu_root_port,
        nvidia_driver_version,
        dgpu_dir,
    }
}

fn probe_drm_and_backlight(root: &Path) -> (Option<PanelHardwareInfo>, Vec<String>, Option<String>) {
    let backlight_driver = sorted_entries(&join_root(root, "/sys/class/backlight"))
        .into_iter()
        .find_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string));

    let mut internal_panel = None;
    let mut thunderbolt_outputs = Vec::new();

    for entry in sorted_entries(&join_root(root, "/sys/class/drm")) {
        let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("card") {
            continue;
        }
        let Some((_, connector)) = name.split_once('-') else {
            continue;
        };

        if internal_panel.is_none() && connector.starts_with("eDP-") {
            let connected = read_trimmed(&entry.join("status"))
                .is_some_and(|s| s.eq_ignore_ascii_case("connected"));
            let edid_data = fs::read(entry.join("edid")).unwrap_or_default();
            let edid_valid = has_valid_edid(&edid_data);
            internal_panel = Some(PanelHardwareInfo {
                connector: connector.to_string(),
                connected,
                edid_bytes: edid_data.len() as u32,
                edid_valid,
                backlight_driver: backlight_driver.clone(),
            });
        } else if connector.starts_with("DP-") {
            let conn_str = connector.to_string();
            if !thunderbolt_outputs.contains(&conn_str) {
                thunderbolt_outputs.push(conn_str);
            }
        }
    }

    (internal_panel, thunderbolt_outputs, backlight_driver)
}

fn has_legion_platform_marker(dir: &Path) -> bool {
    [
        "powermode",
        "fancurve_speed_unit",
        "battery_conservation",
        "rapidcharge",
        "overdrive",
        "gsync",
    ]
    .iter()
    .any(|attr| dir.join(attr).exists())
}

fn discover_legion_platform(root: &Path) -> Option<PathBuf> {
    let primary = join_root(root, "/sys/bus/platform/devices/legion");
    if primary.is_dir() {
        return Some(primary);
    }
    let fallback = join_root(root, "/sys/bus/platform/devices/PNP0C09:00");
    if fallback.is_dir() && has_legion_platform_marker(&fallback) {
        return Some(fallback);
    }
    None
}

fn discover_ideapad_platform(root: &Path) -> Option<PathBuf> {
    sorted_entries(&join_root(root, "/sys/bus/platform/devices"))
        .into_iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|s| s.starts_with("VPC2004:"))
        })
}

fn discover_legion_hwmon(root: &Path) -> Option<PathBuf> {
    sorted_entries(&join_root(root, "/sys/class/hwmon"))
        .into_iter()
        .find(|dir| read_trimmed(&dir.join("name")).as_deref() == Some("legion_hwmon"))
}

fn has_wifi_interface(root: &Path) -> bool {
    sorted_entries(&join_root(root, "/sys/class/net"))
        .into_iter()
        .any(|dir| dir.join("wireless").is_dir())
}

fn has_usb_devices(root: &Path) -> bool {
    sorted_entries(&join_root(root, "/sys/bus/usb/devices"))
        .into_iter()
        .any(|dir| {
            dir.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| !n.contains(':'))
                && dir.join("power/control").exists()
        })
}

fn has_scsi_lpm(root: &Path) -> bool {
    sorted_entries(&join_root(root, "/sys/class/scsi_host"))
        .into_iter()
        .any(|dir| dir.join("link_power_management_policy").exists())
}

fn has_platform_profile_gamezone(root: &Path) -> (bool, bool, Vec<String>) {
    let mut has_any = false;
    let mut has_gamezone = false;
    let mut choices = Vec::new();

    for dir in sorted_entries(&join_root(root, "/sys/class/platform-profile")) {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with("platform-profile-") || !dir.join("profile").exists() {
            continue;
        }
        has_any = true;
        let drv = read_trimmed(&dir.join("name")).unwrap_or_default();
        if drv == "lenovo-wmi-gamezone" || drv == "legion" {
            has_gamezone = true;
        }
        if choices.is_empty() {
            if let Some(c) = read_trimmed(&dir.join("choices")) {
                choices = c.split_whitespace().map(str::to_string).collect();
            }
        }
    }

    if !has_any {
        let acpi_pp = join_root(root, "/sys/firmware/acpi/platform_profile");
        if acpi_pp.exists() {
            has_any = true;
            if let Some(c) =
                read_trimmed(&join_root(root, "/sys/firmware/acpi/platform_profile_choices"))
            {
                choices = c.split_whitespace().map(str::to_string).collect();
            }
        }
    }

    (has_any, has_gamezone, choices)
}

/// Probes the full hardware compatibility profile under `root`.
pub fn probe_hardware_from_root(
    root: &Path,
    probe_source: &str,
    allow_external_commands: bool,
) -> HardwareProfile {
    let sys_vendor = read_dmi_field(root, "sys_vendor");
    let model_family = read_dmi_field(root, "product_family");
    let product_name = read_dmi_field(root, "product_name");
    let board_name = read_dmi_field(root, "board_name");
    let bios_version = read_dmi_field(root, "bios_version");
    let bios_date = read_dmi_field(root, "bios_date");

    let kernel_version = read_trimmed(&join_root(root, "/proc/sys/kernel/osrelease"))
        .or_else(|| {
            if allow_external_commands {
                Command::new("uname")
                    .arg("-r")
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .filter(|s| !s.is_empty())
            } else {
                None
            }
        })
        .unwrap_or_default();

    let secure_boot_enabled = probe_secure_boot(root, allow_external_commands);
    let (cpu_model, cpu_logical_cores) = probe_cpuinfo(root);
    let cpu_pcores = read_trimmed(&join_root(root, "/sys/devices/cpu_core/cpus"))
        .map(|s| parse_cpu_list_count(&s))
        .unwrap_or(0);
    let cpu_ecores = read_trimmed(&join_root(root, "/sys/devices/cpu_atom/cpus"))
        .map(|s| parse_cpu_list_count(&s))
        .unwrap_or(0);
    let cpufreq_driver = probe_cpufreq_driver(root);
    let ram_total_mb = probe_ram_total_mb(root);
    let ram_modules = probe_ram_modules(allow_external_commands);
    let storage_drives = probe_storage_drives(root);
    let battery_info = probe_battery_info(root);

    let GpuProbeResult {
        igpu_model,
        dgpu_model,
        dgpu_pci_slot,
        dgpu_root_port,
        nvidia_driver_version,
        dgpu_dir,
    } = probe_gpus(root, allow_external_commands);
    let (internal_panel, thunderbolt_outputs, backlight_driver) = probe_drm_and_backlight(root);

    let edid_antiflicker_guarded = fs::read(join_root(root, "/lib/firmware/edid/legion-edp.bin"))
        .ok()
        .is_some_and(|b| has_valid_edid(&b));

    let legion_platform = discover_legion_platform(root);
    let ideapad_platform = discover_ideapad_platform(root);
    let legion_hwmon = discover_legion_hwmon(root);
    let (has_acpi_pp, has_pp_gamezone, pp_choices) = has_platform_profile_gamezone(root);

    let lp_has = |attr: &str| {
        legion_platform
            .as_ref()
            .is_some_and(|p| p.join(attr).exists())
    };
    let ip_has = |attr: &str| {
        ideapad_platform
            .as_ref()
            .is_some_and(|p| p.join(attr).exists())
    };
    let hw_has = |attr: &str| {
        legion_hwmon
            .as_ref()
            .is_some_and(|p| p.join(attr).exists())
    };

    let has_rapl_msr = join_root(
        root,
        "/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw",
    )
    .exists();
    let has_rapl_mmio = join_root(
        root,
        "/sys/class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw",
    )
    .exists();
    let intel_rapl_powercap = has_rapl_msr || has_rapl_mmio;

    let cpu_pstate_epp = join_root(
        root,
        "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference",
    )
    .exists()
        || join_root(
            root,
            "/sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference",
        )
        .exists();

    let acpi_dgpu_power_rail = dgpu_dir
        .as_ref()
        .is_some_and(|d| d.join("power/control").exists() || d.join("firmware_node/power_state").exists())
        || join_root(root, "/sys/bus/acpi/devices/LNXPOWER:00").exists();

    let bios_interfaces = BiosInterfaceReport {
        legion_wmi_gamezone: join_root(root, "/sys/module/lenovo_wmi_gamezone").is_dir()
            || has_pp_gamezone,
        legion_wmi_cpu_power: lp_has("cpu_longterm_powerlimit")
            || join_root(root, "/sys/module/lenovo_wmi_other").is_dir(),
        legion_wmi_gpu_power: lp_has("gpu_ctgp_powerlimit")
            || join_root(root, "/sys/module/lenovo_wmi_other").is_dir(),
        legion_wmi_fan_method: (hw_has("auto_points_size") && hw_has("pwm1_auto_point1_pwm"))
            || lp_has("fancurve_speed_unit"),
        legion_ec_hwmon: legion_hwmon.is_some(),
        ideapad_acpi_vpc: ideapad_platform.is_some(),
        acpi_platform_profile: has_acpi_pp,
        intel_rapl_powercap,
        cpu_pstate_epp,
        acpi_dgpu_power_rail,
    };

    let has_kbd_backlight = {
        let leds = join_root(root, "/sys/class/leds");
        leds.join("platform::kbd_backlight/brightness").exists()
            || sorted_entries(&leds).into_iter().any(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains("kbd_backlight"))
                    && p.join("brightness").exists()
            })
    };
    let has_ylogo = join_root(root, "/sys/class/leds/platform::ylogo/brightness").exists();
    let has_turbo = join_root(root, "/sys/devices/system/cpu/intel_pstate/no_turbo").exists()
        || join_root(root, "/sys/devices/system/cpu/cpufreq/boost").exists();
    let has_aspm = join_root(root, "/sys/module/pcie_aspm/parameters/policy").exists();
    let has_snd_ps = join_root(root, "/sys/module/snd_hda_intel/parameters/power_save").exists();
    let has_pcore_max = cpu_pcores > 0
        && join_root(root, "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq").exists();
    let has_wifi = has_wifi_interface(root);
    let has_usb_as = has_usb_devices(root);
    let has_storage_lpm = has_scsi_lpm(root)
        || storage_drives
            .iter()
            .any(|d| d.transport.eq_ignore_ascii_case("nvme"));

    let mut features = BTreeMap::new();
    let insert_feat = |map: &mut BTreeMap<String, FeatureAvailability>,
                       key: &str,
                       ok: bool,
                       reason: &str| {
        map.insert(
            key.to_string(),
            if ok {
                FeatureAvailability::available()
            } else {
                FeatureAvailability::unavailable(reason)
            },
        );
    };

    insert_feat(
        &mut features,
        "custom_mode",
        lp_has("powermode") || pp_choices.iter().any(|c| c == "custom"),
        "Requires Legion WMI/EC custom power mode support",
    );
    insert_feat(
        &mut features,
        "performance_mode",
        has_acpi_pp || lp_has("powermode"),
        "Requires ACPI platform_profile or Legion EC power mode interface",
    );
    insert_feat(
        &mut features,
        "soft_limits_cpu",
        intel_rapl_powercap,
        "Requires Intel RAPL powercap sysfs interface",
    );
    insert_feat(
        &mut features,
        "soft_limits_gpu",
        dgpu_dir.is_some() || lp_has("gpu_ctgp_powerlimit"),
        "Requires NVIDIA dGPU or Legion gpu_ctgp_powerlimit interface",
    );
    insert_feat(
        &mut features,
        "fan_curve",
        hw_has("auto_points_size") && hw_has("pwm1_auto_point1_pwm"),
        "Requires legion_laptop hwmon fan curve interface",
    );
    insert_feat(
        &mut features,
        "mini_fan_curve",
        hw_has("minifancurve"),
        "Requires legion_laptop minifancurve sysfs node",
    );
    insert_feat(
        &mut features,
        "conservation",
        lp_has("battery_conservation") || ip_has("conservation_mode"),
        "Requires ideapad_acpi or legion_laptop conservation mode",
    );
    insert_feat(
        &mut features,
        "rapid_charge",
        lp_has("rapidcharge"),
        "Requires legion_laptop rapidcharge sysfs node",
    );
    insert_feat(
        &mut features,
        "fn_lock",
        ip_has("fn_lock") || lp_has("fn_lock"),
        "Requires ideapad_acpi fn_lock interface",
    );
    insert_feat(
        &mut features,
        "usb_always_on",
        ip_has("usb_charging"),
        "Requires ideapad_acpi usb_charging interface",
    );
    insert_feat(
        &mut features,
        "keyboard_backlight",
        has_kbd_backlight,
        "No keyboard backlight LED class detected",
    );
    insert_feat(
        &mut features,
        "overdrive",
        lp_has("overdrive"),
        "Requires legion_laptop overdrive sysfs node",
    );
    insert_feat(
        &mut features,
        "fan_full_speed",
        lp_has("fan_fullspeed") || lp_has("fan_maxspeed"),
        "Requires legion_laptop fan_fullspeed sysfs node",
    );
    insert_feat(
        &mut features,
        "win_key_lock",
        lp_has("winkey"),
        "Requires legion_laptop winkey sysfs node",
    );
    insert_feat(
        &mut features,
        "touchpad_lock",
        lp_has("touchpad"),
        "Requires legion_laptop touchpad sysfs node",
    );
    insert_feat(
        &mut features,
        "camera_power",
        ip_has("camera_power"),
        "Requires ideapad_acpi camera_power interface",
    );
    insert_feat(
        &mut features,
        "lid_logo_light",
        has_ylogo,
        "Requires platform::ylogo LED sysfs node",
    );
    insert_feat(
        &mut features,
        "gpu_mode_bios_mux",
        lp_has("gsync") || lp_has("igpumode"),
        "Requires BIOS MUX sysfs node (gsync/igpumode)",
    );
    insert_feat(
        &mut features,
        "runtime_gpu_switch",
        dgpu_dir.is_some() && nvidia_driver_version.is_some(),
        "Requires NVIDIA driver bound to RTX GPU",
    );
    insert_feat(
        &mut features,
        "per_app_gpu_offload",
        dgpu_dir.is_some() && nvidia_driver_version.is_some(),
        "Requires NVIDIA driver bound to RTX GPU",
    );
    let any_opt_knob =
        has_turbo || cpu_pstate_epp || has_aspm || has_snd_ps || has_usb_as || has_storage_lpm;
    insert_feat(
        &mut features,
        "power_optimizer",
        any_opt_knob,
        "No Linux runtime power tuning sysfs interfaces detected",
    );
    insert_feat(
        &mut features,
        "cpu_turbo",
        has_turbo,
        "Requires intel_pstate/no_turbo or cpufreq/boost",
    );
    insert_feat(
        &mut features,
        "cpu_epp",
        cpu_pstate_epp,
        "Requires cpufreq energy_performance_preference",
    );
    insert_feat(
        &mut features,
        "pcore_max_freq",
        has_pcore_max,
        "Requires hybrid Intel P-core topology and scaling_max_freq",
    );
    insert_feat(
        &mut features,
        "wifi_power_save",
        has_wifi,
        "No wireless network interface detected",
    );
    insert_feat(
        &mut features,
        "sound_power_save",
        has_snd_ps,
        "Requires snd_hda_intel power_save parameter",
    );
    insert_feat(
        &mut features,
        "pcie_aspm",
        has_aspm,
        "Requires pcie_aspm policy sysfs parameter",
    );
    insert_feat(
        &mut features,
        "usb_autosuspend",
        has_usb_as,
        "No USB runtime PM control nodes detected",
    );
    insert_feat(
        &mut features,
        "sata_nvme_power_save",
        has_storage_lpm,
        "No SATA/NVMe link power management interface detected",
    );
    insert_feat(
        &mut features,
        "display_brightness",
        backlight_driver.is_some(),
        "No /sys/class/backlight driver detected",
    );

    HardwareProfile {
        probed_at_ms: current_timestamp_ms(),
        probe_source: probe_source.to_string(),
        sys_vendor,
        model_family,
        product_name,
        board_name,
        bios_version,
        bios_date,
        kernel_version,
        secure_boot_enabled,
        cpu_model,
        cpu_logical_cores,
        cpu_pcores,
        cpu_ecores,
        cpufreq_driver,
        ram_total_mb,
        ram_modules,
        storage_drives,
        battery_info,
        igpu_model,
        dgpu_model,
        dgpu_pci_slot,
        dgpu_root_port,
        nvidia_driver_version,
        internal_panel,
        thunderbolt_outputs,
        edid_antiflicker_guarded,
        bios_interfaces,
        features,
    }
}

/// Saves a [`HardwareProfile`] as pretty JSON, creating parent directories as needed.
pub fn save_hardware_profile(path: &Path, profile: &HardwareProfile) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let body = serde_json::to_string_pretty(profile)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    fs::write(path, body)
}

/// Loads a cached [`HardwareProfile`] from `path` if valid, otherwise probes from `root`
/// and attempts to persist the result to `path`.
pub fn load_or_probe_hardware_profile(
    path: &Path,
    root: &Path,
    allow_external_commands: bool,
) -> HardwareProfile {
    if let Ok(raw) = fs::read_to_string(path) {
        if let Ok(profile) = serde_json::from_str::<HardwareProfile>(&raw) {
            return profile;
        }
    }
    let profile = probe_hardware_from_root(root, "daemon_startup", allow_external_commands);
    let _ = save_hardware_profile(path, &profile);
    profile
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "legion_hwprobe_{name}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = join_root(root, rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn write_bytes(root: &Path, rel: &str, content: &[u8]) {
        let path = join_root(root, rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    #[test]
    fn probes_full_legion_hardware_profile_and_all_feature_keys() {
        let root = temp_root("full");
        write_file(&root, "/sys/class/dmi/id/sys_vendor", "LENOVO\n");
        write_file(&root, "/sys/class/dmi/id/product_family", "Legion Y9000P IAH7H\n");
        write_file(&root, "/sys/class/dmi/id/product_name", "82RF\n");
        write_file(&root, "/sys/class/dmi/id/board_name", "LNVNB161216\n");
        write_file(&root, "/sys/class/dmi/id/bios_version", "J2CN61WW\n");
        write_file(&root, "/sys/class/dmi/id/bios_date", "01/01/2026\n");
        write_file(&root, "/proc/sys/kernel/osrelease", "7.0.0-48-generic\n");
        write_bytes(
            &root,
            "/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c",
            &[0x06, 0x00, 0x00, 0x00, 0x00],
        );
        write_file(
            &root,
            "/proc/cpuinfo",
            "processor\t: 0\nmodel name\t: 12th Gen Intel(R) Core(TM) i7-12700H\n\nprocessor\t: 1\nmodel name\t: 12th Gen Intel(R) Core(TM) i7-12700H\n",
        );
        write_file(&root, "/sys/devices/cpu_core/cpus", "0-11\n");
        write_file(&root, "/sys/devices/cpu_atom/cpus", "12-19\n");
        write_file(
            &root,
            "/sys/devices/system/cpu/cpufreq/policy0/scaling_driver",
            "intel_pstate\n",
        );
        write_file(&root, "/proc/meminfo", "MemTotal:       16384000 kB\n");
        write_file(&root, "/sys/block/nvme0n1/device/model", "SAMSUNG MZVL21T0\n");
        write_file(&root, "/sys/block/nvme0n1/size", "2000000000\n");
        write_file(&root, "/sys/class/hwmon/hwmon2/name", "nvme\n");
        write_file(&root, "/sys/class/hwmon/hwmon2/temp1_input", "39000\n");
        write_file(&root, "/sys/class/power_supply/ADP0/type", "Mains\n");
        write_file(&root, "/sys/class/power_supply/ADP0/online", "1\n");
        write_file(&root, "/sys/class/power_supply/BAT0/type", "Battery\n");
        write_file(&root, "/sys/class/power_supply/BAT0/manufacturer", "Sunwoda\n");
        write_file(&root, "/sys/class/power_supply/BAT0/energy_full_design", "80000000\n");
        write_file(&root, "/sys/class/power_supply/BAT0/energy_full", "72000000\n");
        write_file(&root, "/sys/class/power_supply/BAT0/cycle_count", "210\n");
        write_file(&root, "/sys/class/power_supply/BAT0/charge_types", "[Standard] Fast\n");
        // iGPU
        write_file(&root, "/sys/bus/pci/devices/0000:00:02.0/vendor", "0x8086\n");
        write_file(&root, "/sys/bus/pci/devices/0000:00:02.0/class", "0x030000\n");
        write_file(&root, "/sys/bus/pci/devices/0000:00:02.0/device", "0x46a6\n");
        // Root port + dGPU
        let real_dgpu = join_root(&root, "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0");
        fs::create_dir_all(&real_dgpu).unwrap();
        write_file(
            &root,
            "/sys/devices/pci0000:00/0000:00:01.0/vendor",
            "0x8086\n",
        );
        write_file(
            &root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/vendor",
            "0x10de\n",
        );
        write_file(
            &root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/class",
            "0x030000\n",
        );
        write_file(
            &root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/power/control",
            "auto\n",
        );
        let pci_links = join_root(&root, "/sys/bus/pci/devices");
        fs::create_dir_all(&pci_links).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real_dgpu, pci_links.join("0000:01:00.0")).unwrap();
        write_file(&root, "/sys/module/nvidia/version", "570.124.04\n");
        // EDID & panel
        let mut edid = vec![0u8; 128];
        edid[..8].copy_from_slice(&EDID_MAGIC);
        write_file(&root, "/sys/class/drm/card1-eDP-1/status", "connected\n");
        write_bytes(&root, "/sys/class/drm/card1-eDP-1/edid", &edid);
        write_file(&root, "/sys/class/drm/card1-DP-1/status", "disconnected\n");
        write_file(&root, "/sys/class/drm/card1-DP-2/status", "connected\n");
        write_bytes(&root, "/lib/firmware/edid/legion-edp.bin", &edid);
        write_file(&root, "/sys/class/backlight/intel_backlight/brightness", "500\n");
        // BIOS / EC interfaces
        write_file(&root, "/sys/class/platform-profile/platform-profile-0/name", "lenovo-wmi-gamezone\n");
        write_file(&root, "/sys/class/platform-profile/platform-profile-0/profile", "balanced\n");
        write_file(&root, "/sys/class/platform-profile/platform-profile-0/choices", "low-power balanced performance custom\n");
        write_file(&root, "/sys/bus/platform/devices/legion/powermode", "2\n");
        write_file(&root, "/sys/bus/platform/devices/legion/rapidcharge", "0\n");
        write_file(&root, "/sys/bus/platform/devices/VPC2004:00/conservation_mode", "1\n");
        write_file(&root, "/sys/class/hwmon/hwmon4/name", "legion_hwmon\n");
        write_file(&root, "/sys/class/hwmon/hwmon4/auto_points_size", "10\n");
        write_file(&root, "/sys/class/hwmon/hwmon4/pwm1_auto_point1_pwm", "50\n");
        write_file(&root, "/sys/class/hwmon/hwmon4/minifancurve", "1\n");
        write_file(&root, "/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw", "45000000\n");
        write_file(&root, "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference", "balance_performance\n");
        write_file(&root, "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq", "4700000\n");
        write_file(&root, "/sys/devices/system/cpu/intel_pstate/no_turbo", "0\n");
        write_file(&root, "/sys/module/pcie_aspm/parameters/policy", "[default] powersupersave\n");
        write_file(&root, "/sys/module/snd_hda_intel/parameters/power_save", "1\n");

        let profile = probe_hardware_from_root(&root, "postinst", false);
        assert_eq!(profile.sys_vendor, "LENOVO");
        assert_eq!(profile.product_name, "82RF");
        assert_eq!(profile.bios_version, "J2CN61WW");
        assert_eq!(profile.secure_boot_enabled, Some(false));
        assert_eq!(profile.cpu_logical_cores, 2);
        assert_eq!(profile.cpu_pcores, 12);
        assert_eq!(profile.cpu_ecores, 8);
        assert_eq!(profile.cpufreq_driver.as_deref(), Some("intel_pstate"));
        assert_eq!(profile.ram_total_mb, 16000);
        assert_eq!(profile.storage_drives.len(), 1);
        assert_eq!(profile.storage_drives[0].transport, "nvme");
        assert!(profile.storage_drives[0].has_temp_sensor);
        let bat = profile.battery_info.as_ref().unwrap();
        assert_eq!(bat.health_percent, Some(90.0));
        assert_eq!(bat.ac_adapter_online, Some(true));
        assert_eq!(profile.dgpu_pci_slot.as_deref(), Some("0000:01:00.0"));
        assert_eq!(profile.dgpu_root_port.as_deref(), Some("0000:00:01.0"));
        assert_eq!(profile.nvidia_driver_version.as_deref(), Some("570.124.04"));
        assert!(profile.edid_antiflicker_guarded);
        assert_eq!(profile.thunderbolt_outputs, vec!["DP-1", "DP-2"]);
        let panel = profile.internal_panel.as_ref().unwrap();
        assert_eq!(panel.connector, "eDP-1");
        assert!(panel.connected);
        assert!(panel.edid_valid);
        assert_eq!(panel.edid_bytes, 128);
        assert_eq!(panel.backlight_driver.as_deref(), Some("intel_backlight"));
        assert!(profile.bios_interfaces.legion_wmi_gamezone);
        assert!(profile.bios_interfaces.legion_ec_hwmon);
        assert!(profile.bios_interfaces.ideapad_acpi_vpc);
        assert!(profile.bios_interfaces.intel_rapl_powercap);
        assert!(profile.bios_interfaces.cpu_pstate_epp);
        assert!(profile.bios_interfaces.acpi_dgpu_power_rail);
        assert_eq!(profile.features.len(), 30);
        assert!(profile.features["runtime_gpu_switch"].supported);
        assert!(profile.features["per_app_gpu_offload"].supported);
        assert!(profile.features["display_brightness"].supported);
        assert!(profile.features["fan_curve"].supported);
        assert!(!profile.features["overdrive"].supported);
        assert!(profile.features["overdrive"].reason.is_some());

        let cache_path = root.join("var/lib/hardware-profile.json");
        save_hardware_profile(&cache_path, &profile).unwrap();
        let reloaded = load_or_probe_hardware_profile(&cache_path, &root, false);
        assert_eq!(reloaded.bios_version, "J2CN61WW");
        assert_eq!(reloaded.probe_source, "postinst");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn marks_runtime_gpu_switch_unsupported_without_nvidia_driver() {
        let root = temp_root("no_nv");
        write_file(&root, "/sys/bus/pci/devices/0000:01:00.0/vendor", "0x10de\n");
        write_file(&root, "/sys/bus/pci/devices/0000:01:00.0/class", "0x030000\n");

        let profile = probe_hardware_from_root(&root, "test", false);
        assert!(!profile.features["runtime_gpu_switch"].supported);
        assert_eq!(
            profile.features["runtime_gpu_switch"].reason.as_deref(),
            Some("Requires NVIDIA driver bound to RTX GPU")
        );
        assert!(!profile.edid_antiflicker_guarded);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn probe_gpus_resolves_pci_ids_without_lspci() {
        let root = temp_root("pci_ids");
        write_file(&root, "/sys/bus/pci/devices/0000:00:02.0/vendor", "0x8086\n");
        write_file(&root, "/sys/bus/pci/devices/0000:00:02.0/device", "0x4626\n");
        write_file(&root, "/sys/bus/pci/devices/0000:00:02.0/class", "0x030000\n");
        write_file(
            &root,
            "/sys/bus/pci/devices/0000:00:02.0/power/runtime_status",
            "active\n",
        );
        write_file(&root, "/sys/bus/pci/devices/0000:01:00.0/vendor", "0x10de\n");
        write_file(&root, "/sys/bus/pci/devices/0000:01:00.0/device", "0x2560\n");
        write_file(&root, "/sys/bus/pci/devices/0000:01:00.0/class", "0x030000\n");
        write_file(
            &root,
            "/sys/bus/pci/devices/0000:01:00.0/power/runtime_status",
            "suspended\n",
        );
        write_file(
            &root,
            "/usr/share/misc/pci.ids",
            "# sample pci.ids\n\
10de  NVIDIA Corporation\n\
\t2560  GA106M [GeForce RTX 3060 Mobile / Max-Q]\n\
\t\t17aa 3ae8  Legion Y9000P\n\
8086  Intel Corporation\n\
\t4626  Alder Lake-P Integrated Graphics Controller\n\
C 03  Display controller\n",
        );

        let profile = probe_hardware_from_root(&root, "test", false);
        assert_eq!(
            profile.igpu_model.as_deref(),
            Some("Intel Corporation Alder Lake-P Integrated Graphics Controller")
        );
        assert_eq!(
            profile.dgpu_model.as_deref(),
            Some("NVIDIA Corporation GA106M [GeForce RTX 3060 Mobile / Max-Q]")
        );

        let _ = fs::remove_dir_all(&root);
    }
}
