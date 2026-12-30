import { invoke } from "@tauri-apps/api/core";
import type {
  AppConfig,
  AutomationRunOutcome,
  Capabilities,
  CommandOutcome,
  DeactivateDgpuResult,
  DebugSimAction,
  DeviceState,
  DiagnosticsBundle,
  ExportConfigResult,
  FanCurve,
  GpuWorkingMode,
  HelloInfo,
  ImportConfigResult,
  KeyboardBacklight,
  PowerMode,
  PresetId,
  QuickActionRunOutcome,
  SoftLimits,
  Toggle,
} from "./bindings";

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
  };
}

export const api = createApi(invoke);
