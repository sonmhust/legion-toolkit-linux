use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::sysfs::current_timestamp_ms;

use serde::Deserialize;
use tokio::sync::{broadcast, watch, Mutex, Notify};

use legion_core::{
    apply_thermal_guard_reduction, check_charger_budget, find_preset, preset_for_source,
    AcquireGpuLeaseParams, AppConfig, ApplicationOrder, AutomationAction, AutomationRule,
    AutomationRunOutcome, AutomationTrigger, BackendError, BuildBoostResult, CommandOutcome,
    DeactivateDgpuResult, DebugSimAction, DeviceInfo, DeviceState, DgpuPowerState, DgpuStatus,
    DiagnosticsBundle, ExportConfigResult, FanCurve, GpuWorkingMode, HardwareBackend,
    HardwareProfile, HardwareProfileResult, HelloInfo, ImportConfigParams, ImportConfigResult,
    IpcErrorPayload, IpcEvent, IpcRequest, IpcResponse, KeyboardBacklight, PolicyEngine,
    PolicyError, PolicyWarning, PowerMode, PowerSource, PowerSourceDebouncer, PresetId,
    QuickActionRunOutcome, ReleaseGpuLeaseParams, RunQuickActionParams, RuntimeGpuMode,
    RuntimeGpuModeResult, SetBuildBoostParams, SetGpuAppsParams, SetRuntimeGpuModeParams,
    SoftLimits, Telemetry, ThermalGuard, Toggle, ToggleStates, UiLanguage,
    AUTOMATION_DELAY_MAX_MS,
    DEFAULT_GPU_MODE_FILE, DEFAULT_HARDWARE_PROFILE_PATH, IPC_METHOD_ACQUIRE_GPU_LEASE,
    IPC_METHOD_APPLY_POWER_OPTIMIZER, IPC_METHOD_DEACTIVATE_DGPU, IPC_METHOD_EXPORT_CONFIG,
    IPC_METHOD_GET_DIAGNOSTICS, IPC_METHOD_GET_HARDWARE_PROFILE, IPC_METHOD_IMPORT_CONFIG,
    IPC_METHOD_LIST_GPU_APPS, IPC_METHOD_RELEASE_GPU_LEASE, IPC_METHOD_REPROBE_HARDWARE,
    IPC_METHOD_RUN_QUICK_ACTION, IPC_METHOD_SET_BUILD_BOOST, IPC_METHOD_SET_GPU_APPS,
    IPC_METHOD_SET_RUNTIME_GPU_MODE, PROTOCOL_VERSION,
};

use crate::config_store::{ConfigError, ConfigStore};
use crate::gpu_manager::GpuManager;
use crate::hardware_probe::{
    load_or_probe_hardware_profile, probe_hardware_from_root, save_hardware_profile,
};
#[cfg(target_os = "linux")]
use crate::linux_events::{detect_external_display_connected, list_running_process_names};
#[cfg(any(feature = "mock", target_os = "windows"))]
use crate::mock_backend::MockBackend;
use crate::power_optimizer::PowerOptimizerController;

#[derive(Debug)]
pub enum RpcError {
    Policy(PolicyError),
    Backend(BackendError),
    Config(ConfigError),
    InvalidParams(String),
    UnknownMethod(String),
}

impl From<PolicyError> for RpcError {
    fn from(value: PolicyError) -> Self {
        Self::Policy(value)
    }
}

impl From<BackendError> for RpcError {
    fn from(value: BackendError) -> Self {
        Self::Backend(value)
    }
}

impl From<ConfigError> for RpcError {
    fn from(value: ConfigError) -> Self {
        Self::Config(value)
    }
}

fn policy_error_code(err: &PolicyError) -> &'static str {
    match err {
        PolicyError::BlockedOnBattery => "BlockedOnBattery",
        PolicyError::BlockedPerformanceOnBattery => "BlockedPerformanceOnBattery",
        PolicyError::BlockedOnLowWattage => "BlockedOnLowWattage",
        PolicyError::OutOfRange { .. } => "OutOfRange",
        PolicyError::InvalidValue { .. } => "InvalidValue",
        PolicyError::InvalidFanCurve(_) => "InvalidFanCurve",
        PolicyError::MutuallyExclusive { .. } => "MutuallyExclusive",
        PolicyError::Unsupported => "Unsupported",
    }
}

fn backend_error_code(err: &BackendError) -> &'static str {
    match err {
        BackendError::NotImplemented => "NotImplemented",
        BackendError::Unsupported => "Unsupported",
        BackendError::Io(_) => "BackendIo",
        BackendError::Parse(_) => "BackendParse",
        BackendError::Busy => "BackendBusy",
    }
}

fn policy_warning_event(warning: &PolicyWarning) -> (&'static str, String) {
    match warning {
        PolicyWarning::PerformanceOnLowWattage => (
            "PerformanceOnLowWattage",
            "Performance mode on low-wattage AC power may exceed adapter limits".to_string(),
        ),
        PolicyWarning::CustomOnLowWattage => (
            "CustomOnLowWattage",
            "Custom mode on low-wattage AC power may exceed adapter limits".to_string(),
        ),
        PolicyWarning::Exceeds170WBudget {
            estimated_w,
            budget_limit_w,
        } => (
            "Exceeds170WBudget",
            format!(
                "Power limits (~{estimated_w}W) exceed charger budget ({budget_limit_w}W)"
            ),
        ),
    }
}

fn preset_application_order(preset_id: PresetId) -> ApplicationOrder {
    match preset_id {
        PresetId::Full300W | PresetId::C245W => ApplicationOrder::PowerModeFirst,
        PresetId::Soft170W | PresetId::C140W | PresetId::BatterySaver => {
            ApplicationOrder::SoftLimitsFirst
        }
    }
}

fn charger_budget_warning(
    preset_id: Option<PresetId>,
    source: PowerSource,
    limits: &SoftLimits,
) -> Option<PolicyWarning> {
    let low_ac = matches!(source, PowerSource::AcLowWattage | PowerSource::AcUnknown);
    let effective_preset = match preset_id {
        Some(PresetId::BatterySaver) => return None,
        Some(PresetId::C140W) => PresetId::C140W,
        Some(PresetId::Soft170W) => PresetId::Soft170W,
        Some(PresetId::C245W) if low_ac => PresetId::Soft170W,
        Some(PresetId::C245W) => PresetId::C245W,
        Some(PresetId::Full300W) if low_ac => PresetId::Soft170W,
        Some(PresetId::Full300W) => PresetId::Full300W,
        None if low_ac => PresetId::Soft170W,
        None => return None,
    };
    let check = check_charger_budget(effective_preset, limits)?;
    check.exceeded.then_some(PolicyWarning::Exceeds170WBudget {
        estimated_w: check.estimated_w,
        budget_limit_w: check.budget_limit_w,
    })
}

impl RpcError {
    fn into_payload(self) -> IpcErrorPayload {
        match self {
            Self::Policy(err) => IpcErrorPayload {
                code: policy_error_code(&err).to_string(),
                message: err.to_string(),
            },
            Self::Backend(err) => IpcErrorPayload {
                code: backend_error_code(&err).to_string(),
                message: err.to_string(),
            },
            Self::Config(err) => IpcErrorPayload {
                code: "ConfigError".to_string(),
                message: err.to_string(),
            },
            Self::InvalidParams(msg) => IpcErrorPayload {
                code: "InvalidParams".to_string(),
                message: msg,
            },
            Self::UnknownMethod(method) => IpcErrorPayload {
                code: "UnknownMethod".to_string(),
                message: format!("unknown IPC method: {method}"),
            },
        }
    }
}

#[derive(Debug, Deserialize)]
struct SubscribeParams {
    interval_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct SetPowerModeParams {
    mode: PowerMode,
}

#[derive(Debug, Deserialize)]
struct ApplyPresetParams {
    preset_id: PresetId,
}

#[derive(Debug, Deserialize)]
struct SetToggleParams {
    toggle: Toggle,
    on: bool,
}

#[derive(Debug, Deserialize)]
struct SetSoftLimitsParams {
    limits: SoftLimits,
}

#[derive(Debug, Deserialize)]
struct SetFanCurveParams {
    curve: FanCurve,
}

#[derive(Debug, Deserialize)]
struct SetKeyboardBacklightParams {
    level: KeyboardBacklight,
}

#[derive(Debug, Deserialize)]
struct SetGpuModeParams {
    mode: GpuWorkingMode,
}

#[derive(Debug, Deserialize)]
struct RunAutomationRuleParams {
    rule_id: String,
}

#[derive(Debug, Deserialize)]
struct UpdateConfigParams {
    config: AppConfig,
}

#[cfg_attr(not(any(feature = "mock", target_os = "windows")), allow(dead_code))]
#[derive(Debug, Deserialize)]
struct DebugSimulateParams {
    action: Option<DebugSimAction>,
    #[serde(default)]
    simulate: Option<String>,
    #[serde(default)]
    battery_percent: Option<u8>,
}

async fn run_blocking<F, T>(backend: &Arc<dyn HardwareBackend>, f: F) -> Result<T, BackendError>
where
    F: FnOnce(&dyn HardwareBackend) -> Result<T, BackendError> + Send + 'static,
    T: Send + 'static,
{
    let backend = Arc::clone(backend);
    tokio::task::spawn_blocking(move || f(backend.as_ref()))
        .await
        .map_err(|err| BackendError::Io(format!("blocking hardware task failed: {err}")))?
}

struct RuntimePaths {
    sysfs_root: PathBuf,
    gpu_mode_file: PathBuf,
    hardware_profile_path: PathBuf,
    fan_curve_reapply_delay: Duration,
    allow_external_commands: bool,
}

struct ActionBatchOutcome {
    applied_steps: u32,
    skipped_steps: u32,
    warnings: Vec<String>,
}

const DEFAULT_FAN_CURVE_REAPPLY_DELAY: Duration = Duration::from_millis(1500);

struct RuntimeInner {
    config: AppConfig,
    debouncer: PowerSourceDebouncer,
    thermal_guard: ThermalGuard,
    active_preset: Option<PresetId>,
    baseline_soft_limits: Option<SoftLimits>,
    effective_soft_limits: Option<SoftLimits>,
    manual_override: bool,
    target_refresh_hz: u32,
    last_telemetry: Telemetry,
    toggles: ToggleStates,
    keyboard_backlight: KeyboardBacklight,
    gpu_mode: GpuWorkingMode,
    gpu_manager: GpuManager,
    power_optimizer: PowerOptimizerController,
    build_boost_active: bool,
    build_boost_expires_at_ms: Option<u64>,
    hardware_profile: Option<HardwareProfile>,
    hardware_profile_path: PathBuf,
    sysfs_root: PathBuf,
    allow_external_commands: bool,
    fan_curve: FanCurve,
    dgpu_status: DgpuStatus,
    device_info: DeviceInfo,
    last_battery_percent: u8,
    fired_battery_below: HashSet<String>,
    fired_battery_above: HashSet<String>,
    external_display_connected: bool,
    #[cfg(target_os = "linux")]
    tracked_processes: Option<HashSet<String>>,
    last_dgpu_poll_ms: u64,
    last_resume_instant: Option<Instant>,
    fan_curve_reapply_gen: u64,
    fan_curve_reapply_tx: watch::Sender<Option<u64>>,
}

impl RuntimeInner {
    fn device_state(&self) -> DeviceState {
        DeviceState {
            telemetry: self.last_telemetry.clone(),
            toggles: self.toggles,
            keyboard_backlight: self.keyboard_backlight,
            active_preset: self.active_preset,
            soft_limits: self.effective_soft_limits,
            manual_override: self.manual_override,
            thermal_guard_step: self.thermal_guard.step(),
            target_refresh_hz: self.target_refresh_hz,
            fan_curve: self.fan_curve.clone(),
            gpu_mode: self.gpu_mode,
            runtime_gpu_mode: self.gpu_manager.mode(),
            gpu_vfs_locked: self.gpu_manager.vfs_locked(),
            active_gpu_leases: self.gpu_manager.active_leases(),
            build_boost_active: self.build_boost_active,
            dgpu_status: self.dgpu_status.clone(),
            device_info: self.device_info.clone(),
            hardware_profile: self.hardware_profile.clone(),
        }
    }

    fn apply_power_optimizer_locked(&mut self, force: bool) {
        self.power_optimizer.apply(
            &self.config.power_optimizer,
            self.last_telemetry.power_source,
            self.last_telemetry.power_mode,
            self.build_boost_active,
            force,
        );
    }

    fn set_runtime_gpu_mode_locked(
        &mut self,
        backend: &Arc<dyn HardwareBackend>,
        config_store: &ConfigStore,
        events_tx: &broadcast::Sender<IpcEvent>,
        mode: RuntimeGpuMode,
    ) {
        self.gpu_manager.set_mode(mode);
        backend.set_dgpu_queries_allowed(!self.gpu_manager.vfs_locked());
        self.config.runtime_gpu_mode = mode;
        let _ = config_store.save(&self.config);
        let _ = events_tx.send(IpcEvent::RuntimeGpuModeChanged {
            mode: self.gpu_manager.mode(),
            vfs_locked: self.gpu_manager.vfs_locked(),
            active_leases: self.gpu_manager.active_leases(),
        });
    }

    fn emit_notification(
        &self,
        events_tx: &broadcast::Sender<IpcEvent>,
        category_enabled: bool,
        title: impl Into<String>,
        body: impl Into<String>,
    ) {
        if self.config.notifications.enabled && category_enabled {
            let _ = events_tx.send(IpcEvent::NotifyRequested {
                title: title.into(),
                body: body.into(),
            });
        }
    }

    #[cfg(target_os = "linux")]
    fn has_process_automation_rules(&self) -> bool {
        self.config.automation.enabled
            && self.config.automation.rules.iter().any(|r| {
                r.enabled
                    && matches!(
                        r.trigger,
                        AutomationTrigger::ProcessStarted { .. }
                            | AutomationTrigger::ProcessStopped { .. }
                    )
            })
    }

    fn schedule_fan_curve_reapply(&mut self) {
        if self.config.saved_fan_curve.is_none() {
            return;
        }
        self.fan_curve_reapply_gen = self.fan_curve_reapply_gen.wrapping_add(1);
        let gen = self.fan_curve_reapply_gen;
        self.fan_curve_reapply_tx.send_replace(Some(gen));
    }

    fn cancel_fan_curve_reapply(&mut self) {
        self.fan_curve_reapply_gen = self.fan_curve_reapply_gen.wrapping_add(1);
        self.fan_curve_reapply_tx.send_replace(None);
    }

    async fn set_power_mode_with_readback(
        &mut self,
        backend: &Arc<dyn HardwareBackend>,
        events_tx: &broadcast::Sender<IpcEvent>,
        target_mode: PowerMode,
    ) -> Result<PowerMode, BackendError> {
        run_blocking(backend, move |b| b.set_power_mode(target_mode)).await?;
        let readback = run_blocking(backend, |b| b.power_mode()).await?;
        if readback == target_mode {
            self.schedule_fan_curve_reapply();
            return Ok(readback);
        }

        // J2CN parked-Custom recovery: re-apply once and read back again.
        run_blocking(backend, move |b| b.set_power_mode(target_mode)).await?;
        let retry_readback = run_blocking(backend, |b| b.power_mode()).await?;
        if retry_readback == target_mode {
            let _ = events_tx.send(IpcEvent::Warning {
                code: "ParkedCustomRecovered".to_string(),
                message: format!(
                    "Firmware power mode mismatch detected (read {readback:?}, expected {target_mode:?}); re-applied {target_mode:?} successfully"
                ),
            });
        } else {
            let _ = events_tx.send(IpcEvent::Warning {
                code: "PowerModeMismatch".to_string(),
                message: format!(
                    "Firmware power mode remained {retry_readback:?} after retry (expected {target_mode:?})"
                ),
            });
        }
        self.schedule_fan_curve_reapply();
        Ok(retry_readback)
    }

