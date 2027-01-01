import type {
  AppConfig,
  AspmPolicy,
  AutomationAction,
  AutomationTrigger,
  Capabilities,
  CommandOutcome,
  CpuEppPolicy,
  DgpuPowerState,
  FeatureAvailability,
  GpuWorkingMode,
  KeyboardBacklight,
  PowerMode,
  PowerSource,
  PresetId,
  RuntimeGpuMode,
  Telemetry,
  Toggle,
} from "./bindings";
import { store } from "./store.ts";

export type ThermalTone = "cool" | "warm" | "hot";

export type AutomationTriggerKind =
  | "AcConnected"
  | "AcFullConnected"
  | "AcLowWattageConnected"
  | "BatteryDisconnected"
  | "OnResume"
  | "BatteryPercentBelow"
  | "BatteryPercentAbove"
  | "ExternalDisplayConnected"
  | "ExternalDisplayDisconnected"
  | "ProcessStarted"
  | "ProcessStopped";

export type AutomationActionKind =
  | "PowerMode"
  | "ApplyPreset"
  | "SetToggle"
  | "DisplayBrightness"
  | "DisplayResolution"
  | "DisplayScale"
  | "DisplayRefreshRate"
  | "GpuMode"
  | "SetRuntimeGpuMode"
  | "ApplyPowerOptimizer"
  | "KeyboardLight"
  | "Delay"
  | "DeactivateGpu"
  | "Notify"
  | "RunCommand"
  | "TurnOffDisplay"
  | "AudioMute";

export const ALL_TOGGLES: Toggle[] = [
  "Conservation",
  "RapidCharge",
  "OverDrive",
  "FanFullSpeed",
  "WinKeyLock",
  "TouchpadLock",
  "CameraPower",
  "LidLogoLight",
  "FnLock",
  "UsbAlwaysOn",
  "MiniFanCurve",
];

export function isToggleSupported(toggle: Toggle, caps: Capabilities | null): boolean {
  if (!caps) return true;
  switch (toggle) {
    case "Conservation":
      return caps.conservation;
    case "RapidCharge":
      return caps.rapid_charge;
    case "FnLock":
      return caps.fn_lock;
    case "UsbAlwaysOn":
      return caps.usb_always_on;
    case "MiniFanCurve":
      return caps.mini_fan_curve;
    case "OverDrive":
      return caps.overdrive;
    case "FanFullSpeed":
      return caps.fan_full_speed;
    case "WinKeyLock":
      return caps.win_key_lock;
    case "TouchpadLock":
      return caps.touchpad_lock;
    case "CameraPower":
      return caps.camera_power;
    case "LidLogoLight":
      return caps.lid_logo_light;
    default:
      return false;
  }
}

export function humanToggle(toggle: Toggle): { label: string; description: string } {
  switch (toggle) {
    case "Conservation":
      return {
        label: "Battery Care (60% Cap)",
        description: "Caps charging near 60% to extend long-term battery health",
      };
    case "RapidCharge":
      return {
        label: "Fast Charge",
        description: "Charges the battery faster while plugged in",
      };
    case "FnLock":
      return {
        label: "Fn Lock",
        description: "Keep top-row keys on media or F1-F12 functions",
      };
    case "UsbAlwaysOn":
      return {
        label: "Always-On USB Charging",
        description: "Power the Always-On USB port while asleep or off",
      };
    case "MiniFanCurve":
      return {
        label: "Mini Fan Curve",
        description: "Use a gentler fan curve at low temperatures",
      };
    case "OverDrive":
      return {
        label: "Panel OverDrive",
        description: "Faster pixel response time for high-refresh motion",
      };
    case "FanFullSpeed":
      return {
        label: "Fan Full Speed",
        description: "Spin cooling fans at maximum speed",
      };
    case "WinKeyLock":
      return {
        label: "Win Key Lock",
        description: "Disable the Windows/Super key to avoid accidental presses",
      };
    case "TouchpadLock":
      return {
        label: "Touchpad Lock",
        description: "Disable the built-in touchpad while using an external mouse",
      };
    case "CameraPower":
      return {
        label: "Camera Power",
        description: "Enable or cut power to the built-in webcam",
      };
    case "LidLogoLight":
      return {
        label: "Lid Y-Logo Light",
        description: "Toggle the illuminated Y logo on the display lid",
      };
    default:
      return {
        label: String(toggle),
        description: "Hardware toggle feature",
      };
  }
}

