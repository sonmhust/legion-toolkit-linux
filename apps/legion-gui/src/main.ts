import "./styles/base.css";
import "./styles/components.css";

import { listen } from "@tauri-apps/api/event";
import { api, type DisplaySettings, type GuiStatus } from "./api";
import type {
  AutomationTrigger,
  DeviceState,
  DgpuStatus,
  PresetId,
  Telemetry,
} from "./bindings";
import {
  escapeHtml,
  formatBatteryHealth,
  formatClockTime,
  formatDrainRange,
  formatDurationMins,
  humanPowerMode,
  humanPowerSource,
  humanWarning,
} from "./humanize";
import { store, toTelemetrySample, type StoreState, type TabId } from "./store";
import { AutomationView } from "./views/automation";
import { DashboardView } from "./views/dashboard";
import { DebugView } from "./views/debug";
import { TuningView } from "./views/tuning";

const dashboardView = new DashboardView();
const tuningView = new TuningView();
const automationView = new AutomationView();
const debugView = new DebugView();

let lastWarningsKey = "";
let openHeaderPopover: "alerts" | "power-info" | null = null;

function setHeaderPopover(next: "alerts" | "power-info" | null): void {
  openHeaderPopover = next;

  const alertsBtn = document.getElementById("btn-alerts");
  const alertsPopover = document.getElementById("alerts-popover");
  const powerBtn = document.getElementById("btn-power-info");
  const powerPopover = document.getElementById("power-info-popover");

  const alertsOpen = next === "alerts";
  const powerOpen = next === "power-info";

  if (alertsBtn) {
    alertsBtn.setAttribute("aria-expanded", String(alertsOpen));
    alertsBtn.classList.toggle("is-active", alertsOpen);
  }
  if (alertsPopover) {
    alertsPopover.classList.toggle("hidden", !alertsOpen);
    alertsPopover.hidden = !alertsOpen;
  }

  if (powerBtn) {
    powerBtn.setAttribute("aria-expanded", String(powerOpen));
    powerBtn.classList.toggle("is-active", powerOpen);
  }
  if (powerPopover) {
    powerPopover.classList.toggle("hidden", !powerOpen);
    powerPopover.hidden = !powerOpen;
  }
}

function ensurePowerInfoBatteryRows(): void {
  const body = document.querySelector<HTMLElement>("#power-info-popover .popover__body");
  const summary = document.getElementById("power-info-summary");
  if (!body || document.getElementById("power-info-battery-ext")) return;

  const ext = document.createElement("div");
  ext.id = "power-info-battery-ext";
  ext.className = "popover-ext-group";
  ext.innerHTML = `
    <div id="power-info-low-charger" class="badge badge--warm hidden">Lower-wattage charger connected</div>
    <div id="power-info-row-health" class="popover-kv hidden">
      <span class="popover-kv__key">Battery Health</span>
      <span class="popover-kv__val tabular" id="power-info-health">--</span>
    </div>
    <div id="power-info-row-cycles" class="popover-kv hidden">
      <span class="popover-kv__key">Cycle Count</span>
      <span class="popover-kv__val tabular" id="power-info-cycles">--</span>
    </div>
    <div id="power-info-row-remaining" class="popover-kv hidden">
      <span class="popover-kv__key">Time Remaining</span>
      <span class="popover-kv__val tabular" id="power-info-remaining">--</span>
    </div>
    <div id="power-info-row-since" class="popover-kv hidden">
      <span class="popover-kv__key">On battery since</span>
      <span class="popover-kv__val tabular" id="power-info-since">--</span>
    </div>
    <div id="power-info-row-drain" class="popover-kv hidden">
      <span class="popover-kv__key">Min / Max drain</span>
      <span class="popover-kv__val tabular" id="power-info-drain">--</span>
    </div>
  `;
  if (summary && summary.parentElement === body) {
    body.insertBefore(ext, summary);
  } else {
    body.appendChild(ext);
  }
}

