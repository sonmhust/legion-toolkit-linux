use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use legion_core::backend::{BackendError, Capabilities, HardwareBackend};
use legion_core::fan_curve::{FanCurve, FanCurvePoint, MAX_FAN_CURVE_POINTS};
use legion_core::models::{
    ConflictingService, DeviceInfo, DgpuPowerState, DgpuProcess, DgpuStatus, GpuWorkingMode,
    KeyboardBacklight, PowerMode, PowerSource, SoftLimits, Telemetry, Toggle, ToggleStates,
};

const DEFAULT_MAX_RPM: u32 = 10_000;
const NVIDIA_SMI_CACHE_TTL: Duration = Duration::from_secs(15);

/// Protected process names that `deactivate_dgpu()` must never terminate.
const PROTECTED_DGPU_PROCESSES: &[&str] = &[
    "xorg",
    "xwayland",
    "cinnamon",
    "gnome-shell",
    "kwin",
    "kwin_x11",
    "kwin_wayland",
    "sway",
    "hyprland",
    "systemd",
    "dbus-daemon",
    "legion-daemon",
    "legion-gui",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FanCurveSpeedUnit {
    RpmHundred,
    Percent,
    Level,
}

#[derive(Debug, Clone, Default)]
struct RaplSnapshot {
    msr_pl1_uw: Option<u64>,
    msr_pl2_uw: Option<u64>,
    mmio_pl1_uw: Option<u64>,
    mmio_pl2_uw: Option<u64>,
    gpu_ctgp_w: Option<u32>,
}

#[derive(Debug, Clone)]
struct DiscoveredPaths {
    legion_platform: Option<PathBuf>,
    ideapad_platform: Option<PathBuf>,
    platform_profile_file: Option<PathBuf>,
    platform_profile_choices: Vec<String>,
    platform_profile_driver: Option<String>,
    legion_hwmon: Option<PathBuf>,
    coretemp_hwmon: Option<PathBuf>,
    nvme_hwmon: Option<PathBuf>,
    ac_supply: Option<PathBuf>,
    battery_supply: Option<PathBuf>,
    rapl_msr: Option<PathBuf>,
    rapl_mmio: Option<PathBuf>,
    kbd_backlight_led: Option<PathBuf>,
    ylogo_led: Option<PathBuf>,
    dgpu_pci: Option<PathBuf>,
    fancurve_speed_unit: FanCurveSpeedUnit,
    fan1_max_rpm: u32,
    fan2_max_rpm: u32,
}

#[derive(Debug, Clone, Default)]
struct CachedBatteryFast {
    percent: u8,
    status_str: String,
    voltage_uv: Option<u64>,
    energy_now_uwh: Option<u64>,
    abs_power_w: f32,
}

#[derive(Debug, Clone, Default)]
struct CachedBatterySlow {
    energy_full_uwh: Option<u64>,
    energy_design_uwh: Option<u64>,
    cycle_count: Option<u32>,
}

#[derive(Debug, Clone, Default)]
struct BatteryOptimizerSnapshot {
    aspm_policy: Option<(PathBuf, String, bool)>,
    nmi_watchdog: Option<(PathBuf, String)>,
    dirty_writeback: Option<(PathBuf, String)>,
    hwp_dynamic_boost: Option<(PathBuf, String)>,
    epp_entries: Vec<(PathBuf, String, bool)>,
    pcore_max_freq_entries: Vec<(PathBuf, String)>,
}

const BATTERY_PCORE_MAX_FREQ_KHZ: u64 = 2_000_000;

#[derive(Debug, Clone)]
struct CachedDgpuMetrics {
    captured_at: Instant,
    gpu_temp_c: Option<f32>,
    gpu_w: Option<f32>,
    pstate: Option<String>,
    procs: Vec<DgpuProcess>,
}

#[derive(Debug, Default)]
struct LinuxInternalState {
    last_rapl_energy_uj: Option<u64>,
    last_rapl_sample: Option<Instant>,
    last_cpu_total: Option<u64>,
    last_cpu_idle: Option<u64>,
    on_battery_since_ms: Option<u64>,
    battery_min_discharge_w: Option<f32>,
    battery_max_discharge_w: Option<f32>,
    nvidia_pl_modified: bool,
    nvidia_default_pl_w: Option<u32>,
    cached_battery_fast: Option<(Instant, PowerSource, CachedBatteryFast)>,
    cached_battery_slow: Option<(Instant, PowerSource, CachedBatterySlow)>,
    last_optimizer_state: Option<(PowerSource, PowerMode)>,
    battery_optimizer_dirty: bool,
    cached_dgpu_metrics: Option<CachedDgpuMetrics>,
}

/// Real Linux hardware backend supporting Kernel 7.0+ (`lenovo-wmi-gamezone` +
/// `legion_laptop` + `ideapad_laptop` + `intel-rapl` + D3cold-safe dGPU) with
/// injectable `SysfsRoot` for hermetic unit testing.
#[cfg_attr(target_os = "windows", allow(dead_code))]
#[derive(Debug)]
pub struct LinuxBackend {
    root: PathBuf,
    allow_external_commands: bool,
    battery_cache_ttl: Duration,
    battery_slow_cache_ttl: Duration,
    paths: DiscoveredPaths,
    capabilities: Capabilities,
    device_info: DeviceInfo,
    rapl_snapshot: RaplSnapshot,
    optimizer_snapshot: BatteryOptimizerSnapshot,
    state: Mutex<LinuxInternalState>,
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
impl LinuxBackend {
    /// Constructs the real Linux backend rooted at `/`.
    pub fn new() -> Result<Self, BackendError> {
        Self::with_options(PathBuf::from("/"), true)
    }

    /// Constructs a `LinuxBackend` rooted at a custom sysfs/proc directory (for tests).
    /// External host commands (`nvidia-smi`, `systemctl`, `kill`) are disabled by default
    /// when rooted outside `/`.
    pub fn with_root(root: PathBuf) -> Result<Self, BackendError> {
        let is_real_root = root == Path::new("/");
        Self::with_options(root, is_real_root)
    }

    fn with_options(root: PathBuf, allow_external_commands: bool) -> Result<Self, BackendError> {
        let paths = discover_paths(&root);
        let dmi_model = read_trimmed(&join_root(&root, "/sys/devices/virtual/dmi/id/product_version"))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                read_trimmed(&join_root(&root, "/sys/devices/virtual/dmi/id/product_name"))
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "Linux Legion".to_string());

        let product_name =
            read_trimmed(&join_root(&root, "/sys/devices/virtual/dmi/id/product_name"))
                .filter(|s| !s.is_empty());
        let bios_version =
            read_trimmed(&join_root(&root, "/sys/devices/virtual/dmi/id/bios_version"))
                .filter(|s| !s.is_empty());
        let kernel_version = read_trimmed(&join_root(&root, "/proc/sys/kernel/osrelease"))
            .filter(|s| !s.is_empty());

        let drivers_detected = detect_drivers(&root, &paths);
        let conflicting_services = if allow_external_commands {
            detect_conflicting_services_live()
        } else {
            Vec::new()
        };

        let capabilities = build_capabilities(&paths, dmi_model.clone());
        let device_info = DeviceInfo {
            model_name: dmi_model,
            product_name,
            bios_version,
            kernel_version,
            drivers_detected,
            conflicting_services,
        };

        let rapl_snapshot = snapshot_power_limits(&paths);
        let optimizer_snapshot = snapshot_battery_optimizer(&root);
        let (battery_cache_ttl, battery_slow_cache_ttl) = if allow_external_commands {
            (Duration::from_secs(5), Duration::from_secs(60))
        } else {
            (Duration::ZERO, Duration::ZERO)
        };

        Ok(Self {
            root,
            allow_external_commands,
            battery_cache_ttl,
            battery_slow_cache_ttl,
            paths,
            capabilities,
            device_info,
            rapl_snapshot,
            optimizer_snapshot,
            state: Mutex::new(LinuxInternalState::default()),
        })
    }

    /// Marks battery optimizer knobs dirty and immediately re-applies for the current
    /// power source & mode (e.g. after system resume when the kernel may reset sysfs).
    pub fn reapply_battery_optimizer(&self) {
        let (power_source, _) = self.read_power_source();
        let power_mode = self.power_mode().unwrap_or(PowerMode::Balanced);
        if let Ok(mut state) = self.state.lock() {
            state.battery_optimizer_dirty = true;
            state.cached_battery_fast = None;
            state.cached_battery_slow = None;
            self.apply_battery_optimizer_locked(&mut state, power_source, power_mode);
        }
    }

    /// Restores EC fan control, RAPL power limits, and OS power knobs to Lenovo factory
    /// defaults on daemon shutdown/reboot so EC RAM never carries Linux's custom fan curve
    /// or `minifancurve=0` across a warm reboot into Windows, and daemon restarts on battery
    /// never leave RAPL stuck at battery wattage.
    pub fn restore_ec_defaults_for_shutdown(&self) {
        let _ = self.clear_soft_limits();
        if let Some(full) = self.fan_fullspeed_path() {
            let _ = Self::write_sysfs(&full, "0");
        }
        if let Some(ref lp) = self.paths.legion_platform {
            let lock_path = lp.join("lockfancontroller");
            if lock_path.exists() {
                let _ = Self::write_sysfs(&lock_path, "0");
            }
        }
        if let Some(ref hwmon) = self.paths.legion_hwmon {
            let mini = hwmon.join("minifancurve");
            if mini.exists() {
                let _ = Self::write_sysfs(&mini, "1");
            }
        }

        // Toggle power mode to an adjacent mode and always finish in Balanced
        // (mirroring legion-laptop.c's toggle_powermode() with a 1500 ms settle delay).
        // Hardware measurements on IT8227E (J2CN61WW) show the EC takes ~1.0–1.35 s to
        // reload its full 10-point factory ROM fan table after a mode switch; sleeping
        // only 350 ms leaves EC RAM half-loaded across a warm reboot into Windows.
        if let Ok(cur_mode) = self.power_mode() {
            let temp_mode = match cur_mode {
                PowerMode::Quiet => PowerMode::Balanced,
                _ => PowerMode::Quiet,
            };
            let final_mode = PowerMode::Balanced;
            if temp_mode == final_mode {
                // Currently Quiet: switch directly to Balanced and wait for full ROM reload.
                if self.set_power_mode(final_mode).is_ok() && self.allow_external_commands {
                    std::thread::sleep(Duration::from_millis(1500));
                }
            } else if self.set_power_mode(temp_mode).is_ok() {
                if self.allow_external_commands {
                    std::thread::sleep(Duration::from_millis(1500));
                }
                if self.set_power_mode(final_mode).is_ok() && self.allow_external_commands {
                    std::thread::sleep(Duration::from_millis(1500));
                }
            }
            if self.allow_external_commands {
                let size_str = self
                    .paths
                    .legion_hwmon
                    .as_ref()
                    .and_then(|h| read_u32(&h.join("auto_points_size")))
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| "n/a".to_string());
                eprintln!(
                    "legion-daemon: restored EC factory defaults for shutdown (mode={final_mode:?}, auto_points_size={size_str})"
                );
            }
        }

        if let Ok(mut state) = self.state.lock() {
            state.battery_optimizer_dirty = true;
            self.apply_battery_optimizer_locked(
                &mut state,
                PowerSource::AcFull,
                PowerMode::Balanced,
            );
        }
    }

    fn apply_battery_optimizer_locked(
        &self,
        state: &mut LinuxInternalState,
        power_source: PowerSource,
        power_mode: PowerMode,
    ) {
        if !state.battery_optimizer_dirty
            && state.last_optimizer_state == Some((power_source, power_mode))
        {
            return;
        }
        let on_battery = power_source == PowerSource::Battery;
        let low_power_epp = on_battery || power_mode == PowerMode::Quiet;
        let snap = &self.optimizer_snapshot;

        if let Some((ref path, ref original, has_powersupersave)) = snap.aspm_policy {
            let target = if on_battery && has_powersupersave {
                "powersupersave"
            } else {
                original.as_str()
            };
            let _ = Self::write_sysfs(path, target);
        }
        if let Some((ref path, ref original)) = snap.nmi_watchdog {
            let target = if on_battery { "0" } else { original.as_str() };
            let _ = Self::write_sysfs(path, target);
        }
        if let Some((ref path, ref original)) = snap.dirty_writeback {
            let target = if on_battery { "1500" } else { original.as_str() };
            let _ = Self::write_sysfs(path, target);
        }
        if let Some((ref path, ref original)) = snap.hwp_dynamic_boost {
            let target = if on_battery { "0" } else { original.as_str() };
            let _ = Self::write_sysfs(path, target);
        }
        for (path, ac_restore, has_power) in &snap.epp_entries {
            let target = if low_power_epp && *has_power {
                "power"
            } else {
                ac_restore.as_str()
            };
            let _ = Self::write_sysfs(path, target);
        }
        for (path, ac_restore) in &snap.pcore_max_freq_entries {
            let target = if on_battery {
                match ac_restore.parse::<u64>() {
                    Ok(orig) => orig.min(BATTERY_PCORE_MAX_FREQ_KHZ).to_string(),
                    Err(_) => ac_restore.clone(),
                }
            } else {
                ac_restore.clone()
            };
            let _ = Self::write_sysfs(path, &target);
        }

        state.last_optimizer_state = Some((power_source, power_mode));
        state.battery_optimizer_dirty = false;
    }

    fn read_power_source(&self) -> (PowerSource, Option<bool>) {
        let ac_online = self
            .paths
            .ac_supply
            .as_ref()
            .and_then(|dir| read_u32(&dir.join("online")));

        match ac_online {
            Some(0) => (PowerSource::Battery, None),
            Some(1) => {
                if let Some(ref lp) = self.paths.legion_platform {
                    if let Some(fit) = read_u32(&lp.join("isacfitforoc")) {
                        return if fit != 0 {
                            (PowerSource::AcFull, Some(false))
                        } else {
                            (PowerSource::AcLowWattage, Some(true))
                        };
                    }
                    // Secondary heuristic: powerchargemode if exposed (some firmwares report 0/1)
                    if let Some(mode) = read_u32(&lp.join("powerchargemode")) {
                        if mode == 0 {
                            return (PowerSource::AcFull, Some(false));
                        }
                    }
                }
                (PowerSource::AcUnknown, None)
            }
            _ => {
                // Fallback to battery status if no AC supply sysfs entry exists.
                if let Some(ref bat) = self.paths.battery_supply {
                    if let Some(status) = read_trimmed(&bat.join("status")) {
                        if status.eq_ignore_ascii_case("discharging") {
                            return (PowerSource::Battery, None);
                        }
                    }
                }
                (PowerSource::AcUnknown, None)
            }
        }
    }

    fn read_cpu_temp_c(&self) -> f32 {
        if let Some(ref hwmon) = self.paths.legion_hwmon {
            if let Some(mc) = read_i64(&hwmon.join("temp1_input")) {
                return (mc as f32) / 1000.0;
            }
        }
        if let Some(ref coretemp) = self.paths.coretemp_hwmon {
            if let Some(temp) = read_coretemp_package_c(coretemp) {
                return temp;
            }
        }
        0.0
    }

    fn read_nvme_temp_c(&self) -> Option<f32> {
        let hwmon = self.paths.nvme_hwmon.as_ref()?;
        let mc = read_i64(&hwmon.join("temp1_input"))?;
        Some((mc as f32) / 1000.0)
    }

    fn read_cpu_package_w(&self, state: &mut LinuxInternalState) -> Option<f32> {
        let rapl_dir = self
            .paths
            .rapl_msr
            .as_ref()
            .or(self.paths.rapl_mmio.as_ref())?;
        let energy_uj = read_u64(&rapl_dir.join("energy_uj"))?;
        let max_range_uj = read_u64(&rapl_dir.join("max_energy_range_uj")).unwrap_or(u64::MAX);
        let now = Instant::now();

        let watts = match (state.last_rapl_energy_uj, state.last_rapl_sample) {
            (Some(prev_uj), Some(prev_instant)) => {
                let dt = now.duration_since(prev_instant).as_secs_f64();
                if dt > 0.05 {
                    let delta_uj = if energy_uj >= prev_uj {
                        energy_uj - prev_uj
                    } else if max_range_uj > prev_uj {
                        (max_range_uj - prev_uj) + energy_uj
                    } else {
                        0
                    };
                    let w = (delta_uj as f64 / 1_000_000.0) / dt;
                    if w.is_finite() && (0.0..=300.0).contains(&w) {
                        Some(((w as f32) * 10.0).round() / 10.0)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        };

        state.last_rapl_energy_uj = Some(energy_uj);
        state.last_rapl_sample = Some(now);
        watts
    }

    fn read_cpu_usage_percent(&self, state: &mut LinuxInternalState) -> Option<f32> {
        let content = fs::read_to_string(join_root(&self.root, "/proc/stat")).ok()?;
        let first_line = content.lines().find(|l| l.starts_with("cpu "))?;
        let mut parts = first_line.split_whitespace();
        let _label = parts.next()?;
        let nums: Vec<u64> = parts.filter_map(|p| p.parse::<u64>().ok()).collect();
        if nums.len() < 4 {
            return None;
        }
        let idle = nums[3].saturating_add(*nums.get(4).unwrap_or(&0));
        let total: u64 = nums.iter().copied().sum();

        let pct = match (state.last_cpu_total, state.last_cpu_idle) {
            (Some(prev_total), Some(prev_idle)) if total > prev_total => {
                let dt = total - prev_total;
                let di = idle.saturating_sub(prev_idle);
                let busy = dt.saturating_sub(di);
                let usage = (busy as f32 / dt as f32) * 100.0;
                Some((usage.clamp(0.0, 100.0) * 10.0).round() / 10.0)
            }
            _ => None,
        };

        state.last_cpu_total = Some(total);
        state.last_cpu_idle = Some(idle);
        pct
    }

    fn read_cpu_freq_mhz(&self) -> Option<u32> {
        let khz = read_u64(&join_root(
            &self.root,
            "/sys/devices/system/cpu/cpufreq/policy0/scaling_cur_freq",
        ))?;
        Some((khz / 1000) as u32)
    }

    fn read_ram_mb(&self) -> (Option<u32>, Option<u32>) {
        let Ok(content) = fs::read_to_string(join_root(&self.root, "/proc/meminfo")) else {
            return (None, None);
        };
        let mut total_kb = None;
        let mut avail_kb = None;
        for line in content.lines() {
            if let Some(rest) = line.strip_prefix("MemTotal:") {
                total_kb = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok());
            } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
                avail_kb = rest.split_whitespace().next().and_then(|s| s.parse::<u64>().ok());
            }
            if total_kb.is_some() && avail_kb.is_some() {
                break;
            }
        }
        match (total_kb, avail_kb) {
            (Some(total), Some(avail)) => (
                Some((total.saturating_sub(avail) / 1024) as u32),
                Some((total / 1024) as u32),
            ),
            (Some(total), None) => (None, Some((total / 1024) as u32)),
            _ => (None, None),
        }
    }

    /// Checks dGPU PCI existence and `power/runtime_status` FIRST so we NEVER wake a D3cold GPU.
    fn read_dgpu_power_state(&self) -> DgpuPowerState {
        let Some(ref pci_dir) = self.paths.dgpu_pci else {
            return DgpuPowerState::NotPresent;
        };
        if !pci_dir.exists() {
            return DgpuPowerState::NotPresent;
        }
        match read_trimmed(&pci_dir.join("power/runtime_status")).as_deref() {
            Some("suspended") => DgpuPowerState::Suspended,
            Some("active") => DgpuPowerState::Active,
            _ => match read_u32(&pci_dir.join("enable")) {
                Some(0) => DgpuPowerState::PoweredOff,
                _ => DgpuPowerState::Suspended,
            },
        }
    }

    fn scan_proc_nvidia_holders(&self) -> Vec<DgpuProcess> {
        let mut procs = Vec::new();
        let proc_dir = join_root(&self.root, "/proc");
        let Ok(entries) = fs::read_dir(proc_dir) else {
            return procs;
        };

        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let pid_str = file_name.to_string_lossy();
            let Ok(pid) = pid_str.parse::<u32>() else {
                continue;
            };
            let fd_dir = entry.path().join("fd");
            let Ok(fds) = fs::read_dir(&fd_dir) else {
                continue;
            };
            let mut holds_nvidia = false;
            for fd_entry in fds.flatten() {
                if let Ok(target) = fs::read_link(fd_entry.path()) {
                    if target.to_string_lossy().contains("/dev/nvidia") {
                        holds_nvidia = true;
                        break;
                    }
                }
            }
            if holds_nvidia {
                let name = read_trimmed(&entry.path().join("comm"))
                    .unwrap_or_else(|| format!("pid-{pid}"));
                procs.push(DgpuProcess {
                    pid,
                    name,
                    memory_mb: None,
                });
            }
        }
        procs.sort_by_key(|p| p.pid);
        procs
    }

    fn query_active_dgpu_metrics_cached(
        &self,
        state: &mut LinuxInternalState,
        on_battery: bool,
    ) -> (Option<f32>, Option<f32>, Option<String>, Vec<DgpuProcess>) {
        // Never invoke `nvidia-smi` on battery: opening /dev/nvidia0 resets RTD3 idle timers
        // and prevents the RTX dGPU from entering D3cold sleep.
        if on_battery {
            state.cached_dgpu_metrics = None;
            let procs = if self
                .paths
                .dgpu_pci
                .as_deref()
                .and_then(read_pci_driver_name)
                .as_deref()
                == Some("nvidia")
                || !self.allow_external_commands
            {
                self.scan_proc_nvidia_holders()
            } else {
                Vec::new()
            };
            return (None, None, None, procs);
        }

        // On AC, throttle `nvidia-smi` calls so daemon CPU stays low and idle dGPU can sleep.
        if let Some(ref cached) = state.cached_dgpu_metrics {
            if cached.captured_at.elapsed() < NVIDIA_SMI_CACHE_TTL {
                return (
                    cached.gpu_temp_c,
                    cached.gpu_w,
                    cached.pstate.clone(),
                    cached.procs.clone(),
                );
            }
        }

        let (t, w, ps, procs) = self.query_active_dgpu_metrics();
        state.cached_dgpu_metrics = Some(CachedDgpuMetrics {
            captured_at: Instant::now(),
            gpu_temp_c: t,
            gpu_w: w,
            pstate: ps.clone(),
            procs: procs.clone(),
        });
        (t, w, ps, procs)
    }

    fn query_active_dgpu_metrics(&self) -> (Option<f32>, Option<f32>, Option<String>, Vec<DgpuProcess>) {
        let mut gpu_temp_c = None;
        let mut gpu_w = None;
        let mut pstate = None;
        let mut by_pid: HashMap<u32, DgpuProcess> = HashMap::new();
        let driver = self.paths.dgpu_pci.as_deref().and_then(read_pci_driver_name);
        let nvidia_bound = driver.as_deref() == Some("nvidia");

        if self.allow_external_commands && nvidia_bound {
            if let Ok(output) = Command::new("nvidia-smi")
                .args([
                    "--query-gpu=temperature.gpu,power.draw,pstate",
                    "--format=csv,noheader,nounits",
                ])
                .output()
            {
                if output.status.success() {
                    if let Some(line) = String::from_utf8_lossy(&output.stdout).lines().next() {
                        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
                        if let Some(t) = cols.first().and_then(|s| s.parse::<f32>().ok()) {
                            gpu_temp_c = Some(t);
                        }
                        if let Some(w) = cols.get(1).and_then(|s| s.parse::<f32>().ok()) {
                            gpu_w = Some((w * 10.0).round() / 10.0);
                        }
                        if let Some(ps) = cols.get(2).filter(|s| !s.is_empty() && **s != "[N/A]") {
                            pstate = Some((*ps).to_string());
                        }
                    }
                }
            }

            if let Ok(output) = Command::new("nvidia-smi")
                .args([
                    "--query-compute-apps=pid,process_name,used_memory",
                    "--format=csv,noheader,nounits",
                ])
                .output()
            {
                if output.status.success() {
                    for line in String::from_utf8_lossy(&output.stdout).lines() {
                        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
                        if let Some(pid) = cols.first().and_then(|s| s.parse::<u32>().ok()) {
                            let raw_name = cols.get(1).copied().unwrap_or("unknown");
                            let name = Path::new(raw_name)
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| raw_name.to_string());
                            let memory_mb = cols.get(2).and_then(|s| s.parse::<u32>().ok());
                            by_pid.insert(
                                pid,
                                DgpuProcess {
                                    pid,
                                    name,
                                    memory_mb,
                                },
                            );
                        }
                    }
                }
            }
        }

        if nvidia_bound || !self.allow_external_commands {
            for proc_info in self.scan_proc_nvidia_holders() {
                by_pid.entry(proc_info.pid).or_insert(proc_info);
            }
        }

        let mut procs: Vec<DgpuProcess> = by_pid.into_values().collect();
        procs.sort_by_key(|p| p.pid);
        (gpu_temp_c, gpu_w, pstate, procs)
    }

    fn conservation_path(&self) -> Option<PathBuf> {
        if let Some(ref lp) = self.paths.legion_platform {
            let p = lp.join("battery_conservation");
            if p.exists() {
                return Some(p);
            }
        }
        if let Some(ref ip) = self.paths.ideapad_platform {
            let p = ip.join("conservation_mode");
            if p.exists() {
                return Some(p);
            }
        }
        None
    }

    fn rapid_charge_path(&self) -> Option<PathBuf> {
        let lp = self.paths.legion_platform.as_ref()?;
        let p = lp.join("rapidcharge");
        p.exists().then_some(p)
    }

    fn fn_lock_path(&self) -> Option<PathBuf> {
        if let Some(ref ip) = self.paths.ideapad_platform {
            let p = ip.join("fn_lock");
            if p.exists() {
                return Some(p);
            }
        }
        if let Some(ref lp) = self.paths.legion_platform {
            let p = lp.join("fn_lock");
            if p.exists() {
                return Some(p);
            }
        }
        None
    }

    fn fan_fullspeed_path(&self) -> Option<PathBuf> {
        let lp = self.paths.legion_platform.as_ref()?;
        let primary = lp.join("fan_fullspeed");
        if primary.exists() {
            return Some(primary);
        }
        let fallback = lp.join("fan_maxspeed");
        fallback.exists().then_some(fallback)
    }

    fn read_bool_sysfs(path: &Path) -> Option<bool> {
        let raw = read_trimmed(path)?;
        match raw.as_str() {
            "0" | "false" | "off" | "N" | "n" => Some(false),
            _ => raw.parse::<i64>().ok().map(|v| v != 0),
        }
    }

    fn write_sysfs(path: &Path, content: &str) -> Result<(), BackendError> {
        fs::write(path, content)
            .map_err(|err| BackendError::Io(format!("failed to write {}: {err}", path.display())))
    }
}

