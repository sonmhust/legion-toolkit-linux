import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createApi, type DaemonInvoker } from "../api.ts";

describe("api", () => {
  it("forwards method names and parameters through daemon_call", async () => {
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
    const mockInvoke: DaemonInvoker = <T>(
      cmd: string,
      args?: Record<string, unknown>
    ): Promise<T> => {
      calls.push({ cmd, args });
      return Promise.resolve({ ok: true } as T);
    };

    const client = createApi(mockInvoke);

    await client.guiStatus();
    await client.hello();
    await client.getState();
    await client.setPowerMode("Performance");
    await client.applyPreset("Soft170W");
    await client.setToggle("Conservation", true);
    await client.setSoftLimits({ cpu_pl1_w: 45, cpu_pl2_w: 65, gpu_w: 80 });
    await client.clearSoftLimits();
    await client.setKeyboardBacklight("High");
    await client.runAutomationRule("rule_1");
    await client.runQuickAction("qa_1");
    await client.setGpuMode("HybridIgpuOnly");
    await client.setRuntimeGpuMode("IntegratedOnly");
    await client.listGpuApps();
    await client.setGpuApps([
      {
        app_id: "blender.desktop",
        name: "Blender",
        exec_preview: "/usr/bin/blender",
        desktop_file: "/usr/share/applications/blender.desktop",
        custom_binary: null,
        enabled: true,
      },
    ]);
    await client.setBuildBoost(true, 900);
    await client.getHardwareProfile();
    await client.reprobeHardware();
    await client.applyPowerOptimizer();
    await client.deactivateDgpu();
    await client.setDisplayRefreshHz(60);
    await client.setDisplayBrightness(75);
    await client.setDisplayResolution(1920, 1200);
    await client.setDisplayScale(125);
    await client.debugSimulate("TriggerParkedCustomQuirk");
    await client.debugSimulateRaw({ simulate_resume: true });

    assert.equal(calls.length, 26);
    for (const c of calls) {
      assert.equal(c.cmd, "daemon_call");
    }

    assert.deepEqual(calls[0].args, { method: "gui_status", params: null });
    assert.deepEqual(calls[1].args, { method: "hello", params: {} });
    assert.deepEqual(calls[3].args, { method: "set_power_mode", params: { mode: "Performance" } });
    assert.deepEqual(calls[4].args, { method: "apply_preset", params: { preset_id: "Soft170W" } });
    assert.deepEqual(calls[5].args, {
      method: "set_toggle",
      params: { toggle: "Conservation", on: true },
    });
    assert.deepEqual(calls[6].args, {
      method: "set_soft_limits",
      params: { limits: { cpu_pl1_w: 45, cpu_pl2_w: 65, gpu_w: 80 } },
    });
    assert.deepEqual(calls[12].args, {
      method: "set_runtime_gpu_mode",
      params: { mode: "IntegratedOnly" },
    });
    assert.deepEqual(calls[13].args, { method: "list_gpu_apps", params: {} });
    assert.deepEqual(calls[15].args, {
      method: "set_build_boost",
      params: { active: true, duration_secs: 900 },
    });
    assert.deepEqual(calls[16].args, { method: "get_hardware_profile", params: {} });
    assert.deepEqual(calls[17].args, { method: "reprobe_hardware", params: {} });
    assert.deepEqual(calls[18].args, { method: "apply_power_optimizer", params: {} });
    assert.deepEqual(calls[22].args, {
      method: "set_display_resolution",
      params: { width: 1920, height: 1200 },
    });
    assert.deepEqual(calls[25].args, {
      method: "debug_simulate",
      params: { simulate_resume: true },
    });
  });

  it("invokes Tauri host desktop app commands directly", async () => {
    const calls: Array<{ cmd: string; args?: Record<string, unknown> }> = [];
    const mockInvoke: DaemonInvoker = <T>(
      cmd: string,
      args?: Record<string, unknown>
    ): Promise<T> => {
      calls.push({ cmd, args });
      return Promise.resolve([] as T);
    };

    const client = createApi(mockInvoke);
    const apps = [
      {
        app_id: "blender.desktop",
        name: "Blender",
        exec_preview: "/usr/bin/blender",
        desktop_file: "/usr/share/applications/blender.desktop",
        custom_binary: null,
        enabled: true,
      },
    ];
    await client.listInstalledDesktopApps();
    await client.syncGpuAppDesktopOverrides(apps);
    await client.launchWithGpuWrapper("custom-test", "/usr/bin/glxinfo", ["-B"]);

    assert.deepEqual(calls, [
      { cmd: "list_installed_desktop_apps", args: undefined },
      { cmd: "sync_gpu_app_desktop_overrides", args: { apps } },
      {
        cmd: "launch_with_gpu_wrapper",
        args: { appId: "custom-test", binary: "/usr/bin/glxinfo", args: ["-B"] },
      },
    ]);
  });

  it("propagates rejection errors from the underlying invoker", async () => {
    const failingInvoke: DaemonInvoker = () => Promise.reject(new Error("IPC disconnected"));
    const client = createApi(failingInvoke);
    await assert.rejects(() => client.getState(), /IPC disconnected/);
  });
});