export function humanPowerSource(source: PowerSource): {
  short: string;
  label: string;
  badgeText: string;
  dialMaxW: number;
  headroomNote: (totalW: number) => string;
} {
  switch (source) {
    case "AcFull":
      return {
        short: "300W AC",
        label: "300W Charger",
        badgeText: "300W AC",
        dialMaxW: 300,
        headroomNote: (totalW: number) =>
          totalW > 240
            ? "Running near full charger capacity"
            : "Plenty of headroom on your 300W charger",
      };
    case "AcLowWattage":
      return {
        short: "170W AC",
        label: "170W Charger",
        badgeText: "170W AC",
        dialMaxW: 170,
        headroomNote: (totalW: number) =>
          totalW > 135
            ? "Near your 170W charger limit"
            : "Balanced for your 170W charger",
      };
    case "AcUnknown":
      return {
        short: "AC Power",
        label: "Standard Charger",
        badgeText: "AC Power",
        dialMaxW: 170,
        headroomNote: () => "Charger wattage unknown, keeping limits safe",
      };
    case "Battery":
      return {
        short: "Battery",
        label: "On Battery",
        badgeText: "Battery",
        dialMaxW: 100,
        headroomNote: () => "Running on battery power",
      };
    default:
      return {
        short: "AC Power",
        label: "Standard Charger",
        badgeText: "AC Power",
        dialMaxW: 170,
        headroomNote: () => "Charger wattage unknown, keeping limits safe",
      };
  }
}

export function humanPowerMode(mode: PowerMode): { title: string; summary: string } {
  switch (mode) {
    case "Quiet":
      return {
        title: "Quiet",
        summary: "Cool and quiet for everyday work",
      };
    case "Balanced":
      return {
        title: "Balanced",
        summary: "Balances speed, noise, and temperature",
      };
    case "Performance":
      return {
        title: "Performance",
        summary: "Full cooling and power for heavy loads",
      };
    case "Custom":
      return {
        title: "Custom",
        summary: "Following your custom power and fan targets",
      };
    default:
      return {
        title: String(mode),
        summary: "Power mode active",
      };
  }
}

export function humanPresetName(presetId: PresetId | null): string {
  switch (presetId) {
    case "Full300W":
      return "C300 / 300W Full";
    case "C245W":
      return "C245 / 245W";
    case "Soft170W":
      return "C170 / 170W Soft";
    case "C140W":
      return "C140 / 140W USB-C";
    case "BatterySaver":
      return "Battery Saver";
    case null:
      return "Manual Setup";
    default:
      return "Manual Setup";
  }
}

export function humanKeyboardLight(level: KeyboardBacklight): string {
  switch (level) {
    case "Off":
      return "Off";
    case "Low":
      return "Dim";
    case "High":
      return "Bright";
    default:
      return "Off";
  }
}

export function humanGpuMode(mode: GpuWorkingMode): string {
  switch (mode) {
    case "Hybrid":
      return "Hybrid";
    case "HybridIgpuOnly":
      return "iGPU Only";
    case "DedicatedGpu":
      return "Dedicated GPU";
    default:
      return "Hybrid";
  }
}

export function humanRuntimeGpuMode(mode: RuntimeGpuMode): {
  label: string;
  short: string;
  description: string;
} {
  switch (mode) {
    case "IntegratedOnly":
      return {
        label: "iGPU Only (0W Locked)",
        short: "iGPU Only (0W)",
        description: "RTX 3060 is VFS-locked offline at 0.0W. All apps stay on Intel i915.",
      };
    case "Hybrid":
      return {
        label: "Hybrid (Per-App)",
        short: "Hybrid (Per-App)",
        description: "RTX 3060 sleeps at 0.0W until a configured app acquires an on-demand lease.",
      };
    case "DedicatedOffload":
      return {
        label: "Dedicated Offload",
        short: "dGPU Active",
        description: "RTX 3060 stays awake for offload while Intel i915 drives eDP-1 and TB4.",
      };
    default:
      return {
        label: "Hybrid (Per-App)",
        short: "Hybrid (Per-App)",
        description: "On-demand hybrid GPU routing.",
      };
  }
}

