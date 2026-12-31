import { api } from "../api.ts";
import type {
  AppConfig,
  AutomationAction,
  AutomationRule,
  AutomationTrigger,
  Capabilities,
  GpuWorkingMode,
  KeyboardBacklight,
  NotificationConfig,
  PowerMode,
  PresetId,
  QuickAction,
  RuntimeGpuMode,
  Toggle,
} from "../bindings";
import { applyFeatureAvailability, el, mountStaticHtml, noteCallout, svgEl, type DomAttrs } from "../dom.ts";
import {
  ALL_TOGGLES,
  applyCommandOutcome,
  canonicalJson,
  humanAutomationActionKind,
  isToggleSupported,
  triggerKindOf,
  type AutomationActionKind,
  type AutomationTriggerKind,
} from "../humanize.ts";
import { getLanguage, t } from "../i18n/index.ts";
import { store, type StoreState } from "../store.ts";
import { showToast } from "../toast.ts";

export function automationComparableSlice(cfg: AppConfig) {
  return {
    allow_performance_on_battery: cfg.allow_performance_on_battery,
    allow_custom_on_low_wattage: cfg.allow_custom_on_low_wattage,
    auto_switch_preset: cfg.auto_switch_preset,
    auto_switch_refresh_rate: cfg.auto_switch_refresh_rate,
    power_source_debounce_ms: cfg.power_source_debounce_ms,
    telemetry_active_interval_ms: cfg.telemetry_active_interval_ms,
    telemetry_idle_interval_ms: cfg.telemetry_idle_interval_ms,
    thermal_guard: cfg.thermal_guard,
    automation: cfg.automation,
    quick_actions: cfg.quick_actions,
    notifications: cfg.notifications,
  };
}

function findActionIndex(actions: AutomationAction[], key: string): number {
  return actions.findIndex((a) => typeof a === "object" && a !== null && key in a);
}

function buildDisplayOrderHint(actions: AutomationAction[]): HTMLDivElement | null {
  const resIdx = findActionIndex(actions, "DisplayResolution");
  const hzIdx = findActionIndex(actions, "DisplayRefreshRate");
  const scaleIdx = findActionIndex(actions, "DisplayScale");
  if (resIdx === -1 && hzIdx === -1 && scaleIdx === -1) {
    return null;
  }

  const outOfOrder: string[] = [];
  if (resIdx !== -1 && hzIdx !== -1 && hzIdx < resIdx) {
    outOfOrder.push(t("hardware.refreshRate"));
  }
  if (resIdx !== -1 && scaleIdx !== -1 && scaleIdx < resIdx) {
    outOfOrder.push(t("hardware.scale"));
  }

  if (outOfOrder.length > 0) {
    return el(
      "div",
      { class: "note-callout note-callout--warn display-order-hint", role: "alert" },
      t("automation.orderHintWarn", { items: outOfOrder.join(" / ") })
    );
  }

  return el(
    "div",
    { class: "note-callout display-order-hint" },
    t("automation.orderHintOk")
  );
}

const COMMON_RESOLUTIONS: Array<{ width: number; height: number; label: string }> = [
  { width: 2560, height: 1600, label: "2560 x 1600" },
  { width: 1920, height: 1200, label: "1920 x 1200" },
  { width: 1920, height: 1080, label: "1920 x 1080" },
  { width: 1680, height: 1050, label: "1680 x 1050" },
];

const COMMON_SCALES = [50, 75, 100, 125, 150, 175, 200, 225, 250, 275, 300];
const COMMON_REFRESH_RATES = [60, 120, 165];

const ALL_TRIGGER_KINDS: AutomationTriggerKind[] = [
  "AcConnected",
  "AcFullConnected",
  "AcLowWattageConnected",
  "BatteryDisconnected",
  "OnResume",
  "BatteryPercentBelow",
  "BatteryPercentAbove",
  "ExternalDisplayConnected",
  "ExternalDisplayDisconnected",
  "ProcessStarted",
  "ProcessStopped",
];

const ALL_ACTION_KIND_IDS: AutomationActionKind[] = [
  "PowerMode",
  "ApplyPreset",
  "SetToggle",
  "DisplayBrightness",
  "DisplayResolution",
  "DisplayScale",
  "DisplayRefreshRate",
  "SetRuntimeGpuMode",
  "ApplyPowerOptimizer",
  "GpuMode",
  "KeyboardLight",
  "Delay",
  "DeactivateGpu",
  "Notify",
  "RunCommand",
  "TurnOffDisplay",
  "AudioMute",
];

function locTriggerLabel(trigger: AutomationTrigger): string {
  if (typeof trigger === "string") {
    return t(`automation.triggers.${trigger}`);
  }
  if ("BatteryPercentBelow" in trigger) {
    return t("automation.triggers.BatteryPercentBelowFmt", {
      n: trigger.BatteryPercentBelow.threshold,
    });
  }
  if ("BatteryPercentAbove" in trigger) {
    return t("automation.triggers.BatteryPercentAboveFmt", {
      n: trigger.BatteryPercentAbove.threshold,
    });
  }
  if ("ProcessStarted" in trigger) {
    const name = trigger.ProcessStarted.process_name.trim();
    return name
      ? t("automation.triggers.ProcessStartedFmt", { name })
      : t("automation.triggers.ProcessStarted");
  }
  const name = trigger.ProcessStopped.process_name.trim();
  return name
    ? t("automation.triggers.ProcessStoppedFmt", { name })
    : t("automation.triggers.ProcessStopped");
}

function locKbdLevel(level: KeyboardBacklight): string {
  return level === "Off"
    ? t("hardware.kbdOff")
    : level === "Low"
      ? t("hardware.kbdLow")
      : t("hardware.kbdHigh");
}

function locWarningMsg(rawMessage: string): string {
  const lower = rawMessage.toLowerCase();
  if (lower.includes("custom") && lower.includes("battery")) {
    return t("warnings.BlockedOnBattery.body");
  }
  if (lower.includes("performance") && lower.includes("battery")) {
    return t("warnings.BlockedPerformanceOnBattery.body");
  }
  if (lower.includes("170w") || lower.includes("low-wattage") || lower.includes("low wattage")) {
    return t("warnings.Exceeds170WBudget.body");
  }
  return rawMessage.trim() || t("errors.generic");
}

const HARDWARE_CARD_TOGGLES: Toggle[] = [
  "OverDrive",
  "WinKeyLock",
  "TouchpadLock",
  "CameraPower",
  "LidLogoLight",
  "FnLock",
  "UsbAlwaysOn",
];

function defaultNotifications(): NotificationConfig {
  return {
    enabled: true,
    on_power_mode: true,
    on_charger: true,
    on_thermal_guard: true,
    on_automation: true,
  };
}

function cloneTrigger(trigger: AutomationTrigger): AutomationTrigger {
  if (typeof trigger === "string") return trigger;
  if ("BatteryPercentBelow" in trigger) {
    return { BatteryPercentBelow: { ...trigger.BatteryPercentBelow } };
  }
  if ("BatteryPercentAbove" in trigger) {
    return { BatteryPercentAbove: { ...trigger.BatteryPercentAbove } };
  }
  if ("ProcessStarted" in trigger) {
    return { ProcessStarted: { ...trigger.ProcessStarted } };
  }
  return { ProcessStopped: { ...trigger.ProcessStopped } };
}

function cloneAction(action: AutomationAction): AutomationAction {
  if (
    action === "DeactivateGpu" ||
    action === "TurnOffDisplay" ||
    action === "ApplyPowerOptimizer"
  ) {
    return action;
  }
  if ("PowerMode" in action) return { PowerMode: { ...action.PowerMode } };
  if ("ApplyPreset" in action) return { ApplyPreset: { ...action.ApplyPreset } };
  if ("SetToggle" in action) return { SetToggle: { ...action.SetToggle } };
  if ("DisplayBrightness" in action) return { DisplayBrightness: { ...action.DisplayBrightness } };
  if ("DisplayResolution" in action) return { DisplayResolution: { ...action.DisplayResolution } };
  if ("DisplayScale" in action) return { DisplayScale: { ...action.DisplayScale } };
  if ("DisplayRefreshRate" in action) return { DisplayRefreshRate: { ...action.DisplayRefreshRate } };
  if ("GpuMode" in action) return { GpuMode: { ...action.GpuMode } };
  if ("SetRuntimeGpuMode" in action) return { SetRuntimeGpuMode: { ...action.SetRuntimeGpuMode } };
  if ("KeyboardLight" in action) return { KeyboardLight: { ...action.KeyboardLight } };
  if ("Delay" in action) return { Delay: { ...action.Delay } };
  if ("Notify" in action) return { Notify: { ...action.Notify } };
  if ("RunCommand" in action) {
    return { RunCommand: { command: action.RunCommand.command, args: [...action.RunCommand.args] } };
  }
  return { AudioMute: { ...action.AudioMute } };
}

/**
 * Returns the sequenced delay-padded AC and Battery rules matching
 * `crates/legion-core/src/config.rs` defaults (300ms / 400ms / 800ms / 300ms).
 */
export function buildRecommendedAutomationRules(): AutomationRule[] {
  return [
    {
      id: "ac_connected",
      trigger: "AcConnected",
      enabled: true,
      run_on_startup: true,
      actions: [
        { PowerMode: { mode: "Balanced" } },
        { Delay: { ms: 300 } },
        "ApplyPowerOptimizer",
        { Delay: { ms: 300 } },
        { DisplayResolution: { width: 2560, height: 1600 } },
        { Delay: { ms: 800 } },
        { DisplayRefreshRate: { hz: 165 } },
        { Delay: { ms: 300 } },
        { DisplayScale: { percent: 100 } },
        { DisplayBrightness: { percent: 80 } },
        { SetRuntimeGpuMode: { mode: "Hybrid" } },
      ],
    },
    {
      id: "battery_disconnected",
      trigger: "BatteryDisconnected",
      enabled: true,
      run_on_startup: true,
      actions: [
        { SetRuntimeGpuMode: { mode: "IntegratedOnly" } },
        { Delay: { ms: 400 } },
        { ApplyPreset: { preset_id: "BatterySaver" } },
        { Delay: { ms: 300 } },
        "ApplyPowerOptimizer",
        { Delay: { ms: 300 } },
        { DisplayResolution: { width: 1680, height: 1050 } },
        { Delay: { ms: 800 } },
        { DisplayRefreshRate: { hz: 60 } },
        { Delay: { ms: 300 } },
        { DisplayScale: { percent: 100 } },
        { DisplayBrightness: { percent: 50 } },
        { KeyboardLight: { level: "Off" } },
        { SetToggle: { toggle: "UsbAlwaysOn", enabled: false } },
        { SetToggle: { toggle: "LidLogoLight", enabled: false } },
      ],
    },
  ];
}

