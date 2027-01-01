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
    #[must_use]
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
    /// Returns the static and probed capabilities supported by this hardware backend.
    fn capabilities(&self) -> Capabilities;

    /// Reads a fresh snapshot of hardware telemetry sensors.
    ///
    /// # Errors
    /// Returns [`BackendError`] if sensor sysfs/WMI reads or parsing fail.
    fn read_telemetry(&self) -> Result<Telemetry, BackendError>;

    /// Reads the currently active hardware power mode.
    ///
    /// # Errors
    /// Returns [`BackendError`] if the power mode attribute cannot be read or parsed.
    fn power_mode(&self) -> Result<PowerMode, BackendError>;

    /// Sets the hardware power mode.
    ///
    /// # Errors
    /// Returns [`BackendError`] if the mode is unsupported or the hardware write fails.
    fn set_power_mode(&self, mode: PowerMode) -> Result<(), BackendError>;

    /// Reads the current state of all hardware toggles.
    ///
    /// # Errors
    /// Returns [`BackendError`] if reading toggle state fails.
    fn toggles(&self) -> Result<ToggleStates, BackendError>;

    /// Enables or disables a single hardware toggle.
    ///
    /// # Errors
    /// Returns [`BackendError`] if the toggle is unsupported or writing to hardware fails.
    fn set_toggle(&self, toggle: Toggle, on: bool) -> Result<(), BackendError>;

    /// Reads the current custom fan curve table from firmware.
    ///
    /// # Errors
    /// Returns [`BackendError`] if fan curve control is unsupported or reading/parsing fails.
    fn fan_curve(&self) -> Result<FanCurve, BackendError>;

    /// Writes a validated custom fan curve table to firmware.
    ///
    /// # Errors
    /// Returns [`BackendError`] if fan curve control is unsupported or writing fails.
    fn set_fan_curve(&self, curve: &FanCurve) -> Result<(), BackendError>;

    /// Applies CPU/GPU wattage soft limits.
    ///
    /// # Errors
    /// Returns [`BackendError`] if soft limits are unsupported or writing fails.
    fn set_soft_limits(&self, limits: &SoftLimits) -> Result<(), BackendError>;

    /// Restores default hardware power limits by clearing active soft limits.
    ///
    /// # Errors
    /// Returns [`BackendError`] if clearing limits is unsupported or writing fails.
    fn clear_soft_limits(&self) -> Result<(), BackendError>;

    /// Reads the current keyboard backlight brightness level.
    ///
    /// # Errors
    /// Returns [`BackendError`] if keyboard backlight control is unsupported or reading fails.
    fn keyboard_backlight(&self) -> Result<KeyboardBacklight, BackendError>;

    /// Sets the keyboard backlight brightness level.
    ///
    /// # Errors
    /// Returns [`BackendError`] if keyboard backlight control is unsupported or writing fails.
    fn set_keyboard_backlight(&self, level: KeyboardBacklight) -> Result<(), BackendError>;

    /// Reads the configured GPU working mode.
    ///
    /// # Errors
    /// Returns [`BackendError`] if GPU mode switching is unsupported or reading fails.
    fn gpu_mode(&self) -> Result<GpuWorkingMode, BackendError>;

    /// Sets the GPU working mode (typically takes effect on next reboot).
    ///
    /// # Errors
    /// Returns [`BackendError`] if GPU mode switching is unsupported or writing fails.
    fn set_gpu_mode(&self, mode: GpuWorkingMode) -> Result<(), BackendError>;

    /// Returns device identification and driver/service diagnostics metadata.
    fn device_info(&self) -> DeviceInfo {
        DeviceInfo {
            model_name: self.capabilities().model_name,
            ..Default::default()
        }
    }

    /// Reads runtime power state and active processes for the discrete GPU.
    ///
    /// # Errors
    /// Returns [`BackendError::Unsupported`] when dGPU inspection is unavailable,
    /// or another [`BackendError`] if querying hardware fails.
    fn dgpu_status(&self) -> Result<DgpuStatus, BackendError> {
        Err(BackendError::Unsupported)
    }

    /// Terminates active processes holding the discrete GPU awake and returns their PIDs.
    ///
    /// # Errors
    /// Returns [`BackendError::Unsupported`] when dGPU control is unavailable,
    /// or another [`BackendError`] if process termination or inspection fails.
    fn deactivate_dgpu(&self) -> Result<Vec<u32>, BackendError> {
        Err(BackendError::Unsupported)
    }

    /// Controls whether active dGPU queries (`nvidia-smi`, `nvidia-smi -pl`) are permitted.
    /// The daemon disables this whenever NVIDIA device nodes are VFS-locked (even on AC)
    /// so its own polling never resets RTD3 idle timers.
    fn set_dgpu_queries_allowed(&self, _allowed: bool) {}
}
