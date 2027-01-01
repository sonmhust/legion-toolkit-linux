import { invoke } from "@tauri-apps/api/core";
import type {
  AppConfig,
  AutomationRunOutcome,
  BuildBoostResult,
  Capabilities,
  CloseAction,
  CommandOutcome,
  DeactivateDgpuResult,
  DebugSimAction,
  DeviceState,
  DiagnosticsBundle,
  ExportConfigResult,
  FanCurve,
  GpuAppProfile,
  GpuWorkingMode,
  HardwareProfileResult,
  HelloInfo,
  ImportConfigResult,
  KeyboardBacklight,
  PowerMode,
  PresetId,
  QuickActionRunOutcome,
  RuntimeGpuMode,
  RuntimeGpuModeResult,
  SoftLimits,
  Toggle,
} from "./bindings";

export interface DesktopAppEntry {
  app_id: string;
  name: string;
  exec_preview: string;
  desktop_file: string;
}

export interface SyncOverridesResult {
  written: string[];
  removed: string[];
}

export interface DisplaySettings {
  brightness_percent: number;
  width: number;
  height: number;
  scale_percent: number;
  refresh_hz: number;
}

export interface GuiStatus {
  connected: boolean;
  backend: string | null;
  capabilities: Capabilities | null;
  refresh_hz: number;
  display?: DisplaySettings | null;
}

export type DaemonInvoker = <T>(
  cmd: string,
  args?: Record<string, unknown>
) => Promise<T>;

type CallFn = <T>(method: string, params?: unknown) => Promise<T>;

function buildPowerAndControlApi(daemonCall: CallFn) {
  return {
    guiStatus: () => daemonCall<GuiStatus>("gui_status"),
    hello: () => daemonCall<HelloInfo>("hello", {}),
    getState: () => daemonCall<DeviceState>("get_state", {}),
    setPowerMode: (mode: PowerMode) => daemonCall<CommandOutcome>("set_power_mode", { mode }),
    applyPreset: (presetId: PresetId) =>
      daemonCall<CommandOutcome>("apply_preset", { preset_id: presetId }),
    setToggle: (toggle: Toggle, on: boolean) =>
      daemonCall<CommandOutcome>("set_toggle", { toggle, on }),
    setSoftLimits: (limits: SoftLimits) =>
      daemonCall<CommandOutcome>("set_soft_limits", { limits }),
    clearSoftLimits: () => daemonCall<CommandOutcome>("clear_soft_limits", {}),
    setFanCurve: (curve: FanCurve) => daemonCall<CommandOutcome>("set_fan_curve", { curve }),
    setKeyboardBacklight: (level: KeyboardBacklight) =>
      daemonCall<CommandOutcome>("set_keyboard_backlight", { level }),
    setBuildBoost: (active: boolean, durationSecs: number | null = 900) =>
      daemonCall<BuildBoostResult>("set_build_boost", { active, duration_secs: durationSecs }),
    applyPowerOptimizer: () => daemonCall<CommandOutcome>("apply_power_optimizer", {}),
  };
}

function buildGpuApi(daemonCall: CallFn, invoker: DaemonInvoker) {
  return {
    setGpuMode: (mode: GpuWorkingMode) => daemonCall<CommandOutcome>("set_gpu_mode", { mode }),
    setRuntimeGpuMode: (mode: RuntimeGpuMode) =>
      daemonCall<RuntimeGpuModeResult>("set_runtime_gpu_mode", { mode }),
    listGpuApps: () => daemonCall<GpuAppProfile[]>("list_gpu_apps", {}),
    setGpuApps: (apps: GpuAppProfile[]) => daemonCall<GpuAppProfile[]>("set_gpu_apps", { apps }),
    deactivateDgpu: () => daemonCall<DeactivateDgpuResult>("deactivate_dgpu", {}),
    listInstalledDesktopApps: () => invoker<DesktopAppEntry[]>("list_installed_desktop_apps"),
    syncGpuAppDesktopOverrides: (apps: GpuAppProfile[]) =>
      invoker<SyncOverridesResult>("sync_gpu_app_desktop_overrides", { apps }),
    launchWithGpuWrapper: (appId: string, binary: string, args: string[] = []) =>
      invoker<void>("launch_with_gpu_wrapper", { appId, binary, args }),
  };
}

function buildDisplayApi(daemonCall: CallFn) {
  return {
    setDisplayRefreshHz: (hz: number) =>
      daemonCall<DisplaySettings>("set_display_refresh_hz", { hz }),
    setDisplayBrightness: (percent: number) =>
      daemonCall<DisplaySettings>("set_display_brightness", { percent }),
    setDisplayResolution: (width: number, height: number) =>
      daemonCall<DisplaySettings>("set_display_resolution", { width, height }),
    setDisplayScale: (percent: number) =>
      daemonCall<DisplaySettings>("set_display_scale", { percent }),
  };
}

function buildSystemApi(daemonCall: CallFn, invoker: DaemonInvoker) {
  return {
    getConfig: () => daemonCall<AppConfig>("get_config", {}),
    updateConfig: (config: AppConfig) => daemonCall<AppConfig>("update_config", { config }),
    runAutomationRule: (ruleId: string) =>
      daemonCall<AutomationRunOutcome>("run_automation_rule", { rule_id: ruleId }),
    runQuickAction: (id: string) => daemonCall<QuickActionRunOutcome>("run_quick_action", { id }),
    getHardwareProfile: () => daemonCall<HardwareProfileResult>("get_hardware_profile", {}),
    reprobeHardware: () => daemonCall<HardwareProfileResult>("reprobe_hardware", {}),
    getDiagnostics: () => daemonCall<DiagnosticsBundle>("get_diagnostics", {}),
    exportConfig: () => daemonCall<ExportConfigResult>("export_config", {}),
    importConfig: (content: string) => daemonCall<ImportConfigResult>("import_config", { content }),
    debugSimulate: (action: DebugSimAction) =>
      daemonCall<{ ok: boolean }>("debug_simulate", { action }),
    debugSimulateRaw: (params: Record<string, unknown>) =>
      daemonCall<unknown>("debug_simulate", params),
    confirmCloseAction: (action: CloseAction, remember: boolean) =>
      invoker<void>("confirm_close_action", { action, remember }),
    getAutostartEnabled: () => invoker<boolean>("get_autostart_enabled"),
    setAutostartEnabled: (enabled: boolean, startMinimized: boolean) =>
      invoker<boolean>("set_autostart_enabled", { enabled, startMinimized }),
  };
}

export function createApi(invoker: DaemonInvoker) {
  const daemonCall: CallFn = <T>(method: string, params?: unknown) =>
    invoker<T>("daemon_call", { method, params: params ?? null });

  return {
    ...buildPowerAndControlApi(daemonCall),
    ...buildGpuApi(daemonCall, invoker),
    ...buildDisplayApi(daemonCall),
    ...buildSystemApi(daemonCall, invoker),
  };
}

export const api = createApi(invoke);
