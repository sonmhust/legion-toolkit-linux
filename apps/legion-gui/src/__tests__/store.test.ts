import assert from "node:assert/strict";
import { beforeEach, describe, it } from "node:test";
import type { DeviceState, DgpuStatus, HardwareProfile, Telemetry } from "../bindings";
import { MAX_TELEMETRY_HISTORY, store, toTelemetrySample } from "../store.ts";

function sampleTelemetry(cpuTemp: number, cpuW: number | null, gpuW: number | null): Telemetry {
  return {
    cpu_temp_c: cpuTemp,
    gpu_temp_c: 45,
    ic_temp_c: 40,
    fan1_rpm: 1800,
    fan2_rpm: 1900,
    cpu_package_w: cpuW,
    gpu_w: gpuW,
    battery_percent: 80,
    battery_rate_w: 0,
    power_source: "AcFull",
    power_mode: "Balanced",
    timestamp_ms: 1700000000000,
    battery_health_percent: null,
    battery_energy_now_wh: null,
    battery_energy_full_wh: null,
    battery_energy_design_wh: null,
    battery_voltage_v: null,
    battery_cycle_count: null,
    battery_time_remaining_mins: null,
    on_battery_since_ms: null,
    battery_min_discharge_w: null,
    battery_max_discharge_w: null,
    charger_low_wattage: null,
    cpu_usage_percent: null,
    cpu_freq_mhz: null,
    ram_used_mb: null,
    ram_total_mb: null,
    nvme_temp_c: null,
  };
}

describe("store", () => {
  beforeEach(() => {
    store.setState({
      connected: false,
      backend: null,
      capabilities: null,
      refreshHz: 165,
      display: null,
      deviceState: null,
      config: null,
      activeTab: "dashboard",
      warnings: [],
      eventLog: [],
      telemetryHistory: [],
      buildBoostExpiresAtMs: null,
    });
  });

  it("converts telemetry into safe finite samples", () => {
    assert.deepEqual(toTelemetrySample(sampleTelemetry(62, 35, 50)), { cpuTemp: 62, totalW: 85 });
    assert.deepEqual(toTelemetrySample(sampleTelemetry(Number.NaN, null, null)), {
      cpuTemp: 0,
      totalW: 0,
    });
    assert.deepEqual(toTelemetrySample(sampleTelemetry(50, -10, -5)), { cpuTemp: 50, totalW: 0 });
  });

  it("notifies subscribers on setState and supports unsubscribe", () => {
    let calls = 0;
    const unsub = store.subscribe((next, prev) => {
      calls += 1;
      assert.equal(prev.activeTab, "dashboard");
      assert.equal(next.activeTab, "tuning");
    });

    store.setState({ activeTab: "tuning" });
    assert.equal(calls, 1);

    unsub();
    store.setState({ activeTab: "automation" });
    assert.equal(calls, 1);
  });

  it("caps telemetry history to MAX_TELEMETRY_HISTORY and updates deviceState telemetry", () => {
    const initialDs = { telemetry: sampleTelemetry(40, 10, 0) } as unknown as DeviceState;
    store.seedTelemetryHistoryIfEmpty(initialDs);
    assert.equal(store.getState().telemetryHistory.length, 1);

    store.setState({ deviceState: initialDs });
    for (let i = 0; i < MAX_TELEMETRY_HISTORY + 10; i++) {
      store.updateTelemetry(sampleTelemetry(40 + i, 20, 10));
    }

    const st = store.getState();
    assert.equal(st.telemetryHistory.length, MAX_TELEMETRY_HISTORY);
    assert.equal(st.telemetryHistory[st.telemetryHistory.length - 1].cpuTemp, 40 + MAX_TELEMETRY_HISTORY + 9);
    assert.equal(st.deviceState?.telemetry.cpu_temp_c, 40 + MAX_TELEMETRY_HISTORY + 9);

    store.clearTelemetryHistory();
    assert.equal(store.getState().telemetryHistory.length, 0);
  });

  it("updates dgpu status and patches deviceState safely", () => {
    const dgpu: DgpuStatus = { state: "Suspended", pstate: "P8", active_processes: [] };
    store.updateDgpuStatus(dgpu);
    assert.equal(store.getState().deviceState, null);

    const ds = {
      telemetry: sampleTelemetry(50, 20, 0),
      dgpu_status: null,
    } as unknown as DeviceState;
    store.setState({ deviceState: ds });
    store.updateDgpuStatus(dgpu);
    assert.deepEqual(store.getState().deviceState?.dgpu_status, dgpu);

    store.patchDeviceState((cur) => ({ ...cur, target_refresh_hz: 60 }));
    assert.equal(store.getState().deviceState?.target_refresh_hz, 60);
  });

  it("updates runtime GPU mode, build boost, and hardware profile", () => {
    const ds = {
      telemetry: sampleTelemetry(50, 20, 0),
      runtime_gpu_mode: "Hybrid",
      gpu_vfs_locked: false,
      active_gpu_leases: [],
      build_boost_active: false,
      hardware_profile: null,
    } as unknown as DeviceState;
    store.setState({ deviceState: ds });

    store.updateRuntimeGpuMode("IntegratedOnly", true, []);
    assert.equal(store.getState().deviceState?.runtime_gpu_mode, "IntegratedOnly");
    assert.equal(store.getState().deviceState?.gpu_vfs_locked, true);

    store.updateBuildBoost(true, 1700000900000);
    assert.equal(store.getState().deviceState?.build_boost_active, true);
    assert.equal(store.getState().buildBoostExpiresAtMs, 1700000900000);

    const profile = { product_name: "82RF", bios_version: "J2CN61WW" } as unknown as HardwareProfile;
    store.updateHardwareProfile(profile);
    assert.equal(store.getState().deviceState?.hardware_profile?.product_name, "82RF");
  });

  it("manages warnings and caps event log length", () => {
    for (let i = 0; i < 8; i++) {
      store.addWarning(i % 2 === 0 ? "CodeA" : "CodeB", `msg ${i}`);
    }
    assert.equal(store.getState().warnings.length, 6);

    const firstId = store.getState().warnings[0].id;
    store.dismissWarning(firstId);
    assert.equal(store.getState().warnings.length, 5);

    store.clearWarningsByCode("CodeA");
    assert.ok(store.getState().warnings.every((w) => w.code === "CodeB"));

    for (let i = 0; i < 170; i++) {
      store.pushEventLog("tick", `detail-${i}`);
    }
    assert.equal(store.getState().eventLog.length, 150);
    assert.equal(store.getState().eventLog[149].detail, "detail-169");
  });
});