function toggleFeatureKey(toggle: Toggle): string {
  switch (toggle) {
    case "Conservation":
      return "conservation";
    case "RapidCharge":
      return "rapid_charge";
    case "OverDrive":
      return "overdrive";
    case "FanFullSpeed":
      return "fan_full_speed";
    case "WinKeyLock":
      return "win_key_lock";
    case "TouchpadLock":
      return "touchpad_lock";
    case "CameraPower":
      return "camera_power";
    case "LidLogoLight":
      return "lid_logo_light";
    case "FnLock":
      return "fn_lock";
    case "UsbAlwaysOn":
      return "usb_always_on";
    case "MiniFanCurve":
      return "mini_fan_curve";
  }
}

function cloneRule(rule: AutomationRule): AutomationRule {
  return {
    ...rule,
    trigger: cloneTrigger(rule.trigger),
    actions: rule.actions.map(cloneAction),
  };
}

function cloneQuickAction(qa: QuickAction): QuickAction {
  return {
    ...qa,
    actions: qa.actions.map(cloneAction),
  };
}

function cloneConfig(cfg: AppConfig): AppConfig {
  return {
    ...cfg,
    presets: cfg.presets.map((p) => ({
      ...p,
      soft_limits: p.soft_limits ? { ...p.soft_limits } : null,
    })),
    thermal_guard: { ...cfg.thermal_guard },
    saved_fan_curve: cfg.saved_fan_curve
      ? { points: cfg.saved_fan_curve.points.map((pt) => ({ ...pt })) }
      : null,
    automation: {
      enabled: cfg.automation?.enabled ?? false,
      rules: (cfg.automation?.rules ?? []).map(cloneRule),
    },
    quick_actions: (cfg.quick_actions ?? []).map(cloneQuickAction),
    notifications: {
      ...defaultNotifications(),
      ...(cfg.notifications ?? {}),
    },
  };
}

export function defaultTriggerForKind(kind: AutomationTriggerKind): AutomationTrigger {
  switch (kind) {
    case "BatteryPercentBelow":
      return { BatteryPercentBelow: { threshold: 25 } };
    case "BatteryPercentAbove":
      return { BatteryPercentAbove: { threshold: 80 } };
    case "ProcessStarted":
      return { ProcessStarted: { process_name: "steam" } };
    case "ProcessStopped":
      return { ProcessStopped: { process_name: "steam" } };
    default:
      return kind;
  }
}

function firstSupportedToggle(caps: Capabilities | null): Toggle {
  for (const t of ALL_TOGGLES) {
    if (isToggleSupported(t, caps)) return t;
  }
  return "Conservation";
}

const DEFAULT_ACTION_FACTORIES: Record<
  AutomationActionKind,
  (caps: Capabilities | null, onAc: boolean) => AutomationAction
> = {
  PowerMode: (_caps, onAc) => ({ PowerMode: { mode: onAc ? "Balanced" : "Quiet" } }),
  ApplyPreset: (_caps, onAc) => ({
    ApplyPreset: { preset_id: onAc ? "Full300W" : "BatterySaver" },
  }),
  SetToggle: (caps) => ({ SetToggle: { toggle: firstSupportedToggle(caps), enabled: true } }),
  DisplayBrightness: (_caps, onAc) => ({ DisplayBrightness: { percent: onAc ? 80 : 50 } }),
  DisplayResolution: () => ({ DisplayResolution: { width: 2560, height: 1600 } }),
  DisplayScale: (_caps, onAc) => ({ DisplayScale: { percent: onAc ? 150 : 125 } }),
  DisplayRefreshRate: (_caps, onAc) => ({ DisplayRefreshRate: { hz: onAc ? 165 : 60 } }),
  GpuMode: (_caps, onAc) => ({ GpuMode: { mode: onAc ? "Hybrid" : "HybridIgpuOnly" } }),
  SetRuntimeGpuMode: (_caps, onAc) => ({
    SetRuntimeGpuMode: { mode: onAc ? "Hybrid" : "IntegratedOnly" },
  }),
  ApplyPowerOptimizer: () => "ApplyPowerOptimizer",
  KeyboardLight: (_caps, onAc) => ({ KeyboardLight: { level: onAc ? "Low" : "Off" } }),
  Delay: () => ({ Delay: { ms: 500 } }),
  DeactivateGpu: () => "DeactivateGpu",
  Notify: () => ({ Notify: { title: "LegionLinuxToolkit", body: "Automation step completed" } }),
  RunCommand: () => ({
    RunCommand: { command: "/usr/bin/notify-send", args: ["LegionLinuxToolkit"] },
  }),
  TurnOffDisplay: () => "TurnOffDisplay",
  AudioMute: () => ({ AudioMute: { muted: true } }),
};

export function defaultActionForKind(
  kind: AutomationActionKind,
  caps: Capabilities | null,
  onAc = true
): AutomationAction {
  const factory = DEFAULT_ACTION_FACTORIES[kind] ?? DEFAULT_ACTION_FACTORIES.AudioMute;
  return factory(caps, onAc);
}

function isAcTrigger(trigger: AutomationTrigger): boolean {
  return (
    trigger === "AcConnected" ||
    trigger === "AcFullConnected" ||
    trigger === "AcLowWattageConnected"
  );
}

function createTriggerIconSvg(trigger: AutomationTrigger): SVGSVGElement {
  const kind = triggerKindOf(trigger);
  const svgAttrs: DomAttrs = {
    width: 18,
    height: 18,
    viewBox: "0 0 24 24",
    fill: "none",
    "aria-hidden": "true",
  };
  if (kind === "AcConnected" || kind === "AcFullConnected" || kind === "AcLowWattageConnected") {
    return svgEl(
      "svg",
      svgAttrs,
      svgEl("path", {
        d: "M9 3v4M15 3v4M7 7h10v4a5 5 0 0 1-5 5 5 5 0 0 1-5-5V7ZM12 16v5",
        stroke: "currentColor",
        "stroke-width": "1.8",
        "stroke-linecap": "round",
        "stroke-linejoin": "round",
      })
    );
  }
  if (kind === "OnResume") {
    return svgEl(
      "svg",
      svgAttrs,
      svgEl("path", {
        d: "M12 3v3M12 18v3M4.2 7.5l2.6 1.5M17.2 15l2.6 1.5M3 12h3M18 12h3",
        stroke: "currentColor",
        "stroke-width": "1.8",
        "stroke-linecap": "round",
      }),
      svgEl("circle", {
        cx: 12,
        cy: 12,
        r: 3.5,
        stroke: "currentColor",
        "stroke-width": "1.8",
      })
    );
  }
  if (kind === "ExternalDisplayConnected" || kind === "ExternalDisplayDisconnected") {
    return svgEl(
      "svg",
      svgAttrs,
      svgEl("rect", {
        x: 3,
        y: 4.5,
        width: 18,
        height: 12,
        rx: 2,
        stroke: "currentColor",
        "stroke-width": "1.8",
      }),
      svgEl("path", {
        d: "M8.5 20h7M12 16.5V20",
        stroke: "currentColor",
        "stroke-width": "1.8",
        "stroke-linecap": "round",
      })
    );
  }
  if (kind === "ProcessStarted" || kind === "ProcessStopped") {
    return svgEl(
      "svg",
      svgAttrs,
      svgEl("rect", {
        x: 3.5,
        y: 4.5,
        width: 17,
        height: 15,
        rx: 2.5,
        stroke: "currentColor",
        "stroke-width": "1.8",
      }),
      svgEl("path", {
        d: "M8 10l3 2.5L8 15M13 15h3.5",
        stroke: "currentColor",
        "stroke-width": "1.8",
        "stroke-linecap": "round",
        "stroke-linejoin": "round",
      })
    );
  }
  return svgEl(
    "svg",
    svgAttrs,
    svgEl("rect", {
      x: 3,
      y: 7,
      width: 16,
      height: 10,
      rx: 2,
      stroke: "currentColor",
      "stroke-width": "1.8",
    }),
    svgEl("path", {
      d: "M21 10v4M7 10.5v3M11 10.5v3",
      stroke: "currentColor",
      "stroke-width": "1.8",
      "stroke-linecap": "round",
    })
  );
}

function createChevronSvg(): SVGSVGElement {
  return svgEl(
    "svg",
    {
      class: "automation-rule-card__chevron",
      viewBox: "0 0 20 20",
      fill: "none",
      "aria-hidden": "true",
    },
    svgEl("path", {
      d: "M5.5 7.5L10 12l4.5-4.5",
      stroke: "currentColor",
      "stroke-width": "1.7",
      "stroke-linecap": "round",
      "stroke-linejoin": "round",
    })
  );
}

export function toggleStateFromDevice(state: StoreState, toggle: Toggle): boolean {
  const t = state.deviceState?.toggles;
  if (!t) return false;
  switch (toggle) {
    case "Conservation":
      return t.conservation;
    case "RapidCharge":
      return t.rapid_charge;
    case "FnLock":
      return t.fn_lock;
    case "UsbAlwaysOn":
      return t.usb_always_on;
    case "MiniFanCurve":
      return t.mini_fan_curve;
    case "OverDrive":
      return t.overdrive;
    case "FanFullSpeed":
      return t.fan_full_speed;
    case "WinKeyLock":
      return t.win_key_lock;
    case "TouchpadLock":
      return t.touchpad_lock;
    case "CameraPower":
      return t.camera_power;
    case "LidLogoLight":
      return t.lid_logo_light;
    default:
      return false;
  }
}

