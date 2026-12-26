use serde::{Deserialize, Serialize};

use crate::fan_curve::FanCurve;
use crate::models::{
    DeviceInfo, DgpuStatus, GpuWorkingMode, KeyboardBacklight, PowerMode, SoftLimits, Telemetry,
    Toggle, ToggleStates,
};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct Capabilities {
    pub custom_mode: bool,
    pub soft_limits_cpu: bool,
    pub soft_limits_gpu: bool,
    pub fan_curve: bool,
    pub mini_fan_curve: bool,
    pub conservation: bool,
    pub rapid_charge: bool,
    pub fn_lock: bool,
    pub usb_always_on: bool,
    pub keyboard_backlight: bool,
    #[serde(default)]
    pub gpu_mode: bool,
    #[serde(default)]
    pub model_name: String,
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
    #[serde(default)]
    pub dgpu_control: bool,
}

impl Capabilities {
    pub fn supports_toggle(&self, toggle: Toggle) -> bool {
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
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum BackendError {
    #[error("backend not implemented yet")]
    NotImplemented,
    #[error("feature unsupported on this hardware")]
    Unsupported,
    #[error("hardware I/O error: {0}")]
    Io(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("device busy")]
    Busy,
}

/// Synchronous, thread-safe hardware abstraction.
/// `legion-daemon` invokes methods via `tokio::task::spawn_blocking`.
pub trait HardwareBackend: Send + Sync {
    fn capabilities(&self) -> Capabilities;
    fn read_telemetry(&self) -> Result<Telemetry, BackendError>;
    fn power_mode(&self) -> Result<PowerMode, BackendError>;
    fn set_power_mode(&self, mode: PowerMode) -> Result<(), BackendError>;
    fn toggles(&self) -> Result<ToggleStates, BackendError>;
    fn set_toggle(&self, toggle: Toggle, on: bool) -> Result<(), BackendError>;
    fn fan_curve(&self) -> Result<FanCurve, BackendError>;
    fn set_fan_curve(&self, curve: &FanCurve) -> Result<(), BackendError>;
    fn set_soft_limits(&self, limits: &SoftLimits) -> Result<(), BackendError>;
    fn clear_soft_limits(&self) -> Result<(), BackendError>;
    fn keyboard_backlight(&self) -> Result<KeyboardBacklight, BackendError>;
    fn set_keyboard_backlight(&self, level: KeyboardBacklight) -> Result<(), BackendError>;
    fn gpu_mode(&self) -> Result<GpuWorkingMode, BackendError>;
    fn set_gpu_mode(&self, mode: GpuWorkingMode) -> Result<(), BackendError>;

    fn device_info(&self) -> DeviceInfo {
        DeviceInfo {
            model_name: self.capabilities().model_name,
            ..Default::default()
        }
    }

    fn dgpu_status(&self) -> Result<DgpuStatus, BackendError> {
        Err(BackendError::Unsupported)
    }

    fn deactivate_dgpu(&self) -> Result<Vec<u32>, BackendError> {
        Err(BackendError::Unsupported)
    }
}