    async fn apply_soft_limits_effective(
        &mut self,
        backend: &Arc<dyn HardwareBackend>,
        effective: Option<SoftLimits>,
        tolerate_unsupported: bool,
    ) -> Result<(), BackendError> {
        let res = match effective {
            Some(limits) => run_blocking(backend, move |b| b.set_soft_limits(&limits)).await,
            None => run_blocking(backend, |b| b.clear_soft_limits()).await,
        };
        match res {
            Ok(()) => {
                self.effective_soft_limits = effective;
                Ok(())
            }
            Err(BackendError::Unsupported) if tolerate_unsupported => {
                self.effective_soft_limits = None;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    async fn apply_preset_locked(
        &mut self,
        backend: &Arc<dyn HardwareBackend>,
        events_tx: &broadcast::Sender<IpcEvent>,
        preset_id: PresetId,
        order: ApplicationOrder,
        reason: &str,
        set_manual_override: Option<bool>,
    ) -> Result<CommandOutcome, RpcError> {
        let preset = find_preset(&self.config, preset_id);
        let source = self.last_telemetry.power_source;
        let prev_mode = self.last_telemetry.power_mode;
        let mut warnings = Vec::new();

        if let Some(warning) =
            PolicyEngine::validate_power_mode(&self.config, source, preset.power_mode)?
        {
            warnings.push(warning);
        }

        let baseline = match preset.soft_limits {
            Some(limits) => Some(PolicyEngine::clamp_and_validate_soft_limits(limits)?),
            None => None,
        };

        if let Some(ref limits) = baseline {
            if let Some(budget_warning) = charger_budget_warning(Some(preset_id), source, limits) {
                warnings.push(budget_warning);
            }
        }

        let effective = apply_thermal_guard_reduction(
            baseline,
            self.thermal_guard.step(),
            self.config.thermal_guard.step_w,
        );

        // Tolerate unsupported soft limits when applying presets so systems
        // without RAPL/hwmon power caps can still switch power modes cleanly.
        let actual_mode = match order {
            ApplicationOrder::SoftLimitsFirst => {
                self.apply_soft_limits_effective(backend, effective, true)
                    .await?;
                self.set_power_mode_with_readback(backend, events_tx, preset.power_mode)
                    .await?
            }
            ApplicationOrder::PowerModeFirst => {
                let mode = self
                    .set_power_mode_with_readback(backend, events_tx, preset.power_mode)
                    .await?;
                self.apply_soft_limits_effective(backend, effective, true)
                    .await?;
                mode
            }
        };

        if let Some(manual) = set_manual_override {
            self.manual_override = manual;
        }
        self.active_preset = Some(preset_id);
        self.baseline_soft_limits = baseline;
        self.target_refresh_hz = preset.refresh_hz;
        self.last_telemetry.power_mode = actual_mode;

        let state = self.device_state();
        let _ = events_tx.send(IpcEvent::PresetApplied {
            preset_id,
            reason: reason.to_string(),
        });
        if self.config.auto_switch_refresh_rate {
            let _ = events_tx.send(IpcEvent::DisplayRefreshRequested {
                hz: preset.refresh_hz,
            });
        }
        if actual_mode != prev_mode && reason != "startup" {
            let (title, body) = match self.config.ui_language {
                UiLanguage::Vi => {
                    let mode_vi = match actual_mode {
                        PowerMode::Quiet => "Yên tĩnh",
                        PowerMode::Balanced => "Cân bằng",
                        PowerMode::Performance => "Hiệu năng",
                        PowerMode::Custom => "Tùy chỉnh",
                    };
                    (
                        "LegionLinuxToolkit",
                        format!("Đã chuyển sang cấu hình {} ({mode_vi}).", preset.name),
                    )
                }
                UiLanguage::En => (
                    "LegionLinuxToolkit",
                    format!("Switched to {} ({actual_mode:?}).", preset.name),
                ),
            };
            self.emit_notification(
                events_tx,
                self.config.notifications.on_power_mode,
                title,
                body,
            );
        }
        let _ = events_tx.send(IpcEvent::StateChanged(state.clone()));

        Ok(CommandOutcome { state, warnings })
    }

    async fn execute_actions_locked(
        &mut self,
        backend: &Arc<dyn HardwareBackend>,
        config_store: &ConfigStore,
        events_tx: &broadcast::Sender<IpcEvent>,
        actions: &[AutomationAction],
    ) -> ActionBatchOutcome {
        let mut applied_steps: u32 = 0;
        let mut skipped_steps: u32 = 0;
        let mut warnings: Vec<String> = Vec::new();
        let source = self.last_telemetry.power_source;

        for action in actions {
            match action {
                AutomationAction::PowerMode { mode } => {
                    let mode = *mode;
                    match PolicyEngine::validate_power_mode(&self.config, source, mode) {
                        Err(err) => {
                            skipped_steps += 1;
                            let code = policy_error_code(&err).to_string();
                            let message = err.to_string();
                            warnings.push(message.clone());
                            let _ = events_tx.send(IpcEvent::Warning { code, message });
                            continue;
                        }
                        Ok(Some(warn)) => {
                            let (code, message) = policy_warning_event(&warn);
                            warnings.push(message.clone());
                            let _ = events_tx.send(IpcEvent::Warning {
                                code: code.to_string(),
                                message,
                            });
                        }
                        Ok(None) => {}
                    }

                    match self
                        .set_power_mode_with_readback(backend, events_tx, mode)
                        .await
                    {
                        Err(err) => {
                            skipped_steps += 1;
                            let code = backend_error_code(&err).to_string();
                            let message = err.to_string();
                            warnings.push(message.clone());
                            let _ = events_tx.send(IpcEvent::Warning { code, message });
                            continue;
                        }
                        Ok(actual) => {
                            self.last_telemetry.power_mode = actual;
                            self.active_preset = None;
                            self.baseline_soft_limits = None;
                            let effective = apply_thermal_guard_reduction(
                                None,
                                self.thermal_guard.step(),
                                self.config.thermal_guard.step_w,
                            );
                            if let Err(err) =
                                self.apply_soft_limits_effective(backend, effective, true).await
                            {
                                let code = backend_error_code(&err).to_string();
                                let message = err.to_string();
                                warnings.push(message.clone());
                                let _ = events_tx.send(IpcEvent::Warning { code, message });
                            }
                            applied_steps += 1;
                        }
                    }
                }
                AutomationAction::ApplyPreset { preset_id } => {
                    let preset_id = *preset_id;
                    let order = preset_application_order(preset_id);
                    match self
                        .apply_preset_locked(
                            backend,
                            events_tx,
                            preset_id,
                            order,
                            "automation",
                            None,
                        )
                        .await
                    {
                        Ok(outcome) => {
                            for w in outcome.warnings {
                                let (code, msg) = policy_warning_event(&w);
                                warnings.push(msg.clone());
                                let _ = events_tx.send(IpcEvent::Warning {
                                    code: code.to_string(),
                                    message: msg,
                                });
                            }
                            applied_steps += 1;
                        }
                        Err(err) => {
                            skipped_steps += 1;
                            let payload = err.into_payload();
                            warnings.push(payload.message.clone());
                            let _ = events_tx.send(IpcEvent::Warning {
                                code: payload.code,
                                message: payload.message,
                            });
                        }
                    }
                }
                AutomationAction::SetToggle { toggle, enabled } => {
                    let toggle = *toggle;
                    let enabled = *enabled;
                    let current = run_blocking(backend, |b| b.toggles())
                        .await
                        .unwrap_or(self.toggles);
                    let sequence = PolicyEngine::resolve_toggle_sequence(&current, toggle, enabled);
                    let mut failed = false;
                    for (t, on) in sequence {
                        if let Err(err) = run_blocking(backend, move |b| b.set_toggle(t, on)).await
                        {
                            skipped_steps += 1;
                            let code = backend_error_code(&err).to_string();
                            let message = err.to_string();
                            warnings.push(message.clone());
                            let _ = events_tx.send(IpcEvent::Warning { code, message });
                            failed = true;
                            break;
                        }
                    }
                    if !failed {
                        if let Ok(updated) = run_blocking(backend, |b| b.toggles()).await {
                            self.toggles = updated;
                        } else {
                            self.toggles.set(toggle, enabled);
                        }
                        if toggle == Toggle::MiniFanCurve {
                            self.config.mini_fan_curve = self.toggles.mini_fan_curve;
                            let _ = config_store.save(&self.config);
                        }
                        applied_steps += 1;
                    }
                }
                AutomationAction::Delay { ms } => {
                    let clamped_ms = (*ms).min(AUTOMATION_DELAY_MAX_MS) as u64;
                    if clamped_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(clamped_ms)).await;
                    }
                    applied_steps += 1;
                }
                AutomationAction::DeactivateGpu => {
                    let cur_status = run_blocking(backend, |b| b.dgpu_status()).await;
                    match cur_status {
                        Ok(status)
                            if matches!(
                                status.state,
                                DgpuPowerState::NotPresent
                                    | DgpuPowerState::PoweredOff
                                    | DgpuPowerState::Suspended
                            ) =>
                        {
                            if status != self.dgpu_status {
                                self.dgpu_status = status.clone();
                                let _ = events_tx.send(IpcEvent::DgpuStatusChanged { status });
                            }
                            applied_steps += 1;
                        }
                        Err(BackendError::Unsupported) => {
                            applied_steps += 1;
                        }
                        _ => match run_blocking(backend, |b| b.deactivate_dgpu()).await {
                            Ok(_pids) => {
                                if let Ok(status) =
                                    run_blocking(backend, |b| b.dgpu_status()).await
                                {
                                    if status != self.dgpu_status {
                                        self.dgpu_status = status.clone();
                                        let _ = events_tx
                                            .send(IpcEvent::DgpuStatusChanged { status });
                                    }
                                }
                                applied_steps += 1;
                            }
                            Err(BackendError::Unsupported) => {
                                applied_steps += 1;
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                if msg.contains("remained active under bound driver") {
                                    // Runtime PM was set to auto; GPU stays awake only while Xorg/driver holds it.
                                    applied_steps += 1;
                                } else {
                                    skipped_steps += 1;
                                    let code = backend_error_code(&err).to_string();
                                    warnings.push(msg.clone());
                                    let _ = events_tx.send(IpcEvent::Warning { code, message: msg });
                                }
                            }
                        },
                    }
                }
                AutomationAction::DisplayBrightness { percent } => {
                    let _ = events_tx.send(IpcEvent::DisplayBrightnessRequested {
                        percent: *percent,
                    });
                    applied_steps += 1;
                }
                AutomationAction::DisplayResolution { width, height } => {
                    let _ = events_tx.send(IpcEvent::DisplayResolutionRequested {
                        width: *width,
                        height: *height,
                    });
                    applied_steps += 1;
                }
                AutomationAction::DisplayScale { percent } => {
                    let _ = events_tx.send(IpcEvent::DisplayScaleRequested { percent: *percent });
                    applied_steps += 1;
                }
                AutomationAction::DisplayRefreshRate { hz } => {
                    self.target_refresh_hz = *hz;
                    let _ = events_tx.send(IpcEvent::DisplayRefreshRequested { hz: *hz });
                    applied_steps += 1;
                }
                AutomationAction::GpuMode { mode } => {
                    let mode = *mode;
                    match run_blocking(backend, move |b| b.set_gpu_mode(mode)).await {
                        Ok(()) => {
                            self.gpu_mode = mode;
                            applied_steps += 1;
                        }
                        Err(err) => {
                            skipped_steps += 1;
                            let code = backend_error_code(&err).to_string();
                            let message = err.to_string();
                            warnings.push(message.clone());
                            let _ = events_tx.send(IpcEvent::Warning { code, message });
                        }
                    }
                }
                AutomationAction::SetRuntimeGpuMode { mode } => {
                    self.set_runtime_gpu_mode_locked(backend, config_store, events_tx, *mode);
                    applied_steps += 1;
                }
                AutomationAction::ApplyPowerOptimizer => {
                    self.apply_power_optimizer_locked(true);
                    applied_steps += 1;
                }
                AutomationAction::KeyboardLight { level } => {
                    let level = *level;
                    match run_blocking(backend, move |b| b.set_keyboard_backlight(level)).await {
                        Ok(()) => {
                            self.keyboard_backlight = level;
                            applied_steps += 1;
                        }
                        Err(err) => {
                            skipped_steps += 1;
                            let code = backend_error_code(&err).to_string();
                            let message = err.to_string();
                            warnings.push(message.clone());
                            let _ = events_tx.send(IpcEvent::Warning { code, message });
                        }
                    }
                }
                AutomationAction::Notify { title, body } => {
                    let _ = events_tx.send(IpcEvent::NotifyRequested {
                        title: title.clone(),
                        body: body.clone(),
                    });
                    applied_steps += 1;
                }
                AutomationAction::RunCommand { command, args } => {
                    // Security invariant: NEVER execute shell commands inside root daemon!
                    // Forward to unprivileged user GUI session via IPC event.
                    let _ = events_tx.send(IpcEvent::RunCommandRequested {
                        command: command.clone(),
                        args: args.clone(),
                    });
                    applied_steps += 1;
                }
                AutomationAction::TurnOffDisplay => {
                    let _ = events_tx.send(IpcEvent::TurnOffDisplayRequested);
                    applied_steps += 1;
                }
                AutomationAction::AudioMute { muted } => {
                    let _ = events_tx.send(IpcEvent::AudioMuteRequested { muted: *muted });
                    applied_steps += 1;
                }
            }
        }

        ActionBatchOutcome {
            applied_steps,
            skipped_steps,
            warnings,
        }
    }

    async fn execute_automation_rule_locked(
        &mut self,
        backend: &Arc<dyn HardwareBackend>,
        config_store: &ConfigStore,
        events_tx: &broadcast::Sender<IpcEvent>,
        rule: &AutomationRule,
    ) -> AutomationRunOutcome {
        let batch = self
            .execute_actions_locked(backend, config_store, events_tx, &rule.actions)
            .await;

        let state = self.device_state();
        let _ = events_tx.send(IpcEvent::AutomationRuleExecuted {
            rule_id: rule.id.clone(),
            trigger: rule.trigger.clone(),
            applied_steps: batch.applied_steps,
            skipped_steps: batch.skipped_steps,
        });
        if batch.applied_steps > 0 {
            let (title, body) = match self.config.ui_language {
                UiLanguage::Vi => (
                    "Tự động hóa đã chạy",
                    format!(
                        "Đã áp dụng quy tắc '{}' ({} bước).",
                        rule.id, batch.applied_steps
                    ),
                ),
                UiLanguage::En => (
                    "Automation ran",
                    format!("Ran '{}' ({} steps).", rule.id, batch.applied_steps),
                ),
            };
            self.emit_notification(
                events_tx,
                self.config.notifications.on_automation,
                title,
                body,
            );
        }
        let _ = events_tx.send(IpcEvent::StateChanged(state.clone()));

        AutomationRunOutcome {
            rule_id: rule.id.clone(),
            state,
            applied_steps: batch.applied_steps,
            skipped_steps: batch.skipped_steps,
            warnings: batch.warnings,
        }
    }

    async fn apply_config_update_locked(
        &mut self,
        backend: &Arc<dyn HardwareBackend>,
        config_store: &ConfigStore,
        events_tx: &broadcast::Sender<IpcEvent>,
        sanitized: AppConfig,
    ) -> Result<(), RpcError> {
        if !self.manual_override {
            if let Some(preset_id) = self.active_preset {
                let preset = find_preset(&sanitized, preset_id);
                PolicyEngine::validate_power_mode(
                    &sanitized,
                    self.last_telemetry.power_source,
                    preset.power_mode,
                )?;
            }
        }

        let prev_step = self.thermal_guard.step();
        let prev_step_w = self.config.thermal_guard.step_w;

        let mut next_guard = self.thermal_guard.clone();
        next_guard.update_config(sanitized.thermal_guard.clone());
        let new_step = next_guard.step();

        let kbd_changed = sanitized.keyboard_backlight != self.keyboard_backlight;
        if kbd_changed {
            let level = sanitized.keyboard_backlight;
            match run_blocking(backend, move |b| b.set_keyboard_backlight(level)).await {
                Ok(()) | Err(BackendError::Unsupported) => {}
                Err(err) => return Err(err.into()),
            }
        }

        let mini_changed = sanitized.mini_fan_curve != self.toggles.mini_fan_curve;
        if mini_changed {
            let mini = sanitized.mini_fan_curve;
            match run_blocking(backend, move |b| b.set_toggle(Toggle::MiniFanCurve, mini)).await {
                Ok(()) | Err(BackendError::Unsupported) => {}
                Err(err) => return Err(err.into()),
            }
        }

        let curve_changed = sanitized
            .saved_fan_curve
            .as_ref()
            .is_some_and(|curve| *curve != self.fan_curve);
        if let Some(ref curve) = sanitized.saved_fan_curve {
            if *curve != self.fan_curve {
                let curve_clone = curve.clone();
                match run_blocking(backend, move |b| b.set_fan_curve(&curve_clone)).await {
                    Ok(()) | Err(BackendError::Unsupported) => {}
                    Err(err) => return Err(err.into()),
                }
            }
        }

        let prev_config = self.config.clone();
        let prev_guard = self.thermal_guard.clone();

        self.thermal_guard = next_guard;
        self.debouncer
            .set_debounce_ms(sanitized.power_source_debounce_ms);
        if kbd_changed {
            self.keyboard_backlight = sanitized.keyboard_backlight;
        }
        if mini_changed {
            self.toggles.mini_fan_curve = sanitized.mini_fan_curve;
        }
        if curve_changed {
            if let Some(ref curve) = sanitized.saved_fan_curve {
                self.fan_curve = curve.clone();
                self.cancel_fan_curve_reapply();
            }
        }
        let prev_power_optimizer = prev_config.power_optimizer.clone();
        let prev_runtime_gpu_mode = prev_config.runtime_gpu_mode;
        self.config = sanitized.clone();

        if sanitized.runtime_gpu_mode != prev_runtime_gpu_mode {
            self.gpu_manager.set_mode(sanitized.runtime_gpu_mode);
            backend.set_dgpu_queries_allowed(!self.gpu_manager.vfs_locked());
            let _ = events_tx.send(IpcEvent::RuntimeGpuModeChanged {
                mode: self.gpu_manager.mode(),
                vfs_locked: self.gpu_manager.vfs_locked(),
                active_leases: self.gpu_manager.active_leases(),
            });
        }
        if sanitized.power_optimizer != prev_power_optimizer {
            if sanitized.power_optimizer.enabled {
                self.apply_power_optimizer_locked(true);
            } else {
                self.power_optimizer.restore_ac_defaults();
            }
        }

        let apply_result: Result<(), RpcError> =
            if let Some(preset_id) = self.active_preset.filter(|_| !self.manual_override) {
                self.apply_preset_locked(
                    backend,
                    events_tx,
                    preset_id,
                    ApplicationOrder::SoftLimitsFirst,
                    "config_updated",
                    None,
                )
                .await
                .map(|_| ())
            } else {
                if new_step != prev_step
                    || (new_step > 0 && sanitized.thermal_guard.step_w != prev_step_w)
                {
                    let effective = apply_thermal_guard_reduction(
                        self.baseline_soft_limits,
                        new_step,
                        sanitized.thermal_guard.step_w,
                    );
                    self.apply_soft_limits_effective(backend, effective, true)
                        .await?;
                }
                let _ = events_tx.send(IpcEvent::StateChanged(self.device_state()));
                Ok(())
            };

        if let Err(err) = apply_result {
            let prev_debounce_ms = prev_config.power_source_debounce_ms;
            self.config = prev_config;
            self.thermal_guard = prev_guard;
            self.debouncer.set_debounce_ms(prev_debounce_ms);
            return Err(err);
        }

        config_store.save(&sanitized)?;
        Ok(())
    }
}

fn spawn_fan_curve_reapply_worker(
    inner_weak: std::sync::Weak<Mutex<RuntimeInner>>,
    mut rx: watch::Receiver<Option<u64>>,
    backend: Arc<dyn HardwareBackend>,
    events_tx: broadcast::Sender<IpcEvent>,
    caps: legion_core::Capabilities,
    delay: Duration,
) {
    tokio::spawn(async move {
        loop {
            let target_gen = loop {
                let pending = *rx.borrow_and_update();
                match pending {
                    Some(gen) => break gen,
                    None => {
                        if rx.changed().await.is_err() {
                            return;
                        }
                    }
                }
            };

            if !delay.is_zero() {
                let restarted = tokio::select! {
                    _ = tokio::time::sleep(delay) => false,
                    res = rx.changed() => {
                        if res.is_err() {
                            return;
                        }
                        true
                    }
                };
                if restarted {
                    continue;
                }
            }

            let Some(inner_arc) = inner_weak.upgrade() else {
                return;
            };

            let (mini_fan_curve, saved_curve) = {
                let inner = inner_arc.lock().await;
                if inner.fan_curve_reapply_gen != target_gen {
                    continue;
                }
                inner.fan_curve_reapply_tx.send_if_modified(|val| {
                    if *val == Some(target_gen) {
                        *val = None;
                        true
                    } else {
                        false
                    }
                });
                let Some(curve) = inner.config.saved_fan_curve.clone() else {
                    continue;
                };
                (inner.config.mini_fan_curve, curve)
            };

            if caps.mini_fan_curve {
                if let Err(err) = run_blocking(&backend, move |b| {
                    b.set_toggle(Toggle::MiniFanCurve, mini_fan_curve)
                })
                .await
                {
                    if err != BackendError::Unsupported {
                        eprintln!(
                            "legion-daemon: post-mode-change mini_fan_curve re-apply warning: {err}"
                        );
                    }
                }
            }

            if caps.fan_curve {
                if let Err(err) = saved_curve.validate() {
                    eprintln!(
                        "legion-daemon: post-mode-change saved_fan_curve validation warning: {err}"
                    );
                    continue;
                }
                let curve_clone = saved_curve.clone();
                match run_blocking(&backend, move |b| b.set_fan_curve(&curve_clone)).await {
                    Ok(()) => {
                        let mut inner = inner_arc.lock().await;
                        if inner.config.saved_fan_curve.as_ref() == Some(&saved_curve) {
                            inner.fan_curve = saved_curve;
                        }
                        let _ = events_tx.send(IpcEvent::StateChanged(inner.device_state()));
                    }
                    Err(BackendError::Unsupported) => {}
                    Err(err) => {
                        eprintln!(
                            "legion-daemon: post-mode-change fan_curve re-apply warning: {err}"
                        );
                    }
                }
            }
        }
    });
}

pub struct DaemonRuntime {
    backend: Arc<dyn HardwareBackend>,
    #[cfg(any(feature = "mock", target_os = "windows"))]
    mock_backend: Option<Arc<MockBackend>>,
    backend_name: &'static str,
    config_store: ConfigStore,
    inner: Arc<Mutex<RuntimeInner>>,
    events_tx: broadcast::Sender<IpcEvent>,
    subscribers: Mutex<HashMap<u64, u64>>,
    next_subscriber_id: AtomicU64,
    poll_notify: Notify,
    start_instant: Instant,
}

impl DaemonRuntime {
    #[cfg(any(feature = "mock", target_os = "windows"))]
    pub async fn new_mock(
        mock_backend: Arc<MockBackend>,
        config_store: ConfigStore,
    ) -> Result<Self, RpcError> {
        let backend: Arc<dyn HardwareBackend> = mock_backend.clone();
        let mock_root = std::env::temp_dir().join(format!(
            "legion-toolkit-mock-{}",
            std::process::id()
        ));
        let gpu_mode_file = mock_root.join("gpu-mode");
        let hardware_profile_path = mock_root.join("hardware-profile.json");
        Self::new_with_parts(
            backend,
            Some(mock_backend),
            "mock",
            config_store,
            RuntimePaths {
                sysfs_root: mock_root,
                gpu_mode_file,
                hardware_profile_path,
                fan_curve_reapply_delay: DEFAULT_FAN_CURVE_REAPPLY_DELAY,
                allow_external_commands: false,
            },
        )
        .await
    }

