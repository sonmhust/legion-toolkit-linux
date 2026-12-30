use serde::{Deserialize, Serialize};

use crate::config::AutomationTrigger;
use crate::fan_curve::FanCurve;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum GpuWorkingMode {
    #[default]
    Hybrid,
    HybridIgpuOnly,
    DedicatedGpu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum PowerMode {
    Quiet,
    Balanced,
    Performance,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum PowerSource {
    AcFull,
    AcLowWattage,
    AcUnknown,
    Battery,
}

impl PowerSource {
    #[must_use]
    pub fn is_ac(self) -> bool {
        matches!(self, Self::AcFull | Self::AcLowWattage | Self::AcUnknown)
    }

    #[must_use]
    pub fn automation_trigger(self) -> AutomationTrigger {
        if self.is_ac() {
            AutomationTrigger::AcConnected
        } else {
            AutomationTrigger::BatteryDisconnected
        }
    }

    /// Returns the charger-wattage-specific automation trigger when applicable.
    #[must_use]
    pub fn specific_automation_trigger(self) -> Option<AutomationTrigger> {
        match self {
            Self::AcFull => Some(AutomationTrigger::AcFullConnected),
            Self::AcLowWattage => Some(AutomationTrigger::AcLowWattageConnected),
            Self::AcUnknown | Self::Battery => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum KeyboardBacklight {
    #[default]
    Off,
    Low,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum Toggle {
    Conservation,
    RapidCharge,
    FnLock,
    UsbAlwaysOn,
    MiniFanCurve,
    OverDrive,
    FanFullSpeed,
    WinKeyLock,
    TouchpadLock,
    CameraPower,
    LidLogoLight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct ToggleStates {
    pub conservation: bool,
    pub rapid_charge: bool,
    pub fn_lock: bool,
    pub usb_always_on: bool,
    pub mini_fan_curve: bool,
    #[serde(default)]
    pub overdrive: bool,
    #[serde(default)]
    pub fan_full_speed: bool,
    #[serde(default)]
    pub win_key_lock: bool,
    #[serde(default)]
    pub touchpad_lock: bool,
    #[serde(default)]
    pub camera_power: bool,
    #[serde(default)]
    pub lid_logo_light: bool,
}

impl ToggleStates {
    #[must_use]
    pub fn get(&self, toggle: Toggle) -> bool {
        match toggle {
            Toggle::Conservation => self.conservation,
            Toggle::RapidCharge => self.rapid_charge,
            Toggle::FnLock => self.fn_lock,
            Toggle::UsbAlwaysOn => self.usb_always_on,
            Toggle::MiniFanCurve => self.mini_fan_curve,
            Toggle::OverDrive => self.overdrive,
            Toggle::FanFullSpeed => self.fan_full_speed,
            Toggle::WinKeyLock => self.win_key_lock,
            Toggle::TouchpadLock => self.touchpad_lock,
            Toggle::CameraPower => self.camera_power,
            Toggle::LidLogoLight => self.lid_logo_light,
        }
    }

    pub fn set(&mut self, toggle: Toggle, on: bool) {
        match toggle {
            Toggle::Conservation => self.conservation = on,
            Toggle::RapidCharge => self.rapid_charge = on,
            Toggle::FnLock => self.fn_lock = on,
            Toggle::UsbAlwaysOn => self.usb_always_on = on,
            Toggle::MiniFanCurve => self.mini_fan_curve = on,
            Toggle::OverDrive => self.overdrive = on,
            Toggle::FanFullSpeed => self.fan_full_speed = on,
            Toggle::WinKeyLock => self.win_key_lock = on,
            Toggle::TouchpadLock => self.touchpad_lock = on,
            Toggle::CameraPower => self.camera_power = on,
            Toggle::LidLogoLight => self.lid_logo_light = on,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct ConflictingService {
    pub name: String,
    pub version: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct DeviceInfo {
    pub model_name: String,
    pub product_name: Option<String>,
    pub bios_version: Option<String>,
    pub kernel_version: Option<String>,
    pub drivers_detected: Vec<String>,
    pub conflicting_services: Vec<ConflictingService>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum DgpuPowerState {
    #[default]
    NotPresent,
    PoweredOff,
    Suspended,
    Active,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct DgpuProcess {
    pub pid: u32,
    pub name: String,
    pub memory_mb: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct DgpuStatus {
    pub state: DgpuPowerState,
    pub pstate: Option<String>,
    pub active_processes: Vec<DgpuProcess>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SoftLimits {
    pub cpu_pl1_w: u32,
    pub cpu_pl2_w: u32,
    pub gpu_w: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct Telemetry {
    pub cpu_temp_c: f32,
    pub gpu_temp_c: Option<f32>,
    pub ic_temp_c: Option<f32>,
    pub fan1_rpm: u32,
    pub fan2_rpm: u32,
    pub cpu_package_w: Option<f32>,
    pub gpu_w: Option<f32>,
    pub battery_percent: u8,
    pub battery_rate_w: f32,
    pub power_source: PowerSource,
    pub power_mode: PowerMode,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub timestamp_ms: u64,
    // Battery health
    #[serde(default)]
    pub battery_health_percent: Option<f32>,
    #[serde(default)]
    pub battery_energy_now_wh: Option<f32>,
    #[serde(default)]
    pub battery_energy_full_wh: Option<f32>,
    #[serde(default)]
    pub battery_energy_design_wh: Option<f32>,
    #[serde(default)]
    pub battery_voltage_v: Option<f32>,
    #[serde(default)]
    pub battery_cycle_count: Option<u32>,
    #[serde(default)]
    pub battery_time_remaining_mins: Option<u32>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub on_battery_since_ms: Option<u64>,
    #[serde(default)]
    pub battery_min_discharge_w: Option<f32>,
    #[serde(default)]
    pub battery_max_discharge_w: Option<f32>,
    #[serde(default)]
    pub charger_low_wattage: Option<bool>,
    // Extended sensors
    #[serde(default)]
    pub cpu_usage_percent: Option<f32>,
    #[serde(default)]
    pub cpu_freq_mhz: Option<u32>,
    #[serde(default)]
    pub ram_used_mb: Option<u32>,
    #[serde(default)]
    pub ram_total_mb: Option<u32>,
    #[serde(default)]
    pub nvme_temp_c: Option<f32>,
}

impl Default for Telemetry {
    fn default() -> Self {
        Self {
            cpu_temp_c: 0.0,
            gpu_temp_c: None,
            ic_temp_c: None,
            fan1_rpm: 0,
            fan2_rpm: 0,
            cpu_package_w: None,
            gpu_w: None,
            battery_percent: 0,
            battery_rate_w: 0.0,
            power_source: PowerSource::AcUnknown,
            power_mode: PowerMode::Balanced,
            timestamp_ms: 0,
            battery_health_percent: None,
            battery_energy_now_wh: None,
            battery_energy_full_wh: None,
            battery_energy_design_wh: None,
            battery_voltage_v: None,
            battery_cycle_count: None,
            battery_time_remaining_mins: None,
            on_battery_since_ms: None,
            battery_min_discharge_w: None,
            battery_max_discharge_w: None,
            charger_low_wattage: None,
            cpu_usage_percent: None,
            cpu_freq_mhz: None,
            ram_used_mb: None,
            ram_total_mb: None,
            nvme_temp_c: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum PresetId {
    Full300W,
    C245W,
    Soft170W,
    C140W,
    BatterySaver,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct Preset {
    pub id: PresetId,
    pub name: String,
    pub power_mode: PowerMode,
    pub soft_limits: Option<SoftLimits>,
    pub refresh_hz: u32,
}

impl Preset {
    #[must_use]
    pub fn default_for(id: PresetId) -> Self {
        match id {
            PresetId::Full300W => Self {
                id: PresetId::Full300W,
                name: "C300 / 300W Full".to_string(),
                power_mode: PowerMode::Balanced,
                soft_limits: None,
                refresh_hz: 165,
            },
            PresetId::C245W => Self {
                id: PresetId::C245W,
                name: "C245 / 245W".to_string(),
                power_mode: PowerMode::Balanced,
                soft_limits: Some(SoftLimits {
                    cpu_pl1_w: 65,
                    cpu_pl2_w: 95,
                    gpu_w: Some(110),
                }),
                refresh_hz: 165,
            },
            PresetId::Soft170W => Self {
                id: PresetId::Soft170W,
                name: "C170 / 170W Soft".to_string(),
                power_mode: PowerMode::Balanced,
                soft_limits: Some(SoftLimits {
                    cpu_pl1_w: 40,
                    cpu_pl2_w: 55,
                    gpu_w: Some(80),
                }),
                refresh_hz: 165,
            },
            PresetId::C140W => Self {
                id: PresetId::C140W,
                name: "C140 / 140W USB-C".to_string(),
                power_mode: PowerMode::Balanced,
                soft_limits: Some(SoftLimits {
                    cpu_pl1_w: 30,
                    cpu_pl2_w: 45,
                    gpu_w: Some(60),
                }),
                refresh_hz: 165,
            },
            PresetId::BatterySaver => Self {
                id: PresetId::BatterySaver,
                name: "Battery Saver".to_string(),
                power_mode: PowerMode::Quiet,
                soft_limits: Some(SoftLimits {
                    cpu_pl1_w: 9,
                    cpu_pl2_w: 15,
                    gpu_w: None,
                }),
                refresh_hz: 60,
            },
        }
    }

    #[must_use]
    pub fn defaults() -> Vec<Self> {
        [
            PresetId::Full300W,
            PresetId::C245W,
            PresetId::Soft170W,
            PresetId::C140W,
            PresetId::BatterySaver,
        ]
        .into_iter()
        .map(Self::default_for)
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct DeviceState {
    pub telemetry: Telemetry,
    pub toggles: ToggleStates,
    pub keyboard_backlight: KeyboardBacklight,
    pub active_preset: Option<PresetId>,
    pub soft_limits: Option<SoftLimits>,
    pub manual_override: bool,
    pub thermal_guard_step: u8,
    pub target_refresh_hz: u32,
    pub fan_curve: FanCurve,
    #[serde(default)]
    pub gpu_mode: GpuWorkingMode,
    #[serde(default)]
    pub dgpu_status: DgpuStatus,
    #[serde(default)]
    pub device_info: DeviceInfo,
}
