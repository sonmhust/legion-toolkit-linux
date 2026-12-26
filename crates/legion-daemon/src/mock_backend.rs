use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use legion_core::backend::{BackendError, Capabilities, HardwareBackend};
use legion_core::fan_curve::FanCurve;
use legion_core::ipc::DebugSimAction;
use legion_core::models::{
    DeviceInfo, DgpuPowerState, DgpuProcess, DgpuStatus, GpuWorkingMode, KeyboardBacklight,
    PowerMode, PowerSource, SoftLimits, Telemetry, Toggle, ToggleStates,
};

pub const DEFAULT_MODEL_NAME: &str = "Legion 5 Pro 16IAH7H";

fn resolve_default_model_name() -> String {
    if let Ok(env_name) = std::env::var("LEGION_MODEL") {
        let trimmed = env_name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    DEFAULT_MODEL_NAME.to_string()
}

#[derive(Debug, Clone)]
struct MockState {
    power_mode: PowerMode,
    power_source: PowerSource,
    toggles: ToggleStates,
    fan_curve: FanCurve,
    soft_limits: Option<SoftLimits>,
    keyboard_backlight: KeyboardBacklight,
    gpu_mode: GpuWorkingMode,
    dgpu_state: DgpuPowerState,
    dgpu_processes: Vec<DgpuProcess>,
    load_percent: u8,
    cpu_temp_override: Option<f32>,
    gpu_temp_override: Option<f32>,
    noise_enabled: bool,
    noise_seed: u64,
    cpu_temp_c: f32,
    gpu_temp_c: f32,
    ic_temp_c: f32,
    battery_percent_f: f32,
    on_battery_since_ms: Option<u64>,
    battery_min_discharge_w: Option<f32>,
    battery_max_discharge_w: Option<f32>,
    last_tick_ms: Option<u64>,
    parked_custom_armed: bool,
    parked_custom_reject_next_write: bool,
    injected_error: Option<String>,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            power_mode: PowerMode::Performance,
            power_source: PowerSource::AcFull,
            toggles: ToggleStates::default(),
            fan_curve: FanCurve::default(),
            soft_limits: None,
            keyboard_backlight: KeyboardBacklight::Off,
            gpu_mode: GpuWorkingMode::Hybrid,
            dgpu_state: DgpuPowerState::Active,
            dgpu_processes: vec![DgpuProcess {
                pid: 4242,
                name: "vkcube".to_string(),
                memory_mb: Some(128),
            }],
            load_percent: 25,
            cpu_temp_override: None,
            gpu_temp_override: None,
            noise_enabled: false,
            noise_seed: 0x9E37_79B9_7F4A_7C15,
            cpu_temp_c: 52.0,
            gpu_temp_c: 46.0,
            ic_temp_c: 38.0,
            battery_percent_f: 85.0,
            on_battery_since_ms: None,
            battery_min_discharge_w: None,
            battery_max_discharge_w: None,
            last_tick_ms: None,
            parked_custom_armed: false,
            parked_custom_reject_next_write: false,
            injected_error: None,
        }
    }
}

impl MockState {
    fn take_injected_error(&mut self) -> Result<(), BackendError> {
        if let Some(msg) = self.injected_error.take() {
            return Err(BackendError::Io(msg));
        }
        Ok(())
    }