function setPopoverKvRow(rowId: string, valId: string, text: string | null): void {
  const row = document.getElementById(rowId);
  const val = document.getElementById(valId);
  if (!row || !val) return;
  if (text === null) {
    row.classList.add("hidden");
  } else {
    row.classList.remove("hidden");
    if (val.textContent !== text) {
      val.textContent = text;
    }
  }
}

function renderKpiStrip(state: StoreState): void {
  const cpuEl = document.querySelector<HTMLElement>('[data-kpi="cpu-temp"]');
  const gpuEl = document.querySelector<HTMLElement>('[data-kpi="gpu-temp"]');
  const gpuUnitEl = document.querySelector<HTMLElement>('[data-kpi-unit="gpu-temp"]');
  const wallEl = document.querySelector<HTMLElement>('[data-kpi="wall-power"]');
  const batEl = document.querySelector<HTMLElement>('[data-kpi="battery"]');

  const t = state.deviceState?.telemetry ?? null;
  if (!t || !state.connected) {
    if (cpuEl) cpuEl.textContent = "--";
    if (gpuEl) {
      gpuEl.textContent = "--";
      gpuEl.classList.remove("kpi-item__num--asleep");
    }
    if (gpuUnitEl) gpuUnitEl.classList.remove("hidden");
    if (wallEl) wallEl.textContent = "--";
    if (batEl) batEl.textContent = "--";
    return;
  }

  if (cpuEl) {
    const nextCpu = String(Math.round(t.cpu_temp_c));
    if (cpuEl.textContent !== nextCpu) cpuEl.textContent = nextCpu;
  }

  if (gpuEl) {
    if (t.gpu_temp_c !== null && Number.isFinite(t.gpu_temp_c)) {
      const nextGpu = String(Math.round(t.gpu_temp_c));
      if (gpuEl.textContent !== nextGpu) gpuEl.textContent = nextGpu;
      gpuEl.classList.remove("kpi-item__num--asleep");
      if (gpuUnitEl) gpuUnitEl.classList.remove("hidden");
    } else {
      if (gpuEl.textContent !== "Asleep") gpuEl.textContent = "Asleep";
      gpuEl.classList.add("kpi-item__num--asleep");
      if (gpuUnitEl) gpuUnitEl.classList.add("hidden");
    }
  }

  if (wallEl) {
    const hasCpu = t.cpu_package_w !== null && Number.isFinite(t.cpu_package_w);
    const hasGpu = t.gpu_w !== null && Number.isFinite(t.gpu_w);
    const nextWall =
      hasCpu || hasGpu
        ? String(
            Math.round(Math.max(0, (hasCpu ? (t.cpu_package_w ?? 0) : 0) + (hasGpu ? (t.gpu_w ?? 0) : 0)))
          )
        : "--";
    if (wallEl.textContent !== nextWall) wallEl.textContent = nextWall;
  }

  if (batEl) {
    const nextBat = String(Math.round(t.battery_percent));
    if (batEl.textContent !== nextBat) batEl.textContent = nextBat;
  }
}

