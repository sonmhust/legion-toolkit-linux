//! Core domain models, IPC protocol types, power presets, fan curve validation,
//! and safety policy rules shared by `legion-daemon`, `legion-cli`, and `legion-gui`.

pub mod backend;
pub mod config;
pub mod fan_curve;
pub mod ipc;
pub mod models;
pub mod policy;
pub mod presets;

pub use backend::{BackendError, Capabilities, HardwareBackend};
pub use config::{
    AppConfig, AutomationAction, AutomationConfig, AutomationRule, AutomationTrigger,
    NotificationConfig, QuickAction, ThermalGuardConfig,
};
pub use fan_curve::{
    FanCurve, FanCurvePoint, FAN_CURVE_TEMP_SENTINEL, MAX_FAN_CURVE_POINTS, MAX_FAN_RPM,
};
pub use ipc::{
    AutomationRunOutcome, CommandOutcome, DeactivateDgpuResult, DebugSimAction, DiagnosticsBundle,
    ExportConfigResult, HelloInfo, ImportConfigParams, ImportConfigResult, IpcErrorPayload,
    IpcEvent, IpcRequest, IpcResponse, PolicyError, PolicyWarning, QuickActionRunOutcome,
    RunQuickActionParams, DEFAULT_TCP_ADDR, DEFAULT_UNIX_SOCKET, IPC_METHOD_DEACTIVATE_DGPU,
    IPC_METHOD_EXPORT_CONFIG, IPC_METHOD_GET_DIAGNOSTICS, IPC_METHOD_IMPORT_CONFIG,
    IPC_METHOD_RUN_QUICK_ACTION, PROTOCOL_VERSION,
};
pub use models::{
    ConflictingService, DeviceInfo, DeviceState, DgpuPowerState, DgpuProcess, DgpuStatus,
    GpuWorkingMode, KeyboardBacklight, PowerMode, PowerSource, Preset, PresetId, SoftLimits,
    Telemetry, Toggle, ToggleStates,
};
pub use policy::{
    apply_thermal_guard_reduction, ApplicationOrder, PolicyEngine, PowerSourceDebouncer,
    ThermalGuard, ThermalGuardTransition, AUTOMATION_DELAY_MAX_MS, BATTERY_TRIGGER_MAX_PERCENT,
    BATTERY_TRIGGER_MIN_PERCENT, CPU_PL1_MAX_W, CPU_PL1_MIN_W, CPU_PL2_MAX_W,
    DEFAULT_FULL_BASELINE, DISPLAY_SCALE_MAX_PERCENT, DISPLAY_SCALE_MIN_PERCENT, GPU_MAX_W,
    GPU_MIN_W,
};
pub use presets::{
    charger_budget_limit_w, charger_wattage, check_170w_budget, check_charger_budget,
    ensure_default_presets, find_preset, preset_for_source, BudgetCheck, BUDGET_170W_FACTOR,
    BUDGET_170W_LIMIT_W, BUDGET_FACTOR, PRESET_ORDER, SYSTEM_OVERHEAD_W,
};