    fn next_noise(&mut self, amplitude: f32) -> f32 {
        if !self.noise_enabled {
            return 0.0;
        }
        // Deterministic xorshift64* PRNG for repeatable simulated jitter without external crates.
        let mut x = self.noise_seed;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.noise_seed = x;
        let unit = ((x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / ((1u64 << 24) as f32);
        (unit * 2.0 - 1.0) * amplitude
    }

    fn mode_power_caps(&self) -> (f32, f32) {
        // Assumed Phase 1 simulated firmware defaults from LEGION_CTL_PLAN.md §6.1.
        let (mode_cpu_w, mode_gpu_w) = match self.power_mode {
            PowerMode::Quiet => (35.0_f32, 55.0_f32),
            PowerMode::Balanced => (55.0, 85.0),
            PowerMode::Performance => (80.0, 140.0),
            PowerMode::Custom => (100.0, 140.0),
        };

        let cpu_cap = match self.soft_limits {
            Some(limits) => mode_cpu_w.min(limits.cpu_pl2_w as f32),
            None => mode_cpu_w,
        };
        let gpu_cap = match self.soft_limits.and_then(|l| l.gpu_w) {
            Some(gpu_w) => mode_gpu_w.min(gpu_w as f32),
            None => mode_gpu_w,
        };
        (cpu_cap, gpu_cap)
    }

    fn evaluate_fan_rpm(&self, cpu_c: f32, gpu_c: Option<f32>, ic_c: f32) -> (u32, u32) {
        if self.toggles.fan_full_speed {
            return (4500, 4500);
        }

        let mut fan1 = 0_u32;
        let mut fan2 = 0_u32;

        for point in &self.fan_curve.points {
            let triggered = cpu_c >= point.cpu_min_c as f32
                || gpu_c.is_some_and(|g| g >= point.gpu_min_c as f32)
                || ic_c >= point.ic_min_c as f32;
            if triggered {
                fan1 = point.fan1_rpm as u32;
                fan2 = point.fan2_rpm as u32;
            }
        }

        // Simulate EC mini fan curve reducing noise when all sensors are cool.
        if self.toggles.mini_fan_curve && cpu_c < 52.0 && gpu_c.is_none_or(|g| g < 48.0) {
            fan1 = fan1.min(1200);
            fan2 = fan2.min(1200);
        }

        (fan1, fan2)
    }
}

/// Full mock hardware backend for Windows development, Linux `--mock` mode, and E2E tests.
#[derive(Debug)]
pub struct MockBackend {
    model_name: String,
    state: Mutex<MockState>,
}

impl MockBackend {
    pub fn new() -> Self {
        Self {
            model_name: resolve_default_model_name(),
            state: Mutex::new(MockState::default()),
        }
    }

    pub fn with_model_name(model_name: impl Into<String>) -> Self {
        let candidate = model_name.into();
        let trimmed = candidate.trim();
        let resolved = if trimmed.is_empty() {
            resolve_default_model_name()
        } else {
            trimmed.to_string()
        };
        Self {
            model_name: resolved,
            state: Mutex::new(MockState::default()),
        }
    }

    pub fn set_mock_dgpu_active(&self, active: bool) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        if active {
            state.dgpu_state = DgpuPowerState::Active;
            if state.dgpu_processes.is_empty() {
                state.dgpu_processes.push(DgpuProcess {
                    pid: 4242,
                    name: "vkcube".to_string(),
                    memory_mb: Some(128),
                });
            }
        } else {
            state.dgpu_state = DgpuPowerState::Suspended;
            state.dgpu_processes.clear();
        }
        Ok(())
    }

    pub fn set_mock_battery_percent(&self, percent: u8) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.battery_percent_f = (percent.min(100)) as f32;
        Ok(())
    }

    pub fn apply_debug_sim(&self, action: DebugSimAction) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        match action {
            DebugSimAction::SetPowerSource(new_source) => {
                let was_battery = matches!(state.power_source, PowerSource::Battery);
                let is_ac = !matches!(new_source, PowerSource::Battery);
                if was_battery && is_ac && state.parked_custom_armed {
                    state.parked_custom_armed = false;
                    // J2CN firmware quirk: jumps to Custom on AC reconnect and ignores first write.
                    state.power_mode = PowerMode::Custom;
                    state.parked_custom_reject_next_write = true;
                }
                state.power_source = new_source;
            }
            DebugSimAction::SetCpuTempOverride(temp) => {
                state.cpu_temp_override = temp;
                if let Some(t) = temp {
                    state.cpu_temp_c = t;
                }
            }
            DebugSimAction::SetGpuTempOverride(temp) => {
                state.gpu_temp_override = temp;
                if let Some(t) = temp {
                    state.gpu_temp_c = t;
                }
            }
            DebugSimAction::SetLoadPercent(load) => {
                state.load_percent = load.min(100);
            }
            DebugSimAction::SetNoiseEnabled(enabled) => {
                state.noise_enabled = enabled;
            }
            DebugSimAction::TriggerParkedCustomQuirk => {
                state.parked_custom_armed = true;
            }
            DebugSimAction::InjectBackendError(err) => {
                state.injected_error = err;
            }
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn soft_limits(&self) -> Result<Option<SoftLimits>, BackendError> {
        let state = self.state.lock().map_err(|_| BackendError::Busy)?;
        Ok(state.soft_limits)
    }
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl HardwareBackend for MockBackend {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            custom_mode: true,
            soft_limits_cpu: true,
            soft_limits_gpu: true,
            fan_curve: true,
            mini_fan_curve: true,
            conservation: true,
            rapid_charge: true,
            fn_lock: true,
            usb_always_on: true,
            keyboard_backlight: true,
            gpu_mode: true,
            model_name: self.model_name.clone(),
            overdrive: true,
            fan_full_speed: true,
            win_key_lock: true,
            touchpad_lock: true,
            camera_power: true,
            lid_logo_light: true,
            dgpu_control: true,
        }
    }