export function humanCpuEppPolicy(policy: CpuEppPolicy): string {
  switch (policy) {
    case "Performance":
      return "Performance";
    case "BalancePerformance":
      return "Balance Performance";
    case "BalancePower":
      return "Balance Power";
    case "Power":
      return "Power Saver";
    default:
      return String(policy);
  }
}

export function humanAspmPolicy(policy: AspmPolicy): string {
  switch (policy) {
    case "Default":
      return "Default (BIOS)";
    case "Performance":
      return "Performance";
    case "Powersave":
      return "Powersave";
    case "Powersupersave":
      return "Powersupersave";
    default:
      return String(policy);
  }
}

export function humanFeatureAvailability(avail: FeatureAvailability | undefined): {
  supported: boolean;
  label: string;
  reason: string;
} {
  if (!avail || avail.supported) {
    return { supported: true, label: "Supported", reason: "" };
  }
  return {
    supported: false,
    label: "Unavailable on this hardware",
    reason: avail.reason?.trim() || "Not detected during hardware probe.",
  };
}

export function humanDgpuState(state: DgpuPowerState): {
  label: string;
  tone: "cool" | "warm" | "neutral";
} {
  switch (state) {
    case "Suspended":
      return { label: "Sleeping", tone: "cool" };
    case "Active":
      return { label: "Active", tone: "warm" };
    case "PoweredOff":
      return { label: "Powered Off", tone: "neutral" };
    case "NotPresent":
      return { label: "Not Present", tone: "neutral" };
    default:
      return { label: "Not Present", tone: "neutral" };
  }
}

export function triggerKindOf(trigger: AutomationTrigger): AutomationTriggerKind {
  if (typeof trigger === "string") {
    return trigger;
  }
  if ("BatteryPercentBelow" in trigger) return "BatteryPercentBelow";
  if ("BatteryPercentAbove" in trigger) return "BatteryPercentAbove";
  if ("ProcessStarted" in trigger) return "ProcessStarted";
  return "ProcessStopped";
}

export function humanTriggerKindLabel(kind: AutomationTriggerKind): string {
  switch (kind) {
    case "AcConnected":
      return "When Plugged In (All AC)";
    case "AcFullConnected":
      return "When Plugged In (300W Full AC)";
    case "AcLowWattageConnected":
      return "When Plugged In (170W Low-Wattage AC)";
    case "BatteryDisconnected":
      return "When Unplugged (Battery)";
    case "OnResume":
      return "After Waking from Sleep";
    case "BatteryPercentBelow":
      return "Battery Drops Below %";
    case "BatteryPercentAbove":
      return "Battery Rises Above %";
    case "ExternalDisplayConnected":
      return "External Monitor Connected";
    case "ExternalDisplayDisconnected":
      return "External Monitor Disconnected";
    case "ProcessStarted":
      return "App Starts";
    case "ProcessStopped":
      return "App Stops";
    default:
      return String(kind);
  }
}

export function humanAutomationTrigger(trigger: AutomationTrigger): string {
  if (typeof trigger === "string") {
    return humanTriggerKindLabel(trigger);
  }
  if ("BatteryPercentBelow" in trigger) {
    return `Battery Drops Below ${trigger.BatteryPercentBelow.threshold}%`;
  }
  if ("BatteryPercentAbove" in trigger) {
    return `Battery Rises Above ${trigger.BatteryPercentAbove.threshold}%`;
  }
  if ("ProcessStarted" in trigger) {
    const name = trigger.ProcessStarted.process_name.trim();
    return name ? `App Starts: ${name}` : "App Starts";
  }
  const name = trigger.ProcessStopped.process_name.trim();
  return name ? `App Stops: ${name}` : "App Stops";
}

const ACTION_KIND_META: Record<
  AutomationActionKind,
  { label: string; description: string }
