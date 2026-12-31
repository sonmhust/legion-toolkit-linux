use serde::{Deserialize, Serialize};

use crate::backend::Capabilities;
use crate::config::{AppConfig, AutomationTrigger};
use crate::models::{
    DeviceInfo, DeviceState, DgpuStatus, GpuAppProfile, GpuLeaseInfo, HardwareProfile,
    PowerSource, PresetId, RuntimeGpuMode, Telemetry, Toggle,
};

pub const DEFAULT_TCP_ADDR: &str = "127.0.0.1:47321";
pub const DEFAULT_UNIX_SOCKET: &str = "/run/legion-linux-toolkit/daemon.sock";
pub const LEGACY_UNIX_SOCKET: &str = "/run/legion-ctl/daemon.sock";
pub const DEFAULT_GPU_MODE_FILE: &str = "/run/legion-linux-toolkit/gpu-mode";
pub const DEFAULT_HARDWARE_PROFILE_PATH: &str =
    "/var/lib/legion-linux-toolkit/hardware-profile.json";
pub const PROTOCOL_VERSION: u32 = 2;

pub const IPC_METHOD_DEACTIVATE_DGPU: &str = "deactivate_dgpu";
pub const IPC_METHOD_RUN_QUICK_ACTION: &str = "run_quick_action";
pub const IPC_METHOD_GET_DIAGNOSTICS: &str = "get_diagnostics";
pub const IPC_METHOD_EXPORT_CONFIG: &str = "export_config";
pub const IPC_METHOD_IMPORT_CONFIG: &str = "import_config";
pub const IPC_METHOD_SET_RUNTIME_GPU_MODE: &str = "set_runtime_gpu_mode";
pub const IPC_METHOD_ACQUIRE_GPU_LEASE: &str = "acquire_gpu_lease";
pub const IPC_METHOD_RELEASE_GPU_LEASE: &str = "release_gpu_lease";
pub const IPC_METHOD_LIST_GPU_APPS: &str = "list_gpu_apps";
pub const IPC_METHOD_SET_GPU_APPS: &str = "set_gpu_apps";
pub const IPC_METHOD_SET_BUILD_BOOST: &str = "set_build_boost";
pub const IPC_METHOD_GET_HARDWARE_PROFILE: &str = "get_hardware_profile";
pub const IPC_METHOD_REPROBE_HARDWARE: &str = "reprobe_hardware";
pub const IPC_METHOD_APPLY_POWER_OPTIMIZER: &str = "apply_power_optimizer";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum PolicyError {
    #[error("Custom mode is hardware-blocked on battery (J2CN firmware quirk)")]
    BlockedOnBattery,
    #[error("Performance mode is blocked on battery by policy")]
    BlockedPerformanceOnBattery,
    #[error("Custom mode is blocked on low-wattage AC by policy")]
    BlockedOnLowWattage,
    #[error("{field} value {actual} is out of range [{min}, {max}]")]
    OutOfRange {
        field: String,
        #[cfg_attr(feature = "ts", ts(type = "number"))]
        min: i64,
        #[cfg_attr(feature = "ts", ts(type = "number"))]
        max: i64,
        #[cfg_attr(feature = "ts", ts(type = "number"))]
        actual: i64,
    },
    #[error("invalid {field}: {reason}")]
    InvalidValue {
        field: String,
        reason: String,
    },
    #[error("invalid fan curve: {0}")]
    InvalidFanCurve(String),
    #[error("{requested:?} is mutually exclusive with {conflicts_with:?}")]
    MutuallyExclusive {
        requested: Toggle,
        conflicts_with: Toggle,
    },
    #[error("operation unsupported")]
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum PolicyWarning {
    PerformanceOnLowWattage,
    CustomOnLowWattage,
    Exceeds170WBudget {
        estimated_w: u32,
        budget_limit_w: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct CommandOutcome {
    pub state: DeviceState,
    pub warnings: Vec<PolicyWarning>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct AutomationRunOutcome {
    pub rule_id: String,
    pub state: DeviceState,
    pub applied_steps: u32,
    pub skipped_steps: u32,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct DeactivateDgpuResult {
    pub terminated_pids: Vec<u32>,
    pub dgpu_status: DgpuStatus,
    pub state: DeviceState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct RunQuickActionParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct QuickActionRunOutcome {
    pub quick_action_id: String,
    pub state: DeviceState,
    pub applied_steps: u32,
    pub skipped_steps: u32,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct DiagnosticsBundle {
    pub protocol_version: u32,
    pub backend: String,
    pub device_info: DeviceInfo,
    pub capabilities: Capabilities,
    pub state: DeviceState,
    pub config: AppConfig,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub collected_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct ExportConfigResult {
    pub format: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct ImportConfigParams {
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct ImportConfigResult {
    pub config: AppConfig,
    pub state: DeviceState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SetRuntimeGpuModeParams {
    pub mode: RuntimeGpuMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct AcquireGpuLeaseParams {
    pub app_id: String,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct AcquireGpuLeaseResult {
    pub granted: bool,
    pub mode: RuntimeGpuMode,
    pub lease: Option<GpuLeaseInfo>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct ReleaseGpuLeaseParams {
    pub lease_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SetGpuAppsParams {
    pub apps: Vec<GpuAppProfile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct SetBuildBoostParams {
    pub active: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub duration_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct BuildBoostResult {
    pub active: bool,
    pub battery_max_perf_pct: u8,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub expires_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct RuntimeGpuModeResult {
    pub mode: RuntimeGpuMode,
    pub vfs_locked: bool,
    pub dgpu_status: DgpuStatus,
    pub active_leases: Vec<GpuLeaseInfo>,
    pub state: DeviceState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct HardwareProfileResult {
    pub profile: HardwareProfile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct IpcRequest {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    pub method: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "unknown"))]
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct IpcErrorPayload {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct IpcResponse {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional, type = "unknown"))]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub error: Option<IpcErrorPayload>,
}

impl IpcResponse {
    #[must_use]
    pub fn ok(id: u64, result: serde_json::Value) -> Self {
        Self {
            id,
            result: Some(result),
            error: None,
        }
    }

    #[must_use]
    pub fn err(id: u64, code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id,
            result: None,
            error: Some(IpcErrorPayload {
                code: code.into(),
                message: message.into(),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct HelloInfo {
    pub protocol_version: u32,
    pub backend: String,
    pub capabilities: Capabilities,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub enum DebugSimAction {
    SetPowerSource(PowerSource),
    SetCpuTempOverride(Option<f32>),
    SetGpuTempOverride(Option<f32>),
    SetLoadPercent(u8),
    SetNoiseEnabled(bool),
    TriggerParkedCustomQuirk,
    InjectBackendError(Option<String>),
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum IpcEvent {
    Telemetry(Telemetry),
    StateChanged(DeviceState),
    PresetApplied {
        preset_id: PresetId,
        reason: String,
    },
    DisplayRefreshRequested {
        hz: u32,
    },
    DisplayBrightnessRequested {
        percent: u8,
    },
    DisplayResolutionRequested {
        width: u32,
        height: u32,
    },
    DisplayScaleRequested {
        percent: u16,
    },
    NotifyRequested {
        title: String,
        body: String,
    },
    RunCommandRequested {
        command: String,
        args: Vec<String>,
    },
    TurnOffDisplayRequested,
    AudioMuteRequested {
        muted: bool,
    },
    DgpuStatusChanged {
        status: DgpuStatus,
    },
    RuntimeGpuModeChanged {
        mode: RuntimeGpuMode,
        vfs_locked: bool,
        active_leases: Vec<GpuLeaseInfo>,
    },
    BuildBoostChanged {
        active: bool,
        #[cfg_attr(feature = "ts", ts(type = "number | null"))]
        expires_at_ms: Option<u64>,
    },
    AutomationRuleExecuted {
        rule_id: String,
        trigger: AutomationTrigger,
        applied_steps: u32,
        skipped_steps: u32,
    },
    ThermalGuardTriggered {
        step: u8,
        active: bool,
        cpu_temp_c: f32,
        gpu_temp_c: Option<f32>,
    },
    Warning {
        code: String,
        message: String,
    },
}

#[cfg(test)]
mod ipc_tests {
    use super::*;
    use crate::models::{DgpuPowerState, DgpuProcess};

    #[test]
    fn new_ipc_events_and_payloads_roundtrip() {
        let events = vec![
            IpcEvent::DisplayScaleRequested { percent: 275 },
            IpcEvent::NotifyRequested {
                title: "Legion Ctl".to_string(),
                body: "Switched to Quiet".to_string(),
            },
            IpcEvent::RunCommandRequested {
                command: "/usr/bin/notify-send".to_string(),
                args: vec!["hi".to_string()],
            },
            IpcEvent::TurnOffDisplayRequested,
            IpcEvent::AudioMuteRequested { muted: true },
            IpcEvent::DgpuStatusChanged {
                status: DgpuStatus {
                    state: DgpuPowerState::Suspended,
                    pstate: Some("P8".to_string()),
                    active_processes: vec![DgpuProcess {
                        pid: 100,
                        name: "blender".to_string(),
                        memory_mb: Some(512),
                    }],
                },
            },
        ];

        for event in events {
            let json = serde_json::to_string(&event).expect("serialize IpcEvent");
            let parsed: IpcEvent = serde_json::from_str(&json).expect("deserialize IpcEvent");
            assert_eq!(parsed, event);
        }

        let run_qa = RunQuickActionParams {
            id: "silent-battery".to_string(),
        };
        let run_qa_parsed: RunQuickActionParams =
            serde_json::from_str(&serde_json::to_string(&run_qa).unwrap()).unwrap();
        assert_eq!(run_qa_parsed, run_qa);

        let export_res = ExportConfigResult {
            format: "toml".to_string(),
            content: "auto_switch_preset = true\n".to_string(),
        };
        let export_parsed: ExportConfigResult =
            serde_json::from_str(&serde_json::to_string(&export_res).unwrap()).unwrap();
        assert_eq!(export_parsed, export_res);

        let import_params = ImportConfigParams {
            content: export_res.content.clone(),
        };
        let import_parsed: ImportConfigParams =
            serde_json::from_str(&serde_json::to_string(&import_params).unwrap()).unwrap();
        assert_eq!(import_parsed, import_params);
    }
}

#[cfg(all(test, feature = "ts"))]
mod ts_export_tests {
    use std::path::PathBuf;

    use ts_rs::TS;

    use crate::backend::{BackendError, Capabilities};
    use crate::config::{
        AppConfig, AspmPolicy, AutomationAction, AutomationConfig, AutomationRule,
        AutomationTrigger, CloseAction, CpuEppPolicy, NotificationConfig, PowerOptimizerConfig,
        PowerRoleTuning, QuickAction, ThermalGuardConfig, UiLanguage, UiTheme,
    };
    use crate::fan_curve::{FanCurve, FanCurvePoint};
    use crate::models::{
        BatteryHardwareInfo, BiosInterfaceReport, ConflictingService, DeviceInfo, DeviceState,
        DgpuPowerState, DgpuProcess, DgpuStatus, FeatureAvailability, GpuAppProfile, GpuLeaseInfo,
        GpuWorkingMode, HardwareProfile, KeyboardBacklight, PanelHardwareInfo, PowerMode,
        PowerSource, Preset, PresetId, RuntimeGpuMode, SoftLimits, StorageDriveInfo, Telemetry,
        Toggle, ToggleStates,
    };
    use crate::presets::BudgetCheck;

    use super::{
        AcquireGpuLeaseParams, AcquireGpuLeaseResult, AutomationRunOutcome, BuildBoostResult,
        CommandOutcome, DeactivateDgpuResult, DebugSimAction, DiagnosticsBundle,
        ExportConfigResult, HardwareProfileResult, HelloInfo, ImportConfigParams,
        ImportConfigResult, IpcErrorPayload, IpcEvent, IpcRequest, IpcResponse, PolicyError,
        PolicyWarning, QuickActionRunOutcome, ReleaseGpuLeaseParams, RunQuickActionParams,
        RuntimeGpuModeResult, SetBuildBoostParams, SetGpuAppsParams, SetRuntimeGpuModeParams,
    };

    #[test]
    fn write_bindings_index_ts() {
        let out_dir = std::env::var_os("TS_RS_EXPORT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../apps/legion-gui/src/bindings")
            });
        std::fs::create_dir_all(&out_dir).expect("failed to create bindings directory");

        // Ensure all exported types and their dependencies are written to disk before building index.ts.
        AcquireGpuLeaseParams::export_all().expect("export AcquireGpuLeaseParams");
        AcquireGpuLeaseResult::export_all().expect("export AcquireGpuLeaseResult");
        AppConfig::export_all().expect("export AppConfig");
        AspmPolicy::export_all().expect("export AspmPolicy");
        AutomationAction::export_all().expect("export AutomationAction");
        AutomationConfig::export_all().expect("export AutomationConfig");
        AutomationRule::export_all().expect("export AutomationRule");
        AutomationRunOutcome::export_all().expect("export AutomationRunOutcome");
        AutomationTrigger::export_all().expect("export AutomationTrigger");
        BackendError::export_all().expect("export BackendError");
        BatteryHardwareInfo::export_all().expect("export BatteryHardwareInfo");
        BiosInterfaceReport::export_all().expect("export BiosInterfaceReport");
        BudgetCheck::export_all().expect("export BudgetCheck");
        BuildBoostResult::export_all().expect("export BuildBoostResult");
        Capabilities::export_all().expect("export Capabilities");
        CloseAction::export_all().expect("export CloseAction");
        CommandOutcome::export_all().expect("export CommandOutcome");
        ConflictingService::export_all().expect("export ConflictingService");
        CpuEppPolicy::export_all().expect("export CpuEppPolicy");
        DeactivateDgpuResult::export_all().expect("export DeactivateDgpuResult");
        DebugSimAction::export_all().expect("export DebugSimAction");
        DeviceInfo::export_all().expect("export DeviceInfo");
        DeviceState::export_all().expect("export DeviceState");
        DgpuPowerState::export_all().expect("export DgpuPowerState");
        DgpuProcess::export_all().expect("export DgpuProcess");
        DgpuStatus::export_all().expect("export DgpuStatus");
        DiagnosticsBundle::export_all().expect("export DiagnosticsBundle");
        ExportConfigResult::export_all().expect("export ExportConfigResult");
        FanCurve::export_all().expect("export FanCurve");
        FanCurvePoint::export_all().expect("export FanCurvePoint");
        FeatureAvailability::export_all().expect("export FeatureAvailability");
        GpuAppProfile::export_all().expect("export GpuAppProfile");
        GpuLeaseInfo::export_all().expect("export GpuLeaseInfo");
        GpuWorkingMode::export_all().expect("export GpuWorkingMode");
        HardwareProfile::export_all().expect("export HardwareProfile");
        HardwareProfileResult::export_all().expect("export HardwareProfileResult");
        HelloInfo::export_all().expect("export HelloInfo");
        ImportConfigParams::export_all().expect("export ImportConfigParams");
        ImportConfigResult::export_all().expect("export ImportConfigResult");
        IpcErrorPayload::export_all().expect("export IpcErrorPayload");
        IpcEvent::export_all().expect("export IpcEvent");
        IpcRequest::export_all().expect("export IpcRequest");
        IpcResponse::export_all().expect("export IpcResponse");
        KeyboardBacklight::export_all().expect("export KeyboardBacklight");
        NotificationConfig::export_all().expect("export NotificationConfig");
        PanelHardwareInfo::export_all().expect("export PanelHardwareInfo");
        PolicyError::export_all().expect("export PolicyError");
        PolicyWarning::export_all().expect("export PolicyWarning");
        PowerMode::export_all().expect("export PowerMode");
        PowerOptimizerConfig::export_all().expect("export PowerOptimizerConfig");
        PowerRoleTuning::export_all().expect("export PowerRoleTuning");
        PowerSource::export_all().expect("export PowerSource");
        Preset::export_all().expect("export Preset");
        PresetId::export_all().expect("export PresetId");
        QuickAction::export_all().expect("export QuickAction");
        QuickActionRunOutcome::export_all().expect("export QuickActionRunOutcome");
        ReleaseGpuLeaseParams::export_all().expect("export ReleaseGpuLeaseParams");
        RunQuickActionParams::export_all().expect("export RunQuickActionParams");
        RuntimeGpuMode::export_all().expect("export RuntimeGpuMode");
        RuntimeGpuModeResult::export_all().expect("export RuntimeGpuModeResult");
        SetBuildBoostParams::export_all().expect("export SetBuildBoostParams");
        SetGpuAppsParams::export_all().expect("export SetGpuAppsParams");
        SetRuntimeGpuModeParams::export_all().expect("export SetRuntimeGpuModeParams");
        SoftLimits::export_all().expect("export SoftLimits");
        StorageDriveInfo::export_all().expect("export StorageDriveInfo");
        Telemetry::export_all().expect("export Telemetry");
        ThermalGuardConfig::export_all().expect("export ThermalGuardConfig");
        Toggle::export_all().expect("export Toggle");
        ToggleStates::export_all().expect("export ToggleStates");
        UiLanguage::export_all().expect("export UiLanguage");
        UiTheme::export_all().expect("export UiTheme");

        let type_names = [
            "AcquireGpuLeaseParams",
            "AcquireGpuLeaseResult",
            "AppConfig",
            "AspmPolicy",
            "AutomationAction",
            "AutomationConfig",
            "AutomationRule",
            "AutomationRunOutcome",
            "AutomationTrigger",
            "BackendError",
            "BatteryHardwareInfo",
            "BiosInterfaceReport",
            "BudgetCheck",
            "BuildBoostResult",
            "Capabilities",
            "CloseAction",
            "CommandOutcome",
            "ConflictingService",
            "CpuEppPolicy",
            "DeactivateDgpuResult",
            "DebugSimAction",
            "DeviceInfo",
            "DeviceState",
            "DgpuPowerState",
            "DgpuProcess",
            "DgpuStatus",
            "DiagnosticsBundle",
            "ExportConfigResult",
            "FanCurve",
            "FanCurvePoint",
            "FeatureAvailability",
            "GpuAppProfile",
            "GpuLeaseInfo",
            "GpuWorkingMode",
            "HardwareProfile",
            "HardwareProfileResult",
            "HelloInfo",
            "ImportConfigParams",
            "ImportConfigResult",
            "IpcErrorPayload",
            "IpcEvent",
            "IpcRequest",
            "IpcResponse",
            "KeyboardBacklight",
            "NotificationConfig",
            "PanelHardwareInfo",
            "PolicyError",
            "PolicyWarning",
            "PowerMode",
            "PowerOptimizerConfig",
            "PowerRoleTuning",
            "PowerSource",
            "Preset",
            "PresetId",
            "QuickAction",
            "QuickActionRunOutcome",
            "ReleaseGpuLeaseParams",
            "RunQuickActionParams",
            "RuntimeGpuMode",
            "RuntimeGpuModeResult",
            "SetBuildBoostParams",
            "SetGpuAppsParams",
            "SetRuntimeGpuModeParams",
            "SoftLimits",
            "StorageDriveInfo",
            "Telemetry",
            "ThermalGuardConfig",
            "Toggle",
            "ToggleStates",
            "UiLanguage",
            "UiTheme",
        ];

        let mut content = String::from(
            "// Auto-generated by legion-core (`cargo test -p legion-core --features ts`).\n",
        );
        for name in type_names {
            content.push_str(&format!("export type {{ {name} }} from \"./{name}\";\n"));
        }

        std::fs::write(out_dir.join("index.ts"), content).expect("failed to write index.ts");
    }
}