const AUTOMATION_LAYOUT_HTML = `
      <section class="bento-card" aria-labelledby="auto-master-title">
        <div class="card__header">
          <div class="card__heading">
            <h2 class="card__title" id="auto-master-title" data-i18n="automation.title">Tự động hóa nguồn &amp; màn hình</h2>
            <p class="card__subtitle" data-i18n="automation.subtitle">Tự đổi cấu hình khi cắm/rút sạc, mở máy từ giấc ngủ hoặc cắm màn hình ngoài.</p>
          </div>
          <div class="row-actions">
            <span class="badge badge--warm hidden" data-el="auto-dirty" data-i18n="automation.unsaved">Chưa lưu</span>
            <label class="pill-switch" for="cfg-automation-enabled">
              <input
                type="checkbox"
                class="pill-switch__input"
                id="cfg-automation-enabled"
                data-el="automation-master-switch"
              />
              <span class="pill-switch__track" aria-hidden="true"></span>
              <span class="pill-switch__label" data-i18n="automation.enableAll">Bật tự động hóa</span>
            </label>
          </div>
        </div>

        <div class="card__body">
          <div class="row-actions">
            <button type="button" class="btn btn-charcoal" data-action="save-config" data-i18n="automation.save">Lưu cài đặt</button>
            <button type="button" class="btn btn-pill" data-action="add-rule" data-i18n="automation.addRule">Thêm quy tắc</button>
            <button type="button" class="btn btn-pill" data-action="restore-recommended" data-i18n="automation.restoreRecommended">Khôi phục mặc định</button>
            <button type="button" class="btn btn-pill" data-action="reload-config" data-i18n="automation.reset">Hoàn tác</button>
          </div>
        </div>
      </section>

      <div class="setting-list" data-el="automation-rules-wrap">
        <div class="note-callout" data-i18n="automation.waitingRules">Đang tải quy tắc tự động hóa...</div>
      </div>

      <section class="bento-card" aria-labelledby="auto-qa-title">
        <div class="card__header">
          <div class="card__heading">
            <h2 class="card__title" id="auto-qa-title" data-i18n="automation.quickActionsTitle">Thao tác nhanh 1 chạm</h2>
            <p class="card__subtitle" data-i18n="automation.quickActionsSub">Gom nhiều bước thành một nút bấm dùng ngay trong app hoặc khay hệ thống.</p>
          </div>
          <button type="button" class="btn btn-sm btn-charcoal" data-action="add-quick-action" data-i18n="automation.addQuickAction">Thêm thao tác</button>
        </div>
        <div class="card__body">
          <div class="setting-list" data-el="quick-actions-wrap">
            <div class="note-callout" data-i18n="automation.waitingQuickActions">Đang tải thao tác nhanh...</div>
          </div>
        </div>
      </section>

      <div class="bento-2col">
        <section class="bento-card" aria-labelledby="auto-kbd-title">
          <div class="card__header">
            <div class="card__heading">
              <h2 class="card__title" id="auto-kbd-title" data-i18n="automation.kbdTitle">Đèn nền bàn phím</h2>
              <p class="card__subtitle" data-i18n="automation.kbdSub">Chỉnh nhanh độ sáng bàn phím tích hợp.</p>
            </div>
            <span class="badge badge--neutral" data-el="kbd-badge">--</span>
          </div>
          <div class="card__body">
            <div class="segmented-track" data-el="kbd-buttons" role="group" aria-label="Đèn nền bàn phím">
              <button type="button" class="btn btn-option" data-kbd="Off" aria-pressed="false" data-i18n="hardware.kbdOff">Tắt</button>
              <button type="button" class="btn btn-option" data-kbd="Low" aria-pressed="false" data-i18n="hardware.kbdLow">Vừa</button>
              <button type="button" class="btn btn-option" data-kbd="High" aria-pressed="false" data-i18n="hardware.kbdHigh">Sáng</button>
            </div>
            <p class="card__subtitle" data-el="kbd-status" role="status" aria-live="polite" data-i18n="automation.kbdWaiting">
              Đang đọc trạng thái đèn bàn phím...
            </p>
          </div>
        </section>

        <section class="bento-card" aria-labelledby="auto-everyday-title">
          <div class="card__header">
            <div class="card__heading">
              <h2 class="card__title" id="auto-everyday-title" data-i18n="automation.hwCardTitle">Phần cứng &amp; Bảo vệ</h2>
              <p class="card__subtitle" data-i18n="automation.hwCardSub">Công tắc nhanh, chống quá nhiệt và thông báo trên màn hình.</p>
            </div>
          </div>
          <div class="card__body">
            <div class="setting-list" data-el="everyday-form">
              <div class="note-callout" data-i18n="automation.waitingSettings">Đang tải cài đặt...</div>
            </div>
          </div>
        </section>
      </div>

      <details class="advanced-drawer" data-el="auto-advanced-drawer">
        <summary class="advanced-drawer__summary" data-i18n="automation.advancedSummary">Cài đặt nâng cao</summary>
        <div class="advanced-drawer__content" data-el="advanced-form">
          <div class="note-callout" data-i18n="automation.waitingSettings">Đang tải cài đặt...</div>
        </div>
      </details>
`;

type ActionValueMutator = (
  el: HTMLSelectElement | HTMLInputElement,
  cur: AutomationAction,
  caps: Capabilities | null
) => { next: AutomationAction; rerender?: boolean };

const ACTION_VALUE_MUTATORS: Record<string, ActionValueMutator> = {
  PowerMode: (inp) => ({ next: { PowerMode: { mode: inp.value as PowerMode } }, rerender: true }),
  ApplyPreset: (inp) => ({ next: { ApplyPreset: { preset_id: inp.value as PresetId } } }),
  SetToggleName: (inp, cur) => ({
    next: {
      SetToggle: {
        toggle: inp.value as Toggle,
        enabled: typeof cur === "object" && "SetToggle" in cur ? cur.SetToggle.enabled : true,
      },
    },
  }),
  SetToggleEnabled: (inp, cur, caps) => ({
    next: {
      SetToggle: {
        toggle:
          typeof cur === "object" && "SetToggle" in cur
            ? cur.SetToggle.toggle
            : firstSupportedToggle(caps),
        enabled: inp.value === "true",
      },
    },
  }),
  DisplayBrightness: (inp) => {
    const val = Math.max(0, Math.min(100, Math.round(Number(inp.value) || 0)));
    inp.value = String(val);
    return { next: { DisplayBrightness: { percent: val } } };
  },
  DisplayResolution: (inp) => {
    const [wStr, hStr] = inp.value.split("x");
    return {
      next: {
        DisplayResolution: {
          width: Math.max(1, Number(wStr) || 2560),
          height: Math.max(1, Number(hStr) || 1600),
        },
      },
    };
  },
  DisplayScale: (inp) => ({
    next: { DisplayScale: { percent: Math.max(50, Math.min(300, Math.round(Number(inp.value) || 150))) } },
  }),
  DisplayRefreshRate: (inp) => ({
    next: { DisplayRefreshRate: { hz: Math.max(1, Math.min(500, Math.round(Number(inp.value) || 165))) } },
  }),
  GpuMode: (inp) => ({ next: { GpuMode: { mode: inp.value as GpuWorkingMode } } }),
  SetRuntimeGpuMode: (inp) => ({
    next: { SetRuntimeGpuMode: { mode: inp.value as RuntimeGpuMode } },
  }),
  KeyboardLight: (inp) => ({ next: { KeyboardLight: { level: inp.value as KeyboardBacklight } } }),
  Delay: (inp) => {
    const ms = Math.max(0, Math.min(30000, Math.round(Number(inp.value) || 0)));
    inp.value = String(ms);
    return { next: { Delay: { ms } } };
  },
  NotifyTitle: (inp, cur) => ({
    next: {
      Notify: {
        title: inp.value.trim() || "LegionLinuxToolkit",
        body: typeof cur === "object" && "Notify" in cur ? cur.Notify.body : "",
      },
    },
  }),
  NotifyBody: (inp, cur) => ({
    next: {
      Notify: {
        title: typeof cur === "object" && "Notify" in cur ? cur.Notify.title : "LegionLinuxToolkit",
        body: inp.value,
      },
    },
  }),
  RunCommandCmd: (inp, cur) => ({
    next: {
      RunCommand: {
        command: inp.value.trim(),
        args: typeof cur === "object" && "RunCommand" in cur ? cur.RunCommand.args : [],
      },
    },
  }),
  RunCommandArgs: (inp, cur) => ({
    next: {
      RunCommand: {
        command: typeof cur === "object" && "RunCommand" in cur ? cur.RunCommand.command : "",
        args: inp.value
          .trim()
          .split(/\s+/)
          .filter((s) => s.length > 0),
      },
    },
  }),
  AudioMute: (inp) => ({ next: { AudioMute: { muted: inp.value === "true" } } }),
};

function buildSelectControl(
  baseAttrs: DomAttrs,
  valKind: string,
  ariaLabel: string,
  options: Array<{ value: string | number; label: string; selected: boolean }>
): HTMLSelectElement {
  return el(
    "select",
    { ...baseAttrs, "data-action-val": valKind, "aria-label": ariaLabel },
    ...options.map((opt) =>
      el("option", { value: opt.value, selected: opt.selected }, opt.label)
    )
  );
}

type ActionControlBuilder = (
  base: DomAttrs,
  stepNum: number,
  action: AutomationAction,
  caps: Capabilities | null
) => HTMLElement[];