    #[cfg(not(target_os = "windows"))]
    pub async fn new_linux(
        backend: Arc<dyn HardwareBackend>,
        config_store: ConfigStore,
    ) -> Result<Self, RpcError> {
        Self::new_with_parts(
            backend,
            #[cfg(any(feature = "mock", target_os = "windows"))]
            None,
            "linux",
            config_store,
            RuntimePaths {
                sysfs_root: PathBuf::from("/"),
                gpu_mode_file: PathBuf::from(DEFAULT_GPU_MODE_FILE),
                hardware_profile_path: PathBuf::from(DEFAULT_HARDWARE_PROFILE_PATH),
                fan_curve_reapply_delay: DEFAULT_FAN_CURVE_REAPPLY_DELAY,
                allow_external_commands: true,
            },
        )
        .await
    }

    #[cfg(not(target_os = "windows"))]
    pub async fn new_linux_with_paths(
        backend: Arc<dyn HardwareBackend>,
        config_store: ConfigStore,
        sysfs_root: PathBuf,
        gpu_mode_file: PathBuf,
        hardware_profile_path: PathBuf,
        allow_external_commands: bool,
    ) -> Result<Self, RpcError> {
        Self::new_with_parts(
            backend,
            #[cfg(any(feature = "mock", target_os = "windows"))]
            None,
            "linux",
            config_store,
            RuntimePaths {
                sysfs_root,
                gpu_mode_file,
                hardware_profile_path,
                fan_curve_reapply_delay: DEFAULT_FAN_CURVE_REAPPLY_DELAY,
                allow_external_commands,
            },
        )
        .await
    }

