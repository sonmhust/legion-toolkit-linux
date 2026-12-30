use serde::{Deserialize, Serialize};

use crate::backend::Capabilities;
use crate::config::{AppConfig, AutomationTrigger};
use crate::models::{DeviceInfo, DeviceState, DgpuStatus, PowerSource, PresetId, Telemetry, Toggle};

pub const DEFAULT_TCP_ADDR: &str = "127.0.0.1:47321";
pub const DEFAULT_UNIX_SOCKET: &str = "/run/legion-ctl/daemon.sock";
pub const PROTOCOL_VERSION: u32 = 1;

pub const IPC_METHOD_DEACTIVATE_DGPU: &str = "deactivate_dgpu";
pub const IPC_METHOD_RUN_QUICK_ACTION: &str = "run_quick_action";
pub const IPC_METHOD_GET_DIAGNOSTICS: &str = "get_diagnostics";
pub const IPC_METHOD_EXPORT_CONFIG: &str = "export_config";
pub const IPC_METHOD_IMPORT_CONFIG: &str = "import_config";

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
        AppConfig, AutomationAction, AutomationConfig, AutomationRule, AutomationTrigger,
        NotificationConfig, QuickAction, ThermalGuardConfig,
    };
    use crate::fan_curve::{FanCurve, FanCurvePoint};
    use crate::models::{
        ConflictingService, DeviceInfo, DeviceState, DgpuPowerState, DgpuProcess, DgpuStatus,
        GpuWorkingMode, KeyboardBacklight, PowerMode, PowerSource, Preset, PresetId, SoftLimits,
        Telemetry, Toggle, ToggleStates,
    };
    use crate::presets::BudgetCheck;

    use super::{
        AutomationRunOutcome, CommandOutcome, DeactivateDgpuResult, DebugSimAction,
        DiagnosticsBundle, ExportConfigResult, HelloInfo, ImportConfigParams, ImportConfigResult,
        IpcErrorPayload, IpcEvent, IpcRequest, IpcResponse, PolicyError, PolicyWarning,
        QuickActionRunOutcome, RunQuickActionParams,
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
        AppConfig::export_all().expect("export AppConfig");
        AutomationAction::export_all().expect("export AutomationAction");
        AutomationConfig::export_all().expect("export AutomationConfig");
        AutomationRule::export_all().expect("export AutomationRule");
        AutomationRunOutcome::export_all().expect("export AutomationRunOutcome");
        AutomationTrigger::export_all().expect("export AutomationTrigger");
        BackendError::export_all().expect("export BackendError");
        BudgetCheck::export_all().expect("export BudgetCheck");
        Capabilities::export_all().expect("export Capabilities");
        CommandOutcome::export_all().expect("export CommandOutcome");
        ConflictingService::export_all().expect("export ConflictingService");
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
        GpuWorkingMode::export_all().expect("export GpuWorkingMode");
        HelloInfo::export_all().expect("export HelloInfo");
        ImportConfigParams::export_all().expect("export ImportConfigParams");
        ImportConfigResult::export_all().expect("export ImportConfigResult");
        IpcErrorPayload::export_all().expect("export IpcErrorPayload");
        IpcEvent::export_all().expect("export IpcEvent");
        IpcRequest::export_all().expect("export IpcRequest");
        IpcResponse::export_all().expect("export IpcResponse");
        KeyboardBacklight::export_all().expect("export KeyboardBacklight");
        NotificationConfig::export_all().expect("export NotificationConfig");
        PolicyError::export_all().expect("export PolicyError");
        PolicyWarning::export_all().expect("export PolicyWarning");
        PowerMode::export_all().expect("export PowerMode");
        PowerSource::export_all().expect("export PowerSource");
        Preset::export_all().expect("export Preset");
        PresetId::export_all().expect("export PresetId");
        QuickAction::export_all().expect("export QuickAction");
        QuickActionRunOutcome::export_all().expect("export QuickActionRunOutcome");
        RunQuickActionParams::export_all().expect("export RunQuickActionParams");
        SoftLimits::export_all().expect("export SoftLimits");
        Telemetry::export_all().expect("export Telemetry");
        ThermalGuardConfig::export_all().expect("export ThermalGuardConfig");
        Toggle::export_all().expect("export Toggle");
        ToggleStates::export_all().expect("export ToggleStates");

        let type_names = [
            "AppConfig",
            "AutomationAction",
            "AutomationConfig",
            "AutomationRule",
            "AutomationRunOutcome",
            "AutomationTrigger",
            "BackendError",
            "BudgetCheck",
            "Capabilities",
            "CommandOutcome",
            "ConflictingService",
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
            "GpuWorkingMode",
            "HelloInfo",
            "ImportConfigParams",
            "ImportConfigResult",
            "IpcErrorPayload",
            "IpcEvent",
            "IpcRequest",
            "IpcResponse",
            "KeyboardBacklight",
            "NotificationConfig",
            "PolicyError",
            "PolicyWarning",
            "PowerMode",
            "PowerSource",
            "Preset",
            "PresetId",
            "QuickAction",
            "QuickActionRunOutcome",
            "RunQuickActionParams",
            "SoftLimits",
            "Telemetry",
            "ThermalGuardConfig",
            "Toggle",
            "ToggleStates",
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