const ACTION_CONTROL_BUILDERS: Record<AutomationActionKind, ActionControlBuilder> = {
  DeactivateGpu: () => [
    el("span", { class: "badge badge--neutral" }, t("automation.deactivateGpuNote")),
  ],
  TurnOffDisplay: () => [
    el("span", { class: "badge badge--neutral" }, t("automation.turnOffDisplayNote")),
  ],
  PowerMode: (base, stepNum, action) => {
    const mode = typeof action === "object" && "PowerMode" in action ? action.PowerMode.mode : "Balanced";
    const modes: PowerMode[] = ["Quiet", "Balanced", "Performance", "Custom"];
    return [
      buildSelectControl(
        base,
        "PowerMode",
        `Step ${stepNum} Power Mode`,
        modes.map((m) => ({ value: m, label: t(`powerModes.${m}`), selected: mode === m }))
      ),
    ];
  },
  ApplyPreset: (base, stepNum, action) => {
    const presetId =
      typeof action === "object" && "ApplyPreset" in action
        ? action.ApplyPreset.preset_id
        : "Full300W";
    const presets: PresetId[] = ["Full300W", "C245W", "Soft170W", "C140W", "BatterySaver"];
    return [
      buildSelectControl(
        base,
        "ApplyPreset",
        `Step ${stepNum} Preset`,
        presets.map((p) => ({ value: p, label: t(`presets.${p}`), selected: presetId === p }))
      ),
    ];
  },
  SetToggle: (base, stepNum, action, caps) => {
    const toggle =
      typeof action === "object" && "SetToggle" in action ? action.SetToggle.toggle : "Conservation";
    const enabled =
      typeof action === "object" && "SetToggle" in action ? action.SetToggle.enabled : true;
    const supported = ALL_TOGGLES.filter((tg) => isToggleSupported(tg, caps) || tg === toggle);
    return [
      buildSelectControl(
        base,
        "SetToggleName",
        `Step ${stepNum} Hardware Toggle`,
        supported.map((tg) => ({
          value: tg,
          label: t(`toggles.${tg}.label`),
          selected: toggle === tg,
        }))
      ),
      buildSelectControl(base, "SetToggleEnabled", `Step ${stepNum} Toggle State`, [
        { value: "true", label: t("automation.toggleOn"), selected: enabled },
        { value: "false", label: t("automation.toggleOff"), selected: !enabled },
      ]),
    ];
  },
  DisplayBrightness: (base, stepNum, action) => {
    const percent =
      typeof action === "object" && "DisplayBrightness" in action
        ? action.DisplayBrightness.percent
        : 80;
    return [
      el("input", {
        ...base,
        type: "number",
        min: 0,
        max: 100,
        step: 5,
        value: percent,
        "data-action-val": "DisplayBrightness",
        "aria-label": `Step ${stepNum} Brightness Percentage`,
      }),
      el("span", { class: "unit-label" }, "%"),
    ];
  },
  DisplayResolution: (base, stepNum, action) => {
    const res =
      typeof action === "object" && "DisplayResolution" in action
        ? action.DisplayResolution
        : { width: 2560, height: 1600 };
    const curKey = `${res.width}x${res.height}`;
    const hasPreset = COMMON_RESOLUTIONS.some((r) => `${r.width}x${r.height}` === curKey);
    const options = hasPreset
      ? COMMON_RESOLUTIONS
      : [{ width: res.width, height: res.height, label: `${res.width} x ${res.height}` }, ...COMMON_RESOLUTIONS];
    return [
      buildSelectControl(
        base,
        "DisplayResolution",
        `Step ${stepNum} Resolution`,
        options.map((r) => {
          const key = `${r.width}x${r.height}`;
          return { value: key, label: r.label, selected: curKey === key };
        })
      ),
    ];
  },
  DisplayScale: (base, stepNum, action) => {
    const cur =
      typeof action === "object" && "DisplayScale" in action ? action.DisplayScale.percent : 150;
    const options = COMMON_SCALES.includes(cur)
      ? COMMON_SCALES
      : [cur, ...COMMON_SCALES].sort((a, b) => a - b);
    return [
      buildSelectControl(
        base,
        "DisplayScale",
        `Step ${stepNum} Display Scale`,
        options.map((s) => ({ value: s, label: `${s}%`, selected: cur === s }))
      ),
    ];
  },
  DisplayRefreshRate: (base, stepNum, action) => {
    const cur =
      typeof action === "object" && "DisplayRefreshRate" in action
        ? action.DisplayRefreshRate.hz
        : 165;
    const options = COMMON_REFRESH_RATES.includes(cur)
      ? COMMON_REFRESH_RATES
      : [cur, ...COMMON_REFRESH_RATES].sort((a, b) => a - b);
    return [
      buildSelectControl(
        base,
        "DisplayRefreshRate",
        `Step ${stepNum} Refresh Rate`,
        options.map((hz) => ({ value: hz, label: `${hz} Hz`, selected: cur === hz }))
      ),
    ];
  },
  GpuMode: (base, stepNum, action) => {
    const mode = typeof action === "object" && "GpuMode" in action ? action.GpuMode.mode : "Hybrid";
    const modes: GpuWorkingMode[] = ["Hybrid", "HybridIgpuOnly", "DedicatedGpu"];
    return [
      buildSelectControl(
        base,
        "GpuMode",
        `Step ${stepNum} Graphics Mode`,
        modes.map((m) => ({ value: m, label: t(`hardware.biosModes.${m}`), selected: mode === m }))
      ),
    ];
  },
  SetRuntimeGpuMode: (base, stepNum, action) => {
    const mode =
      typeof action === "object" && "SetRuntimeGpuMode" in action
        ? action.SetRuntimeGpuMode.mode
        : "Hybrid";
    const modes: RuntimeGpuMode[] = ["IntegratedOnly", "Hybrid", "DedicatedOffload"];
    return [
      buildSelectControl(
        base,
        "SetRuntimeGpuMode",
        `Step ${stepNum} Runtime GPU Mode`,
        modes.map((m) => ({
          value: m,
          label: t(`gpuModes.${m}`),
          selected: mode === m,
        }))
      ),
    ];
  },
  ApplyPowerOptimizer: () => [
    el("span", { class: "badge badge--neutral" }, t("automation.applyOptimizerNote")),
  ],
  KeyboardLight: (base, stepNum, action) => {
    const level =
      typeof action === "object" && "KeyboardLight" in action ? action.KeyboardLight.level : "Low";
    const levels: KeyboardBacklight[] = ["Off", "Low", "High"];
    return [
      buildSelectControl(
        base,
        "KeyboardLight",
        `Step ${stepNum} Keyboard Light`,
        levels.map((lvl) => ({
          value: lvl,
          label: locKbdLevel(lvl),
          selected: level === lvl,
        }))
      ),
    ];
  },
  Delay: (base, stepNum, action) => {
    const ms = typeof action === "object" && "Delay" in action ? action.Delay.ms : 500;
    return [
      el("input", {
        ...base,
        type: "number",
        min: 0,
        max: 30000,
        step: 100,
        value: ms,
        "data-action-val": "Delay",
        "aria-label": `Step ${stepNum} Delay Milliseconds`,
      }),
      el("span", { class: "unit-label" }, "ms"),
    ];
  },
  Notify: (base, stepNum, action) => {
    const notify =
      typeof action === "object" && "Notify" in action
        ? action.Notify
        : { title: "LegionLinuxToolkit", body: "" };
    return [
      el(
        "div",
        { class: "action-inline-inputs" },
        el("input", {
          ...base,
          type: "text",
          value: notify.title,
          placeholder: t("automation.notifyTitlePlaceholder"),
          "data-action-val": "NotifyTitle",
          "aria-label": `Step ${stepNum} Notification Title`,
        }),
        el("input", {
          ...base,
          type: "text",
          value: notify.body,
          placeholder: t("automation.notifyBodyPlaceholder"),
          "data-action-val": "NotifyBody",
          "aria-label": `Step ${stepNum} Notification Message`,
        })
      ),
    ];
  },
  RunCommand: (base, stepNum, action) => {
    const run =
      typeof action === "object" && "RunCommand" in action
        ? action.RunCommand
        : { command: "", args: [] };
    return [
      el(
        "div",
        { class: "action-inline-inputs" },
        el("input", {
          ...base,
          type: "text",
          value: run.command,
          placeholder: t("automation.cmdPathPlaceholder"),
          "data-action-val": "RunCommandCmd",
          "aria-label": `Step ${stepNum} Command`,
        }),
        el("input", {
          ...base,
          type: "text",
          value: run.args.join(" "),
          placeholder: t("automation.cmdArgsPlaceholder"),
          "data-action-val": "RunCommandArgs",
          "aria-label": `Step ${stepNum} Command Arguments`,
        })
      ),
    ];
  },
  AudioMute: (base, stepNum, action) => {
    const muted =
      typeof action === "object" && "AudioMute" in action ? action.AudioMute.muted : true;
    return [
      buildSelectControl(base, "AudioMute", `Step ${stepNum} Audio Mute`, [
        { value: "true", label: t("automation.audioMute"), selected: muted },
        { value: "false", label: t("automation.audioUnmute"), selected: !muted },
      ]),
    ];
  },
};

function buildActionControlNodes(
  scope: "rule" | "qa",
  ownerIdx: number,
  stepIdx: number,
  action: AutomationAction,
  caps: Capabilities | null
): HTMLElement[] {
  const base: DomAttrs = {
    "data-scope": scope,
    "data-owner-idx": ownerIdx,
    "data-step-idx": stepIdx,
  };
  const { kind } = humanAutomationActionKind(action);
  const builder = ACTION_CONTROL_BUILDERS[kind] ?? ACTION_CONTROL_BUILDERS.AudioMute;
  return builder(base, stepIdx + 1, action, caps);
}

function buildTriggerParamNode(
  ruleIdx: number,
  trigger: AutomationTrigger
): HTMLDivElement | null {
  if (typeof trigger !== "object") return null;
  if ("BatteryPercentBelow" in trigger || "BatteryPercentAbove" in trigger) {
    const threshold =
      "BatteryPercentBelow" in trigger
        ? trigger.BatteryPercentBelow.threshold
        : trigger.BatteryPercentAbove.threshold;
    return el(
      "div",
      { class: "trigger-param" },
      el("label", { class: "form-label", for: `rule-thresh-${ruleIdx}` }, t("automation.thresholdLabel")),
      el("input", {
        id: `rule-thresh-${ruleIdx}`,
        type: "number",
        min: 5,
        max: 95,
        step: 1,
        class: "num-input-sm",
        "data-trigger-threshold": ruleIdx,
        value: threshold,
      }),
      el("span", { class: "unit-label" }, "%")
    );
  }
  if ("ProcessStarted" in trigger || "ProcessStopped" in trigger) {
    const processName =
      "ProcessStarted" in trigger
        ? trigger.ProcessStarted.process_name
        : trigger.ProcessStopped.process_name;
    return el(
      "div",
      { class: "trigger-param" },
      el("label", { class: "form-label", for: `rule-proc-${ruleIdx}` }, t("automation.processLabel")),
      el("input", {
        id: `rule-proc-${ruleIdx}`,
        type: "text",
        placeholder: t("automation.processPlaceholder"),
        "data-trigger-process": ruleIdx,
        value: processName,
      })
    );
  }
  return null;
}

function buildSettingSwitchRow(
  id: string,
  title: string,
  description: string,
  inputAttrs: DomAttrs
): HTMLDivElement {
  return el(
    "div",
    { class: "setting-row" },
    el(
      "div",
      { class: "toggle-info" },
      el("label", { class: "toggle-title", for: id }, title),
      el("span", { class: "toggle-desc" }, description)
    ),
    el(
      "label",
      { class: "pill-switch", for: id },
      el("input", {
        type: "checkbox",
        class: "pill-switch__input",
        id,
        ...inputAttrs,
      }),
      el("span", { class: "pill-switch__track", "aria-hidden": "true" }),
      el("span", { class: "sr-only" }, title)
    )
  );
}

function buildNumberFormField(
  id: string,
  label: string,
  dataTg: string,
  value: number,
  min: number,
  max: number,
  step: number
): HTMLDivElement {
  return el(
    "div",
    { class: "form-field" },
    el("label", { class: "form-label", for: id }, label),
    el("input", {
      type: "number",
      id,
      min,
      max,
      step,
      "data-tg": dataTg,
      value,
    })
  );
}

export class AutomationView {
  private root: HTMLElement | null = null;
  private configDraft: AppConfig | null = null;
  private busyToggle = false;
  private runningRuleId: string | null = null;
  private runningQuickActionId: string | null = null;
  private ruleOutcomes = new Map<string, { text: string; warn: boolean }>();
  private qaOutcomes = new Map<string, { text: string; warn: boolean }>();
  private lastCapsKey = "";
  private lastLang = "";

