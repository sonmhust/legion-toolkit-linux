import assert from "node:assert/strict";
import { beforeEach, describe, it } from "node:test";
import type { Capabilities, CommandOutcome, DeviceState, Telemetry } from "../bindings";
import {
  ALL_TOGGLES,
  applyCommandOutcome,
  canonicalJson,
  formatBatteryHealth,
  formatClockTime,
  formatDrainRange,
  formatDurationMins,
  humanAspmPolicy,
  humanAutomationActionKind,
  humanAutomationTrigger,
  humanCpuEppPolicy,
  humanDgpuState,
  humanFeatureAvailability,
  humanGpuMode,
  humanKeyboardLight,
  humanPowerMode,
  humanPowerSource,
  humanPresetName,
  humanRuntimeGpuMode,
  humanThermalGuard,
  humanThermalTone,
  humanToggle,
  humanTriggerKindLabel,
  humanWarning,
  humanWarningMessage,
  isToggleSupported,
  powerModeBlockReason,
  triggerKindOf,
} from "../humanize.ts";
import { store } from "../store.ts";

function makeTelemetry(overrides: Partial<Telemetry> = {}): Telemetry {
  return {
    cpu_temp_c: 55,
    gpu_temp_c: 48,
    ic_temp_c: 42,
    fan1_rpm: 2000,
    fan2_rpm: 2100,
    cpu_package_w: 35,
    gpu_w: 45,
    battery_percent: 82,
    battery_rate_w: 0,
    power_source: "AcFull",
    power_mode: "Balanced",
    timestamp_ms: 1700000000000,
    battery_health_percent: 94.5,
    battery_energy_now_wh: 65,
    battery_energy_full_wh: 75.6,
    battery_energy_design_wh: 80,
    battery_voltage_v: 16.4,
    battery_cycle_count: 42,
    battery_time_remaining_mins: 135,
    on_battery_since_ms: null,
    battery_min_discharge_w: 9.5,
    battery_max_discharge_w: 28.2,
    charger_low_wattage: false,
    cpu_usage_percent: 20,
    cpu_freq_mhz: 3200,
    ram_used_mb: 8192,
    ram_total_mb: 32768,
    nvme_temp_c: 39,
    ...overrides,
  };
}

function makeCapabilities(overrides: Partial<Capabilities> = {}): Capabilities {
  return {
    model_name: "Legion Pro 5",
    custom_mode: true,
    soft_limits_cpu: true,
    soft_limits_gpu: true,
    fan_curve: true,
    dgpu_control: true,
    conservation: true,
    rapid_charge: true,
    fn_lock: true,
    usb_always_on: true,
    mini_fan_curve: true,
    overdrive: false,
    fan_full_speed: true,
    win_key_lock: true,
    touchpad_lock: false,
    camera_power: true,
    lid_logo_light: false,
    gpu_mode: true,
    keyboard_backlight: true,
    ...overrides,
  };
}