impl HardwareBackend for LinuxBackend {
    fn capabilities(&self) -> Capabilities {
        self.capabilities.clone()
    }

    fn device_info(&self) -> DeviceInfo {
        self.device_info.clone()
    }

    fn dgpu_status(&self) -> Result<DgpuStatus, BackendError> {
        let state = self.read_dgpu_power_state();
        match state {
            DgpuPowerState::NotPresent | DgpuPowerState::PoweredOff | DgpuPowerState::Suspended => {
                if let Ok(mut guard) = self.state.lock() {
                    guard.cached_dgpu_metrics = None;
                }
                Ok(DgpuStatus {
                    state,
                    pstate: None,
                    active_processes: Vec::new(),
                })
            }
            DgpuPowerState::Active => {
                let (power_source, _) = self.read_power_source();
                let on_battery = power_source == PowerSource::Battery;
                let (_temp, _w, pstate, active_processes) =
                    if let Ok(mut guard) = self.state.lock() {
                        self.query_active_dgpu_metrics_cached(&mut guard, on_battery)
                    } else {
                        (None, None, None, Vec::new())
                    };
                Ok(DgpuStatus {
                    state,
                    pstate,
                    active_processes,
                })
            }
        }
    }

    fn deactivate_dgpu(&self) -> Result<Vec<u32>, BackendError> {
        let Some(ref pci_dir) = self.paths.dgpu_pci else {
            return Err(BackendError::Unsupported);
        };
        let status = self.dgpu_status()?;
        match status.state {
            DgpuPowerState::NotPresent => return Err(BackendError::Unsupported),
            DgpuPowerState::PoweredOff | DgpuPowerState::Suspended => {
                return Err(BackendError::Io(
                    "dGPU is not active; nothing to deactivate".to_string(),
                ));
            }
            DgpuPowerState::Active => {}
        }

        // Step B: Never power off or remove a dGPU actively driving an external monitor.
        if dgpu_has_connected_display(pci_dir) {
            return Err(BackendError::Io(
                "cannot power off dGPU while an external display is connected to it".to_string(),
            ));
        }

        let driver = read_pci_driver_name(pci_dir);
        let self_pid = std::process::id();
        let mut signaled = Vec::new();

        // Step A: Terminate non-protected processes holding the GPU when nvidia is bound
        // (also runs on mock fixtures holding /dev/nvidia* fds when allow_external_commands is false).
        let should_signal_procs = driver.as_deref() == Some("nvidia")
            || (!self.allow_external_commands
                && driver.is_none()
                && !status.active_processes.is_empty());
        if should_signal_procs {
            for proc_info in status.active_processes {
                if proc_info.pid <= 1 || proc_info.pid == self_pid {
                    continue;
                }
                if is_protected_dgpu_process(&proc_info.name) {
                    continue;
                }
                if self.allow_external_commands {
                    let res = Command::new("kill")
                        .args(["-TERM", &proc_info.pid.to_string()])
                        .status();
                    if res.is_ok_and(|s| s.success()) {
                        signaled.push(proc_info.pid);
                    }
                } else {
                    // In unit test mode (mock sysfs root), report PIDs that would be signaled.
                    signaled.push(proc_info.pid);
                }
            }
        }

        // Step C: Safe, reversible runtime PM sleep (`auto`) on dGPU, sibling audio function,
        // and parent PCIe bridge.
        for sibling in dgpu_sibling_audio_paths(pci_dir) {
            let sib_ctrl = sibling.join("power/control");
            if sib_ctrl.exists() {
                let _ = Self::write_sysfs(&sib_ctrl, "auto");
            }
        }
        if let Some(parent_bridge) = dgpu_parent_bridge_path(pci_dir) {
            let bridge_ctrl = parent_bridge.join("power/control");
            if bridge_ctrl.exists() {
                let _ = Self::write_sysfs(&bridge_ctrl, "auto");
            }
        }
        let dgpu_ctrl = pci_dir.join("power/control");
        if dgpu_ctrl.exists() && Self::write_sysfs(&dgpu_ctrl, "auto").is_ok() {
            if self.allow_external_commands {
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            if self.read_dgpu_power_state() == DgpuPowerState::Suspended {
                return Ok(signaled);
            }
        }

        // Step D: Hard PCI remove fallback ONLY when no kernel driver is bound (e.g. zombie
        // RTX 3060 after nouveau crash with drv=none burning ~45 W). Never yank a bound driver.
        match driver.as_deref() {
            None => {
                let remove_path = pci_dir.join("remove");
                if remove_path.exists() {
                    Self::write_sysfs(&remove_path, "1")?;
                    return Ok(signaled);
                }
                if !self.allow_external_commands && !signaled.is_empty() {
                    return Ok(signaled);
                }
                Err(BackendError::Io(
                    "unbound dGPU remained active and PCI remove sysfs node is unavailable"
                        .to_string(),
                ))
            }
            Some("nvidia") if !signaled.is_empty() => Ok(signaled),
            Some(bound_drv) => Err(BackendError::Io(format!(
                "dGPU remained active under bound driver '{bound_drv}' after setting runtime PM to auto; refusing to PCI-remove a bound GPU driver"
            ))),
        }
    }

    fn read_telemetry(&self) -> Result<Telemetry, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        let now_ms = current_timestamp_ms();

        let cpu_temp_c = self.read_cpu_temp_c();
        let ec_gpu_temp_c = self
            .paths
            .legion_hwmon
            .as_ref()
            .and_then(|h| read_i64(&h.join("temp2_input")))
            .filter(|&mc| mc > 0)
            .map(|mc| (mc as f32) / 1000.0);
        let ic_temp_c = self
            .paths
            .legion_hwmon
            .as_ref()
            .and_then(|h| read_i64(&h.join("temp3_input")))
            .map(|mc| (mc as f32) / 1000.0);
        let nvme_temp_c = self.read_nvme_temp_c();

        let fan1_rpm = self
            .paths
            .legion_hwmon
            .as_ref()
            .and_then(|h| read_u32(&h.join("fan1_input")))
            .unwrap_or(0);
        let fan2_rpm = self
            .paths
            .legion_hwmon
            .as_ref()
            .and_then(|h| read_u32(&h.join("fan2_input")))
            .unwrap_or(0);

        let cpu_package_w = self.read_cpu_package_w(&mut state);

        let (power_source, charger_low_wattage) = self.read_power_source();
        let on_battery = power_source == PowerSource::Battery;

        // D3cold-safe dGPU telemetry: never wake nvidia-smi on battery, and throttle to 15s on AC.
        let dgpu_state = self.read_dgpu_power_state();
        let (nvidia_temp_c, gpu_w) = if dgpu_state == DgpuPowerState::Active {
            let (t, w, _, _) = self.query_active_dgpu_metrics_cached(&mut state, on_battery);
            (t, w)
        } else {
            state.cached_dgpu_metrics = None;
            (None, None)
        };
        let gpu_temp_c = ec_gpu_temp_c.or(nvidia_temp_c);

        let power_mode = self.power_mode().unwrap_or(PowerMode::Balanced);
        self.apply_battery_optimizer_locked(&mut state, power_source, power_mode);

        // Battery telemetry (cached on real Linux to avoid 13ms ACPI EC _BST stalls on every 1s poll;
        // invalidated immediately on power source changes or resume).
        let mut battery_percent: u8 = 0;
        let mut battery_rate_w: f32 = 0.0;
        let mut battery_energy_now_wh = None;
        let mut battery_energy_full_wh = None;
        let mut battery_energy_design_wh = None;
        let mut battery_health_percent = None;
        let mut battery_voltage_v = None;
        let mut battery_cycle_count = None;
        let mut battery_time_remaining_mins = None;

        if let Some(ref bat) = self.paths.battery_supply {
            let now = Instant::now();
            let fast = match state.cached_battery_fast {
                Some((ts, src, ref data))
                    if !self.battery_cache_ttl.is_zero()
                        && src == power_source
                        && now.duration_since(ts) < self.battery_cache_ttl =>
                {
                    data.clone()
                }
                _ => {
                    let percent = read_u32(&bat.join("capacity"))
                        .map(|c| c.min(100) as u8)
                        .unwrap_or(0);
                    let status_str = read_trimmed(&bat.join("status")).unwrap_or_default();
                    let voltage_uv = read_u64(&bat.join("voltage_now"));
                    let energy_now_uwh = read_u64(&bat.join("energy_now")).or_else(|| {
                        let charge_uah = read_u64(&bat.join("charge_now"))?;
                        let v_uv = voltage_uv?;
                        Some((charge_uah as u128 * v_uv as u128 / 1_000_000) as u64)
                    });
                    let abs_power_w = read_u64(&bat.join("power_now"))
                        .map(|uw| (uw as f64 / 1_000_000.0) as f32)
                        .or_else(|| {
                            let cur_ua = read_i64(&bat.join("current_now"))?.unsigned_abs();
                            let v_uv = voltage_uv?;
                            Some(
                                ((cur_ua as u128 * v_uv as u128) as f64 / 1_000_000_000_000.0)
                                    as f32,
                            )
                        })
                        .unwrap_or(0.0);
                    let fresh = CachedBatteryFast {
                        percent,
                        status_str,
                        voltage_uv,
                        energy_now_uwh,
                        abs_power_w,
                    };
                    if !self.battery_cache_ttl.is_zero() {
                        state.cached_battery_fast = Some((now, power_source, fresh.clone()));
                    }
                    fresh
                }
            };

            let slow = match state.cached_battery_slow {
                Some((ts, src, ref data))
                    if !self.battery_slow_cache_ttl.is_zero()
                        && src == power_source
                        && now.duration_since(ts) < self.battery_slow_cache_ttl =>
                {
                    data.clone()
                }
                _ => {
                    let energy_full_uwh = read_u64(&bat.join("energy_full")).or_else(|| {
                        let charge_uah = read_u64(&bat.join("charge_full"))?;
                        let v_uv = fast.voltage_uv?;
                        Some((charge_uah as u128 * v_uv as u128 / 1_000_000) as u64)
                    });
                    let energy_design_uwh =
                        read_u64(&bat.join("energy_full_design")).or_else(|| {
                            let charge_uah = read_u64(&bat.join("charge_full_design"))?;
                            let v_uv = fast.voltage_uv?;
                            Some((charge_uah as u128 * v_uv as u128 / 1_000_000) as u64)
                        });
                    let cycle_count = read_u32(&bat.join("cycle_count"));
                    let fresh = CachedBatterySlow {
                        energy_full_uwh,
                        energy_design_uwh,
                        cycle_count,
                    };
                    if !self.battery_slow_cache_ttl.is_zero() {
                        state.cached_battery_slow = Some((now, power_source, fresh.clone()));
                    }
                    fresh
                }
            };

            battery_percent = fast.percent;
            battery_voltage_v = fast
                .voltage_uv
                .map(|uv| round_2((uv as f64 / 1_000_000.0) as f32));
            battery_cycle_count = slow.cycle_count;
            battery_energy_now_wh = fast
                .energy_now_uwh
                .map(|uwh| round_2((uwh as f64 / 1_000_000.0) as f32));
            battery_energy_full_wh = slow
                .energy_full_uwh
                .map(|uwh| round_2((uwh as f64 / 1_000_000.0) as f32));
            battery_energy_design_wh = slow
                .energy_design_uwh
                .map(|uwh| round_2((uwh as f64 / 1_000_000.0) as f32));

            if let (Some(full), Some(design)) = (battery_energy_full_wh, battery_energy_design_wh) {
                if design > 0.0 {
                    battery_health_percent =
                        Some(round_1(((full / design) * 100.0).clamp(0.0, 120.0)));
                }
            }

            battery_rate_w = if fast.status_str.eq_ignore_ascii_case("discharging") {
                -round_1(fast.abs_power_w)
            } else if fast.status_str.eq_ignore_ascii_case("charging") {
                round_1(fast.abs_power_w)
            } else {
                0.0
            };

            if battery_rate_w < -0.5 {
                if let Some(now_wh) = battery_energy_now_wh {
                    let mins = ((now_wh / (-battery_rate_w)) * 60.0).round();
                    if mins.is_finite() && mins >= 0.0 {
                        battery_time_remaining_mins = Some(mins as u32);
                    }
                }
            } else if battery_rate_w > 0.5 {
                if let (Some(now_wh), Some(full_wh)) = (battery_energy_now_wh, battery_energy_full_wh)
                {
                    if full_wh > now_wh {
                        let mins = (((full_wh - now_wh) / battery_rate_w) * 60.0).round();
                        if mins.is_finite() && mins >= 0.0 {
                            battery_time_remaining_mins = Some(mins as u32);
                        }
                    }
                }
            }
        }

        // Session battery discharge tracking
        if power_source == PowerSource::Battery {
            if state.on_battery_since_ms.is_none() {
                state.on_battery_since_ms = Some(now_ms);
            }
            if battery_rate_w < -0.1 {
                let discharge_w = -battery_rate_w;
                state.battery_min_discharge_w = Some(
                    state
                        .battery_min_discharge_w
                        .map_or(discharge_w, |prev| prev.min(discharge_w)),
                );
                state.battery_max_discharge_w = Some(
                    state
                        .battery_max_discharge_w
                        .map_or(discharge_w, |prev| prev.max(discharge_w)),
                );
            }
        } else {
            state.on_battery_since_ms = None;
            state.battery_min_discharge_w = None;
            state.battery_max_discharge_w = None;
        }

        let cpu_usage_percent = self.read_cpu_usage_percent(&mut state);
        let cpu_freq_mhz = self.read_cpu_freq_mhz();
        let (ram_used_mb, ram_total_mb) = self.read_ram_mb();

        Ok(Telemetry {
            cpu_temp_c: round_1(cpu_temp_c),
            gpu_temp_c: gpu_temp_c.map(round_1),
            ic_temp_c: ic_temp_c.map(round_1),
            fan1_rpm,
            fan2_rpm,
            cpu_package_w,
            gpu_w,
            battery_percent,
            battery_rate_w,
            power_source,
            power_mode,
            timestamp_ms: now_ms,
            battery_health_percent,
            battery_energy_now_wh,
            battery_energy_full_wh,
            battery_energy_design_wh,
            battery_voltage_v,
            battery_cycle_count,
            battery_time_remaining_mins,
            on_battery_since_ms: state.on_battery_since_ms,
            battery_min_discharge_w: state.battery_min_discharge_w,
            battery_max_discharge_w: state.battery_max_discharge_w,
            charger_low_wattage,
            cpu_usage_percent,
            cpu_freq_mhz,
            ram_used_mb,
            ram_total_mb,
            nvme_temp_c: nvme_temp_c.map(round_1),
        })
    }