function renderPowerInfoPopover(state: StoreState): void {
  const connEl = document.getElementById("power-info-conn");
  const sourceEl = document.getElementById("power-info-source");
  const hzEl = document.getElementById("power-info-hz");
  const modeEl = document.getElementById("power-info-mode");
  const summaryEl = document.getElementById("power-info-summary");
  const lowChargerEl = document.getElementById("power-info-low-charger");

  if (connEl) {
    if (state.connected) {
      const label = state.backend === "mock" ? "Simulator" : "Connected";
      if (connEl.textContent !== label) connEl.textContent = label;
      connEl.className = "badge badge--cool";
    } else {
      if (connEl.textContent !== "Reconnecting") connEl.textContent = "Reconnecting";
      connEl.className = "badge badge--hot";
    }
  }

  const ds = state.deviceState;
  if (!ds || !state.connected) {
    if (sourceEl) sourceEl.textContent = "--";
    if (hzEl) hzEl.textContent = `${state.refreshHz} Hz`;
    if (modeEl) modeEl.textContent = "--";
    if (summaryEl) summaryEl.textContent = "Waiting for hardware status.";
    if (lowChargerEl) lowChargerEl.classList.add("hidden");
    setPopoverKvRow("power-info-row-health", "power-info-health", null);
    setPopoverKvRow("power-info-row-cycles", "power-info-cycles", null);
    setPopoverKvRow("power-info-row-remaining", "power-info-remaining", null);
    setPopoverKvRow("power-info-row-since", "power-info-since", null);
    setPopoverKvRow("power-info-row-drain", "power-info-drain", null);
    return;
  }

  const t = ds.telemetry;
  const srcInfo = humanPowerSource(t.power_source);
  const modeInfo = humanPowerMode(t.power_mode);

  if (sourceEl && sourceEl.textContent !== srcInfo.label) sourceEl.textContent = srcInfo.label;
  const hzText = `${state.display?.refresh_hz ?? ds.target_refresh_hz} Hz`;
  if (hzEl && hzEl.textContent !== hzText) hzEl.textContent = hzText;
  if (modeEl && modeEl.textContent !== modeInfo.title) modeEl.textContent = modeInfo.title;
  const summaryText = `${srcInfo.label}, ${modeInfo.summary.toLowerCase()}.`;
  if (summaryEl && summaryEl.textContent !== summaryText) summaryEl.textContent = summaryText;

  if (lowChargerEl) {
    lowChargerEl.classList.toggle("hidden", t.charger_low_wattage !== true);
  }

  setPopoverKvRow("power-info-row-health", "power-info-health", formatBatteryHealth(t));
  setPopoverKvRow(
    "power-info-row-cycles",
    "power-info-cycles",
    t.battery_cycle_count !== null && Number.isFinite(t.battery_cycle_count)
      ? `${t.battery_cycle_count} cycles`
      : null
  );
  setPopoverKvRow(
    "power-info-row-remaining",
    "power-info-remaining",
    t.battery_time_remaining_mins !== null && Number.isFinite(t.battery_time_remaining_mins)
      ? formatDurationMins(t.battery_time_remaining_mins)
      : null
  );
  setPopoverKvRow(
    "power-info-row-since",
    "power-info-since",
    t.on_battery_since_ms !== null && Number.isFinite(t.on_battery_since_ms)
      ? formatClockTime(t.on_battery_since_ms)
      : null
  );
  setPopoverKvRow(
    "power-info-row-drain",
    "power-info-drain",
    formatDrainRange(t.battery_min_discharge_w, t.battery_max_discharge_w)
  );
}

function renderWarningsAndAlerts(state: StoreState): void {
  const alertsDot = document.getElementById("alerts-dot");
  const alertsCount = document.getElementById("alerts-count");
  const alertsBody = document.getElementById("alerts-popover-body");
  const warningBar = document.getElementById("warning-bar");

  const hasAlerts = state.warnings.length > 0;
  if (alertsDot) {
    alertsDot.classList.toggle("hidden", !hasAlerts);
  }
  if (alertsCount) {
    alertsCount.textContent = String(state.warnings.length);
    alertsCount.className = hasAlerts ? "badge badge--warm" : "badge badge-neutral";
  }

  if (warningBar) {
    warningBar.classList.toggle("hidden", !hasAlerts);
  }

  const warningsKey = state.warnings.map((w) => `${w.id}:${w.code}:${w.message}`).join("|");
  if (warningsKey === lastWarningsKey) {
    return;
  }
  lastWarningsKey = warningsKey;

  if (warningBar) {
    warningBar.innerHTML = state.warnings
      .map((w) => {
        const friendly = humanWarning(w.code, w.message);
        return `
      <div class="warning-item">
        <div class="warning-item__text">
          <strong>${escapeHtml(friendly.title)}:</strong>
          <span>${escapeHtml(friendly.body)}</span>
        </div>
        <button type="button" class="btn btn-sm btn-ghost" data-dismiss-warn="${w.id}">Dismiss</button>
      </div>`;
      })
      .join("");
  }

  if (alertsBody) {
    if (!hasAlerts) {
      alertsBody.innerHTML = `<p class="popover__empty">Everything looks normal. No active alerts.</p>`;
    } else {
      alertsBody.innerHTML = state.warnings
        .map((w) => {
          const friendly = humanWarning(w.code, w.message);
          return `
        <div class="alert-entry">
          <div class="alert-entry__copy">
            <span class="alert-entry__title">${escapeHtml(friendly.title)}</span>
            <span class="alert-entry__body">${escapeHtml(friendly.body)}</span>
          </div>
          <button type="button" class="btn btn-sm btn-ghost" data-dismiss-warn="${w.id}">Dismiss</button>
        </div>`;
        })
        .join("");
    }
  }
}

