import { api } from "../api";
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
  Toggle,
} from "../bindings";
import {
  ALL_TOGGLES,
  applyCommandOutcome,
  canonicalJson,
  escapeHtml,
  humanAutomationActionKind,
  humanAutomationTrigger,
  humanGpuMode,
  humanKeyboardLight,
  humanPresetName,
  humanToggle,
  humanTriggerKindLabel,
  humanWarningMessage,
  isToggleSupported,
  triggerKindOf,
  type AutomationActionKind,
  type AutomationTriggerKind,
} from "../humanize";
import { store, type StoreState } from "../store";
import { showToast } from "../toast";

function automationComparableSlice(cfg: AppConfig) {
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

function renderDisplayOrderHint(actions: AutomationAction[]): string {
  const resIdx = actions.findIndex(
    (a) => typeof a === "object" && a !== null && "DisplayResolution" in a
  );
  const hzIdx = actions.findIndex(
    (a) => typeof a === "object" && a !== null && "DisplayRefreshRate" in a
  );
  const scaleIdx = actions.findIndex(
    (a) => typeof a === "object" && a !== null && "DisplayScale" in a
  );
  if (resIdx === -1 && hzIdx === -1 && scaleIdx === -1) {
    return "";
  }

  const outOfOrder: string[] = [];
  if (resIdx !== -1) {
    if (hzIdx !== -1 && hzIdx < resIdx) {
      outOfOrder.push("Refresh Rate");
    }
    if (scaleIdx !== -1 && scaleIdx < resIdx) {
      outOfOrder.push("Display Scale");
    }
  }

  if (outOfOrder.length > 0) {
    return `<div class="note-callout note-callout--warn display-order-hint" role="alert">Recommended order: <strong>Display Resolution → Refresh Rate → Display Scale</strong>. Move <strong>${outOfOrder.join(" and ")}</strong> after Display Resolution so changing resolution doesn't overwrite it.</div>`;
  }

  return `<div class="note-callout display-order-hint">Recommended order: <strong>Display Resolution → Refresh Rate → Display Scale</strong> (changing resolution first prevents overwriting your refresh rate or scale).</div>`;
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

const ALL_ACTION_KINDS: Array<{ kind: AutomationActionKind; label: string }> = [
  { kind: "PowerMode", label: "Power Mode" },
  { kind: "ApplyPreset", label: "Apply Preset" },
  { kind: "SetToggle", label: "Hardware Toggle" },
  { kind: "DisplayBrightness", label: "Display Brightness" },
  { kind: "DisplayResolution", label: "Display Resolution" },
  { kind: "DisplayScale", label: "Display Scale" },
  { kind: "DisplayRefreshRate", label: "Refresh Rate" },
  { kind: "GpuMode", label: "Graphics Mode" },
  { kind: "KeyboardLight", label: "Keyboard Light" },
  { kind: "Delay", label: "Wait / Delay (ms)" },
  { kind: "DeactivateGpu", label: "Kill / Sleep dGPU" },
  { kind: "Notify", label: "Desktop Notification" },
  { kind: "RunCommand", label: "Run App / Command" },
  { kind: "TurnOffDisplay", label: "Turn Off Screen" },
  { kind: "AudioMute", label: "Mute / Unmute Audio" },
];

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
  if (action === "DeactivateGpu" || action === "TurnOffDisplay") return action;
  if ("PowerMode" in action) return { PowerMode: { ...action.PowerMode } };
  if ("ApplyPreset" in action) return { ApplyPreset: { ...action.ApplyPreset } };
  if ("SetToggle" in action) return { SetToggle: { ...action.SetToggle } };
  if ("DisplayBrightness" in action) return { DisplayBrightness: { ...action.DisplayBrightness } };
  if ("DisplayResolution" in action) return { DisplayResolution: { ...action.DisplayResolution } };
  if ("DisplayScale" in action) return { DisplayScale: { ...action.DisplayScale } };
  if ("DisplayRefreshRate" in action) return { DisplayRefreshRate: { ...action.DisplayRefreshRate } };
  if ("GpuMode" in action) return { GpuMode: { ...action.GpuMode } };
  if ("KeyboardLight" in action) return { KeyboardLight: { ...action.KeyboardLight } };
  if ("Delay" in action) return { Delay: { ...action.Delay } };
  if ("Notify" in action) return { Notify: { ...action.Notify } };
  if ("RunCommand" in action) {
    return { RunCommand: { command: action.RunCommand.command, args: [...action.RunCommand.args] } };
  }
  return { AudioMute: { ...action.AudioMute } };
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

function defaultTriggerForKind(kind: AutomationTriggerKind): AutomationTrigger {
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

function defaultActionForKind(
  kind: AutomationActionKind,
  caps: Capabilities | null,
  onAc = true
): AutomationAction {
  switch (kind) {
    case "PowerMode":
      return { PowerMode: { mode: onAc ? "Balanced" : "Quiet" } };
    case "ApplyPreset":
      return { ApplyPreset: { preset_id: onAc ? "Full300W" : "BatterySaver" } };
    case "SetToggle":
      return { SetToggle: { toggle: firstSupportedToggle(caps), enabled: true } };
    case "DisplayBrightness":
      return { DisplayBrightness: { percent: onAc ? 80 : 50 } };
    case "DisplayResolution":
      return { DisplayResolution: { width: 2560, height: 1600 } };
    case "DisplayScale":
      return { DisplayScale: { percent: onAc ? 150 : 125 } };
    case "DisplayRefreshRate":
      return { DisplayRefreshRate: { hz: onAc ? 165 : 60 } };
    case "GpuMode":
      return { GpuMode: { mode: onAc ? "Hybrid" : "HybridIgpuOnly" } };
    case "KeyboardLight":
      return { KeyboardLight: { level: onAc ? "Low" : "Off" } };
    case "Delay":
      return { Delay: { ms: 500 } };
    case "DeactivateGpu":
      return "DeactivateGpu";
    case "Notify":
      return { Notify: { title: "Legion Ctl", body: "Automation step completed" } };
    case "RunCommand":
      return { RunCommand: { command: "/usr/bin/notify-send", args: ["Legion Ctl"] } };
    case "TurnOffDisplay":
      return "TurnOffDisplay";
    case "AudioMute":
      return { AudioMute: { muted: true } };
  }
}

function isAcTrigger(trigger: AutomationTrigger): boolean {
  return (
    trigger === "AcConnected" ||
    trigger === "AcFullConnected" ||
    trigger === "AcLowWattageConnected"
  );
}

function triggerIconSvg(trigger: AutomationTrigger): string {
  const kind = triggerKindOf(trigger);
  if (kind === "AcConnected" || kind === "AcFullConnected" || kind === "AcLowWattageConnected") {
    return `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <path d="M9 3v4M15 3v4M7 7h10v4a5 5 0 0 1-5 5 5 5 0 0 1-5-5V7ZM12 16v5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
    </svg>`;
  }
  if (kind === "OnResume") {
    return `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <path d="M12 3v3M12 18v3M4.2 7.5l2.6 1.5M17.2 15l2.6 1.5M3 12h3M18 12h3" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
      <circle cx="12" cy="12" r="3.5" stroke="currentColor" stroke-width="1.8" />
    </svg>`;
  }
  if (kind === "ExternalDisplayConnected" || kind === "ExternalDisplayDisconnected") {
    return `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <rect x="3" y="4.5" width="18" height="12" rx="2" stroke="currentColor" stroke-width="1.8" />
      <path d="M8.5 20h7M12 16.5V20" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
    </svg>`;
  }
  if (kind === "ProcessStarted" || kind === "ProcessStopped") {
    return `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <rect x="3.5" y="4.5" width="17" height="15" rx="2.5" stroke="currentColor" stroke-width="1.8" />
      <path d="M8 10l3 2.5L8 15M13 15h3.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
    </svg>`;
  }
  return `<svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
    <rect x="3" y="7" width="16" height="10" rx="2" stroke="currentColor" stroke-width="1.8" />
    <path d="M21 10v4M7 10.5v3M11 10.5v3" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
  </svg>`;
}

function chevronSvg(): string {
  return `<svg class="automation-rule-card__chevron" viewBox="0 0 20 20" fill="none" aria-hidden="true">
    <path d="M5.5 7.5L10 12l4.5-4.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
  </svg>`;
}

function toggleStateFromDevice(state: StoreState, toggle: Toggle): boolean {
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
  }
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

  mount(root: HTMLElement): void {
    this.root = root;
    this.lastCapsKey = "";

    root.innerHTML = `
      <section class="bento-card" aria-labelledby="auto-master-title">
        <div class="card__header">
          <div class="card__heading">
            <h2 class="card__title" id="auto-master-title">Power &amp; Display Automation</h2>
            <p class="card__subtitle">Run ordered power, display, GPU, and hardware actions on triggers</p>
          </div>
          <div class="row-actions">
            <span class="badge badge--warm hidden" data-el="auto-dirty">Unsaved edits</span>
            <label class="pill-switch" for="cfg-automation-enabled">
              <input
                type="checkbox"
                class="pill-switch__input"
                id="cfg-automation-enabled"
                data-el="automation-master-switch"
              />
              <span class="pill-switch__track" aria-hidden="true"></span>
              <span class="pill-switch__label">Enable Automation</span>
            </label>
          </div>
        </div>

        <div class="card__body">
          <div class="row-actions">
            <button type="button" class="btn btn-charcoal" data-action="save-config">Save Settings</button>
            <button type="button" class="btn btn-pill" data-action="add-rule">+ Add Rule</button>
            <button type="button" class="btn btn-pill" data-action="reload-config">Reset</button>
          </div>
        </div>
      </section>

      <div class="setting-list" data-el="automation-rules-wrap">
        <div class="note-callout">Waiting for automation rules...</div>
      </div>

      <!-- Quick Actions Card -->
      <section class="bento-card" aria-labelledby="auto-qa-title">
        <div class="card__header">
          <div class="card__heading">
            <h2 class="card__title" id="auto-qa-title">Quick Actions</h2>
            <p class="card__subtitle">One-click manual pipelines available here, in the Overview preset menu, and from the tray</p>
          </div>
          <button type="button" class="btn btn-sm btn-charcoal" data-action="add-quick-action">+ Add Quick Action</button>
        </div>
        <div class="card__body">
          <div class="setting-list" data-el="quick-actions-wrap">
            <div class="note-callout">Waiting for quick actions...</div>
          </div>
        </div>
      </section>

      <div class="bento-2col">
        <section class="bento-card" aria-labelledby="auto-kbd-title">
          <div class="card__header">
            <div class="card__heading">
              <h2 class="card__title" id="auto-kbd-title">Keyboard Light</h2>
              <p class="card__subtitle">Adjust white backlight brightness for the built-in keyboard</p>
            </div>
            <span class="badge badge--neutral" data-el="kbd-badge">--</span>
          </div>
          <div class="card__body">
            <div class="segmented-track" data-el="kbd-buttons" role="group" aria-label="Keyboard Light Brightness">
              <button type="button" class="btn btn-option" data-kbd="Off" aria-pressed="false">Off</button>
              <button type="button" class="btn btn-option" data-kbd="Low" aria-pressed="false">Dim</button>
              <button type="button" class="btn btn-option" data-kbd="High" aria-pressed="false">Bright</button>
            </div>
            <p class="card__subtitle" data-el="kbd-status" role="status" aria-live="polite">
              Waiting for keyboard light status
            </p>
          </div>
        </section>

        <section class="bento-card" aria-labelledby="auto-everyday-title">
          <div class="card__header">
            <div class="card__heading">
              <h2 class="card__title" id="auto-everyday-title">Hardware &amp; Protection</h2>
              <p class="card__subtitle">Supported hardware switches, cooling protection, and desktop alerts</p>
            </div>
          </div>
          <div class="card__body">
            <div class="setting-list" data-el="everyday-form">
              <div class="note-callout">Waiting for hardware settings...</div>
            </div>
          </div>
        </section>
      </div>

      <details class="advanced-drawer" data-el="auto-advanced-drawer">
        <summary class="advanced-drawer__summary">Advanced</summary>
        <div class="advanced-drawer__content" data-el="advanced-form">
          <div class="note-callout">Waiting for advanced settings...</div>
        </div>
      </details>
    `;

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
      .querySelector<HTMLButtonElement>('[data-action="add-quick-action"]')
      ?.addEventListener("click", () => this.addQuickAction());
  }

  update(state: StoreState): void {
    if (!this.root) return;

    const capsKey = JSON.stringify(state.capabilities ?? null);
    const capsChanged = capsKey !== this.lastCapsKey;

    if (!this.configDraft && state.config) {
      this.configDraft = cloneConfig(state.config);
      this.lastCapsKey = capsKey;
      this.renderAllForms();
    } else if (this.configDraft && capsChanged) {
      this.lastCapsKey = capsKey;
      this.renderAllForms();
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
      const nextBadge = level ? humanKeyboardLight(level) : "--";
      if (kbdBadge.textContent !== nextBadge) {
        kbdBadge.textContent = nextBadge;
      }
      kbdBadge.className = level && level !== "Off" ? "badge badge--sage" : "badge badge--neutral";
    }

    const kbdStatus = this.root.querySelector<HTMLElement>('[data-el="kbd-status"]');
    if (kbdStatus) {
      const nextStatus = level
        ? `Keyboard light is ${humanKeyboardLight(level).toLowerCase()}`
        : "Waiting for keyboard light status";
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
      name: `Quick Action ${idx}`,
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

  private renderActionControlHtml(
    scope: "rule" | "qa",
    ownerIdx: number,
    stepIdx: number,
    action: AutomationAction
  ): string {
    const attrs = `data-scope="${scope}" data-owner-idx="${ownerIdx}" data-step-idx="${stepIdx}"`;
    const caps = store.getState().capabilities;

    if (action === "DeactivateGpu") {
      return `<span class="badge badge--neutral">Sleeps or kills zombie dGPU (skips if off)</span>`;
    }
    if (action === "TurnOffDisplay") {
      return `<span class="badge badge--neutral">Turns off display</span>`;
    }
    if ("PowerMode" in action) {
      const modes: PowerMode[] = ["Quiet", "Balanced", "Performance", "Custom"];
      return `
        <select ${attrs} data-action-val="PowerMode" aria-label="Step ${stepIdx + 1} Power Mode">
          ${modes
            .map(
              (m) =>
                `<option value="${m}" ${action.PowerMode.mode === m ? "selected" : ""}>${m}</option>`
            )
            .join("")}
        </select>
      `;
    }
    if ("ApplyPreset" in action) {
      const presets: PresetId[] = ["Full300W", "C245W", "Soft170W", "C140W", "BatterySaver"];
      return `
        <select ${attrs} data-action-val="ApplyPreset" aria-label="Step ${stepIdx + 1} Preset">
          ${presets
            .map(
              (p) =>
                `<option value="${p}" ${action.ApplyPreset.preset_id === p ? "selected" : ""}>${humanPresetName(p)}</option>`
            )
            .join("")}
        </select>
      `;
    }
    if ("SetToggle" in action) {
      const currentToggle = action.SetToggle.toggle;
      const supported = ALL_TOGGLES.filter(
        (t) => isToggleSupported(t, caps) || t === currentToggle
      );
      return `
        <select ${attrs} data-action-val="SetToggleName" aria-label="Step ${stepIdx + 1} Hardware Toggle">
          ${supported
            .map(
              (t) =>
                `<option value="${t}" ${currentToggle === t ? "selected" : ""}>${escapeHtml(humanToggle(t).label)}</option>`
            )
            .join("")}
        </select>
        <select ${attrs} data-action-val="SetToggleEnabled" aria-label="Step ${stepIdx + 1} Toggle State">
          <option value="true" ${action.SetToggle.enabled ? "selected" : ""}>On</option>
          <option value="false" ${!action.SetToggle.enabled ? "selected" : ""}>Off</option>
        </select>
      `;
    }
    if ("DisplayBrightness" in action) {
      return `
        <input
          type="number"
          min="0"
          max="100"
          step="5"
          value="${action.DisplayBrightness.percent}"
          ${attrs}
          data-action-val="DisplayBrightness"
          aria-label="Step ${stepIdx + 1} Brightness Percentage"
        />
        <span class="unit-label">%</span>
      `;
    }
    if ("DisplayResolution" in action) {
      const curKey = `${action.DisplayResolution.width}x${action.DisplayResolution.height}`;
      const hasPreset = COMMON_RESOLUTIONS.some(
        (r) => `${r.width}x${r.height}` === curKey
      );
      const options = hasPreset
        ? COMMON_RESOLUTIONS
        : [
            {
              width: action.DisplayResolution.width,
              height: action.DisplayResolution.height,
              label: `${action.DisplayResolution.width} x ${action.DisplayResolution.height}`,
            },
            ...COMMON_RESOLUTIONS,
          ];
      return `
        <select ${attrs} data-action-val="DisplayResolution" aria-label="Step ${stepIdx + 1} Resolution">
          ${options
            .map((r) => {
              const key = `${r.width}x${r.height}`;
              return `<option value="${key}" ${curKey === key ? "selected" : ""}>${r.label}</option>`;
            })
            .join("")}
        </select>
      `;
    }
    if ("DisplayScale" in action) {
      const cur = action.DisplayScale.percent;
      const options = COMMON_SCALES.includes(cur)
        ? COMMON_SCALES
        : [cur, ...COMMON_SCALES].sort((a, b) => a - b);
      return `
        <select ${attrs} data-action-val="DisplayScale" aria-label="Step ${stepIdx + 1} Display Scale">
          ${options
            .map((s) => `<option value="${s}" ${cur === s ? "selected" : ""}>${s}%</option>`)
            .join("")}
        </select>
      `;
    }
    if ("DisplayRefreshRate" in action) {
      const cur = action.DisplayRefreshRate.hz;
      const options = COMMON_REFRESH_RATES.includes(cur)
        ? COMMON_REFRESH_RATES
        : [cur, ...COMMON_REFRESH_RATES].sort((a, b) => a - b);
      return `
        <select ${attrs} data-action-val="DisplayRefreshRate" aria-label="Step ${stepIdx + 1} Refresh Rate">
          ${options
            .map((hz) => `<option value="${hz}" ${cur === hz ? "selected" : ""}>${hz} Hz</option>`)
            .join("")}
        </select>
      `;
    }
    if ("GpuMode" in action) {
      const modes: GpuWorkingMode[] = ["Hybrid", "HybridIgpuOnly", "DedicatedGpu"];
      return `
        <select ${attrs} data-action-val="GpuMode" aria-label="Step ${stepIdx + 1} Graphics Mode">
          ${modes
            .map(
              (m) =>
                `<option value="${m}" ${action.GpuMode.mode === m ? "selected" : ""}>${humanGpuMode(m)}</option>`
            )
            .join("")}
        </select>
      `;
    }
    if ("KeyboardLight" in action) {
      const levels: KeyboardBacklight[] = ["Off", "Low", "High"];
      return `
        <select ${attrs} data-action-val="KeyboardLight" aria-label="Step ${stepIdx + 1} Keyboard Light">
          ${levels
            .map(
              (lvl) =>
                `<option value="${lvl}" ${action.KeyboardLight.level === lvl ? "selected" : ""}>${humanKeyboardLight(lvl)}</option>`
            )
            .join("")}
        </select>
      `;
    }
    if ("Delay" in action) {
      return `
        <input
          type="number"
          min="0"
          max="30000"
          step="100"
          value="${action.Delay.ms}"
          ${attrs}
          data-action-val="Delay"
          aria-label="Step ${stepIdx + 1} Delay Milliseconds"
        />
        <span class="unit-label">ms</span>
      `;
    }
    if ("Notify" in action) {
      return `
        <div class="action-inline-inputs">
          <input
            type="text"
            value="${escapeHtml(action.Notify.title)}"
            placeholder="Title"
            ${attrs}
            data-action-val="NotifyTitle"
            aria-label="Step ${stepIdx + 1} Notification Title"
          />
          <input
            type="text"
            value="${escapeHtml(action.Notify.body)}"
            placeholder="Message"
            ${attrs}
            data-action-val="NotifyBody"
            aria-label="Step ${stepIdx + 1} Notification Message"
          />
        </div>
      `;
    }
    if ("RunCommand" in action) {
      return `
        <div class="action-inline-inputs">
          <input
            type="text"
            value="${escapeHtml(action.RunCommand.command)}"
            placeholder="Command path"
            ${attrs}
            data-action-val="RunCommandCmd"
            aria-label="Step ${stepIdx + 1} Command"
          />
          <input
            type="text"
            value="${escapeHtml(action.RunCommand.args.join(" "))}"
            placeholder="Args (space-separated)"
            ${attrs}
            data-action-val="RunCommandArgs"
            aria-label="Step ${stepIdx + 1} Command Arguments"
          />
        </div>
      `;
    }
    return `
      <select ${attrs} data-action-val="AudioMute" aria-label="Step ${stepIdx + 1} Audio Mute">
        <option value="true" ${action.AudioMute.muted ? "selected" : ""}>Mute Audio</option>
        <option value="false" ${!action.AudioMute.muted ? "selected" : ""}>Unmute Audio</option>
      </select>
    `;
  }

  private renderStepsListHtml(
    scope: "rule" | "qa",
    ownerIdx: number,
    actions: AutomationAction[],
    batteryTrigger = false
  ): string {
    const stepCount = actions.length;
    if (stepCount === 0) {
      return `<div class="note-callout">No actions in this sequence yet. Click + Add Action to add one.</div>`;
    }
    return actions
      .map((action, stepIdx) => {
        const info = humanAutomationActionKind(action);
        const customOnBattery =
          batteryTrigger &&
          typeof action === "object" &&
          "PowerMode" in action &&
          action.PowerMode.mode === "Custom";
        return `
          <div class="automation-step-row">
            <div class="automation-step-row__main">
              <span class="automation-step-row__index">${stepIdx + 1}</span>
              <div class="automation-step-row__copy">
                <select
                  class="automation-step-row__kind-select"
                  data-scope="${scope}"
                  data-owner-idx="${ownerIdx}"
                  data-step-idx="${stepIdx}"
                  data-action-kind
                  aria-label="Step ${stepIdx + 1} action type"
                >
                  ${ALL_ACTION_KINDS.map(
                    (k) =>
                      `<option value="${k.kind}" ${k.kind === info.kind ? "selected" : ""}>${k.label}</option>`
                  ).join("")}
                </select>
                <span class="automation-step-row__desc">${escapeHtml(info.description)}</span>
                ${
                  customOnBattery
                    ? `<span class="automation-step-row__note">Custom mode stays locked on battery to protect firmware, so this step will be skipped.</span>`
                    : ""
                }
              </div>
            </div>

            <div class="automation-step-row__controls">
              ${this.renderActionControlHtml(scope, ownerIdx, stepIdx, action)}
              <button
                type="button"
                class="btn btn-sm"
                data-move-step="up"
                data-scope="${scope}"
                data-owner-idx="${ownerIdx}"
                data-step-idx="${stepIdx}"
                aria-label="Move step ${stepIdx + 1} up"
                ${stepIdx === 0 ? "disabled" : ""}
              >Up</button>
              <button
                type="button"
                class="btn btn-sm"
                data-move-step="down"
                data-scope="${scope}"
                data-owner-idx="${ownerIdx}"
                data-step-idx="${stepIdx}"
                aria-label="Move step ${stepIdx + 1} down"
                ${stepIdx === stepCount - 1 ? "disabled" : ""}
              >Down</button>
              <button
                type="button"
                class="btn btn-ghost automation-step-row__remove"
                data-remove-step
                data-scope="${scope}"
                data-owner-idx="${ownerIdx}"
                data-step-idx="${stepIdx}"
                aria-label="Remove step ${stepIdx + 1}"
                title="Remove step"
              >&times;</button>
            </div>
          </div>
        `;
      })
      .join("");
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

    container.querySelectorAll<HTMLSelectElement | HTMLInputElement>("[data-action-val]").forEach((el) => {
      el.addEventListener("change", () => {
        const ownerIdx = Number(el.dataset.ownerIdx);
        const stepIdx = Number(el.dataset.stepIdx);
        const actions = getActions(ownerIdx);
        if (!actions || !actions[stepIdx]) return;
        const cur = actions[stepIdx];
        const valKind = el.dataset.actionVal ?? "";

        if (valKind === "PowerMode") {
          actions[stepIdx] = { PowerMode: { mode: el.value as PowerMode } };
          rerender();
        } else if (valKind === "ApplyPreset") {
          actions[stepIdx] = { ApplyPreset: { preset_id: el.value as PresetId } };
        } else if (valKind === "SetToggleName") {
          const enabled =
            typeof cur === "object" && "SetToggle" in cur ? cur.SetToggle.enabled : true;
          actions[stepIdx] = { SetToggle: { toggle: el.value as Toggle, enabled } };
        } else if (valKind === "SetToggleEnabled") {
          const toggle =
            typeof cur === "object" && "SetToggle" in cur
              ? cur.SetToggle.toggle
              : firstSupportedToggle(store.getState().capabilities);
          actions[stepIdx] = { SetToggle: { toggle, enabled: el.value === "true" } };
        } else if (valKind === "DisplayBrightness") {
          const val = Math.max(0, Math.min(100, Math.round(Number(el.value) || 0)));
          el.value = String(val);
          actions[stepIdx] = { DisplayBrightness: { percent: val } };
        } else if (valKind === "DisplayResolution") {
          const [wStr, hStr] = el.value.split("x");
          const width = Math.max(1, Number(wStr) || 2560);
          const height = Math.max(1, Number(hStr) || 1600);
          actions[stepIdx] = { DisplayResolution: { width, height } };
        } else if (valKind === "DisplayScale") {
          const percent = Math.max(50, Math.min(300, Math.round(Number(el.value) || 150)));
          actions[stepIdx] = { DisplayScale: { percent } };
        } else if (valKind === "DisplayRefreshRate") {
          const hz = Math.max(1, Math.min(500, Math.round(Number(el.value) || 165)));
          actions[stepIdx] = { DisplayRefreshRate: { hz } };
        } else if (valKind === "GpuMode") {
          actions[stepIdx] = { GpuMode: { mode: el.value as GpuWorkingMode } };
        } else if (valKind === "KeyboardLight") {
          actions[stepIdx] = { KeyboardLight: { level: el.value as KeyboardBacklight } };
        } else if (valKind === "Delay") {
          const ms = Math.max(0, Math.min(30000, Math.round(Number(el.value) || 0)));
          el.value = String(ms);
          actions[stepIdx] = { Delay: { ms } };
        } else if (valKind === "NotifyTitle") {
          const body = typeof cur === "object" && "Notify" in cur ? cur.Notify.body : "";
          actions[stepIdx] = { Notify: { title: el.value.trim() || "Legion Ctl", body } };
        } else if (valKind === "NotifyBody") {
          const title = typeof cur === "object" && "Notify" in cur ? cur.Notify.title : "Legion Ctl";
          actions[stepIdx] = { Notify: { title, body: el.value } };
        } else if (valKind === "RunCommandCmd") {
          const args = typeof cur === "object" && "RunCommand" in cur ? cur.RunCommand.args : [];
          actions[stepIdx] = { RunCommand: { command: el.value.trim(), args } };
        } else if (valKind === "RunCommandArgs") {
          const command =
            typeof cur === "object" && "RunCommand" in cur ? cur.RunCommand.command : "";
          const args = el.value
            .trim()
            .split(/\s+/)
            .filter((s) => s.length > 0);
          actions[stepIdx] = { RunCommand: { command, args } };
        } else if (valKind === "AudioMute") {
          actions[stepIdx] = { AudioMute: { muted: el.value === "true" } };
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

  private renderTriggerParamHtml(ruleIdx: number, trigger: AutomationTrigger): string {
    if (typeof trigger === "object" && "BatteryPercentBelow" in trigger) {
      return `
        <div class="trigger-param">
          <label class="form-label" for="rule-thresh-${ruleIdx}">Threshold</label>
          <input
            id="rule-thresh-${ruleIdx}"
            type="number"
            min="5"
            max="95"
            step="1"
            class="num-input-sm"
            data-trigger-threshold="${ruleIdx}"
            value="${trigger.BatteryPercentBelow.threshold}"
          />
          <span class="unit-label">%</span>
        </div>
      `;
    }
    if (typeof trigger === "object" && "BatteryPercentAbove" in trigger) {
      return `
        <div class="trigger-param">
          <label class="form-label" for="rule-thresh-${ruleIdx}">Threshold</label>
          <input
            id="rule-thresh-${ruleIdx}"
            type="number"
            min="5"
            max="95"
            step="1"
            class="num-input-sm"
            data-trigger-threshold="${ruleIdx}"
            value="${trigger.BatteryPercentAbove.threshold}"
          />
          <span class="unit-label">%</span>
        </div>
      `;
    }
    if (typeof trigger === "object" && "ProcessStarted" in trigger) {
      return `
        <div class="trigger-param">
          <label class="form-label" for="rule-proc-${ruleIdx}">App / Process</label>
          <input
            id="rule-proc-${ruleIdx}"
            type="text"
            placeholder="e.g. steam"
            data-trigger-process="${ruleIdx}"
            value="${escapeHtml(trigger.ProcessStarted.process_name)}"
          />
        </div>
      `;
    }
    if (typeof trigger === "object" && "ProcessStopped" in trigger) {
      return `
        <div class="trigger-param">
          <label class="form-label" for="rule-proc-${ruleIdx}">App / Process</label>
          <input
            id="rule-proc-${ruleIdx}"
            type="text"
            placeholder="e.g. steam"
            data-trigger-process="${ruleIdx}"
            value="${escapeHtml(trigger.ProcessStopped.process_name)}"
          />
        </div>
      `;
    }
    return "";
  }

  private renderRuleCards(): void {
    if (!this.root) return;
    const wrap = this.root.querySelector<HTMLElement>('[data-el="automation-rules-wrap"]');
    if (!wrap) return;

    const cfg = this.configDraft;
    if (!cfg) {
      wrap.innerHTML = `<div class="note-callout">Waiting for automation rules...</div>`;
      return;
    }

    const openStates = new Map<string, boolean>();
    wrap.querySelectorAll<HTMLDetailsElement>("[data-rule-card]").forEach((el) => {
      if (el.dataset.ruleCard) {
        openStates.set(el.dataset.ruleCard, el.open);
      }
    });

    const connected = store.getState().connected;
    if (cfg.automation.rules.length === 0) {
      wrap.innerHTML = `<div class="note-callout">No automation rules yet. Click + Add Rule to create one.</div>`;
      return;
    }

    wrap.innerHTML = cfg.automation.rules
      .map((rule, ruleIdx) => {
        const isOpen = openStates.get(rule.id) ?? ruleIdx < 2;
        const stepCount = rule.actions.length;
        const outcome = this.ruleOutcomes.get(rule.id);
        const tKind = triggerKindOf(rule.trigger);

        return `
        <details class="automation-rule-card" data-rule-card="${escapeHtml(rule.id)}" ${isOpen ? "open" : ""}>
          <summary class="automation-rule-card__summary">
            <div class="automation-rule-card__title-wrap">
              <span class="automation-rule-card__icon">${triggerIconSvg(rule.trigger)}</span>
              <div class="card__heading">
                <span class="card__title">${escapeHtml(humanAutomationTrigger(rule.trigger))}</span>
                <span class="card__subtitle tabular">${stepCount} step${stepCount === 1 ? "" : "s"}</span>
              </div>
            </div>
            <div class="automation-rule-card__meta">
              <label class="pill-switch" data-rule-switch-wrap>
                <input
                  type="checkbox"
                  class="pill-switch__input"
                  data-rule-enabled="${ruleIdx}"
                  ${rule.enabled ? "checked" : ""}
                  aria-label="Enable ${escapeHtml(humanAutomationTrigger(rule.trigger))}"
                />
                <span class="pill-switch__track" aria-hidden="true"></span>
                <span class="pill-switch__label">${rule.enabled ? "Enabled" : "Paused"}</span>
              </label>
              ${chevronSvg()}
            </div>
          </summary>

          <div class="automation-rule-card__body">
            <div class="trigger-editor">
              <div class="trigger-editor__select-wrap">
                <label class="form-label" for="rule-trigger-${ruleIdx}">Trigger</label>
                <select id="rule-trigger-${ruleIdx}" data-rule-trigger="${ruleIdx}">
                  ${ALL_TRIGGER_KINDS.map(
                    (k) =>
                      `<option value="${k}" ${k === tKind ? "selected" : ""}>${escapeHtml(humanTriggerKindLabel(k))}</option>`
                  ).join("")}
                </select>
              </div>
              ${this.renderTriggerParamHtml(ruleIdx, rule.trigger)}
            </div>

            <div class="automation-steps">
              ${this.renderStepsListHtml(
                "rule",
                ruleIdx,
                rule.actions,
                rule.trigger === "BatteryDisconnected"
              )}
            </div>

            ${renderDisplayOrderHint(rule.actions)}

            ${
              outcome
                ? `<div class="automation-outcome ${outcome.warn ? "automation-outcome--warn" : ""}" role="status" aria-live="polite">${escapeHtml(outcome.text)}</div>`
                : ""
            }

            <div class="automation-rule-footer">
              <div class="automation-rule-footer__toggles">
                <label class="automation-checkbox-label">
                  <input
                    type="checkbox"
                    data-rule-startup="${ruleIdx}"
                    ${rule.run_on_startup ? "checked" : ""}
                  />
                  <span>Run on startup</span>
                </label>
              </div>

              <div class="automation-rule-footer__actions">
                <button
                  type="button"
                  class="btn btn-sm btn-ghost"
                  data-delete-rule="${ruleIdx}"
                >Delete Rule</button>
                <button
                  type="button"
                  class="btn btn-sm"
                  data-run-rule="${escapeHtml(rule.id)}"
                  ${!connected || this.runningRuleId === rule.id ? "disabled" : ""}
                >Run Now</button>
                <button
                  type="button"
                  class="btn btn-sm btn-charcoal"
                  data-add-action="${ruleIdx}"
                >+ Add Action</button>
              </div>
            </div>
          </div>
        </details>
      `;
      })
      .join("");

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
        if (label) label.textContent = rule.enabled ? "Enabled" : "Paused";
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
      wrap.innerHTML = `<div class="note-callout">Waiting for quick actions...</div>`;
      return;
    }

    const openStates = new Map<string, boolean>();
    wrap.querySelectorAll<HTMLDetailsElement>("[data-qa-card]").forEach((el) => {
      if (el.dataset.qaCard) {
        openStates.set(el.dataset.qaCard, el.open);
      }
    });

    const connected = store.getState().connected;
    if (cfg.quick_actions.length === 0) {
      wrap.innerHTML = `<div class="note-callout">No quick actions yet. Click + Add Quick Action to create a reusable one-click pipeline.</div>`;
      return;
    }

    wrap.innerHTML = cfg.quick_actions
      .map((qa, qaIdx) => {
        const isOpen = openStates.get(qa.id) ?? false;
        const stepCount = qa.actions.length;
        const outcome = this.qaOutcomes.get(qa.id);

        return `
        <details class="qa-card" data-qa-card="${escapeHtml(qa.id)}" ${isOpen ? "open" : ""}>
          <summary class="qa-card__summary">
            <div class="qa-card__title-wrap">
              <span class="card__title">${escapeHtml(qa.name)}</span>
              <span class="badge badge--neutral tabular">${stepCount} step${stepCount === 1 ? "" : "s"}</span>
            </div>
            <div class="qa-card__meta" data-qa-meta-stop>
              <button
                type="button"
                class="btn btn-sm btn-charcoal"
                data-run-qa="${escapeHtml(qa.id)}"
                ${!connected || this.runningQuickActionId === qa.id ? "disabled" : ""}
              >Run</button>
              ${chevronSvg()}
            </div>
          </summary>

          <div class="qa-card__body">
            <div class="trigger-editor">
              <div class="trigger-param">
                <label class="form-label" for="qa-name-${qaIdx}">Name</label>
                <input
                  id="qa-name-${qaIdx}"
                  type="text"
                  data-qa-name="${qaIdx}"
                  value="${escapeHtml(qa.name)}"
                />
              </div>
            </div>

            <div class="automation-steps">
              ${this.renderStepsListHtml("qa", qaIdx, qa.actions, false)}
            </div>

            ${
              outcome
                ? `<div class="automation-outcome ${outcome.warn ? "automation-outcome--warn" : ""}" role="status" aria-live="polite">${escapeHtml(outcome.text)}</div>`
                : ""
            }

            <div class="automation-rule-footer">
              <div class="automation-rule-footer__toggles"></div>
              <div class="automation-rule-footer__actions">
                <button
                  type="button"
                  class="btn btn-sm btn-ghost"
                  data-delete-qa="${qaIdx}"
                >Delete</button>
                <button
                  type="button"
                  class="btn btn-sm btn-charcoal"
                  data-add-qa-action="${qaIdx}"
                >+ Add Step</button>
              </div>
            </div>
          </div>
        </details>
      `;
      })
      .join("");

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
        qa.name = inp.value.trim() || `Quick Action ${qaIdx + 1}`;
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
      everydayWrap.innerHTML = `<div class="note-callout">Waiting for hardware settings...</div>`;
      advancedWrap.innerHTML = `<div class="note-callout">Waiting for advanced settings...</div>`;
      return;
    }

    const state = store.getState();
    const caps = state.capabilities;
    const connected = state.connected;

    const supportedToggles = HARDWARE_CARD_TOGGLES.filter((t) =>
      caps ? isToggleSupported(t, caps) : t === "FnLock" || t === "UsbAlwaysOn"
    );

    const hwRowsHtml = supportedToggles
      .map((toggle) => {
        const info = humanToggle(toggle);
        const on = toggleStateFromDevice(state, toggle);
        const id = `hw-toggle-${toggle.toLowerCase()}`;
        return `
        <div class="setting-row">
          <div class="toggle-info">
            <label class="toggle-title" for="${id}">${escapeHtml(info.label)}</label>
            <span class="toggle-desc">${escapeHtml(info.description)}</span>
          </div>
          <label class="pill-switch" for="${id}">
            <input type="checkbox" class="pill-switch__input" id="${id}" data-hw-toggle="${toggle}" ${on ? "checked" : ""} ${!connected ? "disabled" : ""} />
            <span class="pill-switch__track" aria-hidden="true"></span>
            <span class="sr-only">${escapeHtml(info.label)}</span>
          </label>
        </div>`;
      })
      .join("");

    const n = cfg.notifications;

    everydayWrap.innerHTML = `
      <div class="setting-row">
        <div class="toggle-info">
          <label class="toggle-title" for="tg-enabled">Gentle Cooling Protection</label>
          <span class="toggle-desc">Lowers power gently if temperatures stay warm</span>
        </div>
        <label class="pill-switch" for="tg-enabled">
          <input type="checkbox" class="pill-switch__input" id="tg-enabled" data-tg="enabled" ${cfg.thermal_guard.enabled ? "checked" : ""} />
          <span class="pill-switch__track" aria-hidden="true"></span>
          <span class="sr-only">Gentle Cooling Protection</span>
        </label>
      </div>

      ${hwRowsHtml}

      <div class="notif-panel">
        <div class="setting-row">
          <div class="toggle-info">
            <label class="toggle-title" for="notif-enabled">Desktop Notifications</label>
            <span class="toggle-desc">Show lightweight desktop banners for hardware and rule events</span>
          </div>
          <label class="pill-switch" for="notif-enabled">
            <input type="checkbox" class="pill-switch__input" id="notif-enabled" data-notif="enabled" ${n.enabled ? "checked" : ""} />
            <span class="pill-switch__track" aria-hidden="true"></span>
            <span class="sr-only">Desktop Notifications</span>
          </label>
        </div>

        <div class="notif-sublist ${n.enabled ? "" : "hidden"}" data-el="notif-sublist">
          <label class="automation-checkbox-label">
            <input type="checkbox" data-notif="on_power_mode" ${n.on_power_mode ? "checked" : ""} />
            <span>Power mode changes</span>
          </label>
          <label class="automation-checkbox-label">
            <input type="checkbox" data-notif="on_charger" ${n.on_charger ? "checked" : ""} />
            <span>Charger &amp; low-wattage alerts</span>
          </label>
          <label class="automation-checkbox-label">
            <input type="checkbox" data-notif="on_thermal_guard" ${n.on_thermal_guard ? "checked" : ""} />
            <span>Cooling protection adjustments</span>
          </label>
          <label class="automation-checkbox-label">
            <input type="checkbox" data-notif="on_automation" ${n.on_automation ? "checked" : ""} />
            <span>Automation &amp; Quick Actions</span>
          </label>
        </div>
      </div>
    `;

    const tg = cfg.thermal_guard;
    const isMock = state.backend === "mock";
    advancedWrap.innerHTML = `
      <div class="setting-list">
        <div class="setting-row">
          <div class="toggle-info">
            <label class="toggle-title" for="cfg-auto-switch-preset">Fallback preset switching</label>
            <span class="toggle-desc">Switches power presets on plug/unplug when Enable Automation above is off</span>
          </div>
          <label class="pill-switch" for="cfg-auto-switch-preset">
            <input type="checkbox" class="pill-switch__input" id="cfg-auto-switch-preset" data-cfg="auto_switch_preset" ${cfg.auto_switch_preset ? "checked" : ""} />
            <span class="pill-switch__track" aria-hidden="true"></span>
            <span class="sr-only">Fallback preset switching</span>
          </label>
        </div>

        <div class="setting-row">
          <div class="toggle-info">
            <label class="toggle-title" for="cfg-auto-switch-hz">Fallback 60Hz on battery</label>
            <span class="toggle-desc">Lowers screen refresh rate to 60Hz on battery when Enable Automation above is off</span>
          </div>
          <label class="pill-switch" for="cfg-auto-switch-hz">
            <input type="checkbox" class="pill-switch__input" id="cfg-auto-switch-hz" data-cfg="auto_switch_refresh_rate" ${cfg.auto_switch_refresh_rate ? "checked" : ""} />
            <span class="pill-switch__track" aria-hidden="true"></span>
            <span class="sr-only">Fallback 60Hz on battery</span>
          </label>
        </div>

        <div class="setting-row setting-row--wrap">
          <div class="toggle-info">
            <label class="toggle-title" for="cfg-debounce-ms">Power Source Debounce (ms)</label>
            <span class="toggle-desc">Delay before running automatic changes after plug or unplug</span>
          </div>
          <input
            type="number"
            id="cfg-debounce-ms"
            class="num-input-sm"
            min="0"
            max="30000"
            step="100"
            data-cfg="power_source_debounce_ms"
            value="${cfg.power_source_debounce_ms}"
            style="width: 110px;"
          />
        </div>

        <div class="setting-row">
          <label class="pill-switch" for="cfg-allow-perf-batt">
            <input type="checkbox" class="pill-switch__input" id="cfg-allow-perf-batt" data-cfg="allow_performance_on_battery" ${cfg.allow_performance_on_battery ? "checked" : ""} />
            <span class="pill-switch__track" aria-hidden="true"></span>
            <span class="pill-switch__label">Allow Performance mode while on Battery</span>
          </label>
        </div>

        <div class="setting-row">
          <label class="pill-switch" for="cfg-allow-custom-low">
            <input type="checkbox" class="pill-switch__input" id="cfg-allow-custom-low" data-cfg="allow_custom_on_low_wattage" ${cfg.allow_custom_on_low_wattage ? "checked" : ""} />
            <span class="pill-switch__track" aria-hidden="true"></span>
            <span class="pill-switch__label">Allow Custom mode on 170W or unknown chargers</span>
          </label>
        </div>
      </div>

      <div class="note-lock">
        Custom tuning stays locked on battery to protect your laptop's firmware.
      </div>

      <div class="card__heading">
        <h3 class="card__title">Thermal Guard Thresholds</h3>
        <p class="card__subtitle">Control step-down triggers, recovery delays, and watt increments</p>
      </div>

      <div class="form-grid">
        <div class="form-field">
          <label class="form-label" for="tg-cpu-trigger">CPU Trigger (°C)</label>
          <input type="number" id="tg-cpu-trigger" min="60" max="110" step="1" data-tg="cpu_trigger_c" value="${tg.cpu_trigger_c}" />
        </div>

        <div class="form-field">
          <label class="form-label" for="tg-gpu-trigger">GPU Trigger (°C)</label>
          <input type="number" id="tg-gpu-trigger" min="60" max="105" step="1" data-tg="gpu_trigger_c" value="${tg.gpu_trigger_c}" />
        </div>

        <div class="form-field">
          <label class="form-label" for="tg-hysteresis">Hysteresis (°C)</label>
          <input type="number" id="tg-hysteresis" min="1" max="30" step="1" data-tg="hysteresis_c" value="${tg.hysteresis_c}" />
        </div>

        <div class="form-field">
          <label class="form-label" for="tg-step-w">Step Reduction (W)</label>
          <input type="number" id="tg-step-w" min="1" max="50" step="1" data-tg="step_w" value="${tg.step_w}" />
        </div>

        <div class="form-field">
          <label class="form-label" for="tg-trigger-ms">Trigger Duration (ms)</label>
          <input type="number" id="tg-trigger-ms" min="1000" max="60000" step="500" data-tg="trigger_duration_ms" value="${tg.trigger_duration_ms}" />
        </div>

        <div class="form-field">
          <label class="form-label" for="tg-recovery-ms">Recovery Duration (ms)</label>
          <input type="number" id="tg-recovery-ms" min="1000" max="120000" step="1000" data-tg="recovery_duration_ms" value="${tg.recovery_duration_ms}" />
        </div>

        <div class="form-field">
          <label class="form-label" for="tg-max-steps">Max Steps</label>
          <input type="number" id="tg-max-steps" min="1" max="5" step="1" data-tg="max_steps" value="${tg.max_steps}" />
        </div>
      </div>

      <div class="setting-row ${isMock ? "" : "hidden"}" data-el="sim-advanced-row">
        <div class="toggle-info">
          <span class="toggle-title">Hardware Simulator</span>
          <span class="toggle-desc">Simulate charger changes, thermal overrides, and inspect raw IPC events</span>
        </div>
        <button type="button" class="btn btn-pill" data-action="open-simulator">Open Simulator</button>
      </div>
    `;

    this.root.querySelectorAll<HTMLInputElement>("input[data-cfg]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.configDraft) return;
        const key = inp.dataset.cfg!;
        if (inp.type === "checkbox") {
          if (key === "auto_switch_preset") this.configDraft.auto_switch_preset = inp.checked;
          if (key === "auto_switch_refresh_rate")
            this.configDraft.auto_switch_refresh_rate = inp.checked;
          if (key === "allow_performance_on_battery")
            this.configDraft.allow_performance_on_battery = inp.checked;
          if (key === "allow_custom_on_low_wattage")
            this.configDraft.allow_custom_on_low_wattage = inp.checked;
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
    return {
      ...cloneConfig(draft),
      presets: latest
        ? latest.presets.map((p) => ({
            ...p,
            soft_limits: p.soft_limits ? { ...p.soft_limits } : null,
          }))
        : draft.presets,
      saved_fan_curve: latest
        ? latest.saved_fan_curve
          ? { points: latest.saved_fan_curve.points.map((pt) => ({ ...pt })) }
          : null
        : draft.saved_fan_curve,
      mini_fan_curve: ds
        ? ds.toggles.mini_fan_curve
        : latest
          ? latest.mini_fan_curve
          : draft.mini_fan_curve,
      keyboard_backlight: ds
        ? ds.keyboard_backlight
        : latest
          ? latest.keyboard_backlight
          : draft.keyboard_backlight,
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
      const summaryParts = [
        `Applied ${outcome.applied_steps} step${outcome.applied_steps === 1 ? "" : "s"}.`,
      ];
      if (outcome.skipped_steps > 0) {
        summaryParts.push(
          `Skipped ${outcome.skipped_steps} step${outcome.skipped_steps === 1 ? "" : "s"}.`
        );
      }
      if (outcome.warnings.length > 0) {
        const friendlyWarnings = Array.from(
          new Set(outcome.warnings.map((w) => humanWarningMessage(w)))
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
          ? `Rule ran: ${outcome.applied_steps} applied, ${outcome.skipped_steps} skipped`
          : `Rule ran: ${outcome.applied_steps} step${outcome.applied_steps === 1 ? "" : "s"} applied`,
        warn ? "warn" : "success"
      );
    } catch (err) {
      this.ruleOutcomes.set(ruleId, {
        text: String(err),
        warn: true,
      });
      this.renderRuleCards();
      store.addWarning("AutomationRunError", String(err));
      showToast("Could not run automation rule", "error");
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
      const summaryParts = [
        `Applied ${outcome.applied_steps} step${outcome.applied_steps === 1 ? "" : "s"}.`,
      ];
      if (outcome.skipped_steps > 0) {
        summaryParts.push(
          `Skipped ${outcome.skipped_steps} step${outcome.skipped_steps === 1 ? "" : "s"}.`
        );
      }
      if (outcome.warnings.length > 0) {
        const friendlyWarnings = Array.from(
          new Set(outcome.warnings.map((w) => humanWarningMessage(w)))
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
          ? `Quick Action ran: ${outcome.applied_steps} applied, ${outcome.skipped_steps} skipped`
          : `Quick Action ran: ${outcome.applied_steps} step${outcome.applied_steps === 1 ? "" : "s"} applied`,
        warn ? "warn" : "success"
      );
    } catch (err) {
      this.qaOutcomes.set(qaId, {
        text: String(err),
        warn: true,
      });
      this.renderQuickActions();
      store.addWarning("QuickActionError", String(err));
      showToast("Could not run Quick Action", "error");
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
        showToast("Automation settings saved");
      }
      this.syncDirtyIndicator(store.getState());
    } catch (err) {
      store.addWarning("ConfigSaveError", String(err));
      showToast("Could not save automation settings", "error");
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
      showToast("Reset automation settings to saved state");
    } catch (err) {
      store.addWarning("ConfigReloadError", String(err));
      showToast("Could not reload automation settings", "error");
    }
  }
}