    fn power_mode(&self) -> Result<PowerMode, BackendError> {
        // When mainline lenovo-wmi-gamezone owns platform_profile, prefer it over
        // legion_laptop's powermode sysfs attribute (avoids powermode_store calling
        // platform_profile_notify(NULL) on unpatched DKMS builds on Kernel >= 6.14).
        let prefer_pp = self.paths.platform_profile_driver.as_deref()
            == Some("lenovo-wmi-gamezone")
            && self.paths.platform_profile_file.is_some();

        if !prefer_pp {
            if let Some(ref lp) = self.paths.legion_platform {
                let pm_path = lp.join("powermode");
                if pm_path.exists() {
                    let raw = read_u32(&pm_path).ok_or_else(|| {
                        BackendError::Parse(format!("failed to parse {}", pm_path.display()))
                    })?;
                    return match raw {
                        1 => Ok(PowerMode::Quiet),
                        2 => Ok(PowerMode::Balanced),
                        3 | 224 => Ok(PowerMode::Performance),
                        255 => Ok(PowerMode::Custom),
                        other => Err(BackendError::Parse(format!(
                            "unknown powermode value {other}"
                        ))),
                    };
                }
            }
        }

        if let Some(ref profile_path) = self.paths.platform_profile_file {
            let raw = read_trimmed(profile_path).ok_or_else(|| {
                BackendError::Io(format!("failed to read {}", profile_path.display()))
            })?;
            return match raw.as_str() {
                "low-power" | "quiet" => Ok(PowerMode::Quiet),
                "balanced" => Ok(PowerMode::Balanced),
                "performance" | "balanced-performance" => Ok(PowerMode::Performance),
                "custom" => Ok(PowerMode::Custom),
                other => Err(BackendError::Parse(format!(
                    "unknown platform_profile value: {other}"
                ))),
            };
        }

        Err(BackendError::Unsupported)
    }

    fn set_power_mode(&self, mode: PowerMode) -> Result<(), BackendError> {
        let prefer_pp = self.paths.platform_profile_driver.as_deref()
            == Some("lenovo-wmi-gamezone")
            && self.paths.platform_profile_file.is_some();

        if !prefer_pp {
            if let Some(ref lp) = self.paths.legion_platform {
                let pm_path = lp.join("powermode");
                if pm_path.exists() {
                    let val = match mode {
                        PowerMode::Quiet => "1",
                        PowerMode::Balanced => "2",
                        PowerMode::Performance => "3",
                        PowerMode::Custom => "255",
                    };
                    return Self::write_sysfs(&pm_path, val);
                }
            }
        }

        if let Some(ref profile_path) = self.paths.platform_profile_file {
            let target = match mode {
                PowerMode::Quiet => {
                    if self.paths.platform_profile_choices.iter().any(|c| c == "low-power") {
                        "low-power"
                    } else if self.paths.platform_profile_choices.iter().any(|c| c == "quiet") {
                        "quiet"
                    } else {
                        "low-power"
                    }
                }
                PowerMode::Balanced => "balanced",
                PowerMode::Performance => "performance",
                PowerMode::Custom => {
                    if !self.paths.platform_profile_choices.is_empty()
                        && !self.paths.platform_profile_choices.iter().any(|c| c == "custom")
                    {
                        return Err(BackendError::Unsupported);
                    }
                    "custom"
                }
            };
            return Self::write_sysfs(profile_path, target);
        }

        Err(BackendError::Unsupported)
    }

    fn toggles(&self) -> Result<ToggleStates, BackendError> {
        let mut states = ToggleStates::default();

        if let Some(p) = self.conservation_path() {
            states.conservation = Self::read_bool_sysfs(&p).unwrap_or(false);
        }
        if let Some(p) = self.rapid_charge_path() {
            states.rapid_charge = Self::read_bool_sysfs(&p).unwrap_or(false);
        }
        if let Some(p) = self.fn_lock_path() {
            states.fn_lock = Self::read_bool_sysfs(&p).unwrap_or(false);
        }
        if let Some(ref ip) = self.paths.ideapad_platform {
            let usb = ip.join("usb_charging");
            if usb.exists() {
                states.usb_always_on = Self::read_bool_sysfs(&usb).unwrap_or(false);
            }
            let cam = ip.join("camera_power");
            if cam.exists() {
                states.camera_power = Self::read_bool_sysfs(&cam).unwrap_or(false);
            }
        }
        if let Some(ref hwmon) = self.paths.legion_hwmon {
            let mini = hwmon.join("minifancurve");
            if mini.exists() {
                states.mini_fan_curve = Self::read_bool_sysfs(&mini).unwrap_or(false);
            }
        }
        if let Some(ref lp) = self.paths.legion_platform {
            let od = lp.join("overdrive");
            if od.exists() {
                states.overdrive = Self::read_bool_sysfs(&od).unwrap_or(false);
            }
            if let Some(ffs) = self.fan_fullspeed_path() {
                states.fan_full_speed = Self::read_bool_sysfs(&ffs).unwrap_or(false);
            }
            // In legion-laptop.c, winkey & touchpad use invert=true: 1 = enabled, 0 = locked.
            let wk = lp.join("winkey");
            if wk.exists() {
                if let Some(enabled) = Self::read_bool_sysfs(&wk) {
                    states.win_key_lock = !enabled;
                }
            }
            let tp = lp.join("touchpad");
            if tp.exists() {
                if let Some(enabled) = Self::read_bool_sysfs(&tp) {
                    states.touchpad_lock = !enabled;
                }
            }
        }
        if let Some(ref ylogo) = self.paths.ylogo_led {
            let br = ylogo.join("brightness");
            if br.exists() {
                states.lid_logo_light = read_u32(&br).is_some_and(|v| v > 0);
            }
        }

        Ok(states)
    }