function renderChrome(state: StoreState): void {
  const connBanner = document.getElementById("conn-banner");
  const modelEl = document.getElementById("brand-model-name");

  if (connBanner) {
    connBanner.classList.toggle("hidden", state.connected);
  }

  if (modelEl) {
    const modelName =
      state.connected &&
      (state.deviceState?.device_info?.model_name?.trim() || state.capabilities?.model_name.trim())
        ? (
            state.deviceState?.device_info?.model_name?.trim() ||
            state.capabilities?.model_name.trim() ||
            "Detecting model..."
          )
        : "Detecting model...";
    if (modelEl.textContent !== modelName) {
      modelEl.textContent = modelName;
    }
  }

  const isMock = state.backend === "mock";
  if (!isMock && state.activeTab === "debug") {
    store.setState({ activeTab: "dashboard" });
    return;
  }

  renderKpiStrip(state);
  renderPowerInfoPopover(state);
  renderWarningsAndAlerts(state);

  const panes: Record<TabId, string> = {
    dashboard: "view-dashboard",
    tuning: "view-tuning",
    automation: "view-automation",
    debug: "view-debug",
  };

  document.querySelectorAll<HTMLButtonElement>(".dock-btn[data-tab]").forEach((btn) => {
    const isActive = btn.dataset.tab === state.activeTab;
    btn.classList.toggle("active", isActive);
    btn.setAttribute("aria-selected", String(isActive));
    btn.tabIndex = isActive ? 0 : -1;
  });

  (Object.keys(panes) as TabId[]).forEach((tab) => {
    const el = document.getElementById(panes[tab]);
    if (el) {
      const hidden = tab !== state.activeTab;
      el.classList.toggle("hidden", hidden);
      el.hidden = hidden;
    }
  });
}

async function syncInitialData(): Promise<void> {
  const syncBtn = document.getElementById("btn-sync");
  syncBtn?.classList.add("is-spinning");
  try {
    const status = await api.guiStatus();
    if (!status.connected) {
      store.setState({
        connected: false,
        backend: null,
        capabilities: null,
        refreshHz: status.refresh_hz,
        display: status.display ?? null,
        deviceState: null,
        telemetryHistory: [],
      });
      return;
    }
    store.setState({
      connected: status.connected,
      backend: status.backend,
      capabilities: status.capabilities,
      refreshHz: status.refresh_hz,
      display: status.display ?? store.getState().display,
    });
    const [ds, cfg] = await Promise.all([api.getState(), api.getConfig()]);
    const shouldSeed = store.getState().telemetryHistory.length === 0;
    store.setState({
      deviceState: ds,
      config: cfg,
      refreshHz: status.display?.refresh_hz ?? ds.target_refresh_hz,
      ...(shouldSeed ? { telemetryHistory: [toTelemetrySample(ds.telemetry)] } : {}),
    });
  } catch (err) {
    store.pushEventLog("init_error", String(err));
  } finally {
    syncBtn?.classList.remove("is-spinning");
  }
}