> = {
  PowerMode: {
    label: "Power Mode",
    description: "Choose the power mode for this step.",
  },
  ApplyPreset: {
    label: "Apply Preset",
    description: "Apply a saved power and refresh preset.",
  },
  SetToggle: {
    label: "Hardware Toggle",
    description: "Switch a supported hardware feature on or off.",
  },
  DisplayBrightness: {
    label: "Display Brightness",
    description: "Adjust built-in screen brightness.",
  },
  DisplayResolution: {
    label: "Display Resolution",
    description: "Change the built-in screen resolution.",
  },
  DisplayScale: {
    label: "Display Scale",
    description: "Change display scaling on the built-in screen (50% to 300%).",
  },
  DisplayRefreshRate: {
    label: "Refresh Rate",
    description: "Change screen refresh rate.",
  },
  GpuMode: {
    label: "Graphics Mode (Reboot)",
    description: "Choose BIOS graphics switching mode (requires reboot).",
  },
  SetRuntimeGpuMode: {
    label: "Runtime GPU Mode (No Restart)",
    description: "Switch between iGPU Only (0W Locked), Hybrid, and Dedicated Offload immediately.",
  },
  ApplyPowerOptimizer: {
    label: "Apply Power Optimizer",
    description: "Re-apply the built-in TLP AC or Battery tuning profile.",
  },
  KeyboardLight: {
    label: "Keyboard Light",
    description: "Set keyboard backlight brightness.",
  },
  Delay: {
    label: "Wait / Delay (ms)",
    description: "Pause before running the next step.",
  },
  DeactivateGpu: {
    label: "Kill / Sleep dGPU",
    description:
      "Sleeps the dGPU or disconnects an unbound zombie GPU from PCI; skips silently if already off.",
  },
  Notify: {
    label: "Desktop Notification",
    description: "Show a desktop notification banner.",
  },
  RunCommand: {
    label: "Run App / Command",
    description: "Launch an application or script as your desktop user.",
  },
  TurnOffDisplay: {
    label: "Turn Off Screen",
    description: "Put the display into standby immediately.",
  },
  AudioMute: {
    label: "Mute / Unmute Audio",
    description: "Mute or unmute default system audio output.",
  },
};

function resolveActionKind(action: AutomationAction): AutomationActionKind {
  if (typeof action === "string") {
    return action;
  }
  const key = Object.keys(action)[0] as AutomationActionKind | undefined;
  return key && key in ACTION_KIND_META ? key : "AudioMute";
}

export function humanAutomationActionKind(action: AutomationAction): {
  kind: AutomationActionKind;
  label: string;
  description: string;
} {
  const kind = resolveActionKind(action);
  const meta = ACTION_KIND_META[kind];
  return { kind, label: meta.label, description: meta.description };
}

export function formatBatteryHealth(t: Telemetry): string | null {
  const pct = t.battery_health_percent;
  const full = t.battery_energy_full_wh;
  const design = t.battery_energy_design_wh;
  const hasPct = pct !== null && Number.isFinite(pct);
  const hasWh =
    full !== null &&
    Number.isFinite(full) &&
    design !== null &&
    Number.isFinite(design) &&
    design > 0;
  if (!hasPct && !hasWh) return null;
  if (hasPct && hasWh) {
    return `${pct.toFixed(1)}% · ${full.toFixed(1)} / ${design.toFixed(1)} Wh`;
  }
  if (hasPct) {
    return `${pct.toFixed(1)}%`;
  }
  return `${(full as number).toFixed(1)} / ${(design as number).toFixed(1)} Wh`;
}

export function formatDurationMins(mins: number): string {
  const clamped = Math.max(0, Math.round(mins));
  const h = Math.floor(clamped / 60);
  const m = clamped % 60;
  if (h === 0) return `${m}m`;
  return m === 0 ? `${h}h` : `${h}h ${m}m`;
}