describe("humanize helpers", () => {
  beforeEach(() => {
    store.setState({ warnings: [], deviceState: null });
  });

  it("checks toggle support against capabilities", () => {
    const caps = makeCapabilities({ overdrive: false, conservation: true });
    assert.equal(isToggleSupported("Conservation", caps), true);
    assert.equal(isToggleSupported("OverDrive", caps), false);
    assert.equal(isToggleSupported("OverDrive", null), true);

    for (const toggle of ALL_TOGGLES) {
      const info = humanToggle(toggle);
      assert.ok(info.label.length > 0);
      assert.ok(info.description.length > 0);
    }
  });

  it("formats power sources, modes, presets, keyboard light, GPU mode, and dGPU state", () => {
    const acFull = humanPowerSource("AcFull");
    assert.equal(acFull.dialMaxW, 300);
    assert.match(acFull.headroomNote(260), /near full/i);
    assert.match(acFull.headroomNote(100), /headroom/i);

    const acLow = humanPowerSource("AcLowWattage");
    assert.equal(acLow.dialMaxW, 170);
    assert.match(acLow.headroomNote(150), /near your 170W/i);
    assert.match(acLow.headroomNote(90), /balanced/i);

    assert.equal(humanPowerSource("Battery").dialMaxW, 100);
    assert.equal(humanPowerMode("Quiet").title, "Quiet");
    assert.equal(humanPowerMode("Custom").title, "Custom");
    assert.equal(humanPresetName("Soft170W"), "C170 / 170W Soft");
    assert.equal(humanPresetName(null), "Manual Setup");
    assert.equal(humanKeyboardLight("Low"), "Dim");
    assert.equal(humanGpuMode("HybridIgpuOnly"), "iGPU Only");
    assert.equal(humanRuntimeGpuMode("IntegratedOnly").label, "iGPU Only (0W Locked)");
    assert.equal(humanRuntimeGpuMode("Hybrid").short, "Hybrid (Per-App)");
    assert.equal(humanRuntimeGpuMode("DedicatedOffload").short, "dGPU Active");
    assert.equal(humanCpuEppPolicy("BalancePerformance"), "Balance Performance");
    assert.equal(humanCpuEppPolicy("Power"), "Power Saver");
    assert.equal(humanAspmPolicy("Powersupersave"), "Powersupersave");
    assert.deepEqual(humanFeatureAvailability(undefined), {
      supported: true,
      label: "Supported",
      reason: "",
    });
    assert.deepEqual(
      humanFeatureAvailability({ supported: false, reason: "Missing ACPI interface" }),
      {
        supported: false,
        label: "Unavailable on this hardware",
        reason: "Missing ACPI interface",
      }
    );
    assert.deepEqual(humanDgpuState("Suspended"), { label: "Sleeping", tone: "cool" });
    assert.deepEqual(humanDgpuState("Active"), { label: "Active", tone: "warm" });
  });

  it("formats automation triggers and actions", () => {
    assert.equal(triggerKindOf("OnResume"), "OnResume");
    assert.equal(triggerKindOf({ BatteryPercentBelow: { threshold: 20 } }), "BatteryPercentBelow");
    assert.equal(humanTriggerKindLabel("AcFullConnected"), "When Plugged In (300W Full AC)");
    assert.equal(
      humanAutomationTrigger({ BatteryPercentBelow: { threshold: 15 } }),
      "Battery Drops Below 15%"
    );
    assert.equal(
      humanAutomationTrigger({ ProcessStarted: { process_name: "  steam  " } }),
      "App Starts: steam"
    );
    assert.equal(
      humanAutomationTrigger({ ProcessStopped: { process_name: "   " } }),
      "App Stops"
    );

    assert.equal(humanAutomationActionKind("DeactivateGpu").kind, "DeactivateGpu");
    assert.equal(humanAutomationActionKind("TurnOffDisplay").kind, "TurnOffDisplay");
    assert.equal(humanAutomationActionKind("ApplyPowerOptimizer").kind, "ApplyPowerOptimizer");
    assert.equal(
      humanAutomationActionKind({ SetRuntimeGpuMode: { mode: "IntegratedOnly" } }).kind,
      "SetRuntimeGpuMode"
    );
    assert.equal(
      humanAutomationActionKind({ DisplayRefreshRate: { hz: 60 } }).kind,
      "DisplayRefreshRate"
    );
    assert.equal(humanAutomationActionKind({ AudioMute: { muted: true } }).kind, "AudioMute");
  });

  it("formats battery health, duration, clock time, and drain ranges", () => {
    assert.equal(formatBatteryHealth(makeTelemetry()), "94.5% · 75.6 / 80.0 Wh");
    assert.equal(
      formatBatteryHealth(makeTelemetry({ battery_health_percent: null })),
      "75.6 / 80.0 Wh"
    );
    assert.equal(
      formatBatteryHealth(
        makeTelemetry({ battery_health_percent: null, battery_energy_full_wh: null })
      ),
      null
    );

    assert.equal(formatDurationMins(45), "45m");
    assert.equal(formatDurationMins(120), "2h");
    assert.equal(formatDurationMins(135), "2h 15m");
    assert.equal(formatDurationMins(-5), "0m");

    assert.equal(formatClockTime(Number.NaN), "--");
    assert.notEqual(formatClockTime(1700000000000), "--");

    assert.equal(formatDrainRange(8.2, 32.5), "8.2 / 32.5 W");
    assert.equal(formatDrainRange(12.3, null), "12.3 W");
    assert.equal(formatDrainRange(null, null), null);
  });

  it("computes thermal tones, guard copy, and policy block reasons", () => {
    assert.equal(humanThermalTone(55, 50), "cool");
    assert.equal(humanThermalTone(70, 50), "warm");
    assert.equal(humanThermalTone(55, 82), "hot");

    const activeGuard = humanThermalGuard(2, 88, 70, 15);
    assert.equal(activeGuard.tone, "hot");
    assert.match(activeGuard.summary, /30W/);

    const caps = makeCapabilities({ custom_mode: false });
    assert.match(powerModeBlockReason("Custom", "AcFull", null, caps) ?? "", /not supported/i);
    assert.match(powerModeBlockReason("Custom", "Battery", null, null) ?? "", /locked on battery/i);
    assert.match(
      powerModeBlockReason("Custom", "AcLowWattage", null, null) ?? "",
      /170W or unknown/i
    );
    assert.match(
      powerModeBlockReason("Performance", "Battery", null, null) ?? "",
      /Performance mode on battery/i
    );
    assert.equal(powerModeBlockReason("Balanced", "Battery", null, null), null);
  });

  it("maps warning codes and messages to friendly copy", () => {
    assert.equal(humanWarning("BlockedOnBattery", "").title, "Custom Mode Locked on Battery");
    assert.equal(
      humanWarning("PolicyWarning", "Custom active on 170W").title,
      "Custom Mode on Small Charger"
    );
    assert.equal(
      humanWarning("PolicyWarning", "Performance active").title,
      "High Power on Small Charger"
    );
    assert.equal(humanWarning("UnknownCode", "  [TAG] Foo \u2014 bar  ").body, "Foo, bar");
    assert.match(humanWarningMessage("J2CN hardware-blocked on battery"), /locked on battery/i);
  });

  it("applies command outcome to store and translates warnings", () => {
    const fakeState = {
      telemetry: makeTelemetry(),
    } as unknown as DeviceState;
    const outcome: CommandOutcome = {
      state: fakeState,
      warnings: [
        "PerformanceOnLowWattage",
        "CustomOnLowWattage",
        { Exceeds170WBudget: { estimated_w: 185, budget_limit_w: 161 } },
      ],
    };
    applyCommandOutcome(outcome);
    assert.equal(store.getState().deviceState, fakeState);
    assert.deepEqual(
      store.getState().warnings.map((w) => w.code),
      ["PerformanceOnLowWattage", "CustomOnLowWattage", "170WBudget"]
    );
  });

  it("produces deterministic canonical JSON regardless of key order", () => {
    const a = { z: 1, a: { c: 3, b: 2, omitted: undefined }, list: [{ y: 2, x: 1 }] };
    const b = { a: { b: 2, c: 3 }, list: [{ x: 1, y: 2 }], z: 1 };
    assert.equal(canonicalJson(a), canonicalJson(b));
    assert.equal(canonicalJson(a), '{"a":{"b":2,"c":3},"list":[{"x":1,"y":2}],"z":1}');
  });
});