    fn set_toggle(&self, toggle: Toggle, on: bool) -> Result<(), BackendError> {
        let bit = if on { "1" } else { "0" };
        match toggle {
            Toggle::Conservation => {
                let target = self.conservation_path().ok_or(BackendError::Unsupported)?;
                if on {
                    // Always disable rapidcharge first before enabling conservation!
                    if let Some(rc) = self.rapid_charge_path() {
                        if Self::read_bool_sysfs(&rc).unwrap_or(false) {
                            Self::write_sysfs(&rc, "0")?;
                        }
                    }
                }
                Self::write_sysfs(&target, bit)
            }
            Toggle::RapidCharge => {
                let target = self.rapid_charge_path().ok_or(BackendError::Unsupported)?;
                if on {
                    // Always disable conservation first before enabling rapidcharge!
                    if let Some(cons) = self.conservation_path() {
                        if Self::read_bool_sysfs(&cons).unwrap_or(false) {
                            Self::write_sysfs(&cons, "0")?;
                        }
                    }
                }
                Self::write_sysfs(&target, bit)
            }
            Toggle::FnLock => {
                let target = self.fn_lock_path().ok_or(BackendError::Unsupported)?;
                Self::write_sysfs(&target, bit)
            }
            Toggle::UsbAlwaysOn => {
                let ip = self
                    .paths
                    .ideapad_platform
                    .as_ref()
                    .ok_or(BackendError::Unsupported)?;
                let target = ip.join("usb_charging");
                if !target.exists() {
                    return Err(BackendError::Unsupported);
                }
                Self::write_sysfs(&target, bit)
            }
            Toggle::MiniFanCurve => {
                let hwmon = self
                    .paths
                    .legion_hwmon
                    .as_ref()
                    .ok_or(BackendError::Unsupported)?;
                let target = hwmon.join("minifancurve");
                if !target.exists() {
                    return Err(BackendError::Unsupported);
                }
                Self::write_sysfs(&target, bit)
            }
            Toggle::OverDrive => {
                let lp = self
                    .paths
                    .legion_platform
                    .as_ref()
                    .ok_or(BackendError::Unsupported)?;
                let target = lp.join("overdrive");
                if !target.exists() {
                    return Err(BackendError::Unsupported);
                }
                Self::write_sysfs(&target, bit)
            }
            Toggle::FanFullSpeed => {
                let target = self.fan_fullspeed_path().ok_or(BackendError::Unsupported)?;
                Self::write_sysfs(&target, bit)
            }
            Toggle::WinKeyLock => {
                let lp = self
                    .paths
                    .legion_platform
                    .as_ref()
                    .ok_or(BackendError::Unsupported)?;
                let target = lp.join("winkey");
                if !target.exists() {
                    return Err(BackendError::Unsupported);
                }
                // Inverted in legion-laptop.c: 0 = WinKey locked, 1 = WinKey enabled.
                Self::write_sysfs(&target, if on { "0" } else { "1" })
            }
            Toggle::TouchpadLock => {
                let lp = self
                    .paths
                    .legion_platform
                    .as_ref()
                    .ok_or(BackendError::Unsupported)?;
                let target = lp.join("touchpad");
                if !target.exists() {
                    return Err(BackendError::Unsupported);
                }
                // Inverted in legion-laptop.c: 0 = Touchpad locked, 1 = Touchpad enabled.
                Self::write_sysfs(&target, if on { "0" } else { "1" })
            }
            Toggle::CameraPower => {
                let ip = self
                    .paths
                    .ideapad_platform
                    .as_ref()
                    .ok_or(BackendError::Unsupported)?;
                let target = ip.join("camera_power");
                if !target.exists() {
                    return Err(BackendError::Unsupported);
                }
                Self::write_sysfs(&target, bit)
            }
            Toggle::LidLogoLight => {
                let led = self
                    .paths
                    .ylogo_led
                    .as_ref()
                    .ok_or(BackendError::Unsupported)?;
                Self::write_sysfs(&led.join("brightness"), bit)
            }
        }
    }

    fn fan_curve(&self) -> Result<FanCurve, BackendError> {
        let hwmon = self
            .paths
            .legion_hwmon
            .as_ref()
            .ok_or(BackendError::Unsupported)?;
        let size_path = hwmon.join("auto_points_size");
        if !size_path.exists() {
            return Err(BackendError::Unsupported);
        }

        let size = read_u32(&size_path)
            .ok_or_else(|| BackendError::Parse("failed to parse auto_points_size".to_string()))?
            as usize;
        if size == 0 || size > MAX_FAN_CURVE_POINTS {
            return Err(BackendError::Parse(format!(
                "invalid auto_points_size: {size}"
            )));
        }

        let mut points = Vec::with_capacity(size);
        for i in 1..=size {
            let pwm1 = read_u32(&hwmon.join(format!("pwm1_auto_point{i}_pwm")))
                .ok_or_else(|| BackendError::Parse(format!("missing pwm1_auto_point{i}_pwm")))?
                .min(255) as u8;
            let pwm2 = read_u32(&hwmon.join(format!("pwm2_auto_point{i}_pwm")))
                .ok_or_else(|| BackendError::Parse(format!("missing pwm2_auto_point{i}_pwm")))?
                .min(255) as u8;

            // Per legion-laptop.c autopoint_show(): *_temp is upper °C, *_temp_hyst is lower °C.
            let cpu_max_c = read_u8_sysfs(&hwmon.join(format!("pwm1_auto_point{i}_temp")))?;
            let cpu_min_c = read_u8_sysfs(&hwmon.join(format!("pwm1_auto_point{i}_temp_hyst")))?;
            let gpu_max_c = read_u8_sysfs(&hwmon.join(format!("pwm2_auto_point{i}_temp")))?;
            let gpu_min_c = read_u8_sysfs(&hwmon.join(format!("pwm2_auto_point{i}_temp_hyst")))?;
            let ic_max_c = read_u8_sysfs(&hwmon.join(format!("pwm3_auto_point{i}_temp")))?;
            let ic_min_c = read_u8_sysfs(&hwmon.join(format!("pwm3_auto_point{i}_temp_hyst")))?;
            let accel = read_u32(&hwmon.join(format!("pwm1_auto_point{i}_accel")))
                .map(|v| v.clamp(2, 5) as u8)
                .unwrap_or(3);
            let decel = read_u32(&hwmon.join(format!("pwm1_auto_point{i}_decel")))
                .map(|v| v.clamp(2, 5) as u8)
                .unwrap_or(3);

            let fan1_rpm =
                decode_pwm_to_rpm(pwm1, self.paths.fan1_max_rpm, self.paths.fancurve_speed_unit);
            let fan2_rpm =
                decode_pwm_to_rpm(pwm2, self.paths.fan2_max_rpm, self.paths.fancurve_speed_unit);

            points.push(FanCurvePoint {
                fan1_rpm,
                fan2_rpm,
                cpu_max_c,
                cpu_min_c,
                gpu_max_c,
                gpu_min_c,
                ic_max_c,
                ic_min_c,
                accel,
                decel,
            });
        }

        Ok(FanCurve { points })
    }

    fn set_fan_curve(&self, curve: &FanCurve) -> Result<(), BackendError> {
        let hwmon = self
            .paths
            .legion_hwmon
            .as_ref()
            .ok_or(BackendError::Unsupported)?;
        let size_path = hwmon.join("auto_points_size");
        if !size_path.exists() {
            return Err(BackendError::Unsupported);
        }

        // Write curve size first so EC table accepts indices 1..=len.
        Self::write_sysfs(&size_path, &curve.points.len().to_string())?;

        for (idx, p) in curve.points.iter().enumerate() {
            let i = idx + 1;
            let pwm1 = encode_rpm_to_pwm(
                p.fan1_rpm,
                self.paths.fan1_max_rpm,
                self.paths.fancurve_speed_unit,
            );
            let pwm2 = encode_rpm_to_pwm(
                p.fan2_rpm,
                self.paths.fan2_max_rpm,
                self.paths.fancurve_speed_unit,
            );

            Self::write_sysfs(&hwmon.join(format!("pwm1_auto_point{i}_pwm")), &pwm1.to_string())?;
            Self::write_sysfs(&hwmon.join(format!("pwm2_auto_point{i}_pwm")), &pwm2.to_string())?;
            Self::write_sysfs(
                &hwmon.join(format!("pwm1_auto_point{i}_temp")),
                &p.cpu_max_c.to_string(),
            )?;
            Self::write_sysfs(
                &hwmon.join(format!("pwm1_auto_point{i}_temp_hyst")),
                &p.cpu_min_c.to_string(),
            )?;
            Self::write_sysfs(
                &hwmon.join(format!("pwm2_auto_point{i}_temp")),
                &p.gpu_max_c.to_string(),
            )?;
            Self::write_sysfs(
                &hwmon.join(format!("pwm2_auto_point{i}_temp_hyst")),
                &p.gpu_min_c.to_string(),
            )?;
            Self::write_sysfs(
                &hwmon.join(format!("pwm3_auto_point{i}_temp")),
                &p.ic_max_c.to_string(),
            )?;
            Self::write_sysfs(
                &hwmon.join(format!("pwm3_auto_point{i}_temp_hyst")),
                &p.ic_min_c.to_string(),
            )?;

            let accel_supported = hwmon.join("pwm1_auto_point1_accel").exists();
            if accel_supported {
                Self::write_sysfs(
                    &hwmon.join(format!("pwm1_auto_point{i}_accel")),
                    &p.accel.to_string(),
                )?;
            }
            let decel_supported = hwmon.join("pwm1_auto_point1_decel").exists();
            if decel_supported {
                Self::write_sysfs(
                    &hwmon.join(format!("pwm1_auto_point{i}_decel")),
                    &p.decel.to_string(),
                )?;
            }
        }

        Ok(())
    }

    fn set_soft_limits(&self, limits: &SoftLimits) -> Result<(), BackendError> {
        let pl1_uw = (limits.cpu_pl1_w as u64) * 1_000_000;
        let pl2_uw = (limits.cpu_pl2_w as u64) * 1_000_000;
        let mut wrote_cpu = false;

        for rapl_dir in [&self.paths.rapl_msr, &self.paths.rapl_mmio]
            .into_iter()
            .flatten()
        {
            let pl1_path = rapl_dir.join("constraint_0_power_limit_uw");
            if pl1_path.exists() {
                Self::write_sysfs(&pl1_path, &pl1_uw.to_string())?;
                wrote_cpu = true;
            }
            let pl2_path = rapl_dir.join("constraint_1_power_limit_uw");
            if pl2_path.exists() {
                Self::write_sysfs(&pl2_path, &pl2_uw.to_string())?;
                wrote_cpu = true;
            }
        }

        if !wrote_cpu {
            return Err(BackendError::Unsupported);
        }

        if let Some(gpu_w) = limits.gpu_w {
            let mut applied_gpu = false;
            if let Some(ref lp) = self.paths.legion_platform {
                let ctgp = lp.join("gpu_ctgp_powerlimit");
                if ctgp.exists()
                    && self.power_mode().ok() == Some(PowerMode::Custom)
                    && Self::write_sysfs(&ctgp, &gpu_w.to_string()).is_ok()
                {
                    applied_gpu = true;
                }
            }
            // Only call nvidia-smi -pl if dGPU is currently Active (never wake D3cold!).
            if !applied_gpu
                && self.allow_external_commands
                && self.read_dgpu_power_state() == DgpuPowerState::Active
            {
                let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
                if state.nvidia_default_pl_w.is_none() {
                    if let Ok(out) = Command::new("nvidia-smi")
                        .args(["--query-gpu=power.default_limit", "--format=csv,noheader,nounits"])
                        .output()
                    {
                        if out.status.success() {
                            if let Ok(w) = String::from_utf8_lossy(&out.stdout)
                                .trim()
                                .parse::<f32>()
                            {
                                state.nvidia_default_pl_w = Some(w.round() as u32);
                            }
                        }
                    }
                }
                if Command::new("nvidia-smi")
                    .args(["-pl", &gpu_w.to_string()])
                    .status()
                    .is_ok_and(|s| s.success())
                {
                    state.nvidia_pl_modified = true;
                }
            }
        }

        Ok(())
    }

    fn clear_soft_limits(&self) -> Result<(), BackendError> {
        let mut restored_any = false;

        if let Some(ref msr) = self.paths.rapl_msr {
            if let Some(pl1) = self.rapl_snapshot.msr_pl1_uw {
                Self::write_sysfs(&msr.join("constraint_0_power_limit_uw"), &pl1.to_string())?;
                restored_any = true;
            }
            if let Some(pl2) = self.rapl_snapshot.msr_pl2_uw {
                Self::write_sysfs(&msr.join("constraint_1_power_limit_uw"), &pl2.to_string())?;
                restored_any = true;
            }
        }

        if let Some(ref mmio) = self.paths.rapl_mmio {
            if let Some(pl1) = self.rapl_snapshot.mmio_pl1_uw {
                Self::write_sysfs(&mmio.join("constraint_0_power_limit_uw"), &pl1.to_string())?;
                restored_any = true;
            }
            if let Some(pl2) = self.rapl_snapshot.mmio_pl2_uw {
                Self::write_sysfs(&mmio.join("constraint_1_power_limit_uw"), &pl2.to_string())?;
                restored_any = true;
            }
        }

        if let (Some(ref lp), Some(orig_ctgp)) =
            (&self.paths.legion_platform, self.rapl_snapshot.gpu_ctgp_w)
        {
            let ctgp = lp.join("gpu_ctgp_powerlimit");
            if ctgp.exists() && self.power_mode().ok() == Some(PowerMode::Custom) {
                let _ = Self::write_sysfs(&ctgp, &orig_ctgp.to_string());
            }
        }

        if self.allow_external_commands {
            let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
            if state.nvidia_pl_modified && self.read_dgpu_power_state() == DgpuPowerState::Active {
                if let Some(default_pl) = state.nvidia_default_pl_w {
                    let _ = Command::new("nvidia-smi")
                        .args(["-pl", &default_pl.to_string()])
                        .status();
                }
                state.nvidia_pl_modified = false;
            }
        }

        if !restored_any && !self.capabilities.soft_limits_cpu {
            return Err(BackendError::Unsupported);
        }

        Ok(())
    }

    fn keyboard_backlight(&self) -> Result<KeyboardBacklight, BackendError> {
        let led = self
            .paths
            .kbd_backlight_led
            .as_ref()
            .ok_or(BackendError::Unsupported)?;
        let brightness = read_u32(&led.join("brightness"))
            .ok_or_else(|| BackendError::Parse("failed to read kbd_backlight brightness".to_string()))?;
        Ok(match brightness {
            0 => KeyboardBacklight::Off,
            1 => KeyboardBacklight::Low,
            _ => KeyboardBacklight::High,
        })
    }

    fn set_keyboard_backlight(&self, level: KeyboardBacklight) -> Result<(), BackendError> {
        let led = self
            .paths
            .kbd_backlight_led
            .as_ref()
            .ok_or(BackendError::Unsupported)?;
        let val = match level {
            KeyboardBacklight::Off => "0",
            KeyboardBacklight::Low => "1",
            KeyboardBacklight::High => "2",
        };
        Self::write_sysfs(&led.join("brightness"), val)
    }

    fn gpu_mode(&self) -> Result<GpuWorkingMode, BackendError> {
        let lp = self
            .paths
            .legion_platform
            .as_ref()
            .ok_or(BackendError::Unsupported)?;
        let igpu_path = lp.join("igpumode");
        let gsync_path = lp.join("gsync");
        if !igpu_path.exists() && !gsync_path.exists() {
            return Err(BackendError::Unsupported);
        }

        if igpu_path.exists() {
            if let Some(1) = read_u32(&igpu_path) {
                return Ok(GpuWorkingMode::HybridIgpuOnly);
            }
        }
        if gsync_path.exists() {
            return match read_u32(&gsync_path) {
                Some(0) => Ok(GpuWorkingMode::DedicatedGpu),
                Some(_) => Ok(GpuWorkingMode::Hybrid),
                None => Err(BackendError::Parse("failed to parse gsync".to_string())),
            };
        }

        Ok(GpuWorkingMode::Hybrid)
    }

