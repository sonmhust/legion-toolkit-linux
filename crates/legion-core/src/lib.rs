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
    AppConfig, AspmPolicy, AutomationAction, AutomationConfig, AutomationRule, AutomationTrigger,
    CloseAction, CpuEppPolicy, NotificationConfig, PowerOptimizerConfig, PowerRoleTuning,
    QuickAction, ThermalGuardConfig, UiLanguage, UiTheme,
};
pub use fan_curve::{
    FanCurve, FanCurvePoint, FAN_CURVE_TEMP_SENTINEL, MAX_FAN_CURVE_POINTS, MAX_FAN_RPM,
};
pub use ipc::{
    AcquireGpuLeaseParams, AcquireGpuLeaseResult, AutomationRunOutcome, BuildBoostResult,
    CommandOutcome, DeactivateDgpuResult, DebugSimAction, DiagnosticsBundle, ExportConfigResult,
    HardwareProfileResult, HelloInfo, ImportConfigParams, ImportConfigResult, IpcErrorPayload,
    IpcEvent, IpcRequest, IpcResponse, PolicyError, PolicyWarning, QuickActionRunOutcome,
    ReleaseGpuLeaseParams, RunQuickActionParams, RuntimeGpuModeResult, SetBuildBoostParams,
    SetGpuAppsParams, SetRuntimeGpuModeParams, DEFAULT_GPU_MODE_FILE,
    DEFAULT_HARDWARE_PROFILE_PATH, DEFAULT_TCP_ADDR, DEFAULT_UNIX_SOCKET,
    IPC_METHOD_ACQUIRE_GPU_LEASE, IPC_METHOD_APPLY_POWER_OPTIMIZER, IPC_METHOD_DEACTIVATE_DGPU,
    IPC_METHOD_EXPORT_CONFIG, IPC_METHOD_GET_DIAGNOSTICS, IPC_METHOD_GET_HARDWARE_PROFILE,
    IPC_METHOD_IMPORT_CONFIG, IPC_METHOD_LIST_GPU_APPS, IPC_METHOD_RELEASE_GPU_LEASE,
    IPC_METHOD_REPROBE_HARDWARE, IPC_METHOD_RUN_QUICK_ACTION, IPC_METHOD_SET_BUILD_BOOST,
    IPC_METHOD_SET_GPU_APPS, IPC_METHOD_SET_RUNTIME_GPU_MODE, LEGACY_UNIX_SOCKET, PROTOCOL_VERSION,
};
pub use models::{
    BatteryHardwareInfo, BiosInterfaceReport, ConflictingService, DeviceInfo, DeviceState,
    DgpuPowerState, DgpuProcess, DgpuStatus, FeatureAvailability, GpuAppProfile, GpuLeaseInfo,
    GpuWorkingMode, HardwareProfile, KeyboardBacklight, PanelHardwareInfo, PowerMode, PowerSource,
    Preset, PresetId, RuntimeGpuMode, SoftLimits, StorageDriveInfo, Telemetry, Toggle,
    ToggleStates,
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