    fn device_info(&self) -> DeviceInfo {
        DeviceInfo {
            model_name: self.model_name.clone(),
            product_name: Some("82RF".to_string()),
            bios_version: Some("J2CN61WW".to_string()),
            kernel_version: Some("7.0.0-mock".to_string()),
            drivers_detected: vec![
                "legion_laptop".to_string(),
                "ideapad_laptop".to_string(),
                "lenovo_wmi_gamezone".to_string(),
                "mock".to_string(),
            ],
            conflicting_services: Vec::new(),
        }
    }

    fn dgpu_status(&self) -> Result<DgpuStatus, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        let pstate = match state.dgpu_state {
            DgpuPowerState::Active => Some("P8".to_string()),
            _ => None,
        };
        Ok(DgpuStatus {
            state: state.dgpu_state,
            pstate,
            active_processes: state.dgpu_processes.clone(),
        })
    }

    fn deactivate_dgpu(&self) -> Result<Vec<u32>, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        if state.dgpu_state != DgpuPowerState::Active {
            return Err(BackendError::Io(
                "dGPU is not active; nothing to deactivate".to_string(),
            ));
        }
        let pids: Vec<u32> = state.dgpu_processes.iter().map(|p| p.pid).collect();
        state.dgpu_processes.clear();
        state.dgpu_state = DgpuPowerState::Suspended;
        Ok(pids)
    }

    fn read_telemetry(&self) -> Result<Telemetry, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;

        let now_ms = current_timestamp_ms();
        let dt_sec = match state.last_tick_ms {
            Some(prev) if now_ms >= prev => ((now_ms - prev) as f32 / 1000.0).min(10.0),
            _ => 1.0,
        };
        state.last_tick_ms = Some(now_ms);

        let load_ratio = (state.load_percent as f32) / 100.0;
        let (cpu_cap, gpu_cap) = state.mode_power_caps();

        let cpu_noise = state.next_noise(1.2);
        let gpu_noise = state.next_noise(1.0);
        let watt_noise = state.next_noise(1.5);

        let cpu_package_w = (8.0 + load_ratio * (cpu_cap - 8.0).max(0.0) + watt_noise)
            .clamp(5.0, cpu_cap);

        let dgpu_sleeping = state.dgpu_state != DgpuPowerState::Active
            || (matches!(state.power_source, PowerSource::Battery)
                && matches!(state.power_mode, PowerMode::Quiet)
                && state.load_percent == 0
                && state.gpu_temp_override.is_none());

        let gpu_w = if dgpu_sleeping {
            None
        } else {
            Some(
                (5.0 + load_ratio * (gpu_cap - 5.0).max(0.0) + watt_noise * 0.8)
                    .clamp(4.0, gpu_cap),
            )
        };

        // Thermal model responds to wattage + load unless overridden explicitly.
        let target_cpu_c = 36.0 + cpu_package_w * 0.62;
        if let Some(override_cpu) = state.cpu_temp_override {
            state.cpu_temp_c = override_cpu;
        } else {
            state.cpu_temp_c += (target_cpu_c - state.cpu_temp_c) * 0.6 + cpu_noise;
        }

        let gpu_temp_c = if let Some(override_gpu) = state.gpu_temp_override {
            state.gpu_temp_c = override_gpu;
            Some(override_gpu)
        } else if let Some(gw) = gpu_w {
            let target_gpu_c = 34.0 + gw * 0.42;
            state.gpu_temp_c += (target_gpu_c - state.gpu_temp_c) * 0.6 + gpu_noise;
            Some(state.gpu_temp_c)
        } else {
            None
        };

        let target_ic_c = 30.0 + (cpu_package_w + gpu_w.unwrap_or(0.0)) * 0.12;
        state.ic_temp_c += (target_ic_c - state.ic_temp_c) * 0.5;

        let (fan1_rpm, fan2_rpm) =
            state.evaluate_fan_rpm(state.cpu_temp_c, gpu_temp_c, state.ic_temp_c);

        // Battery charge / discharge model (80Wh design / 72.1Wh full pack).
        let energy_design_wh = 80.0_f32;
        let energy_full_wh = 72.1_f32;
        let battery_rate_w = match state.power_source {
            PowerSource::Battery => -(cpu_package_w + gpu_w.unwrap_or(0.0) + 12.0),
            PowerSource::AcFull | PowerSource::AcLowWattage | PowerSource::AcUnknown => {
                let target_max = if state.toggles.conservation { 60.0 } else { 100.0 };
                if state.battery_percent_f >= target_max {
                    0.0
                } else {
                    match (state.power_source, state.toggles.rapid_charge) {
                        (PowerSource::AcFull, true) => 85.0,
                        (PowerSource::AcFull, false) => 45.0,
                        (PowerSource::AcLowWattage | PowerSource::AcUnknown, true) => 35.0,
                        (PowerSource::AcLowWattage | PowerSource::AcUnknown, false) => 20.0,
                        (PowerSource::Battery, _) => 0.0,
                    }
                }
            }
        };

        let delta_pct = (battery_rate_w * dt_sec) / 2880.0 * 100.0;
        let max_pct = if !matches!(state.power_source, PowerSource::Battery)
            && state.toggles.conservation
            && state.battery_percent_f <= 60.5
        {
            60.0
        } else {
            100.0
        };
        state.battery_percent_f = (state.battery_percent_f + delta_pct).clamp(5.0, max_pct);

        let energy_now_wh = ((energy_full_wh * state.battery_percent_f / 100.0) * 100.0).round() / 100.0;
        let battery_time_remaining_mins = if battery_rate_w < -0.5 {
            Some(((energy_now_wh / (-battery_rate_w)) * 60.0).round() as u32)
        } else if battery_rate_w > 0.5 && energy_full_wh > energy_now_wh {
            Some((((energy_full_wh - energy_now_wh) / battery_rate_w) * 60.0).round() as u32)
        } else {
            None
        };

        if state.power_source == PowerSource::Battery {
            if state.on_battery_since_ms.is_none() {
                state.on_battery_since_ms = Some(now_ms);
            }
            if battery_rate_w < -0.1 {
                let abs_w = -battery_rate_w;
                state.battery_min_discharge_w = Some(
                    state
                        .battery_min_discharge_w
                        .map_or(abs_w, |prev| prev.min(abs_w)),
                );
                state.battery_max_discharge_w = Some(
                    state
                        .battery_max_discharge_w
                        .map_or(abs_w, |prev| prev.max(abs_w)),
                );
            }
        } else {
            state.on_battery_since_ms = None;
            state.battery_min_discharge_w = None;
            state.battery_max_discharge_w = None;
        }

        let charger_low_wattage = match state.power_source {
            PowerSource::AcLowWattage => Some(true),
            PowerSource::AcFull => Some(false),
            PowerSource::AcUnknown | PowerSource::Battery => None,
        };

        let cpu_freq_mhz = 1600 + ((state.load_percent as u32) * 30);
        let ram_used_mb = 4200 + ((state.load_percent as u32) * 45);

        Ok(Telemetry {
            cpu_temp_c: (state.cpu_temp_c * 10.0).round() / 10.0,
            gpu_temp_c: gpu_temp_c.map(|t| (t * 10.0).round() / 10.0),
            ic_temp_c: Some((state.ic_temp_c * 10.0).round() / 10.0),
            fan1_rpm,
            fan2_rpm,
            cpu_package_w: Some((cpu_package_w * 10.0).round() / 10.0),
            gpu_w: gpu_w.map(|w| (w * 10.0).round() / 10.0),
            battery_percent: state.battery_percent_f.round() as u8,
            battery_rate_w: (battery_rate_w * 10.0).round() / 10.0,
            power_source: state.power_source,
            power_mode: state.power_mode,
            timestamp_ms: now_ms,
            battery_health_percent: Some(90.1),
            battery_energy_now_wh: Some(energy_now_wh),
            battery_energy_full_wh: Some(energy_full_wh),
            battery_energy_design_wh: Some(energy_design_wh),
            battery_voltage_v: Some(16.82),
            battery_cycle_count: Some(225),
            battery_time_remaining_mins,
            on_battery_since_ms: state.on_battery_since_ms,
            battery_min_discharge_w: state
                .battery_min_discharge_w
                .map(|w| (w * 10.0).round() / 10.0),
            battery_max_discharge_w: state
                .battery_max_discharge_w
                .map(|w| (w * 10.0).round() / 10.0),
            charger_low_wattage,
            cpu_usage_percent: Some((state.load_percent as f32).clamp(0.0, 100.0)),
            cpu_freq_mhz: Some(cpu_freq_mhz),
            ram_used_mb: Some(ram_used_mb),
            ram_total_mb: Some(16_384),
            nvme_temp_c: Some(40.0),
        })
    }

    fn power_mode(&self) -> Result<PowerMode, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        Ok(state.power_mode)
    }

    fn set_power_mode(&self, mode: PowerMode) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;

        if state.parked_custom_reject_next_write {
            // Simulate J2CN parked-Custom firmware quirk ignoring the first write after AC reconnect.
            state.parked_custom_reject_next_write = false;
            return Ok(());
        }

        state.power_mode = mode;
        Ok(())
    }

    fn toggles(&self) -> Result<ToggleStates, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        Ok(state.toggles)
    }

    fn set_toggle(&self, toggle: Toggle, on: bool) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        state.toggles.set(toggle, on);
        Ok(())
    }

    fn fan_curve(&self) -> Result<FanCurve, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        Ok(state.fan_curve.clone())
    }

    fn set_fan_curve(&self, curve: &FanCurve) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        state.fan_curve = curve.clone();
        Ok(())
    }

    fn set_soft_limits(&self, limits: &SoftLimits) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        state.soft_limits = Some(*limits);
        Ok(())
    }

    fn clear_soft_limits(&self) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        state.soft_limits = None;
        Ok(())
    }

    fn keyboard_backlight(&self) -> Result<KeyboardBacklight, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        Ok(state.keyboard_backlight)
    }

    fn set_keyboard_backlight(&self, level: KeyboardBacklight) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        state.keyboard_backlight = level;
        Ok(())
    }

    fn gpu_mode(&self) -> Result<GpuWorkingMode, BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        Ok(state.gpu_mode)
    }

    fn set_gpu_mode(&self, mode: GpuWorkingMode) -> Result<(), BackendError> {
        let mut state = self.state.lock().map_err(|_| BackendError::Busy)?;
        state.take_injected_error()?;
        state.gpu_mode = mode;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_backend_model_name_and_gpu_mode_respect_injected_errors() {
        let backend = MockBackend::with_model_name("  Legion 5 Pro Custom  ");
        let caps = backend.capabilities();
        assert_eq!(caps.model_name, "Legion 5 Pro Custom");
        assert!(caps.gpu_mode);
        assert!(caps.overdrive);
        assert!(caps.dgpu_control);

        let fallback = MockBackend::with_model_name("   ");
        assert!(!fallback.capabilities().model_name.is_empty());

        assert_eq!(backend.gpu_mode().unwrap(), GpuWorkingMode::Hybrid);
        backend.set_gpu_mode(GpuWorkingMode::DedicatedGpu).unwrap();
        assert_eq!(backend.gpu_mode().unwrap(), GpuWorkingMode::DedicatedGpu);

        backend
            .apply_debug_sim(DebugSimAction::InjectBackendError(Some(
                "mux busy".to_string(),
            )))
            .unwrap();
        assert!(matches!(
            backend.set_gpu_mode(GpuWorkingMode::HybridIgpuOnly),
            Err(BackendError::Io(msg)) if msg == "mux busy"
        ));
        assert_eq!(backend.gpu_mode().unwrap(), GpuWorkingMode::DedicatedGpu);

        // New toggles & dGPU deactivation
        backend.set_toggle(Toggle::OverDrive, true).unwrap();
        backend.set_toggle(Toggle::WinKeyLock, true).unwrap();
        let toggles = backend.toggles().unwrap();
        assert!(toggles.overdrive);
        assert!(toggles.win_key_lock);

        let killed = backend.deactivate_dgpu().unwrap();
        assert_eq!(killed, vec![4242]);
        assert_eq!(backend.dgpu_status().unwrap().state, DgpuPowerState::Suspended);
    }
}