    fn set_gpu_mode(&self, mode: GpuWorkingMode) -> Result<(), BackendError> {
        let lp = self
            .paths
            .legion_platform
            .as_ref()
            .ok_or(BackendError::Unsupported)?;
        let igpu_path = lp.join("igpumode");
        let gsync_path = lp.join("gsync");
        if !igpu_path.exists() && !gsync_path.exists() {
            return Err(BackendError::Unsupported);
        }

        match mode {
            GpuWorkingMode::DedicatedGpu => {
                if !gsync_path.exists() {
                    return Err(BackendError::Unsupported);
                }
                if igpu_path.exists() {
                    let _ = Self::write_sysfs(&igpu_path, "0");
                }
                Self::write_sysfs(&gsync_path, "0")
            }
            GpuWorkingMode::Hybrid => {
                if igpu_path.exists() {
                    Self::write_sysfs(&igpu_path, "0")?;
                }
                if gsync_path.exists() {
                    Self::write_sysfs(&gsync_path, "1")?;
                }
                Ok(())
            }
            GpuWorkingMode::HybridIgpuOnly => {
                if !igpu_path.exists() {
                    return Err(BackendError::Unsupported);
                }
                if gsync_path.exists() {
                    let _ = Self::write_sysfs(&gsync_path, "1");
                }
                Self::write_sysfs(&igpu_path, "1")
            }
        }
    }
}

// ============================================================================
// Discovery & Helper Functions
// ============================================================================

fn join_root(root: &Path, abs: &str) -> PathBuf {
    root.join(abs.trim_start_matches('/'))
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn read_u32(path: &Path) -> Option<u32> {
    read_trimmed(path)?.parse::<u32>().ok()
}

fn read_u64(path: &Path) -> Option<u64> {
    read_trimmed(path)?.parse::<u64>().ok()
}

fn read_i64(path: &Path) -> Option<i64> {
    read_trimmed(path)?.parse::<i64>().ok()
}

fn read_u8_sysfs(path: &Path) -> Result<u8, BackendError> {
    let val = read_u32(path)
        .ok_or_else(|| BackendError::Parse(format!("failed to parse {}", path.display())))?;
    u8::try_from(val)
        .map_err(|_| BackendError::Parse(format!("out of u8 range at {}: {val}", path.display())))
}

fn round_1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

fn round_2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn sorted_dir_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    paths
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

fn discover_paths(root: &Path) -> DiscoveredPaths {
    // 1. legion_platform: prefer Kernel >= 7.0 `legion`, fallback `PNP0C09:00` if legion attrs exist
    let legion_primary = join_root(root, "/sys/bus/platform/devices/legion");
    let legion_fallback = join_root(root, "/sys/bus/platform/devices/PNP0C09:00");
    let legion_platform = if legion_primary.is_dir() {
        Some(legion_primary)
    } else if legion_fallback.is_dir() && has_legion_platform_marker(&legion_fallback) {
        Some(legion_fallback)
    } else {
        None
    };

    // 2. ideapad_platform: scan VPC2004:*
    let ideapad_platform = sorted_dir_entries(&join_root(root, "/sys/bus/platform/devices"))
        .into_iter()
        .find(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with("VPC2004:"))
                .unwrap_or(false)
        });

    // 3. platform_profile: prefer /sys/class/platform-profile/platform-profile-* with
    //    name in ["lenovo-wmi-gamezone", "legion"], fallback /sys/firmware/acpi/platform_profile
    let mut platform_profile_file = None;
    let mut platform_profile_choices = Vec::new();
    let mut platform_profile_driver = None;

    let pp_class_dir = join_root(root, "/sys/class/platform-profile");
    let pp_candidates: Vec<(PathBuf, String)> = sorted_dir_entries(&pp_class_dir)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with("platform-profile-"))
                .unwrap_or(false)
                && p.join("profile").exists()
        })
        .map(|p| {
            let name = read_trimmed(&p.join("name")).unwrap_or_default();
            (p, name)
        })
        .collect();

    let chosen_pp = pp_candidates
        .iter()
        .find(|(_, name)| name == "lenovo-wmi-gamezone" || name == "legion")
        .or_else(|| pp_candidates.first());

    if let Some((dir, name)) = chosen_pp {
        platform_profile_file = Some(dir.join("profile"));
        if !name.is_empty() {
            platform_profile_driver = Some(name.clone());
        }
        if let Some(choices) = read_trimmed(&dir.join("choices")) {
            platform_profile_choices = choices.split_whitespace().map(str::to_string).collect();
        }
    } else {
        let acpi_pp = join_root(root, "/sys/firmware/acpi/platform_profile");
        if acpi_pp.exists() {
            platform_profile_file = Some(acpi_pp);
            if let Some(choices) =
                read_trimmed(&join_root(root, "/sys/firmware/acpi/platform_profile_choices"))
            {
                platform_profile_choices =
                    choices.split_whitespace().map(str::to_string).collect();
            }
        }
    }

    // 4. hwmon dynamic scan by `name`
    let mut legion_hwmon = None;
    let mut coretemp_hwmon = None;
    let mut nvme_hwmon = None;
    for dir in sorted_dir_entries(&join_root(root, "/sys/class/hwmon")) {
        let Some(name) = read_trimmed(&dir.join("name")) else {
            continue;
        };
        match name.as_str() {
            "legion_hwmon" if legion_hwmon.is_none() => legion_hwmon = Some(dir),
            "coretemp" if coretemp_hwmon.is_none() => coretemp_hwmon = Some(dir),
            "nvme" if nvme_hwmon.is_none() => nvme_hwmon = Some(dir),
            _ => {}
        }
    }

    // 5. power_supply dynamic scan by `type`
    let mut ac_supply = None;
    let mut battery_supply = None;
    for dir in sorted_dir_entries(&join_root(root, "/sys/class/power_supply")) {
        let Some(kind) = read_trimmed(&dir.join("type")) else {
            continue;
        };
        match kind.as_str() {
            "Mains" if ac_supply.is_none() => ac_supply = Some(dir),
            "Battery" if battery_supply.is_none() => battery_supply = Some(dir),
            _ => {}
        }
    }

    // 6. RAPL powercap domains
    let msr_dir = join_root(root, "/sys/class/powercap/intel-rapl:0");
    let rapl_msr = msr_dir.is_dir().then_some(msr_dir);
    let mmio_dir = join_root(root, "/sys/class/powercap/intel-rapl-mmio:0");
    let rapl_mmio = mmio_dir.is_dir().then_some(mmio_dir);

    // 7. LEDs (white keyboard backlight + lid Y-logo)
    let leds_dir = join_root(root, "/sys/class/leds");
    let kbd_primary = leds_dir.join("platform::kbd_backlight");
    let kbd_backlight_led = if kbd_primary.join("brightness").exists() {
        Some(kbd_primary)
    } else {
        sorted_dir_entries(&leds_dir).into_iter().find(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().contains("kbd_backlight"))
                .unwrap_or(false)
                && p.join("brightness").exists()
        })
    };

    let ylogo_primary = leds_dir.join("platform::ylogo");
    let ylogo_led = ylogo_primary
        .join("brightness")
        .exists()
        .then_some(ylogo_primary);

    // 8. NVIDIA dGPU PCI device (vendor 0x10de, class 0x0300* or 0x0302*)
    let dgpu_pci = sorted_dir_entries(&join_root(root, "/sys/bus/pci/devices"))
        .into_iter()
        .find(|dir| {
            let vendor_ok = read_trimmed(&dir.join("vendor"))
                .is_some_and(|v| v.eq_ignore_ascii_case("0x10de"));
            let class_ok = read_trimmed(&dir.join("class")).is_some_and(|c| {
                let lower = c.to_ascii_lowercase();
                lower.starts_with("0x0300") || lower.starts_with("0x0302")
            });
            vendor_ok && class_ok
        });

    // 9. Fan curve speed unit & max RPM (verified from LLLRefs/kernel_module/legion-laptop.c)
    let fancurve_speed_unit = legion_platform
        .as_ref()
        .and_then(|lp| read_trimmed(&lp.join("fancurve_speed_unit")))
        .map(|s| match s.as_str() {
            "percent" => FanCurveSpeedUnit::Percent,
            "level" => FanCurveSpeedUnit::Level,
            _ => FanCurveSpeedUnit::RpmHundred,
        })
        .unwrap_or(FanCurveSpeedUnit::RpmHundred);

    let fan1_max_rpm = legion_hwmon
        .as_ref()
        .and_then(|h| read_u32(&h.join("fan1_max")))
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_MAX_RPM);
    let fan2_max_rpm = legion_hwmon
        .as_ref()
        .and_then(|h| read_u32(&h.join("fan2_max")))
        .filter(|&v| v > 0)
        .unwrap_or(fan1_max_rpm);

    DiscoveredPaths {
        legion_platform,
        ideapad_platform,
        platform_profile_file,
        platform_profile_choices,
        platform_profile_driver,
        legion_hwmon,
        coretemp_hwmon,
        nvme_hwmon,
        ac_supply,
        battery_supply,
        rapl_msr,
        rapl_mmio,
        kbd_backlight_led,
        ylogo_led,
        dgpu_pci,
        fancurve_speed_unit,
        fan1_max_rpm,
        fan2_max_rpm,
    }
}

fn build_capabilities(paths: &DiscoveredPaths, model_name: String) -> Capabilities {
    let lp_has = |attr: &str| {
        paths
            .legion_platform
            .as_ref()
            .is_some_and(|p| p.join(attr).exists())
    };
    let ip_has = |attr: &str| {
        paths
            .ideapad_platform
            .as_ref()
            .is_some_and(|p| p.join(attr).exists())
    };
    let hw_has = |attr: &str| {
        paths
            .legion_hwmon
            .as_ref()
            .is_some_and(|p| p.join(attr).exists())
    };

    let custom_mode = lp_has("powermode")
        || paths
            .platform_profile_choices
            .iter()
            .any(|c| c == "custom");
    let soft_limits_cpu = [&paths.rapl_msr, &paths.rapl_mmio]
        .into_iter()
        .flatten()
        .any(|d| d.join("constraint_0_power_limit_uw").exists());
    let soft_limits_gpu = paths.dgpu_pci.is_some() || lp_has("gpu_ctgp_powerlimit");
    let fan_curve = hw_has("auto_points_size") && hw_has("pwm1_auto_point1_pwm");
    let mini_fan_curve = hw_has("minifancurve");
    let conservation = lp_has("battery_conservation") || ip_has("conservation_mode");
    let rapid_charge = lp_has("rapidcharge");
    let fn_lock = ip_has("fn_lock") || lp_has("fn_lock");
    let usb_always_on = ip_has("usb_charging");
    let keyboard_backlight = paths.kbd_backlight_led.is_some();
    let gpu_mode = lp_has("gsync") || lp_has("igpumode");
    let overdrive = lp_has("overdrive");
    let fan_full_speed = lp_has("fan_fullspeed") || lp_has("fan_maxspeed");
    let win_key_lock = lp_has("winkey");
    let touchpad_lock = lp_has("touchpad");
    let camera_power = ip_has("camera_power");
    let lid_logo_light = paths.ylogo_led.is_some();
    let dgpu_control = paths.dgpu_pci.is_some();

    Capabilities {
        custom_mode,
        soft_limits_cpu,
        soft_limits_gpu,
        fan_curve,
        mini_fan_curve,
        conservation,
        rapid_charge,
        fn_lock,
        usb_always_on,
        keyboard_backlight,
        gpu_mode,
        model_name,
        overdrive,
        fan_full_speed,
        win_key_lock,
        touchpad_lock,
        camera_power,
        lid_logo_light,
        dgpu_control,
    }
}

fn snapshot_power_limits(paths: &DiscoveredPaths) -> RaplSnapshot {
    let mut snap = RaplSnapshot::default();
    let (fw_pl1_uw, fw_pl2_uw) = if let Some(ref lp) = paths.legion_platform {
        let pl1 = read_u64(&lp.join("cpu_longterm_powerlimit"))
            .filter(|&w| (15..=200).contains(&w))
            .map(|w| w * 1_000_000);
        let pl2 = read_u64(&lp.join("cpu_shortterm_powerlimit"))
            .filter(|&w| (15..=250).contains(&w))
            .map(|w| w * 1_000_000);
        (pl1, pl2)
    } else {
        (None, None)
    };

    let resolve_domain = |dir: &Path| -> (Option<u64>, Option<u64>) {
        let cur_pl1 = read_u64(&dir.join("constraint_0_power_limit_uw"));
        let max_pl1 = read_u64(&dir.join("constraint_0_max_power_uw")).filter(|&v| v > 0);
        let pl1 = cur_pl1.map(|cur| {
            cur.max(max_pl1.unwrap_or(0))
                .max(fw_pl1_uw.unwrap_or(0))
        });

        let cur_pl2 = read_u64(&dir.join("constraint_1_power_limit_uw"));
        let max_pl2 = read_u64(&dir.join("constraint_1_max_power_uw")).filter(|&v| v > 0);
        let pl2 = cur_pl2.map(|cur| {
            cur.max(max_pl2.unwrap_or(0))
                .max(fw_pl2_uw.unwrap_or(0))
                .max(pl1.unwrap_or(0))
        });
        (pl1, pl2)
    };

    if let Some(ref msr) = paths.rapl_msr {
        let (pl1, pl2) = resolve_domain(msr);
        snap.msr_pl1_uw = pl1;
        snap.msr_pl2_uw = pl2;
    }
    if let Some(ref mmio) = paths.rapl_mmio {
        let (pl1, pl2) = resolve_domain(mmio);
        snap.mmio_pl1_uw = pl1;
        snap.mmio_pl2_uw = pl2;
    }
    if let Some(ref lp) = paths.legion_platform {
        snap.gpu_ctgp_w = read_u32(&lp.join("gpu_ctgp_powerlimit"));
    }
    snap
}

fn detect_drivers(root: &Path, paths: &DiscoveredPaths) -> Vec<String> {
    let mut found = HashSet::new();
    let candidates = [
        "legion_laptop",
        "ideapad_laptop",
        "lenovo_wmi_gamezone",
        "lenovo_wmi_other",
        "nvidia",
    ];
    for drv in candidates {
        if join_root(root, &format!("/sys/module/{drv}")).is_dir() {
            found.insert(drv.to_string());
        }
    }
    if paths.legion_platform.is_some() || paths.legion_hwmon.is_some() {
        found.insert("legion_laptop".to_string());
    }
    if paths.ideapad_platform.is_some() {
        found.insert("ideapad_laptop".to_string());
    }
    if paths.platform_profile_driver.as_deref() == Some("lenovo-wmi-gamezone") {
        found.insert("lenovo_wmi_gamezone".to_string());
    }

    let mut list: Vec<String> = found.into_iter().collect();
    list.sort();
    list
}

fn read_coretemp_package_c(coretemp_dir: &Path) -> Option<f32> {
    for entry in sorted_dir_entries(coretemp_dir) {
        let Some(name) = entry.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if let Some(prefix) = name.strip_suffix("_label") {
            if let Some(label) = read_trimmed(&entry) {
                if label.contains("Package id 0") {
                    if let Some(mc) = read_i64(&coretemp_dir.join(format!("{prefix}_input"))) {
                        return Some((mc as f32) / 1000.0);
                    }
                }
            }
        }
    }
    read_i64(&coretemp_dir.join("temp1_input")).map(|mc| (mc as f32) / 1000.0)
}

