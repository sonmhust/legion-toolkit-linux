use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use legion_core::{PowerMode, PowerOptimizerConfig, PowerRoleTuning, PowerSource};

fn join_root(root: &Path, abs: &str) -> PathBuf {
    root.join(abs.trim_start_matches('/'))
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn write_sysfs(path: &Path, content: &str) -> bool {
    let target = content.trim();
    if read_trimmed(path).as_deref() == Some(target) {
        return true;
    }
    fs::write(path, content).is_ok()
}

fn parse_active_choice(raw: &str) -> Option<&str> {
    let mut tokens = raw.split_whitespace();
    let first = tokens.next()?;
    let second = tokens.next();
    for tok in std::iter::once(first).chain(second).chain(tokens) {
        if let Some(inner) = tok.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if !inner.is_empty() {
                return Some(inner);
            }
        }
    }
    if second.is_none() {
        Some(first)
    } else {
        None
    }
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    entries
}

fn parse_cpu_list(spec: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = part.split_once('-') {
            if let (Ok(start), Ok(end)) = (start_s.trim().parse::<u32>(), end_s.trim().parse::<u32>())
            {
                if start <= end && end.saturating_sub(start) < 2048 {
                    out.extend(start..=end);
                }
            }
        } else if let Ok(id) = part.parse::<u32>() {
            out.push(id);
        }
    }
    out
}