  mount(root: HTMLElement): void {
    this.root = root;
    this.lastCapsKey = "";

    mountStaticHtml(root, AUTOMATION_LAYOUT_HTML);

    const masterSwitch = root.querySelector<HTMLInputElement>(
      '[data-el="automation-master-switch"]'
    );
    masterSwitch?.addEventListener("change", () => {
      if (!this.configDraft) return;
      this.configDraft.automation.enabled = masterSwitch.checked;
      this.syncDirtyIndicator();
    });

    root.querySelectorAll<HTMLButtonElement>("[data-kbd]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const level = btn.dataset.kbd as KeyboardBacklight;
        void this.setBacklight(level);
      });
    });

    root
      .querySelector<HTMLButtonElement>('[data-action="save-config"]')
      ?.addEventListener("click", () => void this.saveConfig(true));
    root
      .querySelector<HTMLButtonElement>('[data-action="reload-config"]')
      ?.addEventListener("click", () => void this.reloadConfig());
    root
      .querySelector<HTMLButtonElement>('[data-action="add-rule"]')
      ?.addEventListener("click", () => this.addRule());
    root
      .querySelector<HTMLButtonElement>('[data-action="restore-recommended"]')
      ?.addEventListener("click", () => this.restoreRecommendedSequence());
    root
      .querySelector<HTMLButtonElement>('[data-action="add-quick-action"]')
      ?.addEventListener("click", () => this.addQuickAction());
  }

  update(state: StoreState): void {
    if (!this.root) return;

    const capsKey = JSON.stringify(state.capabilities ?? null);
    const capsChanged = capsKey !== this.lastCapsKey;
    const lang = getLanguage();
    const langChanged = this.lastLang !== "" && lang !== this.lastLang;
    this.lastLang = lang;

    if (!this.configDraft && state.config) {
      this.configDraft = cloneConfig(state.config);
      this.lastCapsKey = capsKey;
      this.renderAllForms();
    } else if (this.configDraft && (capsChanged || langChanged)) {
      this.lastCapsKey = capsKey;
      this.renderAllForms();
    } else if (this.configDraft && state.config && !this.isConfigDraftDirty(state)) {
      this.configDraft.allow_custom_on_low_wattage = state.config.allow_custom_on_low_wattage;
      this.configDraft.allow_performance_on_battery = state.config.allow_performance_on_battery;
      const customInp = this.root.querySelector<HTMLInputElement>(
        'input[data-cfg="allow_custom_on_low_wattage"]'
      );
      if (customInp && customInp.checked !== state.config.allow_custom_on_low_wattage) {
        customInp.checked = state.config.allow_custom_on_low_wattage;
      }
      const perfInp = this.root.querySelector<HTMLInputElement>(
        'input[data-cfg="allow_performance_on_battery"]'
      );
      if (perfInp && perfInp.checked !== state.config.allow_performance_on_battery) {
        perfInp.checked = state.config.allow_performance_on_battery;
      }
    }

    const level = state.deviceState?.keyboard_backlight ?? state.config?.keyboard_backlight ?? null;
    if (this.configDraft && level) {
      this.configDraft.keyboard_backlight = level;
    }

    const masterSwitch = this.root.querySelector<HTMLInputElement>(
      '[data-el="automation-master-switch"]'
    );
    if (masterSwitch && this.configDraft) {
      if (masterSwitch.checked !== this.configDraft.automation.enabled) {
        masterSwitch.checked = this.configDraft.automation.enabled;
      }
      masterSwitch.disabled = !state.connected;
    }

    this.root.querySelectorAll<HTMLButtonElement>("[data-kbd]").forEach((btn) => {
      const btnLevel = btn.dataset.kbd as KeyboardBacklight;
      const active = level === btnLevel;
      btn.disabled = !state.connected;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });

    const kbdBadge = this.root.querySelector<HTMLElement>('[data-el="kbd-badge"]');
    if (kbdBadge) {
      const nextBadge = level ? locKbdLevel(level) : "--";
      if (kbdBadge.textContent !== nextBadge) {
        kbdBadge.textContent = nextBadge;
      }
      kbdBadge.className = level && level !== "Off" ? "badge badge--cool" : "badge badge--neutral";
    }

    const kbdStatus = this.root.querySelector<HTMLElement>('[data-el="kbd-status"]');
    if (kbdStatus) {
      const nextStatus = level
        ? t("automation.kbdStatus", { level: locKbdLevel(level).toLowerCase() })
        : t("automation.kbdWaiting");
      if (kbdStatus.textContent !== nextStatus) {
        kbdStatus.textContent = nextStatus;
      }
    }

    if (!this.busyToggle) {
      this.root.querySelectorAll<HTMLInputElement>("input[data-hw-toggle]").forEach((chk) => {
        const toggle = chk.dataset.hwToggle as Toggle;
        const on = toggleStateFromDevice(state, toggle);
        if (chk.checked !== on) chk.checked = on;
        chk.disabled = !state.connected;
      });
    }

    const simRow = this.root.querySelector<HTMLElement>('[data-el="sim-advanced-row"]');
    if (simRow) {
      simRow.classList.toggle("hidden", state.backend !== "mock");
    }

    this.root.querySelectorAll<HTMLButtonElement>("[data-run-rule]").forEach((btn) => {
      const ruleId = btn.dataset.runRule ?? "";
      btn.disabled = !state.connected || this.runningRuleId === ruleId;
    });

    this.root.querySelectorAll<HTMLButtonElement>("[data-run-qa]").forEach((btn) => {
      const qaId = btn.dataset.runQa ?? "";
      btn.disabled = !state.connected || this.runningQuickActionId === qaId;
    });

    const saveBtn = this.root.querySelector<HTMLButtonElement>('[data-action="save-config"]');
    const reloadBtn = this.root.querySelector<HTMLButtonElement>('[data-action="reload-config"]');
    if (saveBtn) saveBtn.disabled = !state.connected;
    if (reloadBtn) reloadBtn.disabled = !state.connected;

    this.syncDirtyIndicator(state);
  }

  private restoreRecommendedSequence(): void {
    if (!this.configDraft) return;
    const recommended = buildRecommendedAutomationRules();
    const others = this.configDraft.automation.rules.filter(
      (r) => r.id !== "ac_connected" && r.id !== "battery_disconnected"
    );
    this.configDraft.automation.rules = [...recommended, ...others];
    this.ruleOutcomes.delete("ac_connected");
    this.ruleOutcomes.delete("battery_disconnected");
    this.renderRuleCards();
    this.syncDirtyIndicator();
    showToast(t("automation.toastRestored"));
  }

  private addRule(): void {
    if (!this.configDraft) return;
    const id = `rule_${Date.now().toString(36)}`;
    this.configDraft.automation.rules.push({
      id,
      trigger: "OnResume",
      enabled: true,
      run_on_startup: false,
      actions: [defaultActionForKind("PowerMode", store.getState().capabilities, true)],
    });
    this.renderRuleCards();
    this.syncDirtyIndicator();
  }

  private addQuickAction(): void {
    if (!this.configDraft) return;
    const idx = this.configDraft.quick_actions.length + 1;
    this.configDraft.quick_actions.push({
      id: `quick_action_${Date.now().toString(36)}`,
      name: t("automation.quickActionNameDefault", { n: idx }),
      actions: [defaultActionForKind("ApplyPreset", store.getState().capabilities, false)],
    });
    this.renderQuickActions();
    this.syncDirtyIndicator();
  }

  private isConfigDraftDirty(state: StoreState = store.getState()): boolean {
    if (!this.configDraft || !state.config) return false;
    return (
      canonicalJson(automationComparableSlice(this.configDraft)) !==
      canonicalJson(automationComparableSlice(state.config))
    );
  }

  private syncDirtyIndicator(state: StoreState = store.getState()): void {
    if (!this.root) return;
    const badge = this.root.querySelector<HTMLElement>('[data-el="auto-dirty"]');
    if (!badge) return;
    badge.classList.toggle("hidden", !this.isConfigDraftDirty(state));
  }

  private renderAllForms(): void {
    this.renderRuleCards();
    this.renderQuickActions();
    this.renderHardwareAndAdvancedForms();
  }

  private buildStepsListNodes(
    scope: "rule" | "qa",
    ownerIdx: number,
    actions: AutomationAction[],
    batteryTrigger = false
  ): HTMLElement[] {
    const stepCount = actions.length;
    if (stepCount === 0) {
      return [noteCallout(t("automation.emptySteps"))];
    }
    const caps = store.getState().capabilities;
    return actions.map((action, stepIdx) => {
      const info = humanAutomationActionKind(action);
      const customOnBattery =
        batteryTrigger &&
        typeof action === "object" &&
        "PowerMode" in action &&
        action.PowerMode.mode === "Custom";

      return el(
        "div",
        { class: "automation-step-row" },
        el(
          "div",
          { class: "automation-step-row__main" },
          el("span", { class: "automation-step-row__index" }, stepIdx + 1),
          el(
            "div",
            { class: "automation-step-row__copy" },
            el(
              "select",
              {
                class: "automation-step-row__kind-select",
                "data-scope": scope,
                "data-owner-idx": ownerIdx,
                "data-step-idx": stepIdx,
                "data-action-kind": "",
                "aria-label": `${stepIdx + 1}`,
              },
              ...ALL_ACTION_KIND_IDS.map((kind) =>
                el(
                  "option",
                  { value: kind, selected: kind === info.kind },
                  t(`automation.actions.${kind}.label`)
                )
              )
            ),
            el("span", { class: "automation-step-row__desc" }, t(`automation.actions.${info.kind}.desc`)),
            customOnBattery
              ? el(
                  "span",
                  { class: "automation-step-row__note" },
                  t("automation.customOnBatteryNote")
                )
              : null
          )
        ),
        el(
          "div",
          { class: "automation-step-row__controls" },
          ...buildActionControlNodes(scope, ownerIdx, stepIdx, action, caps),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              "data-move-step": "up",
              "data-scope": scope,
              "data-owner-idx": ownerIdx,
              "data-step-idx": stepIdx,
              "aria-label": t("automation.moveUp"),
              disabled: stepIdx === 0,
            },
            t("automation.moveUp")
          ),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              "data-move-step": "down",
              "data-scope": scope,
              "data-owner-idx": ownerIdx,
              "data-step-idx": stepIdx,
              "aria-label": t("automation.moveDown"),
              disabled: stepIdx === stepCount - 1,
            },
            t("automation.moveDown")
          ),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-ghost automation-step-row__remove",
              "data-remove-step": "",
              "data-scope": scope,
              "data-owner-idx": ownerIdx,
              "data-step-idx": stepIdx,
              "aria-label": t("automation.removeStep"),
              title: t("automation.removeStep"),
            },
            "\u00D7"
          )
        )
      );
    });
  }

  private wireStepEvents(container: HTMLElement, scope: "rule" | "qa"): void {
    const getActions = (ownerIdx: number): AutomationAction[] | null => {
      if (!this.configDraft) return null;
      return scope === "rule"
        ? (this.configDraft.automation.rules[ownerIdx]?.actions ?? null)
        : (this.configDraft.quick_actions[ownerIdx]?.actions ?? null);
    };
    const isOwnerOnAc = (ownerIdx: number): boolean => {
      if (!this.configDraft || scope !== "rule") return true;
      const rule = this.configDraft.automation.rules[ownerIdx];
      return rule ? isAcTrigger(rule.trigger) : true;
    };
    const rerender = (): void => {
      if (scope === "rule") this.renderRuleCards();
      else this.renderQuickActions();
    };

    container.querySelectorAll<HTMLSelectElement>("select[data-action-kind]").forEach((sel) => {
      sel.addEventListener("change", () => {
        const ownerIdx = Number(sel.dataset.ownerIdx);
        const stepIdx = Number(sel.dataset.stepIdx);
        const actions = getActions(ownerIdx);
        if (!actions || !actions[stepIdx]) return;
        actions[stepIdx] = defaultActionForKind(
          sel.value as AutomationActionKind,
          store.getState().capabilities,
          isOwnerOnAc(ownerIdx)
        );
        rerender();
        this.syncDirtyIndicator();
      });
    });

    container.querySelectorAll<HTMLSelectElement | HTMLInputElement>("[data-action-val]").forEach((inp) => {
      inp.addEventListener("change", () => {
        const ownerIdx = Number(inp.dataset.ownerIdx);
        const stepIdx = Number(inp.dataset.stepIdx);
        const actions = getActions(ownerIdx);
        if (!actions || !actions[stepIdx]) return;
        const mutator = ACTION_VALUE_MUTATORS[inp.dataset.actionVal ?? ""];
        if (!mutator) return;
        const result = mutator(inp, actions[stepIdx], store.getState().capabilities);
        actions[stepIdx] = result.next;
        if (result.rerender) {
          rerender();
        }
        this.syncDirtyIndicator();
      });
    });

    container.querySelectorAll<HTMLButtonElement>("[data-move-step]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const ownerIdx = Number(btn.dataset.ownerIdx);
        const stepIdx = Number(btn.dataset.stepIdx);
        const actions = getActions(ownerIdx);
        if (!actions) return;
        const targetIdx = btn.dataset.moveStep === "up" ? stepIdx - 1 : stepIdx + 1;
        if (targetIdx < 0 || targetIdx >= actions.length) return;
        const [moved] = actions.splice(stepIdx, 1);
        actions.splice(targetIdx, 0, moved);
        rerender();
        this.syncDirtyIndicator();
      });
    });

    container.querySelectorAll<HTMLButtonElement>("[data-remove-step]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const ownerIdx = Number(btn.dataset.ownerIdx);
        const stepIdx = Number(btn.dataset.stepIdx);
        const actions = getActions(ownerIdx);
        if (!actions) return;
        actions.splice(stepIdx, 1);
        rerender();
        this.syncDirtyIndicator();
      });
    });
  }

  private renderRuleCards(): void {
    if (!this.root) return;
    const wrap = this.root.querySelector<HTMLElement>('[data-el="automation-rules-wrap"]');
    if (!wrap) return;

    const cfg = this.configDraft;
    if (!cfg) {
      wrap.replaceChildren(noteCallout(t("automation.waitingRules")));
      return;
    }

    const openStates = new Map<string, boolean>();
    wrap.querySelectorAll<HTMLDetailsElement>("[data-rule-card]").forEach((details) => {
      if (details.dataset.ruleCard) {
        openStates.set(details.dataset.ruleCard, details.open);
      }
    });

    const connected = store.getState().connected;
    if (cfg.automation.rules.length === 0) {
      wrap.replaceChildren(noteCallout(t("automation.emptyRules")));
      return;
    }

    const cards = cfg.automation.rules.map((rule, ruleIdx) => {
      const isOpen = openStates.get(rule.id) ?? ruleIdx < 2;
      const stepCount = rule.actions.length;
      const outcome = this.ruleOutcomes.get(rule.id);
      const tKind = triggerKindOf(rule.trigger);
      const triggerTitle = locTriggerLabel(rule.trigger);

      return el(
        "details",
        { class: "automation-rule-card", "data-rule-card": rule.id, open: isOpen },
        el(
          "summary",
          { class: "automation-rule-card__summary" },
          el(
            "div",
            { class: "automation-rule-card__title-wrap" },
            el("span", { class: "automation-rule-card__icon" }, createTriggerIconSvg(rule.trigger)),
            el(
              "div",
              { class: "card__heading" },
              el("span", { class: "card__title" }, triggerTitle),
              el(
                "span",
                { class: "card__subtitle tabular" },
                t("automation.stepsCount", { n: stepCount })
              )
            )
          ),
          el(
            "div",
            { class: "automation-rule-card__meta" },
            el(
              "label",
              { class: "pill-switch", "data-rule-switch-wrap": "" },
              el("input", {
                type: "checkbox",
                class: "pill-switch__input",
                "data-rule-enabled": ruleIdx,
                checked: rule.enabled,
                "aria-label": triggerTitle,
              }),
              el("span", { class: "pill-switch__track", "aria-hidden": "true" }),
              el(
                "span",
                { class: "pill-switch__label" },
                rule.enabled ? t("automation.enabled") : t("automation.paused")
              )
            ),
            createChevronSvg()
          )
        ),
        el(
          "div",
          { class: "automation-rule-card__body" },
          el(
            "div",
            { class: "trigger-editor" },
            el(
              "div",
              { class: "trigger-editor__select-wrap" },
              el("label", { class: "form-label", for: `rule-trigger-${ruleIdx}` }, t("automation.triggerLabel")),
              el(
                "select",
                { id: `rule-trigger-${ruleIdx}`, "data-rule-trigger": ruleIdx },
                ...ALL_TRIGGER_KINDS.map((k) =>
                  el("option", { value: k, selected: k === tKind }, t(`automation.triggers.${k}`))
                )
              )
            ),
            buildTriggerParamNode(ruleIdx, rule.trigger)
          ),
          el(
            "div",
            { class: "automation-steps" },
            ...this.buildStepsListNodes(
              "rule",
              ruleIdx,
              rule.actions,
              rule.trigger === "BatteryDisconnected"
            )
          ),
          buildDisplayOrderHint(rule.actions),
          outcome
            ? el(
                "div",
                {
                  class: outcome.warn
                    ? "automation-outcome automation-outcome--warn"
                    : "automation-outcome",
                  role: "status",
                  "aria-live": "polite",
                },
                outcome.text
              )
            : null,
          el(
            "div",
            { class: "automation-rule-footer" },
            el(
              "div",
              { class: "automation-rule-footer__toggles" },
              el(
                "label",
                { class: "automation-checkbox-label" },
                el("input", {
                  type: "checkbox",
                  "data-rule-startup": ruleIdx,
                  checked: rule.run_on_startup,
                }),
                el("span", undefined, t("automation.runOnStartup"))
              )
            ),
            el(
              "div",
              { class: "automation-rule-footer__actions" },
              el(
                "button",
                { type: "button", class: "btn btn-sm btn-ghost", "data-delete-rule": ruleIdx },
                t("automation.deleteRule")
              ),
              el(
                "button",
                {
                  type: "button",
                  class: "btn btn-sm",
                  "data-run-rule": rule.id,
                  disabled: !connected || this.runningRuleId === rule.id,
                },
                t("automation.runNow")
              ),
              el(
                "button",
                {
                  type: "button",
                  class: "btn btn-sm btn-charcoal",
                  "data-add-action": ruleIdx,
                },
                t("automation.addAction")
              )
            )
          )
        )
      );
    });

    wrap.replaceChildren(...cards);

    wrap.querySelectorAll<HTMLElement>("[data-rule-switch-wrap]").forEach((sw) => {
      sw.addEventListener("click", (ev) => {
        ev.stopPropagation();
      });
    });

    wrap.querySelectorAll<HTMLInputElement>("input[data-rule-enabled]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const ruleIdx = Number(inp.dataset.ruleEnabled);
        const rule = this.configDraft.automation.rules[ruleIdx];
        if (!rule) return;
        rule.enabled = inp.checked;
        const label = inp.parentElement?.querySelector(".pill-switch__label");
        if (label) {
          label.textContent = rule.enabled ? t("automation.enabled") : t("automation.paused");
        }
        this.syncDirtyIndicator();
      });
    });

    wrap.querySelectorAll<HTMLSelectElement>("select[data-rule-trigger]").forEach((sel) => {
      sel.addEventListener("change", () => {
        if (!this.configDraft) return;
        const ruleIdx = Number(sel.dataset.ruleTrigger);
        const rule = this.configDraft.automation.rules[ruleIdx];
        if (!rule) return;
        rule.trigger = defaultTriggerForKind(sel.value as AutomationTriggerKind);
        this.renderRuleCards();
        this.syncDirtyIndicator();
      });
    });

    wrap.querySelectorAll<HTMLInputElement>("input[data-trigger-threshold]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const ruleIdx = Number(inp.dataset.triggerThreshold);
        const rule = this.configDraft.automation.rules[ruleIdx];
        if (!rule || typeof rule.trigger !== "object") return;
        const threshold = Math.max(5, Math.min(95, Math.round(Number(inp.value) || 20)));
        inp.value = String(threshold);
        if ("BatteryPercentBelow" in rule.trigger) {
          rule.trigger = { BatteryPercentBelow: { threshold } };
        } else if ("BatteryPercentAbove" in rule.trigger) {
          rule.trigger = { BatteryPercentAbove: { threshold } };
        }
        this.renderRuleCards();
        this.syncDirtyIndicator();
      });
    });

    wrap.querySelectorAll<HTMLInputElement>("input[data-trigger-process]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const ruleIdx = Number(inp.dataset.triggerProcess);
        const rule = this.configDraft.automation.rules[ruleIdx];
        if (!rule || typeof rule.trigger !== "object") return;
        const process_name = inp.value.trim();
        if ("ProcessStarted" in rule.trigger) {
          rule.trigger = { ProcessStarted: { process_name } };
        } else if ("ProcessStopped" in rule.trigger) {
          rule.trigger = { ProcessStopped: { process_name } };
        }
        this.renderRuleCards();
        this.syncDirtyIndicator();
      });
    });

    wrap.querySelectorAll<HTMLInputElement>("input[data-rule-startup]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const ruleIdx = Number(inp.dataset.ruleStartup);
        const rule = this.configDraft.automation.rules[ruleIdx];
        if (!rule) return;
        rule.run_on_startup = inp.checked;
        this.syncDirtyIndicator();
      });
    });

    this.wireStepEvents(wrap, "rule");

    wrap.querySelectorAll<HTMLButtonElement>("[data-add-action]").forEach((btn) => {
      btn.addEventListener("click", () => {
        if (!this.configDraft) return;
        const ruleIdx = Number(btn.dataset.addAction);
        const rule = this.configDraft.automation.rules[ruleIdx];
        if (!rule) return;
        rule.actions.push(
          defaultActionForKind(
            "DisplayBrightness",
            store.getState().capabilities,
            isAcTrigger(rule.trigger)
          )
        );
        this.renderRuleCards();
        this.syncDirtyIndicator();
      });
    });

    wrap.querySelectorAll<HTMLButtonElement>("[data-delete-rule]").forEach((btn) => {
      btn.addEventListener("click", () => {
        if (!this.configDraft) return;
        const ruleIdx = Number(btn.dataset.deleteRule);
        const [removed] = this.configDraft.automation.rules.splice(ruleIdx, 1);
        if (removed) this.ruleOutcomes.delete(removed.id);
        this.renderRuleCards();
        this.syncDirtyIndicator();
      });
    });

    wrap.querySelectorAll<HTMLButtonElement>("[data-run-rule]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const ruleId = btn.dataset.runRule;
        if (ruleId) {
          void this.runRuleNow(ruleId);
        }
      });
    });
  }

  private renderQuickActions(): void {
    if (!this.root) return;
    const wrap = this.root.querySelector<HTMLElement>('[data-el="quick-actions-wrap"]');
    if (!wrap) return;

    const cfg = this.configDraft;
    if (!cfg) {
      wrap.replaceChildren(noteCallout(t("automation.waitingQuickActions")));
      return;
    }

    const openStates = new Map<string, boolean>();
    wrap.querySelectorAll<HTMLDetailsElement>("[data-qa-card]").forEach((details) => {
      if (details.dataset.qaCard) {
        openStates.set(details.dataset.qaCard, details.open);
      }
    });

    const connected = store.getState().connected;
    if (cfg.quick_actions.length === 0) {
      wrap.replaceChildren(noteCallout(t("automation.emptyQuickActions")));
      return;
    }

    const cards = cfg.quick_actions.map((qa, qaIdx) => {
      const isOpen = openStates.get(qa.id) ?? false;
      const stepCount = qa.actions.length;
      const outcome = this.qaOutcomes.get(qa.id);

      return el(
        "details",
        { class: "qa-card", "data-qa-card": qa.id, open: isOpen },
        el(
          "summary",
          { class: "qa-card__summary" },
          el(
            "div",
            { class: "qa-card__title-wrap" },
            el("span", { class: "card__title" }, qa.name),
            el(
              "span",
              { class: "badge badge--neutral tabular" },
              t("automation.stepsCount", { n: stepCount })
            )
          ),
          el(
            "div",
            { class: "qa-card__meta", "data-qa-meta-stop": "" },
            el(
              "button",
              {
                type: "button",
                class: "btn btn-sm btn-charcoal",
                "data-run-qa": qa.id,
                disabled: !connected || this.runningQuickActionId === qa.id,
              },
              t("automation.runShort")
            ),
            createChevronSvg()
          )
        ),
        el(
          "div",
          { class: "qa-card__body" },
          el(
            "div",
            { class: "trigger-editor" },
            el(
              "div",
              { class: "trigger-param" },
              el("label", { class: "form-label", for: `qa-name-${qaIdx}` }, t("automation.nameLabel")),
              el("input", {
                id: `qa-name-${qaIdx}`,
                type: "text",
                "data-qa-name": qaIdx,
                value: qa.name,
              })
            )
          ),
          el(
            "div",
            { class: "automation-steps" },
            ...this.buildStepsListNodes("qa", qaIdx, qa.actions, false)
          ),
          outcome
            ? el(
                "div",
                {
                  class: outcome.warn
                    ? "automation-outcome automation-outcome--warn"
                    : "automation-outcome",
                  role: "status",
                  "aria-live": "polite",
                },
                outcome.text
              )
            : null,
          el(
            "div",
            { class: "automation-rule-footer" },
            el("div", { class: "automation-rule-footer__toggles" }),
            el(
              "div",
              { class: "automation-rule-footer__actions" },
              el(
                "button",
                { type: "button", class: "btn btn-sm btn-ghost", "data-delete-qa": qaIdx },
                t("automation.delete")
              ),
              el(
                "button",
                {
                  type: "button",
                  class: "btn btn-sm btn-charcoal",
                  "data-add-qa-action": qaIdx,
                },
                t("automation.addStep")
              )
            )
          )
        )
      );
    });

    wrap.replaceChildren(...cards);

    wrap.querySelectorAll<HTMLElement>("[data-qa-meta-stop]").forEach((el) => {
      el.addEventListener("click", (ev) => {
        const target = ev.target as HTMLElement | null;
        if (target?.closest("button")) {
          ev.stopPropagation();
        }
      });
    });

    wrap.querySelectorAll<HTMLInputElement>("input[data-qa-name]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const qaIdx = Number(inp.dataset.qaName);
        const qa = this.configDraft.quick_actions[qaIdx];
        if (!qa) return;
        qa.name = inp.value.trim() || t("automation.quickActionNameDefault", { n: qaIdx + 1 });
        this.renderQuickActions();
        this.syncDirtyIndicator();
      });
    });

    this.wireStepEvents(wrap, "qa");

    wrap.querySelectorAll<HTMLButtonElement>("[data-add-qa-action]").forEach((btn) => {
      btn.addEventListener("click", () => {
        if (!this.configDraft) return;
        const qaIdx = Number(btn.dataset.addQaAction);
        const qa = this.configDraft.quick_actions[qaIdx];
        if (!qa) return;
        qa.actions.push(defaultActionForKind("SetToggle", store.getState().capabilities, true));
        this.renderQuickActions();
        this.syncDirtyIndicator();
      });
    });

    wrap.querySelectorAll<HTMLButtonElement>("[data-delete-qa]").forEach((btn) => {
      btn.addEventListener("click", () => {
        if (!this.configDraft) return;
        const qaIdx = Number(btn.dataset.deleteQa);
        const [removed] = this.configDraft.quick_actions.splice(qaIdx, 1);
        if (removed) this.qaOutcomes.delete(removed.id);
        this.renderQuickActions();
        this.syncDirtyIndicator();
      });
    });

    wrap.querySelectorAll<HTMLButtonElement>("[data-run-qa]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const qaId = btn.dataset.runQa;
        if (qaId) {
          void this.runQuickActionNow(qaId);
        }
      });
    });
  }

  private renderHardwareAndAdvancedForms(): void {
    if (!this.root) return;
    const everydayWrap = this.root.querySelector<HTMLElement>('[data-el="everyday-form"]');
    const advancedWrap = this.root.querySelector<HTMLElement>('[data-el="advanced-form"]');
    if (!everydayWrap || !advancedWrap) return;

    const cfg = this.configDraft;
    if (!cfg) {
      everydayWrap.replaceChildren(noteCallout(t("automation.waitingSettings")));
      advancedWrap.replaceChildren(noteCallout(t("automation.waitingSettings")));
      return;
    }

    const state = store.getState();
    const caps = state.capabilities;
    const connected = state.connected;

    const hwProfile = state.deviceState?.hardware_profile ?? null;
    const supportedToggles = HARDWARE_CARD_TOGGLES.filter((tg) => {
      if (hwProfile?.features?.[toggleFeatureKey(tg)]?.supported === false) {
        return true;
      }
      return caps ? isToggleSupported(tg, caps) : tg === "FnLock" || tg === "UsbAlwaysOn";
    });

    const hwRows = supportedToggles.map((toggle) => {
      const on = toggleStateFromDevice(state, toggle);
      const id = `hw-toggle-${toggle.toLowerCase()}`;
      const row = buildSettingSwitchRow(
        id,
        t(`toggles.${toggle}.label`),
        t(`toggles.${toggle}.desc`),
        {
          "data-hw-toggle": toggle,
          checked: on,
          disabled: !connected,
        }
      );
      applyFeatureAvailability(row, hwProfile, toggleFeatureKey(toggle), t("status.unavailable"));
      return row;
    });

    const n = cfg.notifications;
    const notifItems: Array<{ key: keyof NotificationConfig; label: string }> = [
      { key: "on_power_mode", label: t("automation.notifPowerMode") },
      { key: "on_charger", label: t("automation.notifCharger") },
      { key: "on_thermal_guard", label: t("automation.notifThermal") },
      { key: "on_automation", label: t("automation.notifAutomation") },
    ];

    everydayWrap.replaceChildren(
      buildSettingSwitchRow(
        "tg-enabled",
        t("automation.thermalGuardRowTitle"),
        t("automation.thermalGuardRowDesc"),
        { "data-tg": "enabled", checked: cfg.thermal_guard.enabled }
      ),
      ...hwRows,
      el(
        "div",
        { class: "notif-panel" },
        buildSettingSwitchRow(
          "notif-enabled",
          t("automation.notifRowTitle"),
          t("automation.notifRowDesc"),
          { "data-notif": "enabled", checked: n.enabled }
        ),
        el(
          "div",
          {
            class: n.enabled ? "notif-sublist" : "notif-sublist hidden",
            "data-el": "notif-sublist",
          },
          ...notifItems.map(({ key, label }) =>
            el(
              "label",
              { class: "automation-checkbox-label" },
              el("input", { type: "checkbox", "data-notif": key, checked: n[key] }),
              el("span", undefined, label)
            )
          )
        )
      )
    );

    const tg = cfg.thermal_guard;
    const isMock = state.backend === "mock";
    advancedWrap.replaceChildren(
      el(
        "div",
        { class: "setting-list" },
        buildSettingSwitchRow(
          "cfg-auto-switch-preset",
          t("automation.fallbackPresetTitle"),
          t("automation.fallbackPresetDesc"),
          { "data-cfg": "auto_switch_preset", checked: cfg.auto_switch_preset }
        ),
        buildSettingSwitchRow(
          "cfg-auto-switch-hz",
          t("automation.fallbackHzTitle"),
          t("automation.fallbackHzDesc"),
          { "data-cfg": "auto_switch_refresh_rate", checked: cfg.auto_switch_refresh_rate }
        ),
        el(
          "div",
          { class: "setting-row setting-row--wrap" },
          el(
            "div",
            { class: "toggle-info" },
            el("label", { class: "toggle-title", for: "cfg-debounce-ms" }, t("automation.debounceTitle")),
            el("span", { class: "toggle-desc" }, t("automation.debounceDesc"))
          ),
          el("input", {
            type: "number",
            id: "cfg-debounce-ms",
            class: "num-input-sm",
            min: 0,
            max: 30000,
            step: 100,
            "data-cfg": "power_source_debounce_ms",
            value: cfg.power_source_debounce_ms,
            style: "width: 110px;",
          })
        ),
        el(
          "div",
          { class: "setting-row" },
          el(
            "label",
            { class: "pill-switch", for: "cfg-allow-perf-batt" },
            el("input", {
              type: "checkbox",
              class: "pill-switch__input",
              id: "cfg-allow-perf-batt",
              "data-cfg": "allow_performance_on_battery",
              checked: cfg.allow_performance_on_battery,
            }),
            el("span", { class: "pill-switch__track", "aria-hidden": "true" }),
            el("span", { class: "pill-switch__label" }, t("automation.allowPerfBat"))
          )
        ),
        el(
          "div",
          { class: "setting-row" },
          el(
            "label",
            { class: "pill-switch", for: "cfg-allow-custom-low" },
            el("input", {
              type: "checkbox",
              class: "pill-switch__input",
              id: "cfg-allow-custom-low",
              "data-cfg": "allow_custom_on_low_wattage",
              checked: cfg.allow_custom_on_low_wattage,
            }),
            el("span", { class: "pill-switch__track", "aria-hidden": "true" }),
            el("span", { class: "pill-switch__label" }, t("automation.allowCustomLow"))
          )
        )
      ),
      el("div", { class: "note-lock" }, t("automation.customLockedNote")),
      el(
        "div",
        { class: "card__heading" },
        el("h3", { class: "card__title" }, t("automation.thermalThresholdsTitle")),
        el("p", { class: "card__subtitle" }, t("automation.thermalThresholdsSub"))
      ),
      el(
        "div",
        { class: "form-grid" },
        buildNumberFormField("tg-cpu-trigger", t("automation.fieldCpuTrigger"), "cpu_trigger_c", tg.cpu_trigger_c, 60, 110, 1),
        buildNumberFormField("tg-gpu-trigger", t("automation.fieldGpuTrigger"), "gpu_trigger_c", tg.gpu_trigger_c, 60, 105, 1),
        buildNumberFormField("tg-hysteresis", t("automation.fieldHysteresis"), "hysteresis_c", tg.hysteresis_c, 1, 30, 1),
        buildNumberFormField("tg-step-w", t("automation.fieldStepW"), "step_w", tg.step_w, 1, 50, 1),
        buildNumberFormField("tg-trigger-ms", t("automation.fieldTriggerMs"), "trigger_duration_ms", tg.trigger_duration_ms, 1000, 60000, 500),
        buildNumberFormField("tg-recovery-ms", t("automation.fieldRecoveryMs"), "recovery_duration_ms", tg.recovery_duration_ms, 1000, 120000, 1000),
        buildNumberFormField("tg-max-steps", t("automation.fieldMaxSteps"), "max_steps", tg.max_steps, 1, 5, 1)
      ),
      el(
        "div",
        {
          class: isMock ? "setting-row" : "setting-row hidden",
          "data-el": "sim-advanced-row",
        },
        el(
          "div",
          { class: "toggle-info" },
          el("span", { class: "toggle-title" }, t("automation.simRowTitle")),
          el("span", { class: "toggle-desc" }, t("automation.simRowDesc"))
        ),
        el(
          "button",
          { type: "button", class: "btn btn-pill", "data-action": "open-simulator" },
          t("automation.openSimulator")
        )
      )
    );

    this.root.querySelectorAll<HTMLInputElement>("input[data-cfg]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const key = inp.dataset.cfg!;
        if (inp.type === "checkbox") {
          if (key === "auto_switch_preset") this.configDraft.auto_switch_preset = inp.checked;
          if (key === "auto_switch_refresh_rate")
            this.configDraft.auto_switch_refresh_rate = inp.checked;
          if (key === "allow_performance_on_battery") {
            this.configDraft.allow_performance_on_battery = inp.checked;
            void this.saveConfig(false).then(() => showToast(t("automation.toastSaved")));
            return;
          }
          if (key === "allow_custom_on_low_wattage") {
            this.configDraft.allow_custom_on_low_wattage = inp.checked;
            void this.saveConfig(false).then(() => showToast(t("automation.toastSaved")));
            return;
          }
        } else if (key === "power_source_debounce_ms") {
          this.configDraft.power_source_debounce_ms = Math.max(0, Math.round(Number(inp.value) || 0));
        }
        this.syncDirtyIndicator();
      });
    });

    this.root.querySelectorAll<HTMLInputElement>("input[data-notif]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const key = inp.dataset.notif as keyof NotificationConfig;
        this.configDraft.notifications[key] = inp.checked;
        if (key === "enabled") {
          this.root
            ?.querySelector<HTMLElement>('[data-el="notif-sublist"]')
            ?.classList.toggle("hidden", !inp.checked);
        }
        this.syncDirtyIndicator();
      });
    });

    this.root.querySelectorAll<HTMLInputElement>("input[data-tg]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const key = inp.dataset.tg!;
        if (key === "enabled") {
          this.configDraft.thermal_guard.enabled = inp.checked;
          this.syncDirtyIndicator();
          return;
        }
        const num = Number(inp.value);
        if (!Number.isFinite(num)) return;
        if (key === "cpu_trigger_c") this.configDraft.thermal_guard.cpu_trigger_c = num;
        if (key === "gpu_trigger_c") this.configDraft.thermal_guard.gpu_trigger_c = num;
        if (key === "hysteresis_c") this.configDraft.thermal_guard.hysteresis_c = num;
        if (key === "step_w") this.configDraft.thermal_guard.step_w = Math.max(1, Math.round(num));
        if (key === "trigger_duration_ms")
          this.configDraft.thermal_guard.trigger_duration_ms = Math.max(0, Math.round(num));
        if (key === "recovery_duration_ms")
          this.configDraft.thermal_guard.recovery_duration_ms = Math.max(0, Math.round(num));
        if (key === "max_steps")
          this.configDraft.thermal_guard.max_steps = Math.max(1, Math.round(num));
        this.syncDirtyIndicator();
      });
    });

    this.root.querySelectorAll<HTMLInputElement>("input[data-hw-toggle]").forEach((inp) => {
      inp.addEventListener("change", () => {
        const toggle = inp.dataset.hwToggle as Toggle;
        void this.setHardwareToggle(toggle, inp.checked);
      });
    });

    this.root
      .querySelector<HTMLButtonElement>('[data-action="open-simulator"]')
      ?.addEventListener("click", () => {
        store.setState({ activeTab: "debug" });
      });
  }

  private buildMergedConfig(draft: AppConfig): AppConfig {
    const state = store.getState();
    const latest = state.config;
    const ds = state.deviceState;
    const base = latest ? structuredClone(latest) : cloneConfig(draft);
    const clonedDraft = cloneConfig(draft);
    return {
      ...base,
      allow_performance_on_battery: clonedDraft.allow_performance_on_battery,
      allow_custom_on_low_wattage: clonedDraft.allow_custom_on_low_wattage,
      auto_switch_preset: clonedDraft.auto_switch_preset,
      auto_switch_refresh_rate: clonedDraft.auto_switch_refresh_rate,
      power_source_debounce_ms: clonedDraft.power_source_debounce_ms,
      thermal_guard: clonedDraft.thermal_guard,
      automation: clonedDraft.automation,
      quick_actions: clonedDraft.quick_actions,
      notifications: clonedDraft.notifications,
      mini_fan_curve: ds ? ds.toggles.mini_fan_curve : base.mini_fan_curve,
      keyboard_backlight: ds ? ds.keyboard_backlight : base.keyboard_backlight,
    };
  }

  private async runRuleNow(ruleId: string): Promise<void> {
    if (this.runningRuleId) return;
    this.runningRuleId = ruleId;
    this.update(store.getState());
    try {
      const state = store.getState();
      if (this.configDraft && (!state.config || this.isConfigDraftDirty(state))) {
        await this.saveConfig(false);
      }
      const outcome = await api.runAutomationRule(ruleId);
      store.setState({ deviceState: outcome.state });
      const warn = outcome.skipped_steps > 0 || outcome.warnings.length > 0;
      const summaryParts = [t("automation.outcomeSummary", { applied: outcome.applied_steps })];
      if (outcome.skipped_steps > 0) {
        summaryParts.push(t("automation.outcomeSkipped", { skipped: outcome.skipped_steps }));
      }
      if (outcome.warnings.length > 0) {
        const friendlyWarnings = Array.from(
          new Set(outcome.warnings.map((w) => locWarningMsg(w)))
        );
        summaryParts.push(friendlyWarnings.join(" "));
      }
      this.ruleOutcomes.set(outcome.rule_id, {
        text: summaryParts.join(" "),
        warn,
      });
      this.renderRuleCards();
      showToast(
        warn
          ? t("automation.toastRuleWarn", {
              applied: outcome.applied_steps,
              skipped: outcome.skipped_steps,
            })
          : t("automation.toastRuleOk", { applied: outcome.applied_steps }),
        warn ? "warn" : "success"
      );
    } catch (err) {
      this.ruleOutcomes.set(ruleId, {
        text: String(err),
        warn: true,
      });
      this.renderRuleCards();
      store.addWarning("AutomationRunError", String(err));
      showToast(t("automation.toastRuleErr"), "error");
    } finally {
      this.runningRuleId = null;
      this.update(store.getState());
    }
  }

  private async runQuickActionNow(qaId: string): Promise<void> {
    if (this.runningQuickActionId) return;
    this.runningQuickActionId = qaId;
    this.update(store.getState());
    try {
      const state = store.getState();
      if (this.configDraft && (!state.config || this.isConfigDraftDirty(state))) {
        await this.saveConfig(false);
      }
      const outcome = await api.runQuickAction(qaId);
      store.setState({ deviceState: outcome.state });
      const warn = outcome.skipped_steps > 0 || outcome.warnings.length > 0;
      const summaryParts = [t("automation.outcomeSummary", { applied: outcome.applied_steps })];
      if (outcome.skipped_steps > 0) {
        summaryParts.push(t("automation.outcomeSkipped", { skipped: outcome.skipped_steps }));
      }
      if (outcome.warnings.length > 0) {
        const friendlyWarnings = Array.from(
          new Set(outcome.warnings.map((w) => locWarningMsg(w)))
        );
        summaryParts.push(friendlyWarnings.join(" "));
      }
      this.qaOutcomes.set(outcome.quick_action_id, {
        text: summaryParts.join(" "),
        warn,
      });
      this.renderQuickActions();
      showToast(
        warn
          ? t("automation.toastQaWarn", {
              applied: outcome.applied_steps,
              skipped: outcome.skipped_steps,
            })
          : t("automation.toastQaOk", { applied: outcome.applied_steps }),
        warn ? "warn" : "success"
      );
    } catch (err) {
      this.qaOutcomes.set(qaId, {
        text: String(err),
        warn: true,
      });
      this.renderQuickActions();
      store.addWarning("QuickActionError", String(err));
      showToast(t("automation.toastQaErr"), "error");
    } finally {
      this.runningQuickActionId = null;
      this.update(store.getState());
    }
  }

  private async setHardwareToggle(toggle: Toggle, on: boolean): Promise<void> {
    if (this.busyToggle) return;
    this.busyToggle = true;
    try {
      const outcome = await api.setToggle(toggle, on);
      applyCommandOutcome(outcome);
    } catch (err) {
      store.addWarning("ToggleError", String(err));
    } finally {
      this.busyToggle = false;
      this.update(store.getState());
    }
  }

  private async setBacklight(level: KeyboardBacklight): Promise<void> {
    try {
      const outcome = await api.setKeyboardBacklight(level);
      applyCommandOutcome(outcome);
      if (this.configDraft) {
        this.configDraft.keyboard_backlight = outcome.state.keyboard_backlight;
      }
      const cfg = store.getState().config;
      if (cfg) {
        store.setState({
          config: { ...cfg, keyboard_backlight: outcome.state.keyboard_backlight },
        });
      }
    } catch (err) {
      store.addWarning("BacklightError", String(err));
    }
  }

  private async saveConfig(rerender = true): Promise<void> {
    if (!this.configDraft) return;
    try {
      const merged = this.buildMergedConfig(this.configDraft);
      const saved = await api.updateConfig(merged);
      this.configDraft = cloneConfig(saved);
      store.setState({ config: saved });
      if (rerender) {
        this.renderAllForms();
        showToast(t("automation.toastSaved"));
      }
      this.syncDirtyIndicator(store.getState());
    } catch (err) {
      store.addWarning("ConfigSaveError", String(err));
      showToast(t("automation.toastSaveErr"), "error");
      throw err;
    }
  }

  private async reloadConfig(): Promise<void> {
    try {
      const cfg = await api.getConfig();
      this.configDraft = cloneConfig(cfg);
      this.ruleOutcomes.clear();
      this.qaOutcomes.clear();
      store.setState({ config: cfg });
      this.renderAllForms();
      this.syncDirtyIndicator();
      showToast(t("automation.toastReset"));
    } catch (err) {
      store.addWarning("ConfigReloadError", String(err));
      showToast(t("automation.toastReloadErr"), "error");
    }
  }
}