fn parse_bracketed_choice(raw: &str) -> (Option<String>, bool) {
    let mut active = None;
    let mut has_powersupersave = false;
    for tok in raw.split_whitespace() {
        let clean = if let Some(inner) = tok.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            active = Some(inner.to_string());
            inner
        } else {
            tok
        };
        if clean == "powersupersave" {
            has_powersupersave = true;
        }
    }
    (active, has_powersupersave)
}

fn snapshot_battery_optimizer(root: &Path) -> BatteryOptimizerSnapshot {
    let aspm_path = join_root(root, "/sys/module/pcie_aspm/parameters/policy");
    let aspm_policy = read_trimmed(&aspm_path).and_then(|raw| {
        let (active, has_pss) = parse_bracketed_choice(&raw);
        active.map(|orig| (aspm_path, orig, has_pss))
    });

    let nmi_path = join_root(root, "/proc/sys/kernel/nmi_watchdog");
    let nmi_watchdog = read_trimmed(&nmi_path)
        .filter(|s| !s.is_empty())
        .map(|orig| (nmi_path, orig));

    let dirty_path = join_root(root, "/proc/sys/vm/dirty_writeback_centisecs");
    let dirty_writeback = read_trimmed(&dirty_path)
        .filter(|s| !s.is_empty())
        .map(|orig| (dirty_path, orig));

    let hwp_path = join_root(root, "/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost");
    let hwp_dynamic_boost = read_trimmed(&hwp_path)
        .filter(|s| !s.is_empty())
        .map(|orig| {
            // If daemon started while on battery (hwp_dynamic_boost=0), still restore 1 on AC.
            let ac_restore = if orig == "0" {
                "1".to_string()
            } else {
                orig
            };
            (hwp_path, ac_restore)
        });

    let mut epp_entries = Vec::new();
    for cpu_dir in sorted_dir_entries(&join_root(root, "/sys/devices/system/cpu")) {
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
        let Some(raw_orig) = read_trimmed(&epp_path).filter(|s| !s.is_empty()) else {
            continue;
        };
        let avail_path = cpu_dir.join("cpufreq/energy_performance_available_preferences");
        let avail = read_trimmed(&avail_path).unwrap_or_default();
        let has_power = avail.split_whitespace().any(|t| t == "power");
        let has_bal_perf = avail.split_whitespace().any(|t| t == "balance_performance");
        let ac_restore = if raw_orig == "power" && has_bal_perf {
            "balance_performance".to_string()
        } else {
            raw_orig
        };
        epp_entries.push((epp_path, ac_restore, has_power));
    }

    let pcore_max_freq_entries = read_trimmed(&join_root(root, "/sys/devices/cpu_core/cpus"))
        .map(|spec| parse_cpu_list(&spec))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|cpu_id| {
            let path = join_root(
                root,
                &format!("/sys/devices/system/cpu/cpu{cpu_id}/cpufreq/scaling_max_freq"),
            );
            let hw_max_path = join_root(
                root,
                &format!("/sys/devices/system/cpu/cpu{cpu_id}/cpufreq/cpuinfo_max_freq"),
            );
            // Prefer hardware cpuinfo_max_freq so starting the daemon while TLP has
            // no_turbo=1 (scaling_max_freq=2.3GHz) never poisons the AC restore ceiling.
            let ac_restore = read_trimmed(&hw_max_path)
                .filter(|s| s.parse::<u64>().is_ok())
                .or_else(|| read_trimmed(&path).filter(|s| s.parse::<u64>().is_ok()))?;
            if !path.exists() {
                return None;
            }
            Some((path, ac_restore))
        })
        .collect();

    BatteryOptimizerSnapshot {
        aspm_policy,
        nmi_watchdog,
        dirty_writeback,
        hwp_dynamic_boost,
        epp_entries,
        pcore_max_freq_entries,
    }
}

fn parse_cpu_list(spec: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((start_s, end_s)) = part.split_once('-') {
            if let (Ok(start), Ok(end)) = (
                start_s.trim().parse::<u32>(),
                end_s.trim().parse::<u32>(),
            ) {
                if start <= end && end.saturating_sub(start) < 1024 {
                    out.extend(start..=end);
                }
            }
        } else if let Ok(id) = part.parse::<u32>() {
            out.push(id);
        }
    }
    out
}

fn read_pci_driver_name(pci_dir: &Path) -> Option<String> {
    let target = fs::read_link(pci_dir.join("driver")).ok()?;
    target
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
}

fn dgpu_has_connected_display(pci_dir: &Path) -> bool {
    let drm_dir = pci_dir.join("drm");
    for card in sorted_dir_entries(&drm_dir) {
        let Some(card_name) = card.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !card_name.starts_with("card") || card_name.contains('-') {
            continue;
        }
        let prefix = format!("{card_name}-");
        for entry in sorted_dir_entries(&card) {
            let Some(name) = entry.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with(&prefix) {
                continue;
            }
            if read_trimmed(&entry.join("status")).as_deref() == Some("connected") {
                return true;
            }
        }
    }
    false
}

fn dgpu_sibling_audio_paths(pci_dir: &Path) -> Vec<PathBuf> {
    let Some(parent) = pci_dir.parent() else {
        return Vec::new();
    };
    let Some(slot_name) = pci_dir.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let Some((slot_prefix, _func)) = slot_name.rsplit_once('.') else {
        return Vec::new();
    };
    sorted_dir_entries(parent)
        .into_iter()
        .filter(|entry| {
            entry != pci_dir
                && entry
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|name| name.rsplit_once('.'))
                    .is_some_and(|(prefix, _)| prefix == slot_prefix)
        })
        .collect()
}

fn dgpu_parent_bridge_path(pci_dir: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(pci_dir).ok()?;
    let parent = real.parent()?;
    (parent.join("vendor").exists() && parent.join("power/control").exists())
        .then(|| parent.to_path_buf())
}

fn is_protected_dgpu_process(name: &str) -> bool {
    let base = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| name.to_ascii_lowercase());
    PROTECTED_DGPU_PROCESSES.iter().any(|&p| p == base)
}

/// Encodes target fan RPM into `legion_hwmon` `pwm{1,2}_auto_point{i}_pwm` (`0..=255`).
///
/// Verified against `LLLRefs/kernel_module/legion-laptop.c` (`fancurve_set_speed_pwm`):
/// for `FAN_SPEED_UNIT_RPM_HUNDRED`, the kernel computes:
/// `speed_hundred = clamp((pwm * max_rpm + 25499) / 25500, 0, 255)`.
/// Using `pwm = floor(rpm * 255 / max_rpm)` gives an exact lossless roundtrip for
/// every 100-RPM step.
fn encode_rpm_to_pwm(rpm: u16, max_rpm: u32, unit: FanCurveSpeedUnit) -> u8 {
    if rpm == 0 {
        return 0;
    }
    let max_r = max_rpm.max(1);
    match unit {
        FanCurveSpeedUnit::RpmHundred => (((rpm as u32) * 255) / max_r).min(255) as u8,
        FanCurveSpeedUnit::Percent | FanCurveSpeedUnit::Level => {
            (((rpm as u32) * 255 + (max_r / 2)) / max_r).min(255) as u8
        }
    }
}

/// Decodes `legion_hwmon` `pwm{1,2}_auto_point{i}_pwm` (`0..=255`) back to RPM.
///
/// Verified against `LLLRefs/kernel_module/legion-laptop.c` (`fancurve_get_speed_pwm`):
/// `pwm = speed_hundred * 255 * 100 / max_rpm`, inverted cleanly by ceiling division.
fn decode_pwm_to_rpm(pwm: u8, max_rpm: u32, unit: FanCurveSpeedUnit) -> u16 {
    if pwm == 0 {
        return 0;
    }
    match unit {
        FanCurveSpeedUnit::RpmHundred => {
            let speed_hundred = ((pwm as u32) * max_rpm).div_ceil(25_500);
            (speed_hundred * 100).min(10_000) as u16
        }
        FanCurveSpeedUnit::Percent | FanCurveSpeedUnit::Level => {
            (((pwm as u32) * max_rpm + 127) / 255).min(10_000) as u16
        }
    }
}