fn parse_available_choices(raw: &str) -> Vec<String> {
    raw.split_whitespace()
        .map(|tok| tok.trim_matches(|c| c == '[' || c == ']').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[derive(Debug, Clone)]
struct PcoreEntry {
    scaling_max_path: PathBuf,
    cpuinfo_max_khz: u64,
}

#[derive(Debug, Clone)]
struct EppEntry {
    path: PathBuf,
    available: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LastAppliedKey {
    source: PowerSource,
    mode: PowerMode,
    build_boost_active: bool,
    cfg: PowerOptimizerConfig,
}

/// Built-in TLP replacement managing CPU turbo/EPP/max_perf_pct/P-core cap,
/// HWP boost, PCIe ASPM, sound power save, NMI watchdog, dirty writeback,
/// SATA/NVMe LPM, Wi-Fi power save, HID-safe USB autosuspend, and PCI runtime PM.
#[derive(Debug)]
pub struct PowerOptimizerController {
    root: PathBuf,
    allow_external_commands: bool,
    pcore_entries: Vec<PcoreEntry>,
    epp_entries: Vec<EppEntry>,
    aspm_choices: Vec<String>,
    last_applied: Option<LastAppliedKey>,
}

impl PowerOptimizerController {
    pub fn new(root: PathBuf, allow_external_commands: bool) -> Self {
        let pcore_entries = read_trimmed(&join_root(&root, "/sys/devices/cpu_core/cpus"))
            .map(|spec| parse_cpu_list(&spec))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|cpu_id| {
                let scaling_max_path = join_root(
                    &root,
                    &format!("/sys/devices/system/cpu/cpu{cpu_id}/cpufreq/scaling_max_freq"),
                );
                if !scaling_max_path.exists() {
                    return None;
                }
                let cpuinfo_max_path = join_root(
                    &root,
                    &format!("/sys/devices/system/cpu/cpu{cpu_id}/cpufreq/cpuinfo_max_freq"),
                );
                // Always prefer hardware cpuinfo_max_freq so starting on battery (when
                // scaling_max_freq is already clamped) never poisons the AC restore ceiling.
                let cpuinfo_max_khz = read_trimmed(&cpuinfo_max_path)
                    .and_then(|s| s.parse::<u64>().ok())
                    .or_else(|| {
                        read_trimmed(&scaling_max_path).and_then(|s| s.parse::<u64>().ok())
                    })?;
                Some(PcoreEntry {
                    scaling_max_path,
                    cpuinfo_max_khz,
                })
            })
            .collect();

        let mut epp_entries = Vec::new();
        for cpu_dir in sorted_entries(&join_root(&root, "/sys/devices/system/cpu")) {
            let Some(name) = cpu_dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(rest) = name.strip_prefix("cpu") else {
                continue;
            };
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let epp_path = cpu_dir.join("cpufreq/energy_performance_preference");
            if !epp_path.exists() {
                continue;
            }
            let avail_path = cpu_dir.join("cpufreq/energy_performance_available_preferences");
            let available = read_trimmed(&avail_path)
                .map(|raw| parse_available_choices(&raw))
                .unwrap_or_default();
            epp_entries.push(EppEntry {
                path: epp_path,
                available,
            });
        }

        let aspm_choices = read_trimmed(&join_root(&root, "/sys/module/pcie_aspm/parameters/policy"))
            .map(|raw| parse_available_choices(&raw))
            .unwrap_or_default();

        Self {
            root,
            allow_external_commands,
            pcore_entries,
            epp_entries,
            aspm_choices,
            last_applied: None,
        }
    }

    pub fn apply(
        &mut self,
        cfg: &PowerOptimizerConfig,
        source: PowerSource,
        mode: PowerMode,
        build_boost_active: bool,
        force: bool,
    ) {
        if !cfg.enabled && !force {
            return;
        }
        let key = LastAppliedKey {
            source,
            mode,
            build_boost_active,
            cfg: cfg.clone(),
        };
        if !force && self.last_applied.as_ref() == Some(&key) {
            return;
        }

        let on_battery = source == PowerSource::Battery;
        let tuning = if on_battery { &cfg.battery } else { &cfg.ac };
        let boost_on_battery = on_battery && build_boost_active;

        self.apply_role(tuning, on_battery, mode, boost_on_battery, cfg.build_boost_battery_pct);
        self.last_applied = Some(key);
    }

    pub fn restore_ac_defaults(&mut self) {
        let defaults = PowerRoleTuning::default_ac();
        self.apply_role(&defaults, false, PowerMode::Balanced, false, 100);
        self.last_applied = None;
    }

    fn apply_role(
        &self,
        tuning: &PowerRoleTuning,
        on_battery: bool,
        mode: PowerMode,
        boost_on_battery: bool,
        build_boost_battery_pct: u8,
    ) {
        // 1. CPU Turbo (`intel_pstate/no_turbo` or `cpufreq/boost`)
        let turbo_enabled = if boost_on_battery {
            true
        } else {
            tuning.cpu_turbo_enabled
        };
        let no_turbo_path = join_root(&self.root, "/sys/devices/system/cpu/intel_pstate/no_turbo");
        if no_turbo_path.exists() {
            write_sysfs(&no_turbo_path, if turbo_enabled { "0" } else { "1" });
        } else {
            let boost_path = join_root(&self.root, "/sys/devices/system/cpu/cpufreq/boost");
            if boost_path.exists() {
                write_sysfs(&boost_path, if turbo_enabled { "1" } else { "0" });
            }
        }

        // 2. intel_pstate/max_perf_pct (honors build_boost_active on battery)
        let max_perf_pct = if boost_on_battery {
            build_boost_battery_pct.clamp(20, 100)
        } else {
            tuning.cpu_max_perf_pct.clamp(20, 100)
        };
        let max_perf_path =
            join_root(&self.root, "/sys/devices/system/cpu/intel_pstate/max_perf_pct");
        if max_perf_path.exists() {
            write_sysfs(&max_perf_path, &max_perf_pct.to_string());
        }

        // 3. HWP dynamic boost
        let hwp_path = join_root(
            &self.root,
            "/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost",
        );
        if hwp_path.exists() {
            let val = if tuning.hwp_dynamic_boost || boost_on_battery {
                "1"
            } else {
                "0"
            };
            write_sysfs(&hwp_path, val);
        }

        // 4. Per-CPU Energy Performance Preference (EPP)
        let desired_epp = if boost_on_battery {
            "balance_performance"
        } else if !on_battery && mode == PowerMode::Quiet {
            "balance_power"
        } else {
            tuning.cpu_epp.as_sysfs()
        };
        for entry in &self.epp_entries {
            let target = if entry.available.is_empty()
                || entry.available.iter().any(|c| c == desired_epp)
            {
                desired_epp
            } else if entry.available.iter().any(|c| c == "balance_power") {
                "balance_power"
            } else if let Some(first) = entry.available.first() {
                first.as_str()
            } else {
                continue;
            };
            write_sysfs(&entry.path, target);
        }

        // 5. P-core scaling_max_freq (always restore to cpuinfo_max_freq when uncapped or boosting)
        for entry in &self.pcore_entries {
            let target_khz = if boost_on_battery {
                entry.cpuinfo_max_khz
            } else if let Some(mhz) = tuning.pcore_max_freq_mhz {
                entry.cpuinfo_max_khz.min((mhz as u64).saturating_mul(1000))
            } else {
                entry.cpuinfo_max_khz
            };
            write_sysfs(&entry.scaling_max_path, &target_khz.to_string());
        }

        // 6. Sound HDA Intel power save
        let snd_ps_path = join_root(&self.root, "/sys/module/snd_hda_intel/parameters/power_save");
        if snd_ps_path.exists() {
            write_sysfs(&snd_ps_path, &tuning.sound_power_save_sec.to_string());
        }
        let snd_ctrl_path = join_root(
            &self.root,
            "/sys/module/snd_hda_intel/parameters/power_save_controller",
        );
        if snd_ctrl_path.exists() {
            write_sysfs(
                &snd_ctrl_path,
                if tuning.sound_power_save_sec > 0 {
                    "Y"
                } else {
                    "N"
                },
            );
        }

        // 7. PCIe ASPM policy
        let aspm_path = join_root(&self.root, "/sys/module/pcie_aspm/parameters/policy");
        if aspm_path.exists() {
            let desired = tuning.pcie_aspm.as_sysfs();
            let chosen = if self.aspm_choices.is_empty()
                || self.aspm_choices.iter().any(|c| c == desired)
            {
                desired
            } else if self.aspm_choices.iter().any(|c| c == "powersave") {
                "powersave"
            } else {
                "default"
            };
            let already_active = read_trimmed(&aspm_path)
                .is_some_and(|raw| parse_active_choice(&raw) == Some(chosen));
            if !already_active {
                let _ = fs::write(&aspm_path, chosen);
            }
        }

        // 8. NMI watchdog
        let nmi_path = join_root(&self.root, "/proc/sys/kernel/nmi_watchdog");
        if nmi_path.exists() {
            write_sysfs(&nmi_path, if tuning.disable_nmi_watchdog { "0" } else { "1" });
        }

        // 9. VM dirty writeback centisecs
        let dirty_path = join_root(&self.root, "/proc/sys/vm/dirty_writeback_centisecs");
        if dirty_path.exists() {
            write_sysfs(&dirty_path, &tuning.dirty_writeback_centisecs.max(100).to_string());
        }

        // 10. SATA link power management policy
        let lpm_policy = if tuning.sata_nvme_power_save {
            "med_power_with_dipm"
        } else {
            "max_performance"
        };
        for host_dir in sorted_entries(&join_root(&self.root, "/sys/class/scsi_host")) {
            let policy_path = host_dir.join("link_power_management_policy");
            if policy_path.exists() {
                write_sysfs(&policy_path, lpm_policy);
            }
        }

        // 11. Wi-Fi power save via `iw`
        if self.allow_external_commands {
            let flag = if tuning.wifi_power_save { "on" } else { "off" };
            for net_dir in sorted_entries(&join_root(&self.root, "/sys/class/net")) {
                if !net_dir.join("wireless").is_dir() {
                    continue;
                }
                if let Some(iface) = net_dir.file_name().and_then(|n| n.to_str()) {
                    let _ = Command::new("iw")
                        .args(["dev", iface, "set", "power_save", flag])
                        .status();
                }
            }
        }

        // 12. HID-safe USB autosuspend (MUST skip any USB device with child bInterfaceClass == "03")
        self.apply_usb_autosuspend(tuning.usb_autosuspend);

        // 13. PCI runtime PM (skip active Intel iGPU 0x8086 0x0300*, ALWAYS keep `auto` on 0x10de + siblings + parent root port)
        self.apply_pci_runtime_pm(tuning.pci_runtime_pm_auto);
    }

    fn apply_usb_autosuspend(&self, enable: bool) {
        let usb_dir = join_root(&self.root, "/sys/bus/usb/devices");
        let entries = sorted_entries(&usb_dir);
        let desired = if enable { "auto" } else { "on" };

        for dev_dir in &entries {
            let Some(dev_name) = dev_dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            // Skip USB interface entries (e.g. `1-2:1.0`); only tune parent device nodes.
            if dev_name.contains(':') {
                continue;
            }
            let ctrl_path = dev_dir.join("power/control");
            if !ctrl_path.exists() {
                continue;
            }

            // Inspect child interfaces both inside `dev_dir` and as siblings `<dev_name>:*` in `/sys/bus/usb/devices/`.
            let if_prefix = format!("{dev_name}:");
            let mut is_hid = false;
            for child in sorted_entries(dev_dir) {
                if child
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&if_prefix))
                    && read_trimmed(&child.join("bInterfaceClass"))
                        .is_some_and(|cls| cls.eq_ignore_ascii_case("03"))
                {
                    is_hid = true;
                    break;
                }
            }
            if !is_hid {
                for other in &entries {
                    if other
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(&if_prefix))
                        && read_trimmed(&other.join("bInterfaceClass"))
                            .is_some_and(|cls| cls.eq_ignore_ascii_case("03"))
                    {
                        is_hid = true;
                        break;
                    }
                }
            }
            if is_hid {
                continue;
            }

            write_sysfs(&ctrl_path, desired);
        }
    }

    fn apply_pci_runtime_pm(&self, auto_enabled: bool) {
        let pci_dir = join_root(&self.root, "/sys/bus/pci/devices");
        let entries = sorted_entries(&pci_dir);

        // First locate NVIDIA dGPU, sibling functions, and parent root port so we ALWAYS keep them on `auto`.
        // Also keep any PCIe bridge hosting an ACPI dGPU power rail (`LNXVIDEO:00` or `LNXPOWER:00`) on `auto`
        // even if the dGPU endpoint is currently hidden/unenumerated.
        let mut always_auto_paths: Vec<PathBuf> = Vec::new();
        for dir in &entries {
            let fw_node = dir.join("firmware_node");
            let has_dgpu_rail = fw_node.join("LNXVIDEO:00").exists()
                || fw_node.join("power_resources_D0/LNXPOWER:00").exists();
            if has_dgpu_rail {
                always_auto_paths.push(dir.clone());
            }

            let vendor = read_trimmed(&dir.join("vendor")).map(|v| v.to_ascii_lowercase());
            let class = read_trimmed(&dir.join("class")).map(|c| c.to_ascii_lowercase());
            let is_dgpu = vendor.as_deref() == Some("0x10de")
                && class
                    .as_deref()
                    .is_some_and(|c| c.starts_with("0x0300") || c.starts_with("0x0302"));
            if !is_dgpu {
                continue;
            }
            always_auto_paths.push(dir.clone());
            if let Some(slot_name) = dir.file_name().and_then(|n| n.to_str()) {
                if let Some((prefix, _)) = slot_name.rsplit_once('.') {
                    for sib in &entries {
                        if sib != dir
                            && sib
                                .file_name()
                                .and_then(|n| n.to_str())
                                .and_then(|n| n.rsplit_once('.'))
                                .is_some_and(|(p, _)| p == prefix)
                        {
                            always_auto_paths.push(sib.clone());
                        }
                    }
                }
            }
            if let Ok(real) = fs::canonicalize(dir) {
                if let Some(parent) = real.parent() {
                    if parent.join("vendor").exists() && parent.join("power/control").exists() {
                        always_auto_paths.push(parent.to_path_buf());
                    }
                }
            }
        }

        let always_auto_canonical: Vec<PathBuf> = always_auto_paths
            .iter()
            .filter_map(|p| fs::canonicalize(p).ok())
            .collect();

        for path in &always_auto_paths {
            let ctrl = path.join("power/control");
            if ctrl.exists() {
                write_sysfs(&ctrl, "auto");
            }
        }

        for dir in &entries {
            let ctrl = dir.join("power/control");
            if !ctrl.exists() {
                continue;
            }
            let canon = fs::canonicalize(dir).ok();
            if always_auto_paths.contains(dir)
                || canon
                    .as_ref()
                    .is_some_and(|c| always_auto_canonical.contains(c))
            {
                continue;
            }

            let vendor = read_trimmed(&dir.join("vendor")).map(|v| v.to_ascii_lowercase());
            let class = read_trimmed(&dir.join("class")).map(|c| c.to_ascii_lowercase());
            // Never alter active Intel iGPU (0x8086, display class 0x0300*)
            if vendor.as_deref() == Some("0x8086")
                && class.as_deref().is_some_and(|c| c.starts_with("0x0300"))
            {
                continue;
            }

            let target = if auto_enabled { "auto" } else { "on" };
            write_sysfs(&ctrl, target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "legion_pwropt_{name}_{}_{}",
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

    fn read_file(root: &Path, rel: &str) -> String {
        fs::read_to_string(join_root(root, rel))
            .unwrap()
            .trim()
            .to_string()
    }

    fn seed_sysfs(root: &Path) {
        write_file(root, "/sys/devices/system/cpu/intel_pstate/no_turbo", "0\n");
        write_file(root, "/sys/devices/system/cpu/intel_pstate/max_perf_pct", "100\n");
        write_file(root, "/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost", "1\n");
        write_file(root, "/sys/devices/cpu_core/cpus", "0-1\n");
        write_file(
            root,
            "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq",
            "4700000\n",
        );
        // Simulate starting on battery where scaling_max_freq is already clamped at 2.2 GHz
        write_file(
            root,
            "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq",
            "2200000\n",
        );
        write_file(
            root,
            "/sys/devices/system/cpu/cpu1/cpufreq/cpuinfo_max_freq",
            "4700000\n",
        );
        write_file(
            root,
            "/sys/devices/system/cpu/cpu1/cpufreq/scaling_max_freq",
            "2200000\n",
        );
        write_file(
            root,
            "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_available_preferences",
            "default performance balance_performance balance_power power\n",
        );
        write_file(
            root,
            "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference",
            "balance_performance\n",
        );
        write_file(root, "/sys/module/snd_hda_intel/parameters/power_save", "0\n");
        write_file(
            root,
            "/sys/module/snd_hda_intel/parameters/power_save_controller",
            "N\n",
        );
        write_file(
            root,
            "/sys/module/pcie_aspm/parameters/policy",
            "[default] performance powersave powersupersave\n",
        );
        write_file(root, "/proc/sys/kernel/nmi_watchdog", "1\n");
        write_file(root, "/proc/sys/vm/dirty_writeback_centisecs", "500\n");
        write_file(
            root,
            "/sys/class/scsi_host/host0/link_power_management_policy",
            "max_performance\n",
        );
        // HID mouse USB device (must be skipped!)
        write_file(root, "/sys/bus/usb/devices/1-2/power/control", "on\n");
        write_file(root, "/sys/bus/usb/devices/1-2/1-2:1.0/bInterfaceClass", "03\n");
        // Non-HID USB device (webcam, class 0e)
        write_file(root, "/sys/bus/usb/devices/1-4/power/control", "on\n");
        write_file(root, "/sys/bus/usb/devices/1-4/1-4:1.0/bInterfaceClass", "0e\n");
        // Intel iGPU (must be skipped!)
        write_file(root, "/sys/bus/pci/devices/0000:00:02.0/vendor", "0x8086\n");
        write_file(root, "/sys/bus/pci/devices/0000:00:02.0/class", "0x030000\n");
        write_file(root, "/sys/bus/pci/devices/0000:00:02.0/power/control", "on\n");
        // Other PCI device (Wi-Fi / NVMe)
        write_file(root, "/sys/bus/pci/devices/0000:02:00.0/vendor", "0x8086\n");
        write_file(root, "/sys/bus/pci/devices/0000:02:00.0/class", "0x028000\n");
        write_file(root, "/sys/bus/pci/devices/0000:02:00.0/power/control", "on\n");
        // Root port + NVIDIA dGPU + sibling audio (MUST always stay `auto`!)
        let rp = join_root(root, "/sys/devices/pci0000:00/0000:00:01.0");
        let dgpu = rp.join("0000:01:00.0");
        let audio = rp.join("0000:01:00.1");
        fs::create_dir_all(&dgpu).unwrap();
        fs::create_dir_all(&audio).unwrap();
        write_file(root, "/sys/devices/pci0000:00/0000:00:01.0/vendor", "0x8086\n");
        write_file(root, "/sys/devices/pci0000:00/0000:00:01.0/power/control", "on\n");
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/vendor",
            "0x10de\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/class",
            "0x030000\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/power/control",
            "on\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.1/vendor",
            "0x10de\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.1/class",
            "0x040300\n",
        );
        write_file(
            root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.1/power/control",
            "on\n",
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                &rp,
                join_root(root, "/sys/bus/pci/devices/0000:00:01.0"),
            )
            .unwrap();
            std::os::unix::fs::symlink(
                &dgpu,
                join_root(root, "/sys/bus/pci/devices/0000:01:00.0"),
            )
            .unwrap();
            std::os::unix::fs::symlink(
                &audio,
                join_root(root, "/sys/bus/pci/devices/0000:01:00.1"),
            )
            .unwrap();
        }
    }

    #[test]
    fn applies_battery_tuning_skips_hid_and_igpu_and_restores_ac_from_cpuinfo() {
        let root = temp_root("bat_ac");
        seed_sysfs(&root);
        let cfg = PowerOptimizerConfig::default();
        let mut ctrl = PowerOptimizerController::new(root.clone(), false);

        // Battery mode (no build boost)
        ctrl.apply(&cfg, PowerSource::Battery, PowerMode::Quiet, false, true);
        assert_eq!(read_file(&root, "/sys/devices/system/cpu/intel_pstate/no_turbo"), "1");
        assert_eq!(read_file(&root, "/sys/devices/system/cpu/intel_pstate/max_perf_pct"), "75");
        assert_eq!(read_file(&root, "/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost"), "0");
        assert_eq!(
            read_file(&root, "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference"),
            "balance_power"
        );
        assert_eq!(
            read_file(&root, "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"),
            "2200000"
        );
        assert_eq!(read_file(&root, "/sys/module/snd_hda_intel/parameters/power_save"), "1");
        assert_eq!(read_file(&root, "/sys/module/snd_hda_intel/parameters/power_save_controller"), "Y");
        assert_eq!(read_file(&root, "/sys/module/pcie_aspm/parameters/policy"), "powersupersave");
        assert_eq!(read_file(&root, "/proc/sys/kernel/nmi_watchdog"), "0");
        assert_eq!(read_file(&root, "/proc/sys/vm/dirty_writeback_centisecs"), "1500");
        assert_eq!(
            read_file(&root, "/sys/class/scsi_host/host0/link_power_management_policy"),
            "med_power_with_dipm"
        );
        // HID mouse untouched, webcam autosuspended
        assert_eq!(read_file(&root, "/sys/bus/usb/devices/1-2/power/control"), "on");
        assert_eq!(read_file(&root, "/sys/bus/usb/devices/1-4/power/control"), "auto");
        // iGPU untouched, Wi-Fi auto, dGPU + sibling + root port auto
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:00:02.0/power/control"), "on");
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:02:00.0/power/control"), "auto");
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:01:00.0/power/control"), "auto");
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:01:00.1/power/control"), "auto");
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:00:01.0/power/control"), "auto");

        // Build boost on battery uses build_boost_battery_pct (65) and unlocks P-core ceiling
        ctrl.apply(&cfg, PowerSource::Battery, PowerMode::Quiet, true, false);
        assert_eq!(read_file(&root, "/sys/devices/system/cpu/intel_pstate/max_perf_pct"), "65");
        assert_eq!(read_file(&root, "/sys/devices/system/cpu/intel_pstate/no_turbo"), "0");
        assert_eq!(
            read_file(&root, "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"),
            "4700000"
        );

        // AC restore MUST restore cpuinfo_max_freq (4700000), NOT the 2200000 value seen at startup!
        // And dGPU + sibling + root port MUST stay `auto` even on AC!
        ctrl.apply(&cfg, PowerSource::AcFull, PowerMode::Balanced, false, false);
        assert_eq!(read_file(&root, "/sys/devices/system/cpu/intel_pstate/no_turbo"), "0");
        assert_eq!(read_file(&root, "/sys/devices/system/cpu/intel_pstate/max_perf_pct"), "100");
        assert_eq!(
            read_file(&root, "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"),
            "4700000"
        );
        assert_eq!(read_file(&root, "/sys/bus/usb/devices/1-4/power/control"), "on");
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:02:00.0/power/control"), "on");
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:01:00.0/power/control"), "auto");
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:01:00.1/power/control"), "auto");
        assert_eq!(read_file(&root, "/sys/bus/pci/devices/0000:00:01.0/power/control"), "auto");

        // Verify restore_ac_defaults works too
        ctrl.apply(&cfg, PowerSource::Battery, PowerMode::Quiet, false, true);
        assert_eq!(read_file(&root, "/proc/sys/kernel/nmi_watchdog"), "0");
        ctrl.restore_ac_defaults();
        assert_eq!(read_file(&root, "/proc/sys/kernel/nmi_watchdog"), "1");
        assert_eq!(read_file(&root, "/sys/devices/system/cpu/intel_pstate/max_perf_pct"), "100");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_redundant_sysfs_writes_when_values_already_match() {
        let root = temp_root("skip_redundant");
        seed_sysfs(&root);
        // Set attributes to the exact AC default values with trailing newlines / bracketed choice.
        write_file(&root, "/sys/module/snd_hda_intel/parameters/power_save", "1\n");
        write_file(
            &root,
            "/sys/module/snd_hda_intel/parameters/power_save_controller",
            "Y\n",
        );
        let aspm_raw = "[default] performance powersave powersupersave\n";
        write_file(&root, "/sys/module/pcie_aspm/parameters/policy", aspm_raw);
        write_file(
            &root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/power/control",
            "auto\n",
        );
        write_file(
            &root,
            "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.1/power/control",
            "auto\n",
        );
        write_file(
            &root,
            "/sys/devices/pci0000:00/0000:00:01.0/power/control",
            "auto\n",
        );

        let cfg = PowerOptimizerConfig::default();
        let mut ctrl = PowerOptimizerController::new(root.clone(), false);
        ctrl.apply(&cfg, PowerSource::AcFull, PowerMode::Balanced, false, true);
        ctrl.restore_ac_defaults();

        // Raw byte contents (including trailing newline and full bracketed choice) stay untouched,
        // proving fs::write was never called on already-matching kernel attributes.
        assert_eq!(
            fs::read_to_string(join_root(&root, "/sys/module/snd_hda_intel/parameters/power_save"))
                .unwrap(),
            "1\n"
        );
        assert_eq!(
            fs::read_to_string(join_root(
                &root,
                "/sys/module/snd_hda_intel/parameters/power_save_controller"
            ))
            .unwrap(),
            "Y\n"
        );
        assert_eq!(
            fs::read_to_string(join_root(&root, "/sys/module/pcie_aspm/parameters/policy"))
                .unwrap(),
            aspm_raw
        );
        assert_eq!(
            fs::read_to_string(join_root(
                &root,
                "/sys/bus/pci/devices/0000:01:00.0/power/control"
            ))
            .unwrap(),
            "auto\n"
        );
        assert_eq!(
            fs::read_to_string(join_root(
                &root,
                "/sys/bus/pci/devices/0000:01:00.1/power/control"
            ))
            .unwrap(),
            "auto\n"
        );
        assert_eq!(
            fs::read_to_string(join_root(
                &root,
                "/sys/bus/pci/devices/0000:00:01.0/power/control"
            ))
            .unwrap(),
            "auto\n"
        );

        let _ = fs::remove_dir_all(&root);
    }
}