async function setupListeners(): Promise<void> {
  await listen<GuiStatus>("daemon_status", (event) => {
    const status = event.payload;
    if (!status.connected) {
      store.setState({
        connected: false,
        backend: null,
        capabilities: null,
        refreshHz: status.refresh_hz,
        display: status.display ?? null,
        deviceState: null,
        telemetryHistory: [],
      });
      store.pushEventLog("daemon_status", "connected=false backend=none");
      return;
    }

    store.setState({
      connected: true,
      backend: status.backend,
      capabilities: status.capabilities,
      refreshHz: status.refresh_hz,
      display: status.display ?? store.getState().display,
    });
    store.pushEventLog(
      "daemon_status",
      `connected=${status.connected} backend=${status.backend ?? "none"}`
    );
    void Promise.all([api.getState(), api.getConfig()])
      .then(([ds, cfg]) => {
        const shouldSeed = store.getState().telemetryHistory.length === 0;
        store.setState({
          deviceState: ds,
          config: cfg,
          refreshHz: status.display?.refresh_hz ?? ds.target_refresh_hz,
          ...(shouldSeed ? { telemetryHistory: [toTelemetrySample(ds.telemetry)] } : {}),
        });
      })
      .catch((err) => store.pushEventLog("sync_error", String(err)));
  });

  await listen<Telemetry>("telemetry", (event) => {
    const telemetry = event.payload;
    const hadDeviceState = store.getState().deviceState !== null;
    store.updateTelemetry(telemetry);
    if (!hadDeviceState) {
      void api
        .getState()
        .then((ds) => {
          const shouldSeed = store.getState().telemetryHistory.length === 0;
          store.setState({
            deviceState: ds,
            refreshHz: ds.target_refresh_hz,
            ...(shouldSeed ? { telemetryHistory: [toTelemetrySample(ds.telemetry)] } : {}),
          });
        })
        .catch(() => {});
    }
    store.pushEventLog(
      "telemetry",
      `src=${telemetry.power_source} mode=${telemetry.power_mode} cpu=${telemetry.cpu_temp_c.toFixed(
        1
      )}C gpu=${telemetry.gpu_temp_c !== null ? `${telemetry.gpu_temp_c.toFixed(1)}C` : "None"}`
    );
  });

  await listen<DeviceState>("state_changed", (event) => {
    const ds = event.payload;
    const shouldSeed = store.getState().telemetryHistory.length === 0;
    store.setState({
      deviceState: ds,
      refreshHz: ds.target_refresh_hz,
      ...(shouldSeed ? { telemetryHistory: [toTelemetrySample(ds.telemetry)] } : {}),
    });
    store.pushEventLog(
      "state_changed",
      `preset=${ds.active_preset ?? "None"} mode=${ds.telemetry.power_mode} src=${ds.telemetry.power_source}`
    );
  });

  await listen<DgpuStatus>("dgpu_status", (event) => {
    const dgpu = event.payload;
    store.updateDgpuStatus(dgpu);
    store.pushEventLog(
      "dgpu_status",
      `state=${dgpu.state} procs=${dgpu.active_processes.length}`
    );
  });

  await listen<{ preset_id: PresetId; reason: string }>("preset_applied", (event) => {
    store.pushEventLog(
      "preset_applied",
      `preset=${event.payload.preset_id} reason=${event.payload.reason}`
    );
  });

  await listen<{ step: number; active: boolean; cpu_temp_c: number; gpu_temp_c: number | null }>(
    "thermal_guard",
    (event) => {
      const p = event.payload;
      store.pushEventLog(
        "thermal_guard",
        `step=${p.step} active=${p.active} cpu=${p.cpu_temp_c.toFixed(1)}C`
      );
    }
  );

  await listen<{ code: string; message: string }>("warning", (event) => {
    store.addWarning(event.payload.code, event.payload.message);
    store.pushEventLog("warning", `[${event.payload.code}] ${event.payload.message}`);
  });

  await listen<DisplaySettings>("display_changed", (event) => {
    const display = event.payload;
    store.setState({
      display,
      refreshHz: display.refresh_hz,
    });
    store.pushEventLog(
      "display_changed",
      `brightness=${display.brightness_percent}% res=${display.width}x${display.height} scale=${display.scale_percent}% hz=${display.refresh_hz}`
    );
  });

  await listen<{
    rule_id: string;
    trigger: AutomationTrigger;
    applied_steps: number;
    skipped_steps: number;
  }>("automation_executed", (event) => {
    const p = event.payload;
    const triggerStr =
      typeof p.trigger === "string" ? p.trigger : JSON.stringify(p.trigger);
    store.pushEventLog(
      "automation_executed",
      `rule=${p.rule_id} trigger=${triggerStr} applied=${p.applied_steps} skipped=${p.skipped_steps}`
    );
  });
}