fn parse_semver_tuple(raw: &str) -> Option<(u32, u32, u32)> {
    for token in raw.split(|c: char| !c.is_ascii_digit() && c != '.') {
        let parts: Vec<&str> = token.split('.').filter(|s| !s.is_empty()).collect();
        if parts.len() >= 2 {
            let major = parts[0].parse::<u32>().ok()?;
            let minor = parts[1].parse::<u32>().ok()?;
            let patch = parts.get(2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            return Some((major, minor, patch));
        }
    }
    None
}

fn semver_is_less_than(raw: &str, target: (u32, u32, u32)) -> bool {
    parse_semver_tuple(raw).is_some_and(|v| v < target)
}

fn is_systemd_service_active(service: &str) -> bool {
    Command::new("systemctl")
        .args(["is-active", "--quiet", service])
        .status()
        .is_ok_and(|s| s.success())
}

fn detect_conflicting_services_live() -> Vec<ConflictingService> {
    let mut conflicts = Vec::new();

    if is_systemd_service_active("thermald") {
        let ver_str = Command::new("thermald")
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());

        let needs_flag = match ver_str.as_deref() {
            Some(v) => semver_is_less_than(v, (2, 5, 14)),
            None => true,
        };
        if needs_flag {
            conflicts.push(ConflictingService {
                name: "thermald".to_string(),
                version: ver_str,
                reason: "thermald < 2.5.14 conflicts with RAPL soft power limits on J2CN firmware (upgrade to >= 2.5.14 or disable)"
                    .to_string(),
            });
        }
    }

    for (svc, reason) in [
        (
            "power-profiles-daemon",
            "power-profiles-daemon writes platform_profile and may race with legion-daemon power mode control",
        ),
        (
            "tlp",
            "TLP manages battery conservation and power policies and may conflict with legion-daemon",
        ),
        (
            "legiond",
            "legiond controls the same Legion EC/WMI attributes and fan curve as legion-daemon",
        ),
        (
            "nvidia-persistenced",
            "nvidia-persistenced keeps the NVIDIA dGPU awake in D0 24/7, blocking D3cold sleep on battery",
        ),
    ] {
        if is_systemd_service_active(svc) {
            conflicts.push(ConflictingService {
                name: svc.to_string(),
                version: None,
                reason: reason.to_string(),
            });
        }
    }

    conflicts
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockSysfsGuard {
        root: PathBuf,
    }

    impl MockSysfsGuard {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir().join(format!(
                "legion_sysfs_{name}_{}_{}",
                std::process::id(),
                nanos
            ));
            fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn write(&self, rel_abs: &str, content: &str) {
            let path = join_root(&self.root, rel_abs);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, content).unwrap();
        }

        fn read(&self, rel_abs: &str) -> String {
            fs::read_to_string(join_root(&self.root, rel_abs))
                .unwrap()
                .trim()
                .to_string()
        }

        /// Populates a realistic Kernel 7.0 Legion Y9000P IAH7H (82RF, J2CN61WW) sysfs tree.
        fn populate_j2cn_kernel7(&self, include_legion: bool, dgpu_runtime: Option<&str>) {
            // DMI + kernel release
            self.write("/sys/devices/virtual/dmi/id/product_version", "Legion Y9000P IAH7H\n");
            self.write("/sys/devices/virtual/dmi/id/product_name", "82RF\n");
            self.write("/sys/devices/virtual/dmi/id/bios_version", "J2CN61WW\n");
            self.write("/proc/sys/kernel/osrelease", "7.0.0-48-generic\n");
            self.write(
                "/proc/stat",
                "cpu  1000 0 500 8500 100 0 0 0 0 0\n",
            );
            self.write(
                "/proc/meminfo",
                "MemTotal:       16384000 kB\nMemFree:         4000000 kB\nMemAvailable:    8192000 kB\n",
            );
            self.write(
                "/sys/devices/system/cpu/cpufreq/policy0/scaling_cur_freq",
                "3200000\n",
            );

            // Kernel 7.0 platform-profile class (lenovo-wmi-gamezone)
            self.write("/sys/class/platform-profile/platform-profile-0/name", "lenovo-wmi-gamezone\n");
            self.write(
                "/sys/class/platform-profile/platform-profile-0/choices",
                "low-power balanced performance custom\n",
            );
            self.write("/sys/class/platform-profile/platform-profile-0/profile", "balanced\n");

            // ideapad_laptop (VPC2004:00)
            self.write("/sys/bus/platform/devices/VPC2004:00/conservation_mode", "0\n");
            self.write("/sys/bus/platform/devices/VPC2004:00/fn_lock", "1\n");
            self.write("/sys/bus/platform/devices/VPC2004:00/usb_charging", "1\n");
            self.write("/sys/bus/platform/devices/VPC2004:00/camera_power", "0\n");
            fs::create_dir_all(join_root(&self.root, "/sys/module/ideapad_laptop")).unwrap();
            fs::create_dir_all(join_root(&self.root, "/sys/module/lenovo_wmi_gamezone")).unwrap();

            // LEDs
            self.write("/sys/class/leds/platform::kbd_backlight/brightness", "1\n");

            // Hwmon: coretemp + nvme
            self.write("/sys/class/hwmon/hwmon2/name", "nvme\n");
            self.write("/sys/class/hwmon/hwmon2/temp1_input", "41000\n");
            self.write("/sys/class/hwmon/hwmon3/name", "coretemp\n");
            self.write("/sys/class/hwmon/hwmon3/temp1_label", "Package id 0\n");
            self.write("/sys/class/hwmon/hwmon3/temp1_input", "54000\n");

            // Power supplies: ADP0 + BAT0
            self.write("/sys/class/power_supply/ADP0/type", "Mains\n");
            self.write("/sys/class/power_supply/ADP0/online", "1\n");
            self.write("/sys/class/power_supply/BAT0/type", "Battery\n");
            self.write("/sys/class/power_supply/BAT0/status", "Full\n");
            self.write("/sys/class/power_supply/BAT0/capacity", "100\n");
            self.write("/sys/class/power_supply/BAT0/energy_now", "72100000\n");
            self.write("/sys/class/power_supply/BAT0/energy_full", "72100000\n");
            self.write("/sys/class/power_supply/BAT0/energy_full_design", "80000000\n");
            self.write("/sys/class/power_supply/BAT0/voltage_now", "17208000\n");
            self.write("/sys/class/power_supply/BAT0/power_now", "0\n");
            self.write("/sys/class/power_supply/BAT0/cycle_count", "225\n");

            // RAPL MSR + MMIO
            self.write("/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw", "200000000\n");
            self.write("/sys/class/powercap/intel-rapl:0/constraint_1_power_limit_uw", "135000000\n");
            self.write("/sys/class/powercap/intel-rapl:0/energy_uj", "100000000\n");
            self.write("/sys/class/powercap/intel-rapl:0/max_energy_range_uj", "262143328850\n");
            self.write("/sys/class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw", "70000000\n");
            self.write("/sys/class/powercap/intel-rapl-mmio:0/constraint_1_power_limit_uw", "80000000\n");

            if include_legion {
                // Kernel >= 7.0 platform device path: /sys/bus/platform/devices/legion
                self.write("/sys/bus/platform/devices/legion/powermode", "2\n");
                self.write("/sys/bus/platform/devices/legion/isacfitforoc", "1\n");
                self.write("/sys/bus/platform/devices/legion/battery_conservation", "0\n");
                self.write("/sys/bus/platform/devices/legion/rapidcharge", "0\n");
                self.write("/sys/bus/platform/devices/legion/overdrive", "0\n");
                self.write("/sys/bus/platform/devices/legion/fan_fullspeed", "0\n");
                // winkey/touchpad: 1 = enabled (NOT locked)
                self.write("/sys/bus/platform/devices/legion/winkey", "1\n");
                self.write("/sys/bus/platform/devices/legion/touchpad", "1\n");
                self.write("/sys/bus/platform/devices/legion/gsync", "1\n");
                self.write("/sys/bus/platform/devices/legion/igpumode", "0\n");
                self.write("/sys/bus/platform/devices/legion/fancurve_speed_unit", "rpm\n");
                self.write("/sys/class/leds/platform::ylogo/brightness", "1\n");
                fs::create_dir_all(join_root(&self.root, "/sys/module/legion_laptop")).unwrap();

                // legion_hwmon at arbitrary index hwmon7 (proving dynamic discovery!)
                self.write("/sys/class/hwmon/hwmon7/name", "legion_hwmon\n");
                self.write("/sys/class/hwmon/hwmon7/temp1_input", "58000\n");
                self.write("/sys/class/hwmon/hwmon7/temp2_input", "47000\n");
                self.write("/sys/class/hwmon/hwmon7/temp3_input", "39000\n");
                self.write("/sys/class/hwmon/hwmon7/fan1_input", "2100\n");
                self.write("/sys/class/hwmon/hwmon7/fan2_input", "2200\n");
                self.write("/sys/class/hwmon/hwmon7/fan1_max", "10000\n");
                self.write("/sys/class/hwmon/hwmon7/fan2_max", "10000\n");
                self.write("/sys/class/hwmon/hwmon7/minifancurve", "1\n");
                self.write("/sys/class/hwmon/hwmon7/auto_points_size", "2\n");
                // Point 1: 0 RPM, CPU 0..50, GPU 0..50, IC 0..40, accel=3, decel=3
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point1_pwm", "0\n");
                self.write("/sys/class/hwmon/hwmon7/pwm2_auto_point1_pwm", "0\n");
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point1_temp", "50\n");
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point1_temp_hyst", "0\n");
                self.write("/sys/class/hwmon/hwmon7/pwm2_auto_point1_temp", "50\n");
                self.write("/sys/class/hwmon/hwmon7/pwm2_auto_point1_temp_hyst", "0\n");
                self.write("/sys/class/hwmon/hwmon7/pwm3_auto_point1_temp", "40\n");
                self.write("/sys/class/hwmon/hwmon7/pwm3_auto_point1_temp_hyst", "0\n");
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point1_accel", "3\n");
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point1_decel", "3\n");
                // Point 2: 4000 RPM (pwm = 4000*255/10000 = 102), CPU 50..127, GPU 50..127, IC 40..127
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point2_pwm", "102\n");
                self.write("/sys/class/hwmon/hwmon7/pwm2_auto_point2_pwm", "102\n");
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point2_temp", "127\n");
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point2_temp_hyst", "50\n");
                self.write("/sys/class/hwmon/hwmon7/pwm2_auto_point2_temp", "127\n");
                self.write("/sys/class/hwmon/hwmon7/pwm2_auto_point2_temp_hyst", "50\n");
                self.write("/sys/class/hwmon/hwmon7/pwm3_auto_point2_temp", "127\n");
                self.write("/sys/class/hwmon/hwmon7/pwm3_auto_point2_temp_hyst", "40\n");
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point2_accel", "2\n");
                self.write("/sys/class/hwmon/hwmon7/pwm1_auto_point2_decel", "2\n");
            }

            if let Some(rt_status) = dgpu_runtime {
                self.write("/sys/bus/pci/devices/0000:01:00.0/vendor", "0x10de\n");
                self.write("/sys/bus/pci/devices/0000:01:00.0/class", "0x030000\n");
                self.write(
                    "/sys/bus/pci/devices/0000:01:00.0/power/runtime_status",
                    &format!("{rt_status}\n"),
                );
            }
        }
    }

    impl Drop for MockSysfsGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn full_j2cn_kernel7_discovery_telemetry_controls_and_fancurve() {
        let sysfs = MockSysfsGuard::new("full_j2cn");
        sysfs.populate_j2cn_kernel7(true, Some("suspended"));

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();
        let caps = backend.capabilities();
        assert_eq!(caps.model_name, "Legion Y9000P IAH7H");
        assert!(caps.custom_mode);
        assert!(caps.soft_limits_cpu);
        assert!(caps.soft_limits_gpu);
        assert!(caps.fan_curve);
        assert!(caps.mini_fan_curve);
        assert!(caps.conservation);
        assert!(caps.rapid_charge);
        assert!(caps.fn_lock);
        assert!(caps.usb_always_on);
        assert!(caps.keyboard_backlight);
        assert!(caps.gpu_mode);
        assert!(caps.overdrive);
        assert!(caps.fan_full_speed);
        assert!(caps.win_key_lock);
        assert!(caps.touchpad_lock);
        assert!(caps.camera_power);
        assert!(caps.lid_logo_light);
        assert!(caps.dgpu_control);

        let info = backend.device_info();
        assert_eq!(info.product_name.as_deref(), Some("82RF"));
        assert_eq!(info.bios_version.as_deref(), Some("J2CN61WW"));
        assert_eq!(info.kernel_version.as_deref(), Some("7.0.0-48-generic"));
        assert!(info.drivers_detected.contains(&"legion_laptop".to_string()));
        assert!(info.drivers_detected.contains(&"ideapad_laptop".to_string()));

        // Telemetry check
        let tel = backend.read_telemetry().unwrap();
        assert_eq!(tel.cpu_temp_c, 58.0);
        assert_eq!(tel.gpu_temp_c, Some(47.0));
        assert_eq!(tel.ic_temp_c, Some(39.0));
        assert_eq!(tel.nvme_temp_c, Some(41.0));
        assert_eq!(tel.fan1_rpm, 2100);
        assert_eq!(tel.fan2_rpm, 2200);
        assert_eq!(tel.power_source, PowerSource::AcFull);
        assert_eq!(tel.charger_low_wattage, Some(false));
        assert_eq!(tel.power_mode, PowerMode::Balanced);
        assert_eq!(tel.battery_percent, 100);
        assert_eq!(tel.battery_energy_full_wh, Some(72.1));
        assert_eq!(tel.battery_energy_design_wh, Some(80.0));
        assert_eq!(tel.battery_health_percent, Some(90.1));
        assert_eq!(tel.battery_cycle_count, Some(225));
        assert_eq!(tel.cpu_freq_mhz, Some(3200));
        assert_eq!(tel.ram_total_mb, Some(16000));
        assert_eq!(tel.ram_used_mb, Some(8000));
        assert_eq!(tel.gpu_w, None); // D3cold suspended

        // D3cold-safe dGPU check
        let dgpu = backend.dgpu_status().unwrap();
        assert_eq!(dgpu.state, DgpuPowerState::Suspended);
        assert!(backend.deactivate_dgpu().is_err());

        // Power mode write/read prefers mainline lenovo-wmi-gamezone platform_profile
        // when present (never writes legion/powermode, avoiding Kernel >= 6.14 Oops on unpatched DKMS)
        backend.set_power_mode(PowerMode::Performance).unwrap();
        assert_eq!(
            sysfs.read("/sys/class/platform-profile/platform-profile-0/profile"),
            "performance"
        );
        assert_eq!(sysfs.read("/sys/bus/platform/devices/legion/powermode"), "2");
        assert_eq!(backend.power_mode().unwrap(), PowerMode::Performance);

        // Conservation <-> RapidCharge mutual exclusion ordering
        backend.set_toggle(Toggle::RapidCharge, true).unwrap();
        assert_eq!(sysfs.read("/sys/bus/platform/devices/legion/rapidcharge"), "1");
        backend.set_toggle(Toggle::Conservation, true).unwrap();
        assert_eq!(sysfs.read("/sys/bus/platform/devices/legion/rapidcharge"), "0");
        assert_eq!(sysfs.read("/sys/bus/platform/devices/legion/battery_conservation"), "1");

        // WinKeyLock & TouchpadLock inversion check
        backend.set_toggle(Toggle::WinKeyLock, true).unwrap();
        assert_eq!(sysfs.read("/sys/bus/platform/devices/legion/winkey"), "0");
        backend.set_toggle(Toggle::TouchpadLock, true).unwrap();
        assert_eq!(sysfs.read("/sys/bus/platform/devices/legion/touchpad"), "0");
        let toggles = backend.toggles().unwrap();
        assert!(toggles.win_key_lock);
        assert!(toggles.touchpad_lock);
        assert!(toggles.conservation);
        assert!(!toggles.rapid_charge);
        assert!(toggles.fn_lock);
        assert!(toggles.lid_logo_light);

        // Fan curve read + write exact unit roundtrip
        let curve = backend.fan_curve().unwrap();
        assert_eq!(curve.points.len(), 2);
        assert_eq!(curve.points[0].fan1_rpm, 0);
        assert_eq!(curve.points[1].fan1_rpm, 4000);
        assert_eq!(curve.points[1].cpu_max_c, 127);
        assert_eq!(curve.points[1].cpu_min_c, 50);

        let default_curve = FanCurve::default();
        backend.set_fan_curve(&default_curve).unwrap();
        assert_eq!(sysfs.read("/sys/class/hwmon/hwmon7/auto_points_size"), "8");
        let readback = backend.fan_curve().unwrap();
        assert_eq!(readback, default_curve);

        // RAPL soft limits write & restore (including 5W and 9W PL1 values)
        for (pl1, pl2, expected_pl1, expected_pl2) in [
            (5, 15, "5000000", "15000000"),
            (9, 15, "9000000", "15000000"),
            (40, 55, "40000000", "55000000"),
        ] {
            backend
                .set_soft_limits(&SoftLimits {
                    cpu_pl1_w: pl1,
                    cpu_pl2_w: pl2,
                    gpu_w: Some(80),
                })
                .unwrap();
            assert_eq!(
                sysfs.read("/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw"),
                expected_pl1
            );
            assert_eq!(
                sysfs.read("/sys/class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw"),
                expected_pl1
            );
            assert_eq!(
                sysfs.read("/sys/class/powercap/intel-rapl-mmio:0/constraint_1_power_limit_uw"),
                expected_pl2
            );
        }
        backend.clear_soft_limits().unwrap();
        assert_eq!(
            sysfs.read("/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw"),
            "200000000"
        );
        assert_eq!(
            sysfs.read("/sys/class/powercap/intel-rapl-mmio:0/constraint_1_power_limit_uw"),
            "80000000"
        );

        // GPU mode
        assert_eq!(backend.gpu_mode().unwrap(), GpuWorkingMode::Hybrid);
        backend.set_gpu_mode(GpuWorkingMode::HybridIgpuOnly).unwrap();
        assert_eq!(backend.gpu_mode().unwrap(), GpuWorkingMode::HybridIgpuOnly);
        backend.set_gpu_mode(GpuWorkingMode::DedicatedGpu).unwrap();
        assert_eq!(backend.gpu_mode().unwrap(), GpuWorkingMode::DedicatedGpu);

        // Keyboard backlight
        assert_eq!(backend.keyboard_backlight().unwrap(), KeyboardBacklight::Low);
        backend.set_keyboard_backlight(KeyboardBacklight::High).unwrap();
        assert_eq!(backend.keyboard_backlight().unwrap(), KeyboardBacklight::High);
    }

    #[test]
    fn graceful_degradation_without_legion_laptop_or_dgpu() {
        let sysfs = MockSysfsGuard::new("no_legion_no_dgpu");
        sysfs.populate_j2cn_kernel7(false, None);

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();
        let caps = backend.capabilities();
        assert_eq!(caps.model_name, "Legion Y9000P IAH7H");
        assert!(caps.custom_mode); // from platform-profile choices
        assert!(caps.soft_limits_cpu);
        assert!(!caps.soft_limits_gpu);
        assert!(!caps.fan_curve);
        assert!(!caps.mini_fan_curve);
        assert!(caps.conservation); // fallback VPC2004:00/conservation_mode
        assert!(!caps.rapid_charge);
        assert!(caps.fn_lock);
        assert!(caps.usb_always_on);
        assert!(caps.camera_power);
        assert!(caps.keyboard_backlight);
        assert!(!caps.gpu_mode);
        assert!(!caps.dgpu_control);

        // Telemetry falls back to coretemp Package id 0
        let tel = backend.read_telemetry().unwrap();
        assert_eq!(tel.cpu_temp_c, 54.0);
        assert_eq!(tel.gpu_temp_c, None);
        assert_eq!(tel.fan1_rpm, 0);
        assert_eq!(tel.power_source, PowerSource::AcUnknown);

        // Platform-profile control works without legion_laptop
        assert_eq!(backend.power_mode().unwrap(), PowerMode::Balanced);
        backend.set_power_mode(PowerMode::Quiet).unwrap();
        assert_eq!(
            sysfs.read("/sys/class/platform-profile/platform-profile-0/profile"),
            "low-power"
        );
        assert_eq!(backend.power_mode().unwrap(), PowerMode::Quiet);

        // Conservation routes via VPC2004:00
        backend.set_toggle(Toggle::Conservation, true).unwrap();
        assert_eq!(
            sysfs.read("/sys/bus/platform/devices/VPC2004:00/conservation_mode"),
            "1"
        );

        // Unsupported features return BackendError::Unsupported cleanly
        assert_eq!(backend.fan_curve(), Err(BackendError::Unsupported));
        assert_eq!(backend.gpu_mode(), Err(BackendError::Unsupported));
        assert_eq!(
            backend.set_toggle(Toggle::OverDrive, true),
            Err(BackendError::Unsupported)
        );
        assert_eq!(backend.dgpu_status().unwrap().state, DgpuPowerState::NotPresent);
        assert_eq!(backend.deactivate_dgpu(), Err(BackendError::Unsupported));
    }

    #[test]
    fn rpm_pwm_roundtrip_exact_for_all_100_rpm_steps() {
        for max_rpm in [4500_u32, 10_000_u32] {
            for step in 0..=(max_rpm / 100) {
                let rpm = (step * 100) as u16;
                let pwm = encode_rpm_to_pwm(rpm, max_rpm, FanCurveSpeedUnit::RpmHundred);
                let decoded = decode_pwm_to_rpm(pwm, max_rpm, FanCurveSpeedUnit::RpmHundred);
                assert_eq!(
                    decoded, rpm,
                    "roundtrip mismatch for rpm={rpm} max_rpm={max_rpm} pwm={pwm}"
                );
            }
        }
    }

    #[test]
    fn semver_comparison_for_thermald_version() {
        assert!(semver_is_less_than("2.5.11", (2, 5, 14)));
        assert!(semver_is_less_than("thermald 2.5.13", (2, 5, 14)));
        assert!(!semver_is_less_than("2.5.14", (2, 5, 14)));
        assert!(!semver_is_less_than("2.6.0", (2, 5, 14)));
    }

    #[test]
    fn fallback_pnp0c09_low_wattage_ac_and_battery_discharge_tracking() {
        let sysfs = MockSysfsGuard::new("pnp0c09_bat");
        sysfs.write("/sys/devices/virtual/dmi/id/product_version", "Legion Y9000P IAH7H\n");
        sysfs.write("/sys/bus/platform/devices/PNP0C09:00/powermode", "2\n");
        sysfs.write("/sys/bus/platform/devices/PNP0C09:00/isacfitforoc", "0\n");
        sysfs.write("/sys/class/power_supply/ADP0/type", "Mains\n");
        sysfs.write("/sys/class/power_supply/ADP0/online", "1\n");
        sysfs.write("/sys/class/power_supply/BAT0/type", "Battery\n");
        sysfs.write("/sys/class/power_supply/BAT0/status", "Discharging\n");
        sysfs.write("/sys/class/power_supply/BAT0/capacity", "60\n");
        sysfs.write("/sys/class/power_supply/BAT0/energy_now", "40000000\n");
        sysfs.write("/sys/class/power_supply/BAT0/energy_full", "72000000\n");
        sysfs.write("/sys/class/power_supply/BAT0/energy_full_design", "80000000\n");
        sysfs.write("/sys/class/power_supply/BAT0/power_now", "20000000\n");

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();
        let t1 = backend.read_telemetry().unwrap();
        assert_eq!(t1.power_source, PowerSource::AcLowWattage);
        assert_eq!(t1.charger_low_wattage, Some(true));
        assert!(t1.on_battery_since_ms.is_none());

        // Unplug AC -> battery session starts
        sysfs.write("/sys/class/power_supply/ADP0/online", "0\n");
        let t2 = backend.read_telemetry().unwrap();
        assert_eq!(t2.power_source, PowerSource::Battery);
        assert_eq!(t2.battery_rate_w, -20.0);
        assert_eq!(t2.battery_time_remaining_mins, Some(120));
        assert!(t2.on_battery_since_ms.is_some());
        assert_eq!(t2.battery_min_discharge_w, Some(20.0));
        assert_eq!(t2.battery_max_discharge_w, Some(20.0));

        sysfs.write("/sys/class/power_supply/BAT0/power_now", "35000000\n");
        let t3 = backend.read_telemetry().unwrap();
        assert_eq!(t3.battery_min_discharge_w, Some(20.0));
        assert_eq!(t3.battery_max_discharge_w, Some(35.0));
    }

    #[cfg(unix)]
    #[test]
    fn active_dgpu_deactivate_filters_protected_processes() {
        let sysfs = MockSysfsGuard::new("active_dgpu");
        sysfs.populate_j2cn_kernel7(false, Some("active"));

        // Protected process Xorg (PID 900) and user process blender (PID 5000) holding /dev/nvidia0
        sysfs.write("/proc/900/comm", "Xorg\n");
        let xorg_fd_dir = join_root(&sysfs.root, "/proc/900/fd");
        fs::create_dir_all(&xorg_fd_dir).unwrap();
        std::os::unix::fs::symlink("/dev/nvidia0", xorg_fd_dir.join("12")).unwrap();

        sysfs.write("/proc/5000/comm", "blender\n");
        let blender_fd_dir = join_root(&sysfs.root, "/proc/5000/fd");
        fs::create_dir_all(&blender_fd_dir).unwrap();
        std::os::unix::fs::symlink("/dev/nvidia0", blender_fd_dir.join("7")).unwrap();

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();
        let status = backend.dgpu_status().unwrap();
        assert_eq!(status.state, DgpuPowerState::Active);
        assert_eq!(status.active_processes.len(), 2);

        let signaled = backend.deactivate_dgpu().unwrap();
        assert_eq!(signaled, vec![5000]);
    }

    #[cfg(unix)]
    #[test]
    fn unbound_zombie_dgpu_sets_runtime_pm_auto_and_removes_pci_device() {
        let sysfs = MockSysfsGuard::new("zombie_dgpu");
        sysfs.populate_j2cn_kernel7(false, None);

        // Real-style hierarchy: /sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0
        sysfs.write("/sys/devices/pci0000:00/0000:00:01.0/vendor", "0x8086\n");
        sysfs.write(
            "/sys/devices/pci0000:00/0000:00:01.0/power/control",
            "on\n",
        );
        let dgpu_real_rel = "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0";
        sysfs.write(&format!("{dgpu_real_rel}/vendor"), "0x10de\n");
        sysfs.write(&format!("{dgpu_real_rel}/class"), "0x030000\n");
        sysfs.write(&format!("{dgpu_real_rel}/power/control"), "on\n");
        sysfs.write(&format!("{dgpu_real_rel}/power/runtime_status"), "active\n");
        sysfs.write(&format!("{dgpu_real_rel}/remove"), "0\n");

        // Companion audio function 0000:01:00.1
        let audio_real_rel = "/sys/devices/pci0000:00/0000:00:01.0/0000:01:00.1";
        sysfs.write(&format!("{audio_real_rel}/vendor"), "0x10de\n");
        sysfs.write(&format!("{audio_real_rel}/class"), "0x040300\n");
        sysfs.write(&format!("{audio_real_rel}/power/control"), "on\n");

        let pci_bus = join_root(&sysfs.root, "/sys/bus/pci/devices");
        fs::create_dir_all(&pci_bus).unwrap();
        let dgpu_link = pci_bus.join("0000:01:00.0");
        let audio_link = pci_bus.join("0000:01:00.1");
        std::os::unix::fs::symlink(join_root(&sysfs.root, dgpu_real_rel), &dgpu_link).unwrap();
        std::os::unix::fs::symlink(join_root(&sysfs.root, audio_real_rel), &audio_link).unwrap();

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();
        assert!(backend.capabilities().dgpu_control);
        assert_eq!(backend.dgpu_status().unwrap().state, DgpuPowerState::Active);

        let signaled = backend.deactivate_dgpu().unwrap();
        assert!(signaled.is_empty());
        assert_eq!(sysfs.read(&format!("{dgpu_real_rel}/power/control")), "auto");
        assert_eq!(
            sysfs.read(&format!("{audio_real_rel}/power/control")),
            "auto"
        );
        assert_eq!(
            sysfs.read("/sys/devices/pci0000:00/0000:00:01.0/power/control"),
            "auto"
        );
        assert_eq!(sysfs.read(&format!("{dgpu_real_rel}/remove")), "1");

        // Simulate kernel deleting the PCI device node after remove=1
        fs::remove_file(&dgpu_link).unwrap();
        assert_eq!(
            backend.dgpu_status().unwrap().state,
            DgpuPowerState::NotPresent
        );
    }

    #[cfg(unix)]
    #[test]
    fn deactivate_dgpu_refuses_when_external_display_is_connected() {
        let sysfs = MockSysfsGuard::new("dgpu_ext_disp");
        sysfs.populate_j2cn_kernel7(false, Some("active"));
        sysfs.write("/sys/bus/pci/devices/0000:01:00.0/power/control", "on\n");
        sysfs.write("/sys/bus/pci/devices/0000:01:00.0/remove", "0\n");
        sysfs.write(
            "/sys/bus/pci/devices/0000:01:00.0/drm/card0/card0-HDMI-A-1/status",
            "connected\n",
        );

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();
        let err = backend.deactivate_dgpu().unwrap_err();
        assert!(
            matches!(err, BackendError::Io(ref msg) if msg.contains("external display")),
            "unexpected error: {err:?}"
        );
        assert_eq!(
            sysfs.read("/sys/bus/pci/devices/0000:01:00.0/remove"),
            "0"
        );
        assert_eq!(
            sysfs.read("/sys/bus/pci/devices/0000:01:00.0/power/control"),
            "on"
        );
    }

    #[cfg(unix)]
    #[test]
    fn deactivate_dgpu_never_pci_removes_bound_nvidia_driver() {
        let sysfs = MockSysfsGuard::new("dgpu_bound_nvidia");
        sysfs.populate_j2cn_kernel7(false, Some("active"));
        sysfs.write("/sys/bus/pci/devices/0000:01:00.0/power/control", "on\n");
        sysfs.write("/sys/bus/pci/devices/0000:01:00.0/remove", "0\n");
        let nvidia_drv = join_root(&sysfs.root, "/sys/bus/pci/drivers/nvidia");
        fs::create_dir_all(&nvidia_drv).unwrap();
        std::os::unix::fs::symlink(
            &nvidia_drv,
            join_root(&sysfs.root, "/sys/bus/pci/devices/0000:01:00.0/driver"),
        )
        .unwrap();

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();
        let err = backend.deactivate_dgpu().unwrap_err();
        assert!(
            matches!(err, BackendError::Io(ref msg) if msg.contains("refusing to PCI-remove")),
            "unexpected error: {err:?}"
        );
        assert_eq!(
            sysfs.read("/sys/bus/pci/devices/0000:01:00.0/power/control"),
            "auto"
        );
        assert_eq!(
            sysfs.read("/sys/bus/pci/devices/0000:01:00.0/remove"),
            "0"
        );
    }

    #[test]
    fn battery_optimizer_applies_zero_lag_tweaks_on_battery_and_restores_on_ac() {
        let sysfs = MockSysfsGuard::new("bat_opt");
        sysfs.populate_j2cn_kernel7(false, None);
        sysfs.write(
            "/sys/module/pcie_aspm/parameters/policy",
            "[default] performance powersave powersupersave\n",
        );
        sysfs.write("/proc/sys/kernel/nmi_watchdog", "1\n");
        sysfs.write("/proc/sys/vm/dirty_writeback_centisecs", "500\n");
        sysfs.write("/sys/devices/cpu_core/cpus", "0-1\n");
        sysfs.write(
            "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq",
            "4600000\n",
        );
        sysfs.write(
            "/sys/devices/system/cpu/cpu1/cpufreq/scaling_max_freq",
            "4600000\n",
        );
        sysfs.write(
            "/sys/devices/system/cpu/cpu12/cpufreq/scaling_max_freq",
            "3500000\n",
        );
        sysfs.write("/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost", "1\n");
        sysfs.write(
            "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_available_preferences",
            "default performance balance_performance balance_power power\n",
        );
        sysfs.write(
            "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference",
            "balance_performance\n",
        );

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();

        // Switch to Battery -> all 5 knobs move to zero-lag power-saving settings.
        sysfs.write("/sys/class/power_supply/ADP0/online", "0\n");
        let t_bat = backend.read_telemetry().unwrap();
        assert_eq!(t_bat.power_source, PowerSource::Battery);
        assert_eq!(
            sysfs.read("/sys/module/pcie_aspm/parameters/policy"),
            "powersupersave"
        );
        assert_eq!(sysfs.read("/proc/sys/kernel/nmi_watchdog"), "0");
        assert_eq!(sysfs.read("/proc/sys/vm/dirty_writeback_centisecs"), "1500");
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost"),
            "0"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"),
            "2000000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu1/cpufreq/scaling_max_freq"),
            "2000000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu12/cpufreq/scaling_max_freq"),
            "3500000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference"),
            "power"
        );

        // Simulate kernel resetting knobs on resume -> reapply_battery_optimizer restores them.
        sysfs.write("/proc/sys/kernel/nmi_watchdog", "1\n");
        backend.reapply_battery_optimizer();
        assert_eq!(sysfs.read("/proc/sys/kernel/nmi_watchdog"), "0");

        // Switch back to AC (Balanced) -> all 5 knobs restore cleanly.
        sysfs.write("/sys/class/power_supply/ADP0/online", "1\n");
        sysfs.write(
            "/sys/class/platform-profile/platform-profile-0/profile",
            "balanced\n",
        );
        let t_ac = backend.read_telemetry().unwrap();
        assert_ne!(t_ac.power_source, PowerSource::Battery);
        assert_eq!(
            sysfs.read("/sys/module/pcie_aspm/parameters/policy"),
            "default"
        );
        assert_eq!(sysfs.read("/proc/sys/kernel/nmi_watchdog"), "1");
        assert_eq!(sysfs.read("/proc/sys/vm/dirty_writeback_centisecs"), "500");
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost"),
            "1"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"),
            "4600000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu1/cpufreq/scaling_max_freq"),
            "4600000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu12/cpufreq/scaling_max_freq"),
            "3500000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference"),
            "balance_performance"
        );
    }

    #[test]
    fn restore_ec_defaults_for_shutdown_resets_fan_flags_toggles_mode_and_restores_pcores() {
        let sysfs = MockSysfsGuard::new("shutdown_ec_reset");
        sysfs.populate_j2cn_kernel7(true, None);
        sysfs.write("/sys/bus/platform/devices/legion/fan_fullspeed", "1\n");
        sysfs.write("/sys/bus/platform/devices/legion/lockfancontroller", "1\n");
        sysfs.write("/sys/class/hwmon/hwmon7/minifancurve", "0\n");
        sysfs.write(
            "/sys/class/platform-profile/platform-profile-0/profile",
            "custom\n",
        );
        sysfs.write("/sys/devices/cpu_core/cpus", "0-1\n");
        sysfs.write(
            "/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq",
            "4600000\n",
        );
        sysfs.write(
            "/sys/devices/system/cpu/cpu1/cpufreq/scaling_max_freq",
            "4600000\n",
        );

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();
        // Switch to battery first so P-cores are capped to 2.0 GHz.
        sysfs.write("/sys/class/power_supply/ADP0/online", "0\n");
        let _ = backend.read_telemetry().unwrap();
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"),
            "2000000"
        );

        // Shutdown cleanup should restore factory EC fan flags, reset mode Custom -> Quiet -> Balanced,
        // and restore P-core max freq to 4.6 GHz.
        backend.restore_ec_defaults_for_shutdown();

        assert_eq!(sysfs.read("/sys/bus/platform/devices/legion/fan_fullspeed"), "0");
        assert_eq!(
            sysfs.read("/sys/bus/platform/devices/legion/lockfancontroller"),
            "0"
        );
        assert_eq!(sysfs.read("/sys/class/hwmon/hwmon7/minifancurve"), "1");
        assert_eq!(
            sysfs.read("/sys/class/platform-profile/platform-profile-0/profile"),
            "balanced"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"),
            "4600000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu1/cpufreq/scaling_max_freq"),
            "4600000"
        );
    }

    #[test]
    fn daemon_started_on_battery_with_throttled_rapl_and_no_turbo_still_restores_full_ac() {
        let sysfs = MockSysfsGuard::new("start_on_bat_restore_ac");
        sysfs.populate_j2cn_kernel7(true, None);
        // Simulate daemon restarting while on Battery (RAPL already capped 6W/9W, TLP no_turbo=1).
        sysfs.write("/sys/class/power_supply/ADP0/online", "0\n");
        sysfs.write("/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw", "6000000\n");
        sysfs.write("/sys/class/powercap/intel-rapl:0/constraint_0_max_power_uw", "45000000\n");
        sysfs.write("/sys/class/powercap/intel-rapl:0/constraint_1_power_limit_uw", "9000000\n");
        sysfs.write("/sys/class/powercap/intel-rapl-mmio:0/constraint_0_power_limit_uw", "6000000\n");
        sysfs.write("/sys/class/powercap/intel-rapl-mmio:0/constraint_0_max_power_uw", "45000000\n");
        sysfs.write("/sys/class/powercap/intel-rapl-mmio:0/constraint_1_power_limit_uw", "9000000\n");
        sysfs.write("/sys/bus/platform/devices/legion/cpu_longterm_powerlimit", "60\n");
        sysfs.write("/sys/bus/platform/devices/legion/cpu_shortterm_powerlimit", "135\n");
        sysfs.write("/sys/devices/cpu_core/cpus", "0-1\n");
        sysfs.write("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq", "4600000\n");
        sysfs.write("/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq", "2300000\n");
        sysfs.write("/sys/devices/system/cpu/cpu1/cpufreq/cpuinfo_max_freq", "4600000\n");
        sysfs.write("/sys/devices/system/cpu/cpu1/cpufreq/scaling_max_freq", "2300000\n");
        sysfs.write("/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost", "0\n");

        let backend = LinuxBackend::with_root(sysfs.root.clone()).unwrap();

        // Plug in AC and clear soft limits -> must restore full 60W/135W, 4.6 GHz, and HWP boost=1.
        sysfs.write("/sys/class/power_supply/ADP0/online", "1\n");
        backend.clear_soft_limits().unwrap();
        let _ = backend.read_telemetry().unwrap();

        assert_eq!(
            sysfs.read("/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw"),
            "60000000"
        );
        assert_eq!(
            sysfs.read("/sys/class/powercap/intel-rapl:0/constraint_1_power_limit_uw"),
            "135000000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"),
            "4600000"
        );
        assert_eq!(
            sysfs.read("/sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost"),
            "1"
        );
    }
}