export function formatClockTime(timestampMs: number): string {
  const date = new Date(timestampMs);
  if (Number.isNaN(date.getTime())) return "--";
  return date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

export function formatDrainRange(minW: number | null, maxW: number | null): string | null {
  const hasMin = minW !== null && Number.isFinite(minW);
  const hasMax = maxW !== null && Number.isFinite(maxW);
  if (!hasMin && !hasMax) return null;
  if (hasMin && hasMax) {
    return `${minW.toFixed(1)} / ${maxW.toFixed(1)} W`;
  }
  return `${((hasMin ? minW : maxW) as number).toFixed(1)} W`;
}

export function humanThermalTone(cpuTempC: number, gpuTempC: number | null): ThermalTone {
  if (cpuTempC >= 85 || (gpuTempC !== null && gpuTempC >= 80)) {
    return "hot";
  }
  if (cpuTempC >= 65 || (gpuTempC !== null && gpuTempC >= 60)) {
    return "warm";
  }
  return "cool";
}

export function humanThermalGuard(
  step: number,
  cpuTempC: number,
  gpuTempC: number | null,
  stepW?: number
): { pill: string; summary: string; tone: ThermalTone } {
  const tone = humanThermalTone(cpuTempC, gpuTempC);
  if (step > 0) {
    const trimmedW = step * (stepW ?? 10);
    return {
      pill: "Cooling protection active",
      summary: `Running warm, gently lowered power by ${trimmedW}W to cool down`,
      tone: "hot",
    };
  }
  if (tone === "warm") {
    return {
      pill: "Warming up",
      summary: "Warming up, fans speeding up gently",
      tone: "warm",
    };
  }
  if (tone === "hot") {
    return {
      pill: "Running hot",
      summary: "High heat detected, cooling at full pace",
      tone: "hot",
    };
  }
  return {
    pill: "Cool and steady",
    summary: "Temperatures are comfortable",
    tone: "cool",
  };
}

export function powerModeBlockReason(
  mode: PowerMode,
  source: PowerSource,
  config: AppConfig | null,
  caps: Capabilities | null
): string | null {
  if (mode === "Custom") {
    if (caps && !caps.custom_mode) {
      return "Custom tuning is not supported on this hardware.";
    }
    if (source === "Battery") {
      return "Custom tuning stays locked on battery to protect your laptop's firmware.";
    }
    if (
      (source === "AcLowWattage" || source === "AcUnknown") &&
      !(config?.allow_custom_on_low_wattage ?? false)
    ) {
      return "Custom tuning on a 170W or unknown charger is turned off in Automation.";
    }
  }
  if (
    mode === "Performance" &&
    source === "Battery" &&
    !(config?.allow_performance_on_battery ?? false)
  ) {
    return "Performance mode on battery is turned off in Automation.";
  }
  return null;
}

function cleanFallbackMessage(raw: string): string {
  const cleaned = raw
    .replace(/^\s*\[[^\]]+\]\s*/g, "")
    .replace(/\s*\u2014\s*/g, ", ")
    .replace(/\s*\u2013\s*/g, "-")
    .replace(/\s+/g, " ")
    .trim();
  return cleaned.length > 0 ? cleaned : "An update could not be applied cleanly.";
}

function isLowWattageMention(lower: string): boolean {
  return (
    lower.includes("low-wattage") ||
    lower.includes("low wattage") ||
    lower.includes("aclowwattage") ||
    lower.includes("smaller charger")
  );
}

const WARNING_TEXT_RULES: ReadonlyArray<{ test: (lower: string) => boolean; message: string }> = [
  {
    test: (l) =>
      l.includes("j2cn") ||
      l.includes("hardware-blocked on battery") ||
      (l.includes("custom") && l.includes("battery")),
    message: "Custom tuning stays locked on battery to protect your laptop's firmware.",
  },
  {
    test: (l) => l.includes("performance") && l.includes("battery"),
    message: "Performance mode stays locked on battery to protect battery life.",
  },
  {
    test: (l) => l.includes("exceeds 170w") || l.includes("170w adapter budget"),
    message: "These limits may draw more than your 170W charger can supply.",
  },
  {
    test: (l) => l.includes("custom") && isLowWattageMention(l),
    message: "Custom tuning is not enabled for low-wattage chargers right now.",
  },
  {
    test: (l) => l.includes("performance") && isLowWattageMention(l),
    message:
      "Performance mode is running on a 170W or smaller charger, so battery drain may occur under heavy load.",
  },
];

export function humanWarningMessage(rawMessage: string): string {
  const lower = rawMessage.toLowerCase();
  const matched = WARNING_TEXT_RULES.find((rule) => rule.test(lower));
  return matched ? matched.message : cleanFallbackMessage(rawMessage);
}

