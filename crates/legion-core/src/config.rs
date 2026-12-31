use serde::{Deserialize, Serialize};

use crate::fan_curve::FanCurve;
use crate::models::{
    GpuAppProfile, GpuWorkingMode, KeyboardBacklight, PowerMode, Preset, PresetId, RuntimeGpuMode,
    Toggle,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum CloseAction {
    Minimize,
    Quit,
    #[default]
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum UiTheme {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum UiLanguage {
    #[default]
    Vi,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum CpuEppPolicy {
    Performance,
    #[default]
    BalancePerformance,
    BalancePower,
    Power,
}

impl CpuEppPolicy {
    #[must_use]
    pub fn as_sysfs(self) -> &'static str {
        match self {
            Self::Performance => "performance",
            Self::BalancePerformance => "balance_performance",
            Self::BalancePower => "balance_power",
            Self::Power => "power",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum AspmPolicy {
    #[default]
    Default,
    Performance,
    Powersave,
    Powersupersave,
}

impl AspmPolicy {
    #[must_use]
    pub fn as_sysfs(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Performance => "performance",
            Self::Powersave => "powersave",
            Self::Powersupersave => "powersupersave",
        }
    }
}

/// Built-in TLP replacement profile applied separately for AC and Battery roles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct PowerRoleTuning {
    pub cpu_turbo_enabled: bool,
    pub cpu_epp: CpuEppPolicy,
    pub cpu_max_perf_pct: u8,
    pub pcore_max_freq_mhz: Option<u32>,
    pub hwp_dynamic_boost: bool,
    pub wifi_power_save: bool,
    pub sound_power_save_sec: u8,
    pub pcie_aspm: AspmPolicy,
    pub pci_runtime_pm_auto: bool,
    pub usb_autosuspend: bool,
    pub sata_nvme_power_save: bool,
    pub dirty_writeback_centisecs: u32,
    pub disable_nmi_watchdog: bool,
}

impl Default for PowerRoleTuning {
    fn default() -> Self {
        Self::default_ac()
    }
}

impl PowerRoleTuning {
    #[must_use]
    pub fn default_ac() -> Self {
        Self {
            cpu_turbo_enabled: true,
            cpu_epp: CpuEppPolicy::BalancePerformance,
            cpu_max_perf_pct: 100,
            pcore_max_freq_mhz: None,
            hwp_dynamic_boost: true,
            wifi_power_save: false,
            sound_power_save_sec: 1,
            pcie_aspm: AspmPolicy::Default,
            pci_runtime_pm_auto: false,
            usb_autosuspend: false,
            sata_nvme_power_save: false,
            dirty_writeback_centisecs: 500,
            disable_nmi_watchdog: false,
        }
    }

    /// "Smooth Max Saver" profile: cuts Turbo voltage spikes and drops idle draw
    /// to ~8.5–11 W while keeping scrolling/web/PDF completely lag-free.
    #[must_use]
    pub fn default_battery() -> Self {
        Self {
            cpu_turbo_enabled: false,
            cpu_epp: CpuEppPolicy::BalancePower,
            cpu_max_perf_pct: 75,
            pcore_max_freq_mhz: Some(2200),
            hwp_dynamic_boost: false,
            wifi_power_save: true,
            sound_power_save_sec: 1,
            pcie_aspm: AspmPolicy::Powersupersave,
            pci_runtime_pm_auto: true,
            usb_autosuspend: true,
            sata_nvme_power_save: true,
            dirty_writeback_centisecs: 1500,
            disable_nmi_watchdog: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct PowerOptimizerConfig {
    pub enabled: bool,
    pub ac: PowerRoleTuning,
    pub battery: PowerRoleTuning,
    pub build_boost_battery_pct: u8,
}

impl Default for PowerOptimizerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            ac: PowerRoleTuning::default_ac(),
            battery: PowerRoleTuning::default_battery(),
            build_boost_battery_pct: 65,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum AutomationTrigger {
    #[default]
    AcConnected,
    BatteryDisconnected,
    AcFullConnected,
    AcLowWattageConnected,
    OnResume,
    BatteryPercentBelow {
        threshold: u8,
    },
    BatteryPercentAbove {
        threshold: u8,
    },
    ExternalDisplayConnected,
    ExternalDisplayDisconnected,
    ProcessStarted {
        process_name: String,
    },
    ProcessStopped {
        process_name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum AutomationAction {
    PowerMode { mode: PowerMode },
    DisplayBrightness { percent: u8 },
    DisplayResolution { width: u32, height: u32 },
    DisplayScale { percent: u16 },
    DisplayRefreshRate { hz: u32 },
    GpuMode { mode: GpuWorkingMode },
    SetRuntimeGpuMode { mode: RuntimeGpuMode },
    ApplyPowerOptimizer,
    KeyboardLight { level: KeyboardBacklight },
    ApplyPreset { preset_id: PresetId },
    SetToggle { toggle: Toggle, enabled: bool },
    Delay { ms: u32 },
    DeactivateGpu,
    Notify { title: String, body: String },
    RunCommand { command: String, args: Vec<String> },
    TurnOffDisplay,
    AudioMute { muted: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct QuickAction {
    pub id: String,
    pub name: String,
    pub actions: Vec<AutomationAction>,
}

impl QuickAction {
    #[must_use]
    pub fn defaults() -> Vec<Self> {
        vec![
            Self {
                id: "silent-battery".to_string(),
                name: "Silent Battery".to_string(),
                actions: vec![
                    AutomationAction::ApplyPreset {
                        preset_id: PresetId::BatterySaver,
                    },
                    AutomationAction::DisplayRefreshRate { hz: 60 },
                    AutomationAction::DisplayBrightness { percent: 40 },
                    AutomationAction::KeyboardLight {
                        level: KeyboardBacklight::Off,
                    },
                    AutomationAction::DeactivateGpu,
                ],
            },
            Self {
                id: "gaming-prep".to_string(),
                name: "Gaming Prep".to_string(),
                actions: vec![
                    AutomationAction::ApplyPreset {
                        preset_id: PresetId::Full300W,
                    },
                    AutomationAction::DisplayRefreshRate { hz: 165 },
                    AutomationAction::SetToggle {
                        toggle: Toggle::OverDrive,
                        enabled: true,
                    },
                    AutomationAction::SetToggle {
                        toggle: Toggle::WinKeyLock,
                        enabled: true,
                    },
                    AutomationAction::SetToggle {
                        toggle: Toggle::TouchpadLock,
                        enabled: true,
                    },
                ],
            },
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct NotificationConfig {
    pub enabled: bool,
    pub on_power_mode: bool,
    pub on_charger: bool,
    pub on_thermal_guard: bool,
    pub on_automation: bool,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            on_power_mode: true,
            on_charger: true,
            on_thermal_guard: true,
            on_automation: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct AutomationRule {
    pub id: String,
    pub trigger: AutomationTrigger,
    pub enabled: bool,
    pub run_on_startup: bool,
    pub actions: Vec<AutomationAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct AutomationConfig {
    pub enabled: bool,
    pub rules: Vec<AutomationRule>,
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            rules: vec![
                AutomationRule {
                    id: "ac_connected".to_string(),
                    trigger: AutomationTrigger::AcConnected,
                    enabled: true,
                    run_on_startup: true,
                    actions: vec![
                    AutomationAction::PowerMode {
                        mode: PowerMode::Balanced,
                    },
                    AutomationAction::Delay { ms: 300 },
                    AutomationAction::ApplyPowerOptimizer,
                    AutomationAction::Delay { ms: 300 },
                    AutomationAction::DisplayResolution {
                        width: 2560,
                        height: 1600,
                    },
                    AutomationAction::Delay { ms: 800 },
                    AutomationAction::DisplayRefreshRate { hz: 165 },
                    AutomationAction::Delay { ms: 300 },
                    AutomationAction::DisplayScale { percent: 100 },
                    AutomationAction::DisplayBrightness { percent: 80 },
                    AutomationAction::SetRuntimeGpuMode {
                        mode: RuntimeGpuMode::Hybrid,
                    },
                    ],
                },
                AutomationRule {
                    id: "battery_disconnected".to_string(),
                    trigger: AutomationTrigger::BatteryDisconnected,
                    enabled: true,
                    run_on_startup: true,
                    actions: vec![
                    AutomationAction::SetRuntimeGpuMode {
                        mode: RuntimeGpuMode::IntegratedOnly,
                    },
                    AutomationAction::Delay { ms: 400 },
                    AutomationAction::ApplyPreset {
                        preset_id: PresetId::BatterySaver,
                    },
                    AutomationAction::Delay { ms: 300 },
                    AutomationAction::ApplyPowerOptimizer,
                    AutomationAction::Delay { ms: 300 },
                    AutomationAction::DisplayResolution {
                        width: 1680,
                        height: 1050,
                    },
                    AutomationAction::Delay { ms: 800 },
                    AutomationAction::DisplayRefreshRate { hz: 60 },
                    AutomationAction::Delay { ms: 300 },
                    AutomationAction::DisplayScale { percent: 100 },
                    AutomationAction::DisplayBrightness { percent: 50 },
                    AutomationAction::KeyboardLight {
                        level: KeyboardBacklight::Off,
                    },
                    AutomationAction::SetToggle {
                        toggle: Toggle::UsbAlwaysOn,
                        enabled: false,
                    },
                    AutomationAction::SetToggle {
                        toggle: Toggle::LidLogoLight,
                        enabled: false,
                    },
                    ],
                },
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct ThermalGuardConfig {
    pub enabled: bool,
    pub cpu_trigger_c: f32,
    pub gpu_trigger_c: f32,
    pub hysteresis_c: f32,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub trigger_duration_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub recovery_duration_ms: u64,
    pub step_w: u32,
    pub max_steps: u8,
}

impl Default for ThermalGuardConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cpu_trigger_c: 95.0,
            gpu_trigger_c: 87.0,
            hysteresis_c: 10.0,
            trigger_duration_ms: 10_000,
            recovery_duration_ms: 30_000,
            step_w: 10,
            max_steps: 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(default)]
pub struct AppConfig {
    pub presets: Vec<Preset>,
    pub allow_performance_on_battery: bool,
    pub allow_custom_on_low_wattage: bool,
    pub auto_switch_preset: bool,
    pub auto_switch_refresh_rate: bool,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub power_source_debounce_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub telemetry_active_interval_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub telemetry_idle_interval_ms: u64,
    pub thermal_guard: ThermalGuardConfig,
    pub keyboard_backlight: KeyboardBacklight,
    pub saved_fan_curve: Option<FanCurve>,
    pub mini_fan_curve: bool,
    #[serde(default)]
    pub automation: AutomationConfig,
    #[serde(default = "QuickAction::defaults")]
    pub quick_actions: Vec<QuickAction>,
    #[serde(default)]
    pub notifications: NotificationConfig,
    #[serde(default)]
    pub power_optimizer: PowerOptimizerConfig,
    #[serde(default)]
    pub runtime_gpu_mode: RuntimeGpuMode,
    #[serde(default)]
    pub gpu_apps: Vec<GpuAppProfile>,
    #[serde(default)]
    pub close_action: CloseAction,
    #[serde(default = "default_true")]
    pub start_minimized: bool,
    #[serde(default)]
    pub ui_theme: UiTheme,
    #[serde(default)]
    pub ui_language: UiLanguage,
}

fn default_true() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            presets: Preset::defaults(),
            allow_performance_on_battery: false,
            allow_custom_on_low_wattage: false,
            auto_switch_preset: true,
            auto_switch_refresh_rate: true,
            power_source_debounce_ms: 3_000,
            telemetry_active_interval_ms: 1_000,
            telemetry_idle_interval_ms: 5_000,
            thermal_guard: ThermalGuardConfig::default(),
            keyboard_backlight: KeyboardBacklight::Off,
            saved_fan_curve: None,
            mini_fan_curve: true,
            automation: AutomationConfig::default(),
            quick_actions: QuickAction::defaults(),
            notifications: NotificationConfig::default(),
            power_optimizer: PowerOptimizerConfig::default(),
            runtime_gpu_mode: RuntimeGpuMode::Hybrid,
            gpu_apps: Vec::new(),
            close_action: CloseAction::Ask,
            start_minimized: true,
            ui_theme: UiTheme::Dark,
            ui_language: UiLanguage::Vi,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Capabilities;
    use crate::models::{
        ConflictingService, DeviceInfo, DeviceState, DgpuPowerState, DgpuProcess, DgpuStatus,
        PowerSource, Telemetry, ToggleStates,
    };

    #[test]
    fn keyboard_backlight_defaults_and_json_roundtrip() {
        assert_eq!(KeyboardBacklight::default(), KeyboardBacklight::Off);

        for level in [
            KeyboardBacklight::Off,
            KeyboardBacklight::Low,
            KeyboardBacklight::High,
        ] {
            let json = serde_json::to_string(&level).expect("serialize KeyboardBacklight");
            let parsed: KeyboardBacklight =
                serde_json::from_str(&json).expect("deserialize KeyboardBacklight");
            assert_eq!(parsed, level);
        }
    }

    #[test]
    fn app_config_keyboard_backlight_default_and_roundtrip() {
        let default_cfg = AppConfig::default();
        assert_eq!(default_cfg.keyboard_backlight, KeyboardBacklight::Off);
        assert_eq!(default_cfg.quick_actions.len(), 2);
        assert_eq!(default_cfg.quick_actions[0].id, "silent-battery");
        assert_eq!(default_cfg.quick_actions[1].id, "gaming-prep");
        assert!(default_cfg.notifications.enabled);
        assert!(default_cfg.notifications.on_power_mode);
        assert!(default_cfg.notifications.on_charger);
        assert!(default_cfg.notifications.on_thermal_guard);
        assert!(default_cfg.notifications.on_automation);
        assert_eq!(default_cfg.presets.len(), 5);
        assert_eq!(default_cfg.automation.rules[0].id, "ac_connected");
        assert_eq!(
            default_cfg.automation.rules[0].actions,
            vec![
                AutomationAction::PowerMode {
                    mode: PowerMode::Balanced,
                },
                AutomationAction::Delay { ms: 300 },
                AutomationAction::ApplyPowerOptimizer,
                AutomationAction::Delay { ms: 300 },
                AutomationAction::DisplayResolution {
                    width: 2560,
                    height: 1600,
                },
                AutomationAction::Delay { ms: 800 },
                AutomationAction::DisplayRefreshRate { hz: 165 },
                AutomationAction::Delay { ms: 300 },
                AutomationAction::DisplayScale { percent: 100 },
                AutomationAction::DisplayBrightness { percent: 80 },
                AutomationAction::SetRuntimeGpuMode {
                    mode: RuntimeGpuMode::Hybrid,
                },
            ]
        );
        assert_eq!(default_cfg.automation.rules[1].id, "battery_disconnected");
        assert_eq!(
            default_cfg.automation.rules[1].actions,
            vec![
                AutomationAction::SetRuntimeGpuMode {
                    mode: RuntimeGpuMode::IntegratedOnly,
                },
                AutomationAction::Delay { ms: 400 },
                AutomationAction::ApplyPreset {
                    preset_id: PresetId::BatterySaver,
                },
                AutomationAction::Delay { ms: 300 },
                AutomationAction::ApplyPowerOptimizer,
                AutomationAction::Delay { ms: 300 },
                AutomationAction::DisplayResolution {
                    width: 1680,
                    height: 1050,
                },
                AutomationAction::Delay { ms: 800 },
                AutomationAction::DisplayRefreshRate { hz: 60 },
                AutomationAction::Delay { ms: 300 },
                AutomationAction::DisplayScale { percent: 100 },
                AutomationAction::DisplayBrightness { percent: 50 },
                AutomationAction::KeyboardLight {
                    level: KeyboardBacklight::Off,
                },
                AutomationAction::SetToggle {
                    toggle: Toggle::UsbAlwaysOn,
                    enabled: false,
                },
                AutomationAction::SetToggle {
                    toggle: Toggle::LidLogoLight,
                    enabled: false,
                },
            ]
        );

        for level in [
            KeyboardBacklight::Off,
            KeyboardBacklight::Low,
            KeyboardBacklight::High,
        ] {
            let cfg = AppConfig {
                keyboard_backlight: level,
                ..Default::default()
            };
            let json = serde_json::to_string(&cfg).expect("serialize AppConfig");
            let parsed: AppConfig = serde_json::from_str(&json).expect("deserialize AppConfig");
            assert_eq!(parsed.keyboard_backlight, level);
        }
    }

    #[test]
    fn backward_compatible_app_config_and_capabilities_deserialization() {
        let legacy_cfg_json = r#"{
            "allow_performance_on_battery": true,
            "auto_switch_preset": true,
            "power_source_debounce_ms": 2500
        }"#;
        let parsed_cfg: AppConfig =
            serde_json::from_str(legacy_cfg_json).expect("deserialize legacy AppConfig");
        assert!(parsed_cfg.allow_performance_on_battery);
        assert_eq!(parsed_cfg.power_source_debounce_ms, 2500);
        assert!(!parsed_cfg.automation.enabled);
        assert_eq!(parsed_cfg.automation, AutomationConfig::default());
        assert_eq!(parsed_cfg.automation.rules.len(), 2);
        assert_eq!(parsed_cfg.automation.rules[0].id, "ac_connected");
        assert_eq!(parsed_cfg.automation.rules[1].id, "battery_disconnected");
        assert_eq!(parsed_cfg.quick_actions, QuickAction::defaults());
        assert_eq!(parsed_cfg.notifications, NotificationConfig::default());

        let legacy_caps_json = r#"{
            "custom_mode": true,
            "soft_limits_cpu": true,
            "soft_limits_gpu": true,
            "fan_curve": true,
            "mini_fan_curve": true,
            "conservation": true,
            "rapid_charge": true,
            "fn_lock": true,
            "usb_always_on": true,
            "keyboard_backlight": true
        }"#;
        let parsed_caps: Capabilities =
            serde_json::from_str(legacy_caps_json).expect("deserialize legacy Capabilities");
        assert!(parsed_caps.custom_mode);
        assert!(!parsed_caps.gpu_mode);
        assert_eq!(parsed_caps.model_name, "");
        assert!(!parsed_caps.overdrive);
        assert!(!parsed_caps.fan_full_speed);
        assert!(!parsed_caps.win_key_lock);
        assert!(!parsed_caps.touchpad_lock);
        assert!(!parsed_caps.camera_power);
        assert!(!parsed_caps.lid_logo_light);
        assert!(!parsed_caps.dgpu_control);

        // Legacy Phase 1 ToggleStates without the 6 new fields.
        let legacy_toggles_json = r#"{
            "conservation": true,
            "rapid_charge": false,
            "fn_lock": true,
            "usb_always_on": true,
            "mini_fan_curve": false
        }"#;
        let parsed_toggles: ToggleStates =
            serde_json::from_str(legacy_toggles_json).expect("deserialize legacy ToggleStates");
        assert!(parsed_toggles.conservation);
        assert!(parsed_toggles.fn_lock);
        assert!(!parsed_toggles.overdrive);
        assert!(!parsed_toggles.fan_full_speed);
        assert!(!parsed_toggles.win_key_lock);
        assert!(!parsed_toggles.touchpad_lock);
        assert!(!parsed_toggles.camera_power);
        assert!(!parsed_toggles.lid_logo_light);

        // Legacy Phase 1 Telemetry & DeviceState without new battery/sensor/dgpu/device_info fields.
        let legacy_state_json = r#"{
            "telemetry": {
                "cpu_temp_c": 52.5,
                "gpu_temp_c": 44.0,
                "ic_temp_c": 38.0,
                "fan1_rpm": 1800,
                "fan2_rpm": 1800,
                "cpu_package_w": 24.5,
                "gpu_w": 15.0,
                "battery_percent": 82,
                "battery_rate_w": 0.0,
                "power_source": "AcFull",
                "power_mode": "Balanced",
                "timestamp_ms": 123456789
            },
            "toggles": {
                "conservation": true,
                "rapid_charge": false,
                "fn_lock": true,
                "usb_always_on": true,
                "mini_fan_curve": true
            },
            "keyboard_backlight": "Low",
            "active_preset": "Full300W",
            "soft_limits": null,
            "manual_override": false,
            "thermal_guard_step": 0,
            "target_refresh_hz": 165,
            "fan_curve": {
                "points": [
                    {
                        "fan1_rpm": 0,
                        "fan2_rpm": 0,
                        "cpu_max_c": 127,
                        "cpu_min_c": 0,
                        "gpu_max_c": 127,
                        "gpu_min_c": 0,
                        "ic_max_c": 127,
                        "ic_min_c": 0,
                        "accel": 3,
                        "decel": 3
                    }
                ]
            }
        }"#;
        let parsed_state: DeviceState =
            serde_json::from_str(legacy_state_json).expect("deserialize legacy DeviceState");
        assert_eq!(parsed_state.telemetry.cpu_temp_c, 52.5);
        assert_eq!(parsed_state.telemetry.battery_health_percent, None);
        assert_eq!(parsed_state.telemetry.battery_cycle_count, None);
        assert_eq!(parsed_state.telemetry.on_battery_since_ms, None);
        assert_eq!(parsed_state.telemetry.cpu_usage_percent, None);
        assert_eq!(parsed_state.telemetry.nvme_temp_c, None);
        assert_eq!(parsed_state.dgpu_status, DgpuStatus::default());
        assert_eq!(parsed_state.device_info, DeviceInfo::default());
    }

    #[test]
    fn backward_compatible_phase1_toml_deserialization() {
        let phase1_toml = r#"
allow_performance_on_battery = false
allow_custom_on_low_wattage = true
auto_switch_preset = true
auto_switch_refresh_rate = true
power_source_debounce_ms = 3000
telemetry_active_interval_ms = 1000
telemetry_idle_interval_ms = 5000
keyboard_backlight = "Low"
mini_fan_curve = true

[thermal_guard]
enabled = true
cpu_trigger_c = 95.0
gpu_trigger_c = 87.0
hysteresis_c = 10.0
trigger_duration_ms = 10000
recovery_duration_ms = 30000
step_w = 10
max_steps = 3

[automation]
enabled = true

[[automation.rules]]
id = "ac_connected"
trigger = "AcConnected"
enabled = true
run_on_startup = true
actions = [
    { PowerMode = { mode = "Balanced" } },
    { DisplayScale = { percent = 125 } },
    { DisplayRefreshRate = { hz = 165 } },
]
"#;

        let parsed: AppConfig =
            toml::from_str(phase1_toml).expect("Phase 1 TOML should deserialize cleanly");
        assert!(parsed.allow_custom_on_low_wattage);
        assert_eq!(parsed.keyboard_backlight, KeyboardBacklight::Low);
        assert!(parsed.automation.enabled);
        assert_eq!(parsed.automation.rules.len(), 1);
        assert_eq!(
            parsed.automation.rules[0].actions[1],
            AutomationAction::DisplayScale { percent: 125 }
        );
        // New fields receive sensible defaults.
        assert_eq!(parsed.quick_actions, QuickAction::defaults());
        assert_eq!(parsed.notifications, NotificationConfig::default());
        assert!(parsed.notifications.enabled);
    }

    #[test]
    fn extended_models_triggers_actions_and_quick_actions_roundtrip() {
        let mut cfg = AppConfig::default();
        cfg.automation.enabled = true;
        cfg.automation.rules = vec![
            AutomationRule {
                id: "ac_full".to_string(),
                trigger: AutomationTrigger::AcFullConnected,
                enabled: true,
                run_on_startup: true,
                actions: vec![
                    AutomationAction::ApplyPreset {
                        preset_id: PresetId::Full300W,
                    },
                    AutomationAction::DisplayScale { percent: 275 },
                    AutomationAction::SetToggle {
                        toggle: Toggle::OverDrive,
                        enabled: true,
                    },
                    AutomationAction::SetToggle {
                        toggle: Toggle::LidLogoLight,
                        enabled: true,
                    },
                    AutomationAction::Delay { ms: 500 },
                    AutomationAction::Notify {
                        title: "300W AC Connected".to_string(),
                        body: "Performance ready".to_string(),
                    },
                ],
            },
            AutomationRule {
                id: "ac_low".to_string(),
                trigger: AutomationTrigger::AcLowWattageConnected,
                enabled: true,
                run_on_startup: false,
                actions: vec![AutomationAction::ApplyPreset {
                    preset_id: PresetId::Soft170W,
                }],
            },
            AutomationRule {
                id: "resume".to_string(),
                trigger: AutomationTrigger::OnResume,
                enabled: true,
                run_on_startup: false,
                actions: vec![AutomationAction::SetToggle {
                    toggle: Toggle::CameraPower,
                    enabled: false,
                }],
            },
            AutomationRule {
                id: "low_bat".to_string(),
                trigger: AutomationTrigger::BatteryPercentBelow { threshold: 20 },
                enabled: true,
                run_on_startup: false,
                actions: vec![
                    AutomationAction::DeactivateGpu,
                    AutomationAction::AudioMute { muted: true },
                    AutomationAction::TurnOffDisplay,
                ],
            },
            AutomationRule {
                id: "high_bat".to_string(),
                trigger: AutomationTrigger::BatteryPercentAbove { threshold: 80 },
                enabled: true,
                run_on_startup: false,
                actions: vec![AutomationAction::SetToggle {
                    toggle: Toggle::Conservation,
                    enabled: true,
                }],
            },
            AutomationRule {
                id: "ext_disp_in".to_string(),
                trigger: AutomationTrigger::ExternalDisplayConnected,
                enabled: true,
                run_on_startup: false,
                actions: vec![AutomationAction::DisplayRefreshRate { hz: 144 }],
            },
            AutomationRule {
                id: "ext_disp_out".to_string(),
                trigger: AutomationTrigger::ExternalDisplayDisconnected,
                enabled: true,
                run_on_startup: false,
                actions: vec![AutomationAction::DisplayRefreshRate { hz: 60 }],
            },
            AutomationRule {
                id: "game_start".to_string(),
                trigger: AutomationTrigger::ProcessStarted {
                    process_name: "cyberpunk.exe".to_string(),
                },
                enabled: true,
                run_on_startup: false,
                actions: vec![
                    AutomationAction::SetToggle {
                        toggle: Toggle::FanFullSpeed,
                        enabled: true,
                    },
                    AutomationAction::RunCommand {
                        command: "/usr/local/bin/game-hook.sh".to_string(),
                        args: vec!["--start".to_string()],
                    },
                ],
            },
            AutomationRule {
                id: "game_stop".to_string(),
                trigger: AutomationTrigger::ProcessStopped {
                    process_name: "cyberpunk.exe".to_string(),
                },
                enabled: true,
                run_on_startup: false,
                actions: vec![AutomationAction::SetToggle {
                    toggle: Toggle::FanFullSpeed,
                    enabled: false,
                }],
            },
        ];

        let serialized_toml = toml::to_string(&cfg).expect("serialize extended AppConfig to TOML");
        let parsed_toml: AppConfig =
            toml::from_str(&serialized_toml).expect("deserialize extended AppConfig from TOML");
        assert_eq!(parsed_toml, cfg);

        let serialized_json =
            serde_json::to_string(&cfg).expect("serialize extended AppConfig to JSON");
        let parsed_json: AppConfig =
            serde_json::from_str(&serialized_json).expect("deserialize extended AppConfig from JSON");
        assert_eq!(parsed_json, cfg);

        let telemetry = Telemetry {
            cpu_temp_c: 64.0,
            battery_percent: 90,
            battery_health_percent: Some(90.1),
            battery_energy_now_wh: Some(64.8),
            battery_energy_full_wh: Some(72.1),
            battery_energy_design_wh: Some(80.0),
            battery_voltage_v: Some(17.208),
            battery_cycle_count: Some(225),
            battery_time_remaining_mins: Some(210),
            on_battery_since_ms: Some(1_700_000_000_000),
            battery_min_discharge_w: Some(8.2),
            battery_max_discharge_w: Some(32.5),
            charger_low_wattage: Some(false),
            cpu_usage_percent: Some(18.5),
            cpu_freq_mhz: Some(3200),
            ram_used_mb: Some(8192),
            ram_total_mb: Some(16384),
            nvme_temp_c: Some(41.0),
            ..Telemetry::default()
        };
        let t_json = serde_json::to_string(&telemetry).expect("serialize Telemetry");
        let t_parsed: Telemetry = serde_json::from_str(&t_json).expect("deserialize Telemetry");
        assert_eq!(t_parsed, telemetry);

        let info = DeviceInfo {
            model_name: "Legion Y9000P IAH7H".to_string(),
            product_name: Some("82RF".to_string()),
            bios_version: Some("J2CN61WW".to_string()),
            kernel_version: Some("7.0.0-48-generic".to_string()),
            drivers_detected: vec![
                "ideapad_laptop".to_string(),
                "lenovo_wmi_gamezone".to_string(),
            ],
            conflicting_services: vec![ConflictingService {
                name: "thermald".to_string(),
                version: Some("2.5.11".to_string()),
                reason: "Older thermald may contend on RAPL powercap limits".to_string(),
            }],
        };
        let info_json = serde_json::to_string(&info).expect("serialize DeviceInfo");
        let info_parsed: DeviceInfo =
            serde_json::from_str(&info_json).expect("deserialize DeviceInfo");
        assert_eq!(info_parsed, info);

        let dgpu = DgpuStatus {
            state: DgpuPowerState::Active,
            pstate: Some("P0".to_string()),
            active_processes: vec![DgpuProcess {
                pid: 4242,
                name: "vkcube".to_string(),
                memory_mb: Some(128),
            }],
        };
        let dgpu_json = serde_json::to_string(&dgpu).expect("serialize DgpuStatus");
        let dgpu_parsed: DgpuStatus =
            serde_json::from_str(&dgpu_json).expect("deserialize DgpuStatus");
        assert_eq!(dgpu_parsed, dgpu);
    }

    #[test]
    fn power_source_unified_and_specific_automation_triggers() {
        for ac in [
            PowerSource::AcFull,
            PowerSource::AcLowWattage,
            PowerSource::AcUnknown,
        ] {
            assert!(ac.is_ac());
            assert_eq!(ac.automation_trigger(), AutomationTrigger::AcConnected);
        }

        assert_eq!(
            PowerSource::AcFull.specific_automation_trigger(),
            Some(AutomationTrigger::AcFullConnected)
        );
        assert_eq!(
            PowerSource::AcLowWattage.specific_automation_trigger(),
            Some(AutomationTrigger::AcLowWattageConnected)
        );
        assert_eq!(PowerSource::AcUnknown.specific_automation_trigger(), None);
        assert_eq!(PowerSource::Battery.specific_automation_trigger(), None);

        assert!(!PowerSource::Battery.is_ac());
        assert_eq!(
            PowerSource::Battery.automation_trigger(),
            AutomationTrigger::BatteryDisconnected
        );
    }

    #[test]
    fn v0117_config_deserializes_with_v110_defaults_and_roundtrips() {
        let v0117_toml = r#"
allow_performance_on_battery = false
allow_custom_on_low_wattage = false
auto_switch_preset = true
auto_switch_refresh_rate = true
power_source_debounce_ms = 3000
telemetry_active_interval_ms = 1000
telemetry_idle_interval_ms = 5000
keyboard_backlight = "Off"
mini_fan_curve = true

[automation]
enabled = true

[[automation.rules]]
id = "ac_connected"
trigger = "AcConnected"
enabled = true
run_on_startup = true
actions = [
    { PowerMode = { mode = "Balanced" } },
]
"#;
        let parsed: AppConfig = toml::from_str(v0117_toml).expect("v0.1.17 TOML must parse");
        assert!(parsed.power_optimizer.enabled);
        assert!(!parsed.power_optimizer.battery.cpu_turbo_enabled);
        assert_eq!(parsed.power_optimizer.battery.cpu_epp, CpuEppPolicy::BalancePower);
        assert_eq!(parsed.power_optimizer.battery.cpu_max_perf_pct, 75);
        assert_eq!(parsed.power_optimizer.battery.pcore_max_freq_mhz, Some(2200));
        assert_eq!(parsed.runtime_gpu_mode, RuntimeGpuMode::Hybrid);
        assert!(parsed.gpu_apps.is_empty());

        let mut full = parsed.clone();
        full.gpu_apps.push(GpuAppProfile {
            app_id: "blender.desktop".to_string(),
            name: "Blender".to_string(),
            exec_preview: "blender %f".to_string(),
            desktop_file: Some("/usr/share/applications/blender.desktop".to_string()),
            custom_binary: None,
            enabled: true,
        });
        full.automation.rules[0].actions.push(AutomationAction::SetRuntimeGpuMode {
            mode: RuntimeGpuMode::Hybrid,
        });
        full.automation.rules[0].actions.push(AutomationAction::ApplyPowerOptimizer);
        let serialized = toml::to_string(&full).expect("serialize v1.1.0 TOML");
        let reparsed: AppConfig = toml::from_str(&serialized).expect("reparse v1.1.0 TOML");
        assert_eq!(reparsed, full);

        assert_eq!(
            RuntimeGpuMode::from_slug("integrated"),
            Some(RuntimeGpuMode::IntegratedOnly)
        );
        assert_eq!(RuntimeGpuMode::from_slug("hybrid"), Some(RuntimeGpuMode::Hybrid));
        assert_eq!(
            RuntimeGpuMode::from_slug("dedicated"),
            Some(RuntimeGpuMode::DedicatedOffload)
        );
        assert_eq!(RuntimeGpuMode::from_slug("unknown"), None);
    }
}