    async fn new_with_parts(
        backend: Arc<dyn HardwareBackend>,
        #[cfg(any(feature = "mock", target_os = "windows"))] mock_backend: Option<Arc<MockBackend>>,
        backend_name: &'static str,
        config_store: ConfigStore,
        paths: RuntimePaths,
    ) -> Result<Self, RpcError> {
        let RuntimePaths {
            sysfs_root,
            gpu_mode_file,
            hardware_profile_path,
            fan_curve_reapply_delay,
            allow_external_commands,
        } = paths;
        let config = config_store.load_or_init()?;
        let mut gpu_manager = GpuManager::new(
            sysfs_root.clone(),
            gpu_mode_file,
            allow_external_commands,
            config.runtime_gpu_mode,
        );
        if backend_name == "mock" && cfg!(unix) {
            gpu_manager = gpu_manager.with_proc_root(PathBuf::from("/proc"));
        }
        backend.set_dgpu_queries_allowed(!gpu_manager.vfs_locked());
        let caps = backend.capabilities();
        let device_info = backend.device_info();

        // Restore persisted hardware preferences gracefully: check capabilities and tolerate Unsupported.
        if caps.keyboard_backlight {
            let kbd_level = config.keyboard_backlight;
            if let Err(err) =
                run_blocking(&backend, move |b| b.set_keyboard_backlight(kbd_level)).await
            {
                if err != BackendError::Unsupported {
                    eprintln!("legion-daemon: startup keyboard_backlight restore warning: {err}");
                }
            }
        }

        if caps.mini_fan_curve {
            let mini_curve = config.mini_fan_curve;
            if let Err(err) = run_blocking(&backend, move |b| {
                b.set_toggle(Toggle::MiniFanCurve, mini_curve)
            })
            .await
            {
                if err != BackendError::Unsupported {
                    eprintln!("legion-daemon: startup mini_fan_curve restore warning: {err}");
                }
            }
        }

        if caps.fan_curve {
            if let Some(curve) = config.saved_fan_curve.clone() {
                curve.validate()?;
                if let Err(err) = run_blocking(&backend, move |b| b.set_fan_curve(&curve)).await {
                    if err != BackendError::Unsupported {
                        eprintln!("legion-daemon: startup fan_curve restore warning: {err}");
                    }
                }
            }
        }

        let telemetry = run_blocking(&backend, |b| b.read_telemetry()).await?;
        let toggles = match run_blocking(&backend, |b| b.toggles()).await {
            Ok(t) => t,
            Err(BackendError::Unsupported) => ToggleStates::default(),
            Err(err) => return Err(err.into()),
        };
        let fan_curve = match run_blocking(&backend, |b| b.fan_curve()).await {
            Ok(c) => c,
            Err(BackendError::Unsupported) => {
                config.saved_fan_curve.clone().unwrap_or_default()
            }
            Err(err) => return Err(err.into()),
        };
        let keyboard_backlight = match run_blocking(&backend, |b| b.keyboard_backlight()).await {
            Ok(k) => k,
            Err(BackendError::Unsupported) => config.keyboard_backlight,
            Err(err) => return Err(err.into()),
        };
        let gpu_mode = match run_blocking(&backend, |b| b.gpu_mode()).await {
            Ok(g) => g,
            Err(BackendError::Unsupported) => GpuWorkingMode::default(),
            Err(err) => return Err(err.into()),
        };
        let dgpu_status = match run_blocking(&backend, |b| b.dgpu_status()).await {
            Ok(s) => s,
            Err(BackendError::Unsupported) => DgpuStatus::default(),
            Err(err) => {
                eprintln!("legion-daemon: startup dgpu_status read warning: {err}");
                DgpuStatus::default()
            }
        };

        let debouncer =
            PowerSourceDebouncer::new(telemetry.power_source, config.power_source_debounce_ms);
        let thermal_guard = ThermalGuard::new(config.thermal_guard.clone());
        let (events_tx, _) = broadcast::channel(256);

        #[cfg(target_os = "linux")]
        let external_display_connected = if backend_name == "linux" {
            detect_external_display_connected(Path::new("/"))
        } else {
            false
        };
        #[cfg(not(target_os = "linux"))]
        let external_display_connected = false;

        let mut power_optimizer =
            PowerOptimizerController::new(sysfs_root.clone(), allow_external_commands);
        if config.power_optimizer.enabled {
            power_optimizer.apply(
                &config.power_optimizer,
                telemetry.power_source,
                telemetry.power_mode,
                false,
                true,
            );
        }
        let hardware_profile = if backend_name == "linux" {
            Some(load_or_probe_hardware_profile(
                &hardware_profile_path,
                &sysfs_root,
                allow_external_commands,
            ))
        } else {
            Some(probe_hardware_from_root(&sysfs_root, "mock", false))
        };

        let (fan_curve_reapply_tx, fan_curve_reapply_rx) = watch::channel(None);
        let initial_preset = preset_for_source(telemetry.power_source);
        let mut inner = RuntimeInner {
            config,
            debouncer,
            thermal_guard,
            active_preset: None,
            baseline_soft_limits: None,
            effective_soft_limits: None,
            manual_override: false,
            target_refresh_hz: 165,
            last_battery_percent: telemetry.battery_percent,
            last_telemetry: telemetry.clone(),
            toggles,
            keyboard_backlight,
            gpu_mode,
            gpu_manager,
            power_optimizer,
            build_boost_active: false,
            build_boost_expires_at_ms: None,
            hardware_profile,
            hardware_profile_path,
            sysfs_root,
            allow_external_commands,
            fan_curve,
            dgpu_status,
            device_info,
            fired_battery_below: HashSet::new(),
            fired_battery_above: HashSet::new(),
            external_display_connected,
            #[cfg(target_os = "linux")]
            tracked_processes: None,
            last_dgpu_poll_ms: 0,
            last_resume_instant: None,
            fan_curve_reapply_gen: 0,
            fan_curve_reapply_tx,
        };

        if inner.config.automation.enabled {
            let coarse_trigger = telemetry.power_source.automation_trigger();
            let specific_trigger = telemetry.power_source.specific_automation_trigger();
            let matching_rules: Vec<AutomationRule> = inner
                .config
                .automation
                .rules
                .iter()
                .filter(|rule| {
                    rule.enabled
                        && rule.run_on_startup
                        && (rule.trigger == coarse_trigger
                            || specific_trigger.as_ref() == Some(&rule.trigger))
                })
                .cloned()
                .collect();
            for rule in &matching_rules {
                inner
                    .execute_automation_rule_locked(&backend, &config_store, &events_tx, rule)
                    .await;
            }
        } else if inner.config.auto_switch_preset {
            let order = match telemetry.power_source {
                PowerSource::Battery | PowerSource::AcLowWattage | PowerSource::AcUnknown => {
                    ApplicationOrder::SoftLimitsFirst
                }
                PowerSource::AcFull => ApplicationOrder::PowerModeFirst,
            };
            if let Err(err) = inner
                .apply_preset_locked(
                    &backend,
                    &events_tx,
                    initial_preset,
                    order,
                    "startup",
                    None,
                )
                .await
            {
                if !matches!(err, RpcError::Backend(BackendError::Unsupported)) {
                    return Err(err);
                }
            }
        }

        let inner = Arc::new(Mutex::new(inner));
        spawn_fan_curve_reapply_worker(
            Arc::downgrade(&inner),
            fan_curve_reapply_rx,
            Arc::clone(&backend),
            events_tx.clone(),
            caps,
            fan_curve_reapply_delay,
        );

        Ok(Self {
            backend,
            #[cfg(any(feature = "mock", target_os = "windows"))]
            mock_backend,
            backend_name,
            config_store,
            inner,
            events_tx,
            subscribers: Mutex::new(HashMap::new()),
            next_subscriber_id: AtomicU64::new(1),
            poll_notify: Notify::new(),
            start_instant: Instant::now(),
        })
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<IpcEvent> {
        self.events_tx.subscribe()
    }

    pub fn allocate_subscriber_id(&self) -> u64 {
        self.next_subscriber_id.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn register_subscriber(&self, id: u64, interval_ms: u64) {
        let mut subs = self.subscribers.lock().await;
        subs.insert(id, interval_ms.max(50));
        drop(subs);
        self.poll_notify.notify_one();
    }

    pub async fn unregister_subscriber(&self, id: u64) {
        let mut subs = self.subscribers.lock().await;
        if subs.remove(&id).is_some() {
            drop(subs);
            self.poll_notify.notify_one();
        }
    }

    async fn current_poll_interval_ms(&self) -> u64 {
        let subs = self.subscribers.lock().await;
        if let Some(&min_sub) = subs.values().min() {
            return min_sub.max(50);
        }
        drop(subs);

        let inner = self.inner.lock().await;
        inner.config.telemetry_idle_interval_ms.max(50)
    }

    pub async fn run_poll_loop(&self, mut shutdown: watch::Receiver<bool>) {
        let initial_ms = self.current_poll_interval_ms().await;
        let mut next_poll_at =
            tokio::time::Instant::now() + Duration::from_millis(initial_ms);

        loop {
            if *shutdown.borrow() {
                break;
            }

            tokio::select! {
                _ = tokio::time::sleep_until(next_poll_at) => {
                    self.poll_once().await;
                    let interval_ms = self.current_poll_interval_ms().await;
                    next_poll_at = tokio::time::Instant::now() + Duration::from_millis(interval_ms);
                }
                _ = self.poll_notify.notified() => {
                    let interval_ms = self.current_poll_interval_ms().await;
                    let earliest = tokio::time::Instant::now() + Duration::from_millis(interval_ms);
                    if earliest < next_poll_at {
                        next_poll_at = earliest;
                    }
                }
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    }

    /// Cancels any pending debounced EC writes (e.g. fan-curve re-apply) prior to shutdown.
    pub async fn cancel_pending_background_writes(&self) {
        let mut inner = self.inner.lock().await;
        inner.cancel_fan_curve_reapply();
    }

    /// Restores AC default optimizer knobs prior to daemon shutdown/reboot.
    pub async fn restore_power_optimizer_for_shutdown(&self) {
        let mut inner = self.inner.lock().await;
        inner.power_optimizer.restore_ac_defaults();
    }

    /// Invoked on Linux `udev` `power_supply` hotplug events to immediately re-poll.
    pub async fn handle_power_supply_event(&self) {
        self.poll_once().await;
        self.poll_notify.notify_one();
    }

    /// Invoked on Linux `udev` `drm` connector hotplug events (or mock simulation).
    pub async fn handle_drm_event(&self) {
        #[cfg(target_os = "linux")]
        let connected = detect_external_display_connected(Path::new("/"));
        #[cfg(not(target_os = "linux"))]
        let connected = false;

        self.apply_external_display_state(connected).await;
    }

    async fn apply_external_display_state(&self, connected: bool) {
        let mut inner = self.inner.lock().await;
        if inner.external_display_connected == connected {
            return;
        }
        inner.external_display_connected = connected;
        if !inner.config.automation.enabled {
            return;
        }

        let trigger = if connected {
            AutomationTrigger::ExternalDisplayConnected
        } else {
            AutomationTrigger::ExternalDisplayDisconnected
        };
        let matching_rules: Vec<AutomationRule> = inner
            .config
            .automation
            .rules
            .iter()
            .filter(|r| r.enabled && r.trigger == trigger)
            .cloned()
            .collect();
        for rule in &matching_rules {
            inner
                .execute_automation_rule_locked(
                    &self.backend,
                    &self.config_store,
                    &self.events_tx,
                    rule,
                )
                .await;
        }

        // When unplugging an external monitor on Battery without a dedicated
        // ExternalDisplayDisconnected display rule, Cinnamon/X11 resets eDP-1 to its
        // preferred mode (2560x1600). Re-apply the active BatteryDisconnected display
        // actions after a short settle delay so battery resolution/Hz/scale stick.
        if !connected && inner.last_telemetry.power_source == PowerSource::Battery {
            let has_ext_display_override = matching_rules.iter().any(|r| {
                r.actions.iter().any(|a| {
                    matches!(
                        a,
                        AutomationAction::DisplayResolution { .. }
                            | AutomationAction::DisplayRefreshRate { .. }
                            | AutomationAction::DisplayScale { .. }
                    )
                })
            });
            if !has_ext_display_override {
                let display_actions: Vec<AutomationAction> = inner
                    .config
                    .automation
                    .rules
                    .iter()
                    .find(|r| r.enabled && r.trigger == AutomationTrigger::BatteryDisconnected)
                    .map(|r| {
                        let mut acts = vec![AutomationAction::Delay { ms: 1200 }];
                        let filtered: Vec<AutomationAction> = r
                            .actions
                            .iter()
                            .filter(|a| {
                                matches!(
                                    a,
                                    AutomationAction::DisplayResolution { .. }
                                        | AutomationAction::DisplayRefreshRate { .. }
                                        | AutomationAction::DisplayScale { .. }
                                )
                            })
                            .cloned()
                            .collect();
                        if filtered.is_empty() {
                            return Vec::new();
                        }
                        acts.extend(filtered);
                        acts
                    })
                    .unwrap_or_default();

                if !display_actions.is_empty() {
                    let reapply_rule = AutomationRule {
                        id: "battery_display_restore_after_ext_unplug".to_string(),
                        trigger: AutomationTrigger::ExternalDisplayDisconnected,
                        enabled: true,
                        run_on_startup: false,
                        actions: display_actions,
                    };
                    inner
                        .execute_automation_rule_locked(
                            &self.backend,
                            &self.config_store,
                            &self.events_tx,
                            &reapply_rule,
                        )
                        .await;
                }
            }
        }
    }

    /// Invoked on Linux `logind` `PrepareForSleep(false)` (or wall-clock jump fallback)
    /// resume events: re-applies persisted fan curve, soft limits, and keyboard backlight,
    /// then fires `OnResume` rules — or, when no explicit `OnResume` rule is configured,
    /// re-applies the active power-source automation rule (`AcConnected` / `BatteryDisconnected`).
    pub async fn handle_system_resume(&self) {
        let caps = self.backend.capabilities();
        let mut inner = self.inner.lock().await;

        let now = Instant::now();
        if let Some(prev) = inner.last_resume_instant {
            if now.saturating_duration_since(prev) < Duration::from_secs(3) {
                return;
            }
        }
        inner.last_resume_instant = Some(now);

        let live_telemetry = run_blocking(&self.backend, |b| b.read_telemetry()).await.ok();
        let current_source = live_telemetry
            .as_ref()
            .map(|t| t.power_source)
            .unwrap_or(inner.last_telemetry.power_source);
        if let Some(ref tel) = live_telemetry {
            inner.last_telemetry = tel.clone();
            inner.last_battery_percent = tel.battery_percent;
            inner.debouncer =
                PowerSourceDebouncer::new(tel.power_source, inner.config.power_source_debounce_ms);
        }

        if caps.keyboard_backlight {
            let level = inner.keyboard_backlight;
            let _ = run_blocking(&self.backend, move |b| b.set_keyboard_backlight(level)).await;
        }
        if caps.mini_fan_curve {
            let mini = inner.toggles.mini_fan_curve;
            let _ =
                run_blocking(&self.backend, move |b| b.set_toggle(Toggle::MiniFanCurve, mini))
                    .await;
        }
        if caps.fan_curve {
            if let Some(curve) = inner.config.saved_fan_curve.clone() {
                let _ = run_blocking(&self.backend, move |b| b.set_fan_curve(&curve)).await;
            }
        }
        if let Some(limits) = inner.effective_soft_limits {
            let _ = inner
                .apply_soft_limits_effective(&self.backend, Some(limits), true)
                .await;
        }
        inner.cancel_fan_curve_reapply();
        inner.apply_power_optimizer_locked(true);

        let on_resume_rules: Vec<AutomationRule> = if inner.config.automation.enabled {
            inner
                .config
                .automation
                .rules
                .iter()
                .filter(|r| r.enabled && r.trigger == AutomationTrigger::OnResume)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        let rules_to_run: Vec<AutomationRule> = if !on_resume_rules.is_empty() {
            on_resume_rules
        } else if inner.config.automation.enabled {
            let coarse_trigger = current_source.automation_trigger();
            let specific_trigger = current_source.specific_automation_trigger();
            inner
                .config
                .automation
                .rules
                .iter()
                .filter(|r| {
                    r.enabled
                        && (r.trigger == coarse_trigger
                            || specific_trigger.as_ref() == Some(&r.trigger))
                })
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        let has_mode_rule = rules_to_run.iter().any(|r| {
            r.actions.iter().any(|a| {
                matches!(
                    a,
                    AutomationAction::PowerMode { .. } | AutomationAction::ApplyPreset { .. }
                )
            })
        });

        if !has_mode_rule {
            let on_ac = matches!(
                current_source,
                PowerSource::AcFull | PowerSource::AcLowWattage | PowerSource::AcUnknown
            );
            if on_ac
                && inner.last_telemetry.power_mode != PowerMode::Balanced
                && inner
                    .set_power_mode_with_readback(
                        &self.backend,
                        &self.events_tx,
                        PowerMode::Balanced,
                    )
                    .await
                    .is_ok()
            {
                inner.manual_override = false;
                let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
            }
        }

        eprintln!(
            "legion-daemon: system resumed (power_source={current_source:?}), executing {} automation rule(s)",
            rules_to_run.len()
        );
        for rule in &rules_to_run {
            inner
                .execute_automation_rule_locked(
                    &self.backend,
                    &self.config_store,
                    &self.events_tx,
                    rule,
                )
                .await;
        }

        let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
        drop(inner);
        self.poll_once().await;
    }

    pub async fn poll_once(&self) {
        let telemetry = match run_blocking(&self.backend, |b| b.read_telemetry()).await {
            Ok(t) => t,
            Err(err) => {
                let _ = self.events_tx.send(IpcEvent::Warning {
                    code: "TelemetryReadError".to_string(),
                    message: err.to_string(),
                });
                return;
            }
        };

        let now_ms = self.start_instant.elapsed().as_millis() as u64;
        let mut inner = self.inner.lock().await;
        let prev_bat_pct = inner.last_battery_percent;
        let prev_power_mode = inner.last_telemetry.power_mode;
        inner.last_battery_percent = telemetry.battery_percent;
        inner.last_telemetry = telemetry.clone();

        if telemetry.power_mode != prev_power_mode {
            inner.schedule_fan_curve_reapply();
        }

        // 0. Prune exited GPU leases, enforce VFS lock on late-created nodes, & auto-expire Build Boost
        if inner.gpu_manager.prune_dead_leases() {
            self.backend
                .set_dgpu_queries_allowed(!inner.gpu_manager.vfs_locked());
            let _ = self.events_tx.send(IpcEvent::RuntimeGpuModeChanged {
                mode: inner.gpu_manager.mode(),
                vfs_locked: inner.gpu_manager.vfs_locked(),
                active_leases: inner.gpu_manager.active_leases(),
            });
            let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
        }
        inner.gpu_manager.enforce_vfs_lock_if_needed();
        let wall_now_ms = current_timestamp_ms();
        if inner.build_boost_active {
            if let Some(exp) = inner.build_boost_expires_at_ms {
                if wall_now_ms >= exp {
                    inner.build_boost_active = false;
                    inner.build_boost_expires_at_ms = None;
                    inner.apply_power_optimizer_locked(true);
                    let _ = self.events_tx.send(IpcEvent::BuildBoostChanged {
                        active: false,
                        expires_at_ms: None,
                    });
                    let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
                }
            }
        }
        inner.apply_power_optimizer_locked(false);

        // 1. Power source transitions (coarse AcConnected/BatteryDisconnected + specific AcFull/AcLowWattage)
        let prev_source = inner.debouncer.stable_source();
        if let Some(preset_id) = inner.debouncer.evaluate(telemetry.power_source, now_ms) {
            inner.manual_override = false;
            if telemetry.power_source == PowerSource::AcLowWattage {
                let (title, body) = match inner.config.ui_language {
                    UiLanguage::Vi => (
                        "Đang dùng sạc 170W",
                        "Đã chuyển sang cấu hình êm để tránh sụt pin.",
                    ),
                    UiLanguage::En => (
                        "170W charger connected",
                        "Switched to a cooler profile to avoid battery drain.",
                    ),
                };
                inner.emit_notification(
                    &self.events_tx,
                    inner.config.notifications.on_charger,
                    title,
                    body,
                );
            } else if prev_source.is_ac() != telemetry.power_source.is_ac() {
                let (title, msg) = match inner.config.ui_language {
                    UiLanguage::Vi => {
                        if telemetry.power_source.is_ac() {
                            ("Đã cắm sạc", "Đã chuyển sang cấu hình dùng sạc.")
                        } else {
                            ("Đang dùng pin", "Đã bật chế độ tiết kiệm pin.")
                        }
                    }
                    UiLanguage::En => {
                        if telemetry.power_source.is_ac() {
                            ("Charger connected", "Switched to plugged-in profile.")
                        } else {
                            ("Running on battery", "Switched to battery-saving profile.")
                        }
                    }
                };
                inner.emit_notification(
                    &self.events_tx,
                    inner.config.notifications.on_charger,
                    title,
                    msg,
                );
            }

            if inner.config.automation.enabled {
                let prev_coarse = prev_source.automation_trigger();
                let next_coarse = telemetry.power_source.automation_trigger();
                let prev_specific = prev_source.specific_automation_trigger();
                let next_specific = telemetry.power_source.specific_automation_trigger();

                let mut triggers_to_fire = Vec::new();
                if prev_coarse != next_coarse {
                    triggers_to_fire.push(next_coarse);
                }
                if prev_specific != next_specific {
                    if let Some(spec) = next_specific {
                        triggers_to_fire.push(spec);
                    }
                }

                if !triggers_to_fire.is_empty() {
                    let matching_rules: Vec<AutomationRule> = inner
                        .config
                        .automation
                        .rules
                        .iter()
                        .filter(|rule| rule.enabled && triggers_to_fire.contains(&rule.trigger))
                        .cloned()
                        .collect();
                    for rule in &matching_rules {
                        inner
                            .execute_automation_rule_locked(
                                &self.backend,
                                &self.config_store,
                                &self.events_tx,
                                rule,
                            )
                            .await;
                    }
                }
                let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
            } else if inner.config.auto_switch_preset {
                let order = PolicyEngine::application_order(prev_source, telemetry.power_source);
                let reason = format!("power_source:{:?}", telemetry.power_source);
                if let Err(err) = inner
                    .apply_preset_locked(
                        &self.backend,
                        &self.events_tx,
                        preset_id,
                        order,
                        &reason,
                        None,
                    )
                    .await
                {
                    let payload = err.into_payload();
                    let _ = self.events_tx.send(IpcEvent::Warning {
                        code: payload.code,
                        message: payload.message,
                    });
                }
            } else {
                let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
            }
        }

        // 2. Battery percent threshold automation triggers (with 2% hysteresis)
        if inner.config.automation.enabled {
            let cur_pct = telemetry.battery_percent;
            let on_battery = telemetry.power_source == PowerSource::Battery;
            let rules_snapshot = inner.config.automation.rules.clone();
            for rule in &rules_snapshot {
                if !rule.enabled {
                    continue;
                }
                match rule.trigger {
                    AutomationTrigger::BatteryPercentBelow { threshold } => {
                        if !on_battery || cur_pct >= threshold.saturating_add(2) {
                            inner.fired_battery_below.remove(&rule.id);
                        } else if on_battery
                            && cur_pct <= threshold
                            && !inner.fired_battery_below.contains(&rule.id)
                        {
                            inner.fired_battery_below.insert(rule.id.clone());
                            inner
                                .execute_automation_rule_locked(
                                    &self.backend,
                                    &self.config_store,
                                    &self.events_tx,
                                    rule,
                                )
                                .await;
                        }
                    }
                    AutomationTrigger::BatteryPercentAbove { threshold } => {
                        if cur_pct <= threshold.saturating_sub(2) {
                            inner.fired_battery_above.remove(&rule.id);
                        } else if cur_pct >= threshold
                            && prev_bat_pct < threshold
                            && !inner.fired_battery_above.contains(&rule.id)
                        {
                            inner.fired_battery_above.insert(rule.id.clone());
                            inner
                                .execute_automation_rule_locked(
                                    &self.backend,
                                    &self.config_store,
                                    &self.events_tx,
                                    rule,
                                )
                                .await;
                        }
                    }
                    _ => {}
                }
            }
        }

        // 3. Lightweight process-based automation triggers (Linux /proc/*/comm, only when rules exist)
        #[cfg(target_os = "linux")]
        if self.backend_name == "linux" && inner.has_process_automation_rules() {
            let current_procs = list_running_process_names(Path::new("/"));
            if let Some(prev_procs) = inner.tracked_processes.replace(current_procs.clone()) {
                let rules_snapshot = inner.config.automation.rules.clone();
                for rule in &rules_snapshot {
                    if !rule.enabled {
                        continue;
                    }
                    match &rule.trigger {
                        AutomationTrigger::ProcessStarted { process_name } => {
                            let target = process_name.trim().to_ascii_lowercase();
                            if !prev_procs.contains(&target) && current_procs.contains(&target) {
                                inner
                                    .execute_automation_rule_locked(
                                        &self.backend,
                                        &self.config_store,
                                        &self.events_tx,
                                        rule,
                                    )
                                    .await;
                            }
                        }
                        AutomationTrigger::ProcessStopped { process_name } => {
                            let target = process_name.trim().to_ascii_lowercase();
                            if prev_procs.contains(&target) && !current_procs.contains(&target) {
                                inner
                                    .execute_automation_rule_locked(
                                        &self.backend,
                                        &self.config_store,
                                        &self.events_tx,
                                        rule,
                                    )
                                    .await;
                            }
                        }
                        _ => {}
                    }
                }
            }
        } else {
            inner.tracked_processes = None;
        }

        // 4. Thermal Guard evaluation
        if let Some(_transition) = inner
            .thermal_guard
            .evaluate(telemetry.cpu_temp_c, telemetry.gpu_temp_c, now_ms)
        {
            let step = inner.thermal_guard.step();
            let effective = apply_thermal_guard_reduction(
                inner.baseline_soft_limits,
                step,
                inner.config.thermal_guard.step_w,
            );
            if let Err(err) = inner
                .apply_soft_limits_effective(&self.backend, effective, true)
                .await
            {
                let _ = self.events_tx.send(IpcEvent::Warning {
                    code: "ThermalGuardError".to_string(),
                    message: err.to_string(),
                });
            } else {
                let _ = self.events_tx.send(IpcEvent::ThermalGuardTriggered {
                    step,
                    active: step > 0,
                    cpu_temp_c: telemetry.cpu_temp_c,
                    gpu_temp_c: telemetry.gpu_temp_c,
                });
                let (title, body) = match inner.config.ui_language {
                    UiLanguage::Vi => {
                        if step > 0 {
                            (
                                "Bảo vệ nhiệt đang bật",
                                format!(
                                    "Máy đang nóng (CPU {:.0}°C), đã hạ nhẹ công suất bước {step}.",
                                    telemetry.cpu_temp_c
                                ),
                            )
                        } else {
                            (
                                "Nhiệt độ đã ổn định",
                                "Đã trả lại mức công suất bình thường.".to_string(),
                            )
                        }
                    }
                    UiLanguage::En => {
                        if step > 0 {
                            (
                                "Cooling protection active",
                                format!(
                                    "Running warm (CPU {:.0}°C). Lowered power step {step}.",
                                    telemetry.cpu_temp_c
                                ),
                            )
                        } else {
                            (
                                "Temperatures normal",
                                "Restored normal power limits.".to_string(),
                            )
                        }
                    }
                };
                inner.emit_notification(
                    &self.events_tx,
                    inner.config.notifications.on_thermal_guard,
                    title,
                    body,
                );
                let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
            }
        }

        // 5. Periodic D3cold-safe dGPU status check (every >= 3s)
        if now_ms.saturating_sub(inner.last_dgpu_poll_ms) >= 3_000 {
            inner.last_dgpu_poll_ms = now_ms;
            if let Ok(status) = run_blocking(&self.backend, |b| b.dgpu_status()).await {
                if status != inner.dgpu_status {
                    inner.dgpu_status = status.clone();
                    let _ = self.events_tx.send(IpcEvent::DgpuStatusChanged { status });
                    let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
                }
            }
        }

        let _ = self.events_tx.send(IpcEvent::Telemetry(telemetry));
    }

    pub async fn handle_request(
        &self,
        subscriber_id: u64,
        req: IpcRequest,
    ) -> (IpcResponse, Option<u64>) {
        let req_id = req.id;
        match self.dispatch_request(subscriber_id, req).await {
            Ok((value, new_sub_interval)) => (IpcResponse::ok(req_id, value), new_sub_interval),
            Err(err) => {
                let payload = err.into_payload();
                (IpcResponse::err(req_id, payload.code, payload.message), None)
            }
        }
    }

    async fn dispatch_request(
        &self,
        subscriber_id: u64,
        req: IpcRequest,
    ) -> Result<(serde_json::Value, Option<u64>), RpcError> {
        let params = if req.params.is_null() {
            serde_json::json!({})
        } else {
            req.params
        };

        match req.method.as_str() {
            "hello" => {
                let info = HelloInfo {
                    protocol_version: PROTOCOL_VERSION,
                    backend: self.backend_name.to_string(),
                    capabilities: self.backend.capabilities(),
                };
                Ok((to_json(info)?, None))
            }
            "get_state" => {
                let state = self.inner.lock().await.device_state();
                Ok((to_json(state)?, None))
            }
            "subscribe" => {
                let parsed: SubscribeParams = parse_params(params)?;
                let interval_ms = {
                    let inner = self.inner.lock().await;
                    parsed
                        .interval_ms
                        .unwrap_or(inner.config.telemetry_active_interval_ms)
                        .max(50)
                };
                self.register_subscriber(subscriber_id, interval_ms).await;
                Ok((
                    serde_json::json!({ "subscribed": true, "interval_ms": interval_ms }),
                    Some(interval_ms),
                ))
            }
            "set_power_mode" => {
                let parsed: SetPowerModeParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let source = inner.last_telemetry.power_source;
                let prev_mode = inner.last_telemetry.power_mode;
                let mut warnings = Vec::new();
                if let Some(warning) =
                    PolicyEngine::validate_power_mode(&inner.config, source, parsed.mode)?
                {
                    warnings.push(warning);
                }
                let actual = inner
                    .set_power_mode_with_readback(&self.backend, &self.events_tx, parsed.mode)
                    .await?;
                inner.last_telemetry.power_mode = actual;
                inner.manual_override = true;
                if actual != prev_mode {
                    let (title, body) = match inner.config.ui_language {
                        UiLanguage::Vi => {
                            let mode_vi = match actual {
                                PowerMode::Quiet => "Yên tĩnh",
                                PowerMode::Balanced => "Cân bằng",
                                PowerMode::Performance => "Hiệu năng",
                                PowerMode::Custom => "Tùy chỉnh",
                            };
                            ("Đã đổi chế độ nguồn", format!("Đang chạy chế độ {mode_vi}."))
                        }
                        UiLanguage::En => (
                            "Power mode changed",
                            format!("Now running {actual:?} mode."),
                        ),
                    };
                    inner.emit_notification(
                        &self.events_tx,
                        inner.config.notifications.on_power_mode,
                        title,
                        body,
                    );
                }
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((to_json(CommandOutcome { state, warnings })?, None))
            }
            "apply_preset" => {
                let parsed: ApplyPresetParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let order = preset_application_order(parsed.preset_id);
                let outcome = inner
                    .apply_preset_locked(
                        &self.backend,
                        &self.events_tx,
                        parsed.preset_id,
                        order,
                        "manual",
                        Some(true),
                    )
                    .await?;
                Ok((to_json(outcome)?, None))
            }
            "set_toggle" => {
                let parsed: SetToggleParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let current = run_blocking(&self.backend, |b| b.toggles()).await?;
                let sequence =
                    PolicyEngine::resolve_toggle_sequence(&current, parsed.toggle, parsed.on);
                for (toggle, on) in sequence {
                    run_blocking(&self.backend, move |b| b.set_toggle(toggle, on)).await?;
                }
                let updated = run_blocking(&self.backend, |b| b.toggles()).await?;
                PolicyEngine::validate_toggles(&updated)?;
                inner.toggles = updated;
                if parsed.toggle == Toggle::MiniFanCurve {
                    inner.config.mini_fan_curve = updated.mini_fan_curve;
                    self.config_store.save(&inner.config)?;
                }
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(CommandOutcome {
                        state,
                        warnings: vec![],
                    })?,
                    None,
                ))
            }
            "set_soft_limits" => {
                let parsed: SetSoftLimitsParams = parse_params(params)?;
                let clamped = PolicyEngine::clamp_and_validate_soft_limits(parsed.limits)?;
                let mut inner = self.inner.lock().await;
                let mut warnings = Vec::new();
                if let Some(w) = charger_budget_warning(
                    inner.active_preset,
                    inner.last_telemetry.power_source,
                    &clamped,
                ) {
                    warnings.push(w);
                }
                inner.baseline_soft_limits = Some(clamped);
                let effective = apply_thermal_guard_reduction(
                    Some(clamped),
                    inner.thermal_guard.step(),
                    inner.config.thermal_guard.step_w,
                );
                inner
                    .apply_soft_limits_effective(&self.backend, effective, false)
                    .await?;
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((to_json(CommandOutcome { state, warnings })?, None))
            }
            "clear_soft_limits" => {
                let mut inner = self.inner.lock().await;
                inner.baseline_soft_limits = None;
                let effective = apply_thermal_guard_reduction(
                    None,
                    inner.thermal_guard.step(),
                    inner.config.thermal_guard.step_w,
                );
                inner
                    .apply_soft_limits_effective(&self.backend, effective, false)
                    .await?;
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(CommandOutcome {
                        state,
                        warnings: vec![],
                    })?,
                    None,
                ))
            }
            "set_fan_curve" => {
                let parsed: SetFanCurveParams = parse_params(params)?;
                parsed.curve.validate()?;
                let mut inner = self.inner.lock().await;
                let curve_clone = parsed.curve.clone();
                run_blocking(&self.backend, move |b| b.set_fan_curve(&curve_clone)).await?;
                inner.fan_curve = parsed.curve.clone();
                inner.config.saved_fan_curve = Some(parsed.curve);
                inner.cancel_fan_curve_reapply();
                self.config_store.save(&inner.config)?;
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(CommandOutcome {
                        state,
                        warnings: vec![],
                    })?,
                    None,
                ))
            }
            "set_keyboard_backlight" => {
                let parsed: SetKeyboardBacklightParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let level = parsed.level;
                run_blocking(&self.backend, move |b| b.set_keyboard_backlight(level)).await?;
                inner.keyboard_backlight = level;
                inner.config.keyboard_backlight = level;
                self.config_store.save(&inner.config)?;
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(CommandOutcome {
                        state,
                        warnings: vec![],
                    })?,
                    None,
                ))
            }
            "set_gpu_mode" => {
                let parsed: SetGpuModeParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let mode = parsed.mode;
                run_blocking(&self.backend, move |b| b.set_gpu_mode(mode)).await?;
                inner.gpu_mode = mode;
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(CommandOutcome {
                        state,
                        warnings: vec![],
                    })?,
                    None,
                ))
            }
            IPC_METHOD_SET_RUNTIME_GPU_MODE => {
                let parsed: SetRuntimeGpuModeParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                inner.set_runtime_gpu_mode_locked(
                    &self.backend,
                    &self.config_store,
                    &self.events_tx,
                    parsed.mode,
                );
                let dgpu_status = inner.dgpu_status.clone();
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(RuntimeGpuModeResult {
                        mode: inner.gpu_manager.mode(),
                        vfs_locked: inner.gpu_manager.vfs_locked(),
                        dgpu_status,
                        active_leases: inner.gpu_manager.active_leases(),
                        state,
                    })?,
                    None,
                ))
            }
            IPC_METHOD_ACQUIRE_GPU_LEASE => {
                let parsed: AcquireGpuLeaseParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let apps = inner.config.gpu_apps.clone();
                let res = inner
                    .gpu_manager
                    .acquire_lease(&parsed.app_id, parsed.pid, &apps);
                if res.granted {
                    self.backend
                        .set_dgpu_queries_allowed(!inner.gpu_manager.vfs_locked());
                    let _ = self.events_tx.send(IpcEvent::RuntimeGpuModeChanged {
                        mode: inner.gpu_manager.mode(),
                        vfs_locked: inner.gpu_manager.vfs_locked(),
                        active_leases: inner.gpu_manager.active_leases(),
                    });
                    let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
                }
                Ok((to_json(res)?, None))
            }
            IPC_METHOD_RELEASE_GPU_LEASE => {
                let parsed: ReleaseGpuLeaseParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let released = inner.gpu_manager.release_lease(&parsed.lease_id);
                if released {
                    self.backend
                        .set_dgpu_queries_allowed(!inner.gpu_manager.vfs_locked());
                    let _ = self.events_tx.send(IpcEvent::RuntimeGpuModeChanged {
                        mode: inner.gpu_manager.mode(),
                        vfs_locked: inner.gpu_manager.vfs_locked(),
                        active_leases: inner.gpu_manager.active_leases(),
                    });
                }
                let state = inner.device_state();
                if released {
                    let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                }
                Ok((
                    serde_json::json!({
                        "ok": true,
                        "released": released,
                        "vfs_locked": inner.gpu_manager.vfs_locked(),
                        "active_leases": inner.gpu_manager.active_leases(),
                        "state": state,
                    }),
                    None,
                ))
            }
            IPC_METHOD_LIST_GPU_APPS => {
                let apps = self.inner.lock().await.config.gpu_apps.clone();
                Ok((to_json(apps)?, None))
            }
            IPC_METHOD_SET_GPU_APPS => {
                let parsed: SetGpuAppsParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                inner.config.gpu_apps = parsed.apps.clone();
                self.config_store.save(&inner.config)?;
                let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
                Ok((to_json(parsed.apps)?, None))
            }
            IPC_METHOD_SET_BUILD_BOOST => {
                let parsed: SetBuildBoostParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                inner.build_boost_active = parsed.active;
                inner.build_boost_expires_at_ms = if parsed.active {
                    parsed
                        .duration_secs
                        .filter(|&s| s > 0)
                        .map(|s| current_timestamp_ms().saturating_add(s.saturating_mul(1000)))
                } else {
                    None
                };
                inner.apply_power_optimizer_locked(true);
                let result = BuildBoostResult {
                    active: inner.build_boost_active,
                    battery_max_perf_pct: inner.config.power_optimizer.build_boost_battery_pct,
                    expires_at_ms: inner.build_boost_expires_at_ms,
                };
                let _ = self.events_tx.send(IpcEvent::BuildBoostChanged {
                    active: result.active,
                    expires_at_ms: result.expires_at_ms,
                });
                let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
                Ok((to_json(result)?, None))
            }
            IPC_METHOD_GET_HARDWARE_PROFILE => {
                let mut inner = self.inner.lock().await;
                let profile = match inner.hardware_profile.clone() {
                    Some(p) => p,
                    None => {
                        let p = load_or_probe_hardware_profile(
                            &inner.hardware_profile_path,
                            &inner.sysfs_root,
                            inner.allow_external_commands,
                        );
                        inner.hardware_profile = Some(p.clone());
                        p
                    }
                };
                Ok((to_json(HardwareProfileResult { profile })?, None))
            }
            IPC_METHOD_REPROBE_HARDWARE => {
                let mut inner = self.inner.lock().await;
                let source = if self.backend_name == "linux" {
                    "manual_reprobe"
                } else {
                    "mock_reprobe"
                };
                let profile = probe_hardware_from_root(
                    &inner.sysfs_root,
                    source,
                    inner.allow_external_commands,
                );
                if self.backend_name == "linux" {
                    let _ = save_hardware_profile(&inner.hardware_profile_path, &profile);
                }
                inner.hardware_profile = Some(profile.clone());
                let _ = self.events_tx.send(IpcEvent::StateChanged(inner.device_state()));
                Ok((to_json(HardwareProfileResult { profile })?, None))
            }
            IPC_METHOD_APPLY_POWER_OPTIMIZER => {
                let mut inner = self.inner.lock().await;
                inner.apply_power_optimizer_locked(true);
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(CommandOutcome {
                        state,
                        warnings: vec![],
                    })?,
                    None,
                ))
            }
            "run_automation_rule" => {
                let parsed: RunAutomationRuleParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let rule = inner
                    .config
                    .automation
                    .rules
                    .iter()
                    .find(|r| r.id == parsed.rule_id)
                    .cloned()
                    .ok_or_else(|| {
                        RpcError::InvalidParams(format!(
                            "automation rule not found: {}",
                            parsed.rule_id
                        ))
                    })?;
                let outcome = inner
                    .execute_automation_rule_locked(
                        &self.backend,
                        &self.config_store,
                        &self.events_tx,
                        &rule,
                    )
                    .await;
                Ok((to_json(outcome)?, None))
            }
            IPC_METHOD_DEACTIVATE_DGPU => {
                let mut inner = self.inner.lock().await;
                let terminated_pids =
                    run_blocking(&self.backend, |b| b.deactivate_dgpu()).await?;
                let dgpu_status = run_blocking(&self.backend, |b| b.dgpu_status())
                    .await
                    .unwrap_or_default();
                inner.dgpu_status = dgpu_status.clone();
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::DgpuStatusChanged {
                    status: dgpu_status.clone(),
                });
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(DeactivateDgpuResult {
                        terminated_pids,
                        dgpu_status,
                        state,
                    })?,
                    None,
                ))
            }
            IPC_METHOD_RUN_QUICK_ACTION => {
                let parsed: RunQuickActionParams = parse_params(params)?;
                let mut inner = self.inner.lock().await;
                let qa = inner
                    .config
                    .quick_actions
                    .iter()
                    .find(|q| q.id == parsed.id)
                    .cloned()
                    .ok_or_else(|| {
                        RpcError::InvalidParams(format!("quick action not found: {}", parsed.id))
                    })?;
                let batch = inner
                    .execute_actions_locked(
                        &self.backend,
                        &self.config_store,
                        &self.events_tx,
                        &qa.actions,
                    )
                    .await;
                let state = inner.device_state();
                let _ = self.events_tx.send(IpcEvent::StateChanged(state.clone()));
                Ok((
                    to_json(QuickActionRunOutcome {
                        quick_action_id: qa.id,
                        state,
                        applied_steps: batch.applied_steps,
                        skipped_steps: batch.skipped_steps,
                        warnings: batch.warnings,
                    })?,
                    None,
                ))
            }
            IPC_METHOD_GET_DIAGNOSTICS => {
                let (device_info, state, config) = {
                    let inner = self.inner.lock().await;
                    (
                        inner.device_info.clone(),
                        inner.device_state(),
                        inner.config.clone(),
                    )
                };
                let bundle = DiagnosticsBundle {
                    protocol_version: PROTOCOL_VERSION,
                    backend: self.backend_name.to_string(),
                    device_info,
                    capabilities: self.backend.capabilities(),
                    state,
                    config,
                    collected_at_ms: current_timestamp_ms(),
                };
                Ok((to_json(bundle)?, None))
            }
            IPC_METHOD_EXPORT_CONFIG => {
                let config = self.inner.lock().await.config.clone();
                let content = toml::to_string_pretty(&config).map_err(ConfigError::from)?;
                Ok((
                    to_json(ExportConfigResult {
                        format: "toml".to_string(),
                        content,
                    })?,
                    None,
                ))
            }
            IPC_METHOD_IMPORT_CONFIG => {
                let parsed: ImportConfigParams = parse_params(params)?;
                let decoded: AppConfig = toml::from_str(&parsed.content)
                    .map_err(ConfigError::from)?;
                let sanitized = PolicyEngine::validate_config(&decoded)?;
                let mut inner = self.inner.lock().await;
                inner
                    .apply_config_update_locked(
                        &self.backend,
                        &self.config_store,
                        &self.events_tx,
                        sanitized.clone(),
                    )
                    .await?;
                let state = inner.device_state();
                drop(inner);
                self.poll_notify.notify_one();
                Ok((
                    to_json(ImportConfigResult {
                        config: sanitized,
                        state,
                    })?,
                    None,
                ))
            }
            "get_config" => {
                let config = self.inner.lock().await.config.clone();
                Ok((to_json(config)?, None))
            }
            "update_config" => {
                let parsed: UpdateConfigParams = parse_params(params)?;
                let sanitized = PolicyEngine::validate_config(&parsed.config)?;
                let mut inner = self.inner.lock().await;
                inner
                    .apply_config_update_locked(
                        &self.backend,
                        &self.config_store,
                        &self.events_tx,
                        sanitized.clone(),
                    )
                    .await?;
                drop(inner);
                self.poll_notify.notify_one();
                Ok((to_json(sanitized)?, None))
            }
            "debug_simulate" => {
                let parsed: DebugSimulateParams = parse_params(params)?;
                #[cfg(any(feature = "mock", target_os = "windows"))]
                {
                    let Some(ref mock) = self.mock_backend else {
                        return Err(RpcError::Backend(BackendError::Unsupported));
                    };

                    if let Some(pct) = parsed.battery_percent {
                        mock.set_mock_battery_percent(pct)?;
                    }

                    if let Some(ref sim) = parsed.simulate {
                        match sim.as_str() {
                            "resume" | "simulate_resume" => {
                                self.handle_system_resume().await;
                                return Ok((serde_json::json!({ "ok": true }), None));
                            }
                            "external_display_connected" | "simulate_external_display" => {
                                self.apply_external_display_state(true).await;
                                return Ok((serde_json::json!({ "ok": true }), None));
                            }
                            "external_display_disconnected" => {
                                self.apply_external_display_state(false).await;
                                return Ok((serde_json::json!({ "ok": true }), None));
                            }
                            "dgpu_active" | "simulate_dgpu_active" => {
                                mock.set_mock_dgpu_active(true)?;
                                if let Ok(status) =
                                    run_blocking(&self.backend, |b| b.dgpu_status()).await
                                {
                                    let mut inner = self.inner.lock().await;
                                    inner.dgpu_status = status.clone();
                                    let _ =
                                        self.events_tx.send(IpcEvent::DgpuStatusChanged { status });
                                    let _ = self
                                        .events_tx
                                        .send(IpcEvent::StateChanged(inner.device_state()));
                                }
                                return Ok((serde_json::json!({ "ok": true }), None));
                            }
                            "dgpu_suspended" => {
                                mock.set_mock_dgpu_active(false)?;
                                if let Ok(status) =
                                    run_blocking(&self.backend, |b| b.dgpu_status()).await
                                {
                                    let mut inner = self.inner.lock().await;
                                    inner.dgpu_status = status.clone();
                                    let _ =
                                        self.events_tx.send(IpcEvent::DgpuStatusChanged { status });
                                    let _ = self
                                        .events_tx
                                        .send(IpcEvent::StateChanged(inner.device_state()));
                                }
                                return Ok((serde_json::json!({ "ok": true }), None));
                            }
                            other => {
                                return Err(RpcError::InvalidParams(format!(
                                    "unknown debug simulate trigger: {other}"
                                )));
                            }
                        }
                    }

                    if let Some(action) = parsed.action {
                        let skip_telemetry_refresh =
                            matches!(action, DebugSimAction::InjectBackendError(Some(_)));
                        mock.apply_debug_sim(action)?;
                        if !skip_telemetry_refresh {
                            if let Ok(telemetry) =
                                run_blocking(&self.backend, |b| b.read_telemetry()).await
                            {
                                let mut inner = self.inner.lock().await;
                                inner.last_telemetry = telemetry.clone();
                                let _ = self.events_tx.send(IpcEvent::Telemetry(telemetry));
                            }
                        }
                    } else if parsed.battery_percent.is_none() {
                        return Err(RpcError::InvalidParams(
                            "debug_simulate requires `action`, `simulate`, or `battery_percent`"
                                .to_string(),
                        ));
                    }

                    self.poll_notify.notify_one();
                    Ok((serde_json::json!({ "ok": true }), None))
                }
                #[cfg(not(any(feature = "mock", target_os = "windows")))]
                {
                    let _ = parsed;
                    Err(RpcError::Backend(BackendError::Unsupported))
                }
            }
            other => Err(RpcError::UnknownMethod(other.to_string())),
        }
    }
}

