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

export function createApi(invoker: DaemonInvoker) {
  function daemonCall<T>(method: string, params?: unknown): Promise<T> {
    return invoker<T>("daemon_call", {
      method,
      params: params ?? null,
    });
  }

  return {
    guiStatus(): Promise<GuiStatus> {
      return daemonCall<GuiStatus>("gui_status");
    },

    hello(): Promise<HelloInfo> {
      return daemonCall<HelloInfo>("hello", {});
    },

    getState(): Promise<DeviceState> {
      return daemonCall<DeviceState>("get_state", {});
    },

    setPowerMode(mode: PowerMode): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("set_power_mode", { mode });
    },

    applyPreset(presetId: PresetId): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("apply_preset", { preset_id: presetId });
    },

    setToggle(toggle: Toggle, on: boolean): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("set_toggle", { toggle, on });
    },

    setSoftLimits(limits: SoftLimits): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("set_soft_limits", { limits });
    },

    clearSoftLimits(): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("clear_soft_limits", {});
    },

    setFanCurve(curve: FanCurve): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("set_fan_curve", { curve });
    },

    setKeyboardBacklight(level: KeyboardBacklight): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("set_keyboard_backlight", { level });
    },

    getConfig(): Promise<AppConfig> {
      return daemonCall<AppConfig>("get_config", {});
    },

    updateConfig(config: AppConfig): Promise<AppConfig> {
      return daemonCall<AppConfig>("update_config", { config });
    },

    runAutomationRule(ruleId: string): Promise<AutomationRunOutcome> {
      return daemonCall<AutomationRunOutcome>("run_automation_rule", { rule_id: ruleId });
    },

    runQuickAction(id: string): Promise<QuickActionRunOutcome> {
      return daemonCall<QuickActionRunOutcome>("run_quick_action", { id });
    },

    setGpuMode(mode: GpuWorkingMode): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("set_gpu_mode", { mode });
    },

    setRuntimeGpuMode(mode: RuntimeGpuMode): Promise<RuntimeGpuModeResult> {
      return daemonCall<RuntimeGpuModeResult>("set_runtime_gpu_mode", { mode });
    },

    listGpuApps(): Promise<GpuAppProfile[]> {
      return daemonCall<GpuAppProfile[]>("list_gpu_apps", {});
    },

    setGpuApps(apps: GpuAppProfile[]): Promise<GpuAppProfile[]> {
      return daemonCall<GpuAppProfile[]>("set_gpu_apps", { apps });
    },

    setBuildBoost(active: boolean, durationSecs: number | null = 900): Promise<BuildBoostResult> {
      return daemonCall<BuildBoostResult>("set_build_boost", {
        active,
        duration_secs: durationSecs,
      });
    },

    getHardwareProfile(): Promise<HardwareProfileResult> {
      return daemonCall<HardwareProfileResult>("get_hardware_profile", {});
    },

    reprobeHardware(): Promise<HardwareProfileResult> {
      return daemonCall<HardwareProfileResult>("reprobe_hardware", {});
    },

    applyPowerOptimizer(): Promise<CommandOutcome> {
      return daemonCall<CommandOutcome>("apply_power_optimizer", {});
    },

    listInstalledDesktopApps(): Promise<DesktopAppEntry[]> {
      return invoker<DesktopAppEntry[]>("list_installed_desktop_apps");
    },

    syncGpuAppDesktopOverrides(apps: GpuAppProfile[]): Promise<SyncOverridesResult> {
      return invoker<SyncOverridesResult>("sync_gpu_app_desktop_overrides", { apps });
    },

    launchWithGpuWrapper(appId: string, binary: string, args: string[] = []): Promise<void> {
      return invoker<void>("launch_with_gpu_wrapper", {
        appId,
        binary,
        args,
      });
    },

    deactivateDgpu(): Promise<DeactivateDgpuResult> {
      return daemonCall<DeactivateDgpuResult>("deactivate_dgpu", {});
    },

    getDiagnostics(): Promise<DiagnosticsBundle> {
      return daemonCall<DiagnosticsBundle>("get_diagnostics", {});
    },

    exportConfig(): Promise<ExportConfigResult> {
      return daemonCall<ExportConfigResult>("export_config", {});
    },

    importConfig(content: string): Promise<ImportConfigResult> {
      return daemonCall<ImportConfigResult>("import_config", { content });
    },

    setDisplayRefreshHz(hz: number): Promise<DisplaySettings> {
      return daemonCall<DisplaySettings>("set_display_refresh_hz", { hz });
    },

    setDisplayBrightness(percent: number): Promise<DisplaySettings> {
      return daemonCall<DisplaySettings>("set_display_brightness", { percent });
    },

    setDisplayResolution(width: number, height: number): Promise<DisplaySettings> {
      return daemonCall<DisplaySettings>("set_display_resolution", { width, height });
    },

    setDisplayScale(percent: number): Promise<DisplaySettings> {
      return daemonCall<DisplaySettings>("set_display_scale", { percent });
    },

    debugSimulate(action: DebugSimAction): Promise<{ ok: boolean }> {
      return daemonCall<{ ok: boolean }>("debug_simulate", { action });
    },

    debugSimulateRaw(params: Record<string, unknown>): Promise<unknown> {
      return daemonCall<unknown>("debug_simulate", params);
    },

    confirmCloseAction(action: CloseAction, remember: boolean): Promise<void> {
      return invoker<void>("confirm_close_action", { action, remember });
    },

    getAutostartEnabled(): Promise<boolean> {
      return invoker<boolean>("get_autostart_enabled");
    },

    setAutostartEnabled(enabled: boolean, startMinimized: boolean): Promise<boolean> {
      return invoker<boolean>("set_autostart_enabled", {
        enabled,
        startMinimized,
      });
    },
  };
}

export const api = createApi(invoke);