const WARNING_CATALOG: Record<string, { title: string; body: string }> = {
  BlockedOnBattery: {
    title: "Custom Mode Locked on Battery",
    body: "Custom tuning stays locked on battery to protect your laptop's firmware.",
  },
  BlockedPerformanceOnBattery: {
    title: "Performance Mode Locked on Battery",
    body: "Performance mode stays locked on battery to protect battery life.",
  },
  BlockedOnLowWattage: {
    title: "Custom Mode Disabled on Small Charger",
    body: "Custom tuning is not enabled for low-wattage chargers right now.",
  },
  ParkedCustomRecovered: {
    title: "AC Profile Restored",
    body: "Restored your AC power profile after waking from battery.",
  },
  PerformanceOnLowWattage: {
    title: "High Power on Small Charger",
    body: "Performance mode is running on a 170W or smaller charger, so battery drain may occur under heavy load.",
  },
  CustomOnLowWattage: {
    title: "Custom Mode on Small Charger",
    body: "Custom tuning is running on a 170W or smaller charger. Keep limits moderate to avoid battery drain.",
  },
  Exceeds170WBudget: {
    title: "Charger Limit Warning",
    body: "These limits may draw more than your 170W charger can supply.",
  },
  "170WBudget": {
    title: "Charger Limit Warning",
    body: "These limits may draw more than your 170W charger can supply.",
  },
  PowerModeMismatch: {
    title: "Mode Synced",
    body: "Power mode shifted after waking or changing power source, synced to current hardware state.",
  },
  TelemetryReadError: {
    title: "Sensor Reading Delayed",
    body: "Could not read one or more hardware sensors on the last check.",
  },
  ThermalGuardError: {
    title: "Cooling Protection Notice",
    body: "Thermal protection had trouble adjusting power limits automatically.",
  },
  InvalidFanCurve: {
    title: "Fan Curve Rejected",
    body: "Fan curve settings were rejected; make sure speeds and temperatures rise smoothly and the final step ends at 127°C.",
  },
  BackendError: {
    title: "Hardware Service Error",
    body: "Hardware service reported an error while updating settings.",
  },
};

function policyWarningCopy(rawMessage: string): { title: string; body: string } {
  if (rawMessage.toLowerCase().includes("custom")) {
    return {
      title: "Custom Mode on Small Charger",
      body: "Custom tuning is running on a smaller charger. Keep limits moderate to avoid battery drain.",
    };
  }
  return {
    title: "High Power on Small Charger",
    body: "High power mode is running on a smaller charger, so battery drain may occur under heavy load.",
  };
}

export function humanWarning(code: string, rawMessage: string): { title: string; body: string } {
  if (code === "PolicyWarning") {
    return policyWarningCopy(rawMessage);
  }
  const known = WARNING_CATALOG[code];
  if (known) return known;
  return {
    title: "System Notice",
    body: humanWarningMessage(rawMessage),
  };
}

export function applyCommandOutcome(outcome: CommandOutcome): void {
  store.setState({ deviceState: outcome.state });
  for (const w of outcome.warnings) {
    if (w === "PerformanceOnLowWattage") {
      store.addWarning(
        "PerformanceOnLowWattage",
        "Performance mode is running on a smaller charger."
      );
    } else if (w === "CustomOnLowWattage") {
      store.addWarning(
        "CustomOnLowWattage",
        "Custom tuning is running on a smaller charger."
      );
    } else if (typeof w === "object" && "Exceeds170WBudget" in w) {
      store.addWarning(
        "170WBudget",
        "These limits may draw more than your 170W charger can supply."
      );
    }
  }
}

function sortJsonKeys(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map((item) => sortJsonKeys(item));
  }
  if (value !== null && typeof value === "object") {
    const sorted: Record<string, unknown> = {};
    for (const key of Object.keys(value as Record<string, unknown>).sort((a, b) =>
      a.localeCompare(b)
    )) {
      const entry = (value as Record<string, unknown>)[key];
      if (entry !== undefined) {
        sorted[key] = sortJsonKeys(entry);
      }
    }
    return sorted;
  }
  return value;
}

export function canonicalJson(value: unknown): string {
  return JSON.stringify(sortJsonKeys(value));
}