fn parse_params<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, RpcError> {
    serde_json::from_value(value).map_err(|err| RpcError::InvalidParams(err.to_string()))
}

fn to_json<T: serde::Serialize>(value: T) -> Result<serde_json::Value, RpcError> {
    serde_json::to_value(value).map_err(|err| RpcError::InvalidParams(err.to_string()))
}

#[cfg(all(test, not(target_os = "windows")))]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use crate::linux_backend::LinuxBackend;

    #[tokio::test]
    async fn linux_runtime_starts_gracefully_without_legion_laptop_or_dgpu() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "legion_rt_minimal_{}_{}",
            std::process::id(),
            nanos
        ));
        let write = |rel: &str, body: &str| {
            let p = root.join(rel.trim_start_matches('/'));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };

        write("/sys/devices/virtual/dmi/id/product_version", "Legion Y9000P IAH7H\n");
        write("/sys/devices/virtual/dmi/id/product_name", "82RF\n");
        write("/sys/devices/virtual/dmi/id/bios_version", "J2CN61WW\n");
        write("/proc/sys/kernel/osrelease", "7.0.0-48-generic\n");
        write("/sys/class/platform-profile/platform-profile-0/name", "lenovo-wmi-gamezone\n");
        write(
            "/sys/class/platform-profile/platform-profile-0/choices",
            "low-power balanced performance custom\n",
        );
        write("/sys/class/platform-profile/platform-profile-0/profile", "balanced\n");
        write("/sys/class/hwmon/hwmon3/name", "coretemp\n");
        write("/sys/class/hwmon/hwmon3/temp1_input", "51000\n");
        write("/sys/class/power_supply/ADP0/type", "Mains\n");
        write("/sys/class/power_supply/ADP0/online", "1\n");

        let config_path = root.join("config.toml");
        let backend = Arc::new(LinuxBackend::with_root(root.clone()).unwrap());
        let rt = DaemonRuntime::new_linux_with_paths(
            backend,
            ConfigStore::new(config_path),
            root.clone(),
            root.join("run/gpu-mode"),
            root.join("var/lib/hardware-profile.json"),
            false,
        )
        .await
        .expect("runtime must start cleanly even without legion_laptop, RAPL, or dGPU");

        let (diag_resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 1,
                    method: IPC_METHOD_GET_DIAGNOSTICS.to_string(),
                    params: serde_json::Value::Null,
                },
            )
            .await;
        assert!(diag_resp.error.is_none());
        let diag: DiagnosticsBundle = serde_json::from_value(diag_resp.result.unwrap()).unwrap();
        assert_eq!(diag.backend, "linux");
        assert_eq!(diag.device_info.model_name, "Legion Y9000P IAH7H");
        assert_eq!(diag.device_info.bios_version.as_deref(), Some("J2CN61WW"));

        // Export & import config roundtrip
        let (exp_resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 2,
                    method: IPC_METHOD_EXPORT_CONFIG.to_string(),
                    params: serde_json::Value::Null,
                },
            )
            .await;
        assert!(exp_resp.error.is_none());
        let exported: ExportConfigResult = serde_json::from_value(exp_resp.result.unwrap()).unwrap();
        assert_eq!(exported.format, "toml");

        let (imp_resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 3,
                    method: IPC_METHOD_IMPORT_CONFIG.to_string(),
                    params: serde_json::json!({ "content": exported.content }),
                },
            )
            .await;
        assert!(imp_resp.error.is_none());

        // Quick action executes cleanly even when optional hardware features are unsupported
        let (qa_resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 4,
                    method: IPC_METHOD_RUN_QUICK_ACTION.to_string(),
                    params: serde_json::json!({ "id": "silent-battery" }),
                },
            )
            .await;
        assert!(qa_resp.error.is_none());
        let outcome: QuickActionRunOutcome =
            serde_json::from_value(qa_resp.result.unwrap()).unwrap();
        assert_eq!(outcome.quick_action_id, "silent-battery");
        assert!(outcome.applied_steps >= 3);

        let _ = std::fs::remove_dir_all(&root);
    }

    struct EcResetState {
        power_mode: PowerMode,
        toggles: ToggleStates,
        fan_curve: FanCurve,
        mini_write_count: usize,
        fan_curve_write_count: usize,
        write_log: Vec<&'static str>,
    }

    /// Simulates Lenovo EC firmware overwriting fan curve & mini_fan_curve on power mode changes.
    struct EcResetTestBackend {
        state: std::sync::Mutex<EcResetState>,
    }

    impl EcResetTestBackend {
        fn new() -> Self {
            Self {
                state: std::sync::Mutex::new(EcResetState {
                    power_mode: PowerMode::Balanced,
                    toggles: ToggleStates::default(),
                    fan_curve: FanCurve::default(),
                    mini_write_count: 0,
                    fan_curve_write_count: 0,
                    write_log: Vec::new(),
                }),
            }
        }

        fn ec_default_curve() -> FanCurve {
            let mut curve = FanCurve::default();
            curve.points[0].fan1_rpm = 1800;
            curve.points[0].fan2_rpm = 1800;
            curve
        }
    }

    impl HardwareBackend for EcResetTestBackend {
        fn capabilities(&self) -> legion_core::Capabilities {
            legion_core::Capabilities {
                custom_mode: true,
                soft_limits_cpu: true,
                fan_curve: true,
                mini_fan_curve: true,
                model_name: "Legion Y9000P IAH7H".to_string(),
                ..Default::default()
            }
        }

        fn read_telemetry(&self) -> Result<Telemetry, BackendError> {
            let s = self.state.lock().unwrap();
            Ok(Telemetry {
                cpu_temp_c: 45.0,
                power_source: PowerSource::AcFull,
                power_mode: s.power_mode,
                battery_percent: 80,
                ..Default::default()
            })
        }

        fn power_mode(&self) -> Result<PowerMode, BackendError> {
            Ok(self.state.lock().unwrap().power_mode)
        }

        fn set_power_mode(&self, mode: PowerMode) -> Result<(), BackendError> {
            let mut s = self.state.lock().unwrap();
            s.power_mode = mode;
            // Simulate EC firmware resetting fan curve & mini_fan_curve on mode transition.
            s.fan_curve = Self::ec_default_curve();
            s.toggles.mini_fan_curve = true;
            s.write_log.push("set_power_mode");
            Ok(())
        }

        fn toggles(&self) -> Result<ToggleStates, BackendError> {
            Ok(self.state.lock().unwrap().toggles)
        }

        fn set_toggle(&self, toggle: Toggle, on: bool) -> Result<(), BackendError> {
            let mut s = self.state.lock().unwrap();
            s.toggles.set(toggle, on);
            if toggle == Toggle::MiniFanCurve {
                s.mini_write_count += 1;
                s.write_log.push("set_mini_fan_curve");
            }
            Ok(())
        }

        fn fan_curve(&self) -> Result<FanCurve, BackendError> {
            Ok(self.state.lock().unwrap().fan_curve.clone())
        }

        fn set_fan_curve(&self, curve: &FanCurve) -> Result<(), BackendError> {
            let mut s = self.state.lock().unwrap();
            s.fan_curve = curve.clone();
            s.fan_curve_write_count += 1;
            s.write_log.push("set_fan_curve");
            Ok(())
        }

        fn set_soft_limits(&self, _limits: &SoftLimits) -> Result<(), BackendError> {
            Ok(())
        }

        fn clear_soft_limits(&self) -> Result<(), BackendError> {
            Ok(())
        }

        fn keyboard_backlight(&self) -> Result<KeyboardBacklight, BackendError> {
            Err(BackendError::Unsupported)
        }

        fn set_keyboard_backlight(&self, _level: KeyboardBacklight) -> Result<(), BackendError> {
            Err(BackendError::Unsupported)
        }

        fn gpu_mode(&self) -> Result<GpuWorkingMode, BackendError> {
            Err(BackendError::Unsupported)
        }

        fn set_gpu_mode(&self, _mode: GpuWorkingMode) -> Result<(), BackendError> {
            Err(BackendError::Unsupported)
        }
    }

    async fn wait_for_reapply(
        mock: &Arc<EcResetTestBackend>,
        expected_writes: usize,
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline {
            if mock.state.lock().unwrap().fan_curve_write_count >= expected_writes {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        Err(format!(
            "timed out waiting for fan_curve_write_count >= {expected_writes} (got {})",
            mock.state.lock().unwrap().fan_curve_write_count
        ))
    }

    #[tokio::test]
    async fn fan_curve_reapplied_after_mode_switch_preset_external_change_and_debounced() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let config_path = std::env::temp_dir().join(format!(
            "legion_rt_reapply_{}_{}.toml",
            std::process::id(),
            nanos
        ));
        let mock = Arc::new(EcResetTestBackend::new());
        let backend: Arc<dyn HardwareBackend> = mock.clone();
        let test_root = std::env::temp_dir().join(format!(
            "legion_rt_reapply_root_{}_{}",
            std::process::id(),
            nanos
        ));
        let rt = DaemonRuntime::new_with_parts(
            backend,
            #[cfg(any(feature = "mock", target_os = "windows"))]
            None,
            "linux",
            ConfigStore::new(config_path.clone()),
            RuntimePaths {
                sysfs_root: test_root.clone(),
                gpu_mode_file: test_root.join("gpu-mode"),
                hardware_profile_path: test_root.join("hardware-profile.json"),
                fan_curve_reapply_delay: Duration::from_millis(60),
                allow_external_commands: false,
            },
        )
        .await
        .unwrap();

        // Ignore startup restore of mini_fan_curve when asserting mode-switch behavior.
        mock.state.lock().unwrap().mini_write_count = 0;

        // 1. When saved_fan_curve is None, mode switches & external changes must NOT write curve or mini_fan_curve.
        let (resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 1,
                    method: "set_power_mode".to_string(),
                    params: serde_json::json!({ "mode": PowerMode::Quiet }),
                },
            )
            .await;
        assert!(resp.error.is_none());
        mock.state.lock().unwrap().power_mode = PowerMode::Performance;
        rt.poll_once().await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        {
            let s = mock.state.lock().unwrap();
            assert_eq!(s.fan_curve_write_count, 0);
            assert_eq!(s.mini_write_count, 0);
            assert_eq!(s.fan_curve, EcResetTestBackend::ec_default_curve());
        }

        // 2. Save mini_fan_curve=false and a quiet custom fan curve.
        let (resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 2,
                    method: "set_toggle".to_string(),
                    params: serde_json::json!({ "toggle": Toggle::MiniFanCurve, "on": false }),
                },
            )
            .await;
        assert!(resp.error.is_none());

        let mut custom_curve = FanCurve::default();
        custom_curve.points[0].fan1_rpm = 0;
        custom_curve.points[0].fan2_rpm = 0;
        custom_curve.points[1].fan1_rpm = 1400;
        custom_curve.points[1].fan2_rpm = 1400;
        let (resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 3,
                    method: "set_fan_curve".to_string(),
                    params: serde_json::json!({ "curve": custom_curve }),
                },
            )
            .await;
        assert!(resp.error.is_none(), "unexpected error: {:?}", resp.error);

        // Reset counters before testing automatic re-apply.
        {
            let mut s = mock.state.lock().unwrap();
            s.fan_curve_write_count = 0;
            s.mini_write_count = 0;
            s.write_log.clear();
        }

        // 3. set_power_mode -> EC resets curve & mini_fan_curve -> daemon re-applies mini_fan_curve THEN custom_curve.
        let (resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 4,
                    method: "set_power_mode".to_string(),
                    params: serde_json::json!({ "mode": PowerMode::Quiet }),
                },
            )
            .await;
        assert!(resp.error.is_none());
        wait_for_reapply(&mock, 1).await.unwrap();
        {
            let s = mock.state.lock().unwrap();
            assert_eq!(s.fan_curve, custom_curve);
            assert!(!s.toggles.mini_fan_curve);
            assert_eq!(
                s.write_log,
                vec!["set_power_mode", "set_mini_fan_curve", "set_fan_curve"]
            );
        }

        // 4. apply_preset triggers re-apply after EC reset.
        let (resp, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 5,
                    method: "apply_preset".to_string(),
                    params: serde_json::json!({ "preset_id": PresetId::Soft170W }),
                },
            )
            .await;
        assert!(resp.error.is_none());
        wait_for_reapply(&mock, 2).await.unwrap();
        assert_eq!(mock.state.lock().unwrap().fan_curve, custom_curve);
        assert!(!mock.state.lock().unwrap().toggles.mini_fan_curve);

        // 5. External power mode change (e.g. Fn+Q) detected in poll_once triggers re-apply.
        {
            let mut s = mock.state.lock().unwrap();
            s.power_mode = PowerMode::Performance;
            s.fan_curve = EcResetTestBackend::ec_default_curve();
            s.toggles.mini_fan_curve = true;
        }
        rt.poll_once().await;
        wait_for_reapply(&mock, 3).await.unwrap();
        assert_eq!(mock.state.lock().unwrap().fan_curve, custom_curve);
        assert!(!mock.state.lock().unwrap().toggles.mini_fan_curve);

        // 6. Rapid mode switches debounce into a single re-apply write.
        for (id, mode) in [
            (6, PowerMode::Quiet),
            (7, PowerMode::Balanced),
            (8, PowerMode::Performance),
        ] {
            let (resp, _) = rt
                .handle_request(
                    1,
                    IpcRequest {
                        id,
                        method: "set_power_mode".to_string(),
                        params: serde_json::json!({ "mode": mode }),
                    },
                )
                .await;
            assert!(resp.error.is_none());
        }
        wait_for_reapply(&mock, 4).await.unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        {
            let s = mock.state.lock().unwrap();
            assert_eq!(s.fan_curve_write_count, 4);
            assert_eq!(s.mini_write_count, 4);
            assert_eq!(s.fan_curve, custom_curve);
            assert!(!s.toggles.mini_fan_curve);
        }

        let _ = std::fs::remove_file(&config_path);
    }

    #[test]
    fn charger_budget_checks_all_five_presets() {
        assert_eq!(
            preset_application_order(PresetId::Full300W),
            ApplicationOrder::PowerModeFirst
        );
        assert_eq!(
            preset_application_order(PresetId::C245W),
            ApplicationOrder::PowerModeFirst
        );
        assert_eq!(
            preset_application_order(PresetId::Soft170W),
            ApplicationOrder::SoftLimitsFirst
        );
        assert_eq!(
            preset_application_order(PresetId::C140W),
            ApplicationOrder::SoftLimitsFirst
        );
        assert_eq!(
            preset_application_order(PresetId::BatterySaver),
            ApplicationOrder::SoftLimitsFirst
        );

        // C245W on AcFull: cap = 232W (pl2 + gpu + 25)
        let ok_245 = SoftLimits {
            cpu_pl1_w: 65,
            cpu_pl2_w: 97,
            gpu_w: Some(110),
        };
        assert_eq!(
            charger_budget_warning(Some(PresetId::C245W), PowerSource::AcFull, &ok_245),
            None
        );
        let over_245 = SoftLimits {
            cpu_pl1_w: 65,
            cpu_pl2_w: 98,
            gpu_w: Some(110),
        };
        assert_eq!(
            charger_budget_warning(Some(PresetId::C245W), PowerSource::AcFull, &over_245),
            Some(PolicyWarning::Exceeds170WBudget {
                estimated_w: 233,
                budget_limit_w: 232,
            })
        );

        // C140W: cap = 133W
        let ok_140 = SoftLimits {
            cpu_pl1_w: 30,
            cpu_pl2_w: 48,
            gpu_w: Some(60),
        };
        assert_eq!(
            charger_budget_warning(Some(PresetId::C140W), PowerSource::AcLowWattage, &ok_140),
            None
        );
        let over_140 = SoftLimits {
            cpu_pl1_w: 30,
            cpu_pl2_w: 49,
            gpu_w: Some(60),
        };
        assert_eq!(
            charger_budget_warning(Some(PresetId::C140W), PowerSource::AcLowWattage, &over_140),
            Some(PolicyWarning::Exceeds170WBudget {
                estimated_w: 134,
                budget_limit_w: 133,
            })
        );

        // Full300W on AcLowWattage clamps budget warning to 170W safe cap (161W)
        assert_eq!(
            charger_budget_warning(Some(PresetId::Full300W), PowerSource::AcLowWattage, &ok_245),
            Some(PolicyWarning::Exceeds170WBudget {
                estimated_w: 232,
                budget_limit_w: 161,
            })
        );

        // Full300W on AcFull fits max soft limits (115 + 140 + 25 = 280 <= 285)
        let max_full = SoftLimits {
            cpu_pl1_w: 115,
            cpu_pl2_w: 115,
            gpu_w: Some(140),
        };
        assert_eq!(
            charger_budget_warning(Some(PresetId::Full300W), PowerSource::AcFull, &max_full),
            None
        );

        // BatterySaver has no wall charger cap
        assert_eq!(
            charger_budget_warning(Some(PresetId::BatterySaver), PowerSource::Battery, &max_full),
            None
        );
    }

    #[tokio::test]
    async fn automation_deactivate_gpu_silently_skips_when_not_present_or_suspended() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        // Case 1: NotPresent (no dGPU PCI device)
        let root_none = std::env::temp_dir().join(format!(
            "legion_rt_dgpu_none_{}_{}",
            std::process::id(),
            nanos
        ));
        let write_base = |root: &Path| {
            let w = |rel: &str, body: &str| {
                let p = root.join(rel.trim_start_matches('/'));
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, body).unwrap();
            };
            w("/sys/devices/virtual/dmi/id/product_version", "Legion Y9000P IAH7H\n");
            w("/sys/class/hwmon/hwmon3/name", "coretemp\n");
            w("/sys/class/hwmon/hwmon3/temp1_input", "45000\n");
            w("/sys/class/power_supply/ADP0/type", "Mains\n");
            w("/sys/class/power_supply/ADP0/online", "0\n");
            w("/sys/class/platform-profile/platform-profile-0/name", "lenovo-wmi-gamezone\n");
            w("/sys/class/platform-profile/platform-profile-0/choices", "low-power balanced performance custom\n");
            w("/sys/class/platform-profile/platform-profile-0/profile", "balanced\n");
            w("/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw", "45000000\n");
            w("/sys/class/powercap/intel-rapl:0/constraint_1_power_limit_uw", "65000000\n");
            w("/sys/class/leds/platform::kbd_backlight/brightness", "1\n");
        };
        write_base(&root_none);
        let backend_none = Arc::new(LinuxBackend::with_root(root_none.clone()).unwrap());
        let rt_none = DaemonRuntime::new_linux_with_paths(
            backend_none,
            ConfigStore::new(root_none.join("config.toml")),
            root_none.clone(),
            root_none.join("run/gpu-mode"),
            root_none.join("var/lib/hardware-profile.json"),
            false,
        )
        .await
        .unwrap();
        let (resp, _) = rt_none
            .handle_request(
                1,
                IpcRequest {
                    id: 1,
                    method: IPC_METHOD_RUN_QUICK_ACTION.to_string(),
                    params: serde_json::json!({ "id": "silent-battery" }),
                },
            )
            .await;
        assert!(resp.error.is_none());
        let out: QuickActionRunOutcome = serde_json::from_value(resp.result.unwrap()).unwrap();
        assert_eq!(out.skipped_steps, 0);
        assert!(out.warnings.is_empty(), "unexpected warnings: {:?}", out.warnings);
        let _ = std::fs::remove_dir_all(&root_none);

        // Case 2: Suspended
        let root_susp = std::env::temp_dir().join(format!(
            "legion_rt_dgpu_susp_{}_{}",
            std::process::id(),
            nanos
        ));
        write_base(&root_susp);
        let dgpu = root_susp.join("sys/bus/pci/devices/0000:01:00.0");
        std::fs::create_dir_all(dgpu.join("power")).unwrap();
        std::fs::write(dgpu.join("vendor"), "0x10de\n").unwrap();
        std::fs::write(dgpu.join("class"), "0x030000\n").unwrap();
        std::fs::write(dgpu.join("power/runtime_status"), "suspended\n").unwrap();
        let backend_susp = Arc::new(LinuxBackend::with_root(root_susp.clone()).unwrap());
        let rt_susp = DaemonRuntime::new_linux_with_paths(
            backend_susp,
            ConfigStore::new(root_susp.join("config.toml")),
            root_susp.clone(),
            root_susp.join("run/gpu-mode"),
            root_susp.join("var/lib/hardware-profile.json"),
            false,
        )
        .await
        .unwrap();
        let (resp, _) = rt_susp
            .handle_request(
                1,
                IpcRequest {
                    id: 2,
                    method: IPC_METHOD_RUN_QUICK_ACTION.to_string(),
                    params: serde_json::json!({ "id": "silent-battery" }),
                },
            )
            .await;
        assert!(resp.error.is_none());
        let out: QuickActionRunOutcome = serde_json::from_value(resp.result.unwrap()).unwrap();
        assert_eq!(out.skipped_steps, 0);
        assert!(out.warnings.is_empty(), "unexpected warnings: {:?}", out.warnings);
        let _ = std::fs::remove_dir_all(&root_susp);

        // Case 3: Active under bound `nvidia` driver -> runtime PM auto set, no scary warning in Automation
        let root_nv = std::env::temp_dir().join(format!(
            "legion_rt_dgpu_nv_{}_{}",
            std::process::id(),
            nanos
        ));
        write_base(&root_nv);
        let dgpu_nv = root_nv.join("sys/bus/pci/devices/0000:01:00.0");
        std::fs::create_dir_all(dgpu_nv.join("power")).unwrap();
        std::fs::write(dgpu_nv.join("vendor"), "0x10de\n").unwrap();
        std::fs::write(dgpu_nv.join("class"), "0x030000\n").unwrap();
        std::fs::write(dgpu_nv.join("power/control"), "on\n").unwrap();
        std::fs::write(dgpu_nv.join("power/runtime_status"), "active\n").unwrap();
        std::fs::write(dgpu_nv.join("remove"), "0\n").unwrap();
        #[cfg(unix)]
        {
            let nvidia_drv = root_nv.join("sys/bus/pci/drivers/nvidia");
            std::fs::create_dir_all(&nvidia_drv).unwrap();
            std::os::unix::fs::symlink(&nvidia_drv, dgpu_nv.join("driver")).unwrap();
        }
        let backend_nv = Arc::new(LinuxBackend::with_root(root_nv.clone()).unwrap());
        let rt_nv = DaemonRuntime::new_linux_with_paths(
            backend_nv,
            ConfigStore::new(root_nv.join("config.toml")),
            root_nv.clone(),
            root_nv.join("run/gpu-mode"),
            root_nv.join("var/lib/hardware-profile.json"),
            false,
        )
        .await
        .unwrap();
        let (resp, _) = rt_nv
            .handle_request(
                1,
                IpcRequest {
                    id: 3,
                    method: IPC_METHOD_RUN_QUICK_ACTION.to_string(),
                    params: serde_json::json!({ "id": "silent-battery" }),
                },
            )
            .await;
        assert!(resp.error.is_none());
        let out: QuickActionRunOutcome = serde_json::from_value(resp.result.unwrap()).unwrap();
        assert_eq!(out.skipped_steps, 0);
        assert!(out.warnings.is_empty(), "unexpected warnings: {:?}", out.warnings);
        assert_eq!(
            std::fs::read_to_string(dgpu_nv.join("power/control"))
                .unwrap()
                .trim(),
            "auto"
        );
        assert_eq!(
            std::fs::read_to_string(dgpu_nv.join("remove"))
                .unwrap()
                .trim(),
            "0"
        );
        let _ = std::fs::remove_dir_all(&root_nv);
    }

    #[cfg(feature = "mock")]
    #[tokio::test]
    async fn unplugging_external_display_on_battery_restores_display_settings() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cfg_path = std::env::temp_dir().join(format!(
            "legion_rt_ext_disp_{}_{}.toml",
            std::process::id(),
            nanos
        ));
        let store = ConfigStore::new(cfg_path.clone());
        let mut cfg = AppConfig::default();
        cfg.automation.enabled = true;
        store.save(&cfg).unwrap();

        let backend = Arc::new(MockBackend::new());
        backend
            .apply_debug_sim(legion_core::ipc::DebugSimAction::SetPowerSource(
                PowerSource::Battery,
            ))
            .unwrap();
        let runtime = DaemonRuntime::new_mock(backend, store).await.unwrap();
        let mut rx = runtime.subscribe_events();
        runtime.poll_once().await;

        // Simulate external monitor connected then unplugged while on Battery.
        runtime.apply_external_display_state(true).await;
        runtime.apply_external_display_state(false).await;

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }

        assert!(
            events.iter().any(|e| matches!(
                e,
                IpcEvent::DisplayResolutionRequested {
                    width: 1680,
                    height: 1050
                }
            )),
            "expected DisplayResolutionRequested(1680x1050), got {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, IpcEvent::DisplayRefreshRequested { hz: 60 })),
            "expected DisplayRefreshRequested(60), got {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, IpcEvent::DisplayScaleRequested { percent: 100 })),
            "expected DisplayScaleRequested(100), got {events:?}"
        );

        let _ = std::fs::remove_file(&cfg_path);
    }

    #[cfg(feature = "mock")]
    #[tokio::test]
    async fn handle_system_resume_runs_matching_power_source_rule_and_deduplicates() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cfg_path = std::env::temp_dir().join(format!(
            "legion_rt_resume_{}_{}.toml",
            std::process::id(),
            nanos
        ));
        let store = ConfigStore::new(cfg_path.clone());
        let mut cfg = AppConfig::default();
        cfg.automation.enabled = true;
        store.save(&cfg).unwrap();

        let backend = Arc::new(MockBackend::new());
        backend
            .apply_debug_sim(legion_core::ipc::DebugSimAction::SetPowerSource(
                PowerSource::Battery,
            ))
            .unwrap();
        let runtime = DaemonRuntime::new_mock(backend, store).await.unwrap();
        let mut rx = runtime.subscribe_events();

        // First resume call fires BatteryDisconnected automation rule even without an OnResume rule.
        runtime.handle_system_resume().await;
        // Immediate duplicate call (e.g., gdbus + wall-clock backup) must be deduplicated.
        runtime.handle_system_resume().await;

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }

        let executed_count = events
            .iter()
            .filter(|e| {
                matches!(
                    e,
                    IpcEvent::AutomationRuleExecuted { rule_id, .. }
                        if rule_id == "battery_disconnected"
                )
            })
            .count();
        assert_eq!(
            executed_count, 1,
            "expected battery_disconnected to execute exactly once on resume, got {events:?}"
        );
        assert!(events.iter().any(|e| matches!(
            e,
            IpcEvent::DisplayResolutionRequested {
                width: 1680,
                height: 1050
            }
        )));
        assert!(events
            .iter()
            .any(|e| matches!(e, IpcEvent::DisplayRefreshRequested { hz: 60 })));

        let _ = std::fs::remove_file(&cfg_path);
    }

    #[tokio::test]
    async fn power_optimizer_and_legion_hardware_controls_have_zero_resource_conflict() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "legion_rt_noconflict_{}_{}",
            std::process::id(),
            nanos
        ));
        let sys = root.clone();

        // Populate full Legion EC + RAPL + Intel P-state + PCIe + USB sysfs tree.
        std::fs::create_dir_all(sys.join("sys/class/power_supply/ADP0")).unwrap();
        std::fs::write(sys.join("sys/class/power_supply/ADP0/type"), "Mains\n").unwrap();
        std::fs::write(sys.join("sys/class/power_supply/ADP0/online"), "1\n").unwrap();
        std::fs::create_dir_all(sys.join("sys/class/power_supply/BAT0")).unwrap();
        std::fs::write(sys.join("sys/class/power_supply/BAT0/type"), "Battery\n").unwrap();
        std::fs::write(sys.join("sys/class/power_supply/BAT0/status"), "Full\n").unwrap();
        std::fs::write(sys.join("sys/class/power_supply/BAT0/capacity"), "95\n").unwrap();
        std::fs::write(sys.join("sys/class/power_supply/BAT0/power_now"), "0\n").unwrap();

        std::fs::create_dir_all(sys.join("sys/class/platform-profile/platform-profile-0")).unwrap();
        std::fs::write(
            sys.join("sys/class/platform-profile/platform-profile-0/name"),
            "lenovo-wmi-gamezone\n",
        )
        .unwrap();
        std::fs::write(
            sys.join("sys/class/platform-profile/platform-profile-0/choices"),
            "low-power balanced performance custom\n",
        )
        .unwrap();
        std::fs::write(
            sys.join("sys/class/platform-profile/platform-profile-0/profile"),
            "balanced\n",
        )
        .unwrap();

        std::fs::create_dir_all(sys.join("sys/bus/platform/devices/legion")).unwrap();
        std::fs::write(sys.join("sys/bus/platform/devices/legion/isacfitforoc"), "1\n").unwrap();

        std::fs::create_dir_all(sys.join("sys/class/powercap/intel-rapl:0")).unwrap();
        std::fs::write(
            sys.join("sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw"),
            "55000000\n",
        )
        .unwrap();
        std::fs::write(
            sys.join("sys/class/powercap/intel-rapl:0/constraint_0_max_power_uw"),
            "115000000\n",
        )
        .unwrap();
        std::fs::write(
            sys.join("sys/class/powercap/intel-rapl:0/constraint_1_power_limit_uw"),
            "115000000\n",
        )
        .unwrap();

        // TLP-managed knobs: intel_pstate + P-core + EPP + ASPM + NMI + USB + PCI
        std::fs::create_dir_all(sys.join("sys/devices/system/cpu/intel_pstate")).unwrap();
        std::fs::write(sys.join("sys/devices/system/cpu/intel_pstate/no_turbo"), "0\n").unwrap();
        std::fs::write(sys.join("sys/devices/system/cpu/intel_pstate/max_perf_pct"), "100\n").unwrap();
        std::fs::write(sys.join("sys/devices/system/cpu/intel_pstate/hwp_dynamic_boost"), "1\n").unwrap();
        std::fs::create_dir_all(sys.join("sys/devices/cpu_core")).unwrap();
        std::fs::write(sys.join("sys/devices/cpu_core/cpus"), "0\n").unwrap();
        std::fs::create_dir_all(sys.join("sys/devices/system/cpu/cpu0/cpufreq")).unwrap();
        std::fs::write(sys.join("sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq"), "4700000\n").unwrap();
        std::fs::write(sys.join("sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq"), "4700000\n").unwrap();
        std::fs::write(
            sys.join("sys/devices/system/cpu/cpu0/cpufreq/energy_performance_available_preferences"),
            "performance balance_performance balance_power power\n",
        )
        .unwrap();
        std::fs::write(
            sys.join("sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference"),
            "balance_performance\n",
        )
        .unwrap();
        std::fs::create_dir_all(sys.join("sys/module/pcie_aspm/parameters")).unwrap();
        std::fs::write(
            sys.join("sys/module/pcie_aspm/parameters/policy"),
            "[default] powersave powersupersave\n",
        )
        .unwrap();
        std::fs::create_dir_all(sys.join("proc/sys/kernel")).unwrap();
        std::fs::write(sys.join("proc/sys/kernel/nmi_watchdog"), "1\n").unwrap();

        // Intel iGPU (must stay `on` untouched) + NVIDIA dGPU + root port (must stay `auto` always)
        let igpu = sys.join("sys/bus/pci/devices/0000:00:02.0");
        std::fs::create_dir_all(igpu.join("power")).unwrap();
        std::fs::write(igpu.join("vendor"), "0x8086\n").unwrap();
        std::fs::write(igpu.join("class"), "0x030000\n").unwrap();
        std::fs::write(igpu.join("power/control"), "on\n").unwrap();

        let rp = sys.join("sys/devices/pci0000:00/0000:00:01.0");
        let dgpu = rp.join("0000:01:00.0");
        std::fs::create_dir_all(rp.join("power")).unwrap();
        std::fs::create_dir_all(dgpu.join("power")).unwrap();
        std::fs::write(rp.join("vendor"), "0x8086\n").unwrap();
        std::fs::write(rp.join("power/control"), "auto\n").unwrap();
        std::fs::write(dgpu.join("vendor"), "0x10de\n").unwrap();
        std::fs::write(dgpu.join("class"), "0x030000\n").unwrap();
        std::fs::write(dgpu.join("power/control"), "auto\n").unwrap();
        std::fs::write(dgpu.join("power/runtime_status"), "suspended\n").unwrap();
        #[cfg(unix)]
        {
            std::fs::create_dir_all(sys.join("sys/bus/pci/devices")).unwrap();
            std::os::unix::fs::symlink(&rp, sys.join("sys/bus/pci/devices/0000:00:01.0")).unwrap();
            std::os::unix::fs::symlink(&dgpu, sys.join("sys/bus/pci/devices/0000:01:00.0")).unwrap();
        }

        let cfg_store = ConfigStore::new(root.join("config.toml"));
        let init_cfg = AppConfig {
            power_source_debounce_ms: 0,
            ..Default::default()
        };
        cfg_store.save(&init_cfg).unwrap();

        let backend = Arc::new(LinuxBackend::with_root(sys.clone()).unwrap());
        let rt = DaemonRuntime::new_linux_with_paths(
            backend,
            cfg_store,
            sys.clone(),
            root.join("run/gpu-mode"),
            root.join("var/lib/hardware-profile.json"),
            false,
        )
        .await
        .unwrap();

        // 1. Apply RAPL soft limits + PowerMode::Performance via Legion controls while on AC.
        let (r1, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 1,
                    method: "set_power_mode".to_string(),
                    params: serde_json::json!({ "mode": "Performance" }),
                },
            )
            .await;
        assert!(r1.error.is_none());

        let (r2, _) = rt
            .handle_request(
                1,
                IpcRequest {
                    id: 2,
                    method: "set_soft_limits".to_string(),
                    params: serde_json::json!({ "limits": { "cpu_pl1_w": 45, "cpu_pl2_w": 85, "gpu_w": 80 } }),
                },
            )
            .await;
        assert!(r2.error.is_none());

        // 2. Switch to Battery & trigger poll_once(): BatterySaver preset sets 12W RAPL while
        //    built-in TLP sets battery knobs without clobbering iGPU (`on`) or dGPU (`auto`).
        std::fs::write(sys.join("sys/class/power_supply/ADP0/online"), "0\n").unwrap();
        std::fs::write(sys.join("sys/class/power_supply/BAT0/status"), "Discharging\n").unwrap();
        rt.poll_once().await;

        assert_eq!(std::fs::read_to_string(sys.join("sys/devices/system/cpu/intel_pstate/no_turbo")).unwrap().trim(), "1");
        assert_eq!(std::fs::read_to_string(sys.join("sys/devices/system/cpu/intel_pstate/max_perf_pct")).unwrap().trim(), "75");
        assert_eq!(std::fs::read_to_string(sys.join("sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq")).unwrap().trim(), "2200000");
        assert_eq!(std::fs::read_to_string(igpu.join("power/control")).unwrap().trim(), "on");
        assert_eq!(std::fs::read_to_string(dgpu.join("power/control")).unwrap().trim(), "auto");
        assert_eq!(std::fs::read_to_string(rp.join("power/control")).unwrap().trim(), "auto");
        assert_eq!(
            std::fs::read_to_string(sys.join("sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw"))
                .unwrap()
                .trim(),
            "12000000"
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