function setupTabNavigation(): void {
  const tablist = document.querySelector<HTMLElement>('.floating-dock[role="tablist"]');
  const tabs = Array.from(document.querySelectorAll<HTMLButtonElement>(".dock-btn[data-tab]"));

  tabs.forEach((btn) => {
    btn.addEventListener("click", () => {
      store.setState({ activeTab: btn.dataset.tab as TabId });
    });
  });

  tablist?.addEventListener("keydown", (ev) => {
    const visibleTabs = tabs.filter((t) => !t.classList.contains("hidden"));
    if (visibleTabs.length === 0) return;

    const currentIdx = visibleTabs.indexOf(document.activeElement as HTMLButtonElement);
    if (currentIdx === -1) return;

    let nextIdx: number | null = null;
    if (ev.key === "ArrowRight") {
      nextIdx = (currentIdx + 1) % visibleTabs.length;
    } else if (ev.key === "ArrowLeft") {
      nextIdx = (currentIdx - 1 + visibleTabs.length) % visibleTabs.length;
    } else if (ev.key === "Home") {
      nextIdx = 0;
    } else if (ev.key === "End") {
      nextIdx = visibleTabs.length - 1;
    }

    if (nextIdx !== null) {
      ev.preventDefault();
      const target = visibleTabs[nextIdx];
      target.focus();
      store.setState({ activeTab: target.dataset.tab as TabId });
    }
  });
}

function setupHeaderControls(): void {
  ensurePowerInfoBatteryRows();

  const syncBtn = document.getElementById("btn-sync");
  const alertsBtn = document.getElementById("btn-alerts");
  const powerBtn = document.getElementById("btn-power-info");
  const actionsWrap = document.querySelector<HTMLElement>(".kpi-actions");

  syncBtn?.addEventListener("click", () => {
    void syncInitialData();
  });

  alertsBtn?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    setHeaderPopover(openHeaderPopover === "alerts" ? null : "alerts");
  });

  powerBtn?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    setHeaderPopover(openHeaderPopover === "power-info" ? null : "power-info");
  });

  document.addEventListener("click", (ev) => {
    if (!openHeaderPopover) return;
    const target = ev.target as Node | null;
    if (actionsWrap && target && actionsWrap.contains(target)) {
      return;
    }
    setHeaderPopover(null);
  });

  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape" && openHeaderPopover) {
      setHeaderPopover(null);
    }
  });

  const handleDismissClick = (ev: Event): void => {
    const target = ev.target as HTMLElement | null;
    const btn = target?.closest<HTMLElement>("[data-dismiss-warn]");
    const idStr = btn?.dataset.dismissWarn;
    if (idStr) {
      store.dismissWarning(Number(idStr));
    }
  };

  document.getElementById("warning-bar")?.addEventListener("click", handleDismissClick);
  document.getElementById("alerts-popover-body")?.addEventListener("click", handleDismissClick);
}

function bootstrap(): void {
  const dashEl = document.getElementById("view-dashboard");
  const tuningEl = document.getElementById("view-tuning");
  const autoEl = document.getElementById("view-automation");
  const debugEl = document.getElementById("view-debug");

  if (dashEl) dashboardView.mount(dashEl);
  if (tuningEl) tuningView.mount(tuningEl);
  if (autoEl) automationView.mount(autoEl);
  if (debugEl) debugView.mount(debugEl);

  setupTabNavigation();
  setupHeaderControls();

  store.subscribe((state) => {
    renderChrome(state);
    dashboardView.update(state);
    tuningView.update(state);
    automationView.update(state);
    debugView.update(state);
  });

  const initial = store.getState();
  renderChrome(initial);
  dashboardView.update(initial);
  tuningView.update(initial);
  automationView.update(initial);
  debugView.update(initial);

  void setupListeners().then(() => syncInitialData());
}

bootstrap();
