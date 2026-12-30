import "./styles/base.css";
import "./styles/components.css";

import { listen, type Event as TauriEvent } from "@tauri-apps/api/event";
import { api, type DisplaySettings, type GuiStatus } from "./api.ts";
import type {
  AutomationTrigger,
  DeviceState,
  DgpuStatus,
  PresetId,
  Telemetry,
} from "./bindings";
import { el } from "./dom.ts";
import {
  formatBatteryHealth,
  formatClockTime,
  formatDrainRange,
  formatDurationMins,
  humanPowerMode,
  humanPowerSource,
  humanWarning,
} from "./humanize.ts";
import {
  store,
  toTelemetrySample,
  type StoreState,
  type TabId,
  type WarningItem,
} from "./store.ts";
import { AutomationView } from "./views/automation.ts";
import { DashboardView } from "./views/dashboard.ts";
import { DebugView } from "./views/debug.ts";
import { TuningView } from "./views/tuning.ts";

const dashboardView = new DashboardView();
const tuningView = new TuningView();
const automationView = new AutomationView();
const debugView = new DebugView();

const TAB_PANES: Record<TabId, string> = {
  dashboard: "view-dashboard",
  tuning: "view-tuning",
  automation: "view-automation",
  debug: "view-debug",
};

const BATTERY_POPOVER_ROWS: ReadonlyArray<{ rowId: string; valId: string; label: string }> = [
  { rowId: "power-info-row-health", valId: "power-info-health", label: "Battery Health" },
  { rowId: "power-info-row-cycles", valId: "power-info-cycles", label: "Cycle Count" },
  { rowId: "power-info-row-remaining", valId: "power-info-remaining", label: "Time Remaining" },
  { rowId: "power-info-row-since", valId: "power-info-since", label: "On battery since" },
  { rowId: "power-info-row-drain", valId: "power-info-drain", label: "Min / Max drain" },
];

let lastWarningsKey = "";
let openHeaderPopover: "alerts" | "power-info" | null = null;

function setElementText(elem: HTMLElement | null, text: string): void {
  if (elem && elem.textContent !== text) {
    elem.textContent = text;
  }
}

function syncPopoverState(
  btnId: string,
  popoverId: string,
  isOpen: boolean
): void {
  const btn = document.getElementById(btnId);
  const popover = document.getElementById(popoverId);
  if (btn) {
    btn.setAttribute("aria-expanded", String(isOpen));
    btn.classList.toggle("is-active", isOpen);
  }
  if (popover) {
    popover.classList.toggle("hidden", !isOpen);
    popover.hidden = !isOpen;
  }
}

function setHeaderPopover(next: "alerts" | "power-info" | null): void {
  openHeaderPopover = next;
  syncPopoverState("btn-alerts", "alerts-popover", next === "alerts");
  syncPopoverState("btn-power-info", "power-info-popover", next === "power-info");
}

function ensurePowerInfoBatteryRows(): void {
  const body = document.querySelector<HTMLElement>("#power-info-popover .popover__body");
  const summary = document.getElementById("power-info-summary");
  if (!body || document.getElementById("power-info-battery-ext")) return;

  const ext = el(
    "div",
    { id: "power-info-battery-ext", class: "popover-ext-group" },
    el(
      "div",
      { id: "power-info-low-charger", class: "badge badge--warm hidden" },
      "Lower-wattage charger connected"
    ),
    ...BATTERY_POPOVER_ROWS.map(({ rowId, valId, label }) =>
      el(
        "div",
        { id: rowId, class: "popover-kv hidden" },
        el("span", { class: "popover-kv__key" }, label),
        el("span", { class: "popover-kv__val tabular", id: valId }, "--")
      )
    )
  );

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
    return;
  }
  row.classList.remove("hidden");
  setElementText(val, text);
}

function clearKpiStrip(): void {
  setElementText(document.querySelector<HTMLElement>('[data-kpi="cpu-temp"]'), "--");
  const gpuEl = document.querySelector<HTMLElement>('[data-kpi="gpu-temp"]');
  if (gpuEl) {
    gpuEl.textContent = "--";
    gpuEl.classList.remove("kpi-item__num--asleep");
  }
  document.querySelector<HTMLElement>('[data-kpi-unit="gpu-temp"]')?.classList.remove("hidden");
  setElementText(document.querySelector<HTMLElement>('[data-kpi="wall-power"]'), "--");
  setElementText(document.querySelector<HTMLElement>('[data-kpi="battery"]'), "--");
}

function renderGpuKpi(gpuTempC: number | null): void {
  const gpuEl = document.querySelector<HTMLElement>('[data-kpi="gpu-temp"]');
  const gpuUnitEl = document.querySelector<HTMLElement>('[data-kpi-unit="gpu-temp"]');
  if (!gpuEl) return;

  if (gpuTempC !== null && Number.isFinite(gpuTempC)) {
    setElementText(gpuEl, String(Math.round(gpuTempC)));
    gpuEl.classList.remove("kpi-item__num--asleep");
    gpuUnitEl?.classList.remove("hidden");
    return;
  }
  setElementText(gpuEl, "Asleep");
  gpuEl.classList.add("kpi-item__num--asleep");
  gpuUnitEl?.classList.add("hidden");
}

function formatWallPowerKpi(t: Telemetry): string {
  const hasCpu = t.cpu_package_w !== null && Number.isFinite(t.cpu_package_w);
  const hasGpu = t.gpu_w !== null && Number.isFinite(t.gpu_w);
  if (!hasCpu && !hasGpu) return "--";
  const total = (hasCpu ? (t.cpu_package_w ?? 0) : 0) + (hasGpu ? (t.gpu_w ?? 0) : 0);
  return String(Math.round(Math.max(0, total)));
}

function renderKpiStrip(state: StoreState): void {
  const t = state.deviceState?.telemetry ?? null;
  if (!t || !state.connected) {
    clearKpiStrip();
    return;
  }
  setElementText(
    document.querySelector<HTMLElement>('[data-kpi="cpu-temp"]'),
    String(Math.round(t.cpu_temp_c))
  );
  renderGpuKpi(t.gpu_temp_c);
  setElementText(
    document.querySelector<HTMLElement>('[data-kpi="wall-power"]'),
    formatWallPowerKpi(t)
  );
  setElementText(
    document.querySelector<HTMLElement>('[data-kpi="battery"]'),
    String(Math.round(t.battery_percent))
  );
}

function renderConnectionBadge(state: StoreState): void {
  const connEl = document.getElementById("power-info-conn");
  if (!connEl) return;
  if (state.connected) {
    setElementText(connEl, state.backend === "mock" ? "Simulator" : "Connected");
    connEl.className = "badge badge--cool";
    return;
  }
  setElementText(connEl, "Reconnecting");
  connEl.className = "badge badge--hot";
}

function clearPowerInfoDetails(refreshHz: number): void {
  setElementText(document.getElementById("power-info-source"), "--");
  setElementText(document.getElementById("power-info-hz"), `${refreshHz} Hz`);
  setElementText(document.getElementById("power-info-mode"), "--");
  setElementText(document.getElementById("power-info-summary"), "Waiting for hardware status.");
  document.getElementById("power-info-low-charger")?.classList.add("hidden");
  for (const { rowId, valId } of BATTERY_POPOVER_ROWS) {
    setPopoverKvRow(rowId, valId, null);
  }
}

function renderPowerInfoBatteryRows(t: Telemetry): void {
  document
    .getElementById("power-info-low-charger")
    ?.classList.toggle("hidden", t.charger_low_wattage !== true);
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

function renderPowerInfoPopover(state: StoreState): void {
  renderConnectionBadge(state);
  const ds = state.deviceState;
  if (!ds || !state.connected) {
    clearPowerInfoDetails(state.refreshHz);
    return;
  }

  const t = ds.telemetry;
  const srcInfo = humanPowerSource(t.power_source);
  const modeInfo = humanPowerMode(t.power_mode);

  setElementText(document.getElementById("power-info-source"), srcInfo.label);
  setElementText(
    document.getElementById("power-info-hz"),
    `${state.display?.refresh_hz ?? ds.target_refresh_hz} Hz`
  );
  setElementText(document.getElementById("power-info-mode"), modeInfo.title);
  setElementText(
    document.getElementById("power-info-summary"),
    `${srcInfo.label}, ${modeInfo.summary.toLowerCase()}.`
  );
  renderPowerInfoBatteryRows(t);
}

function buildWarningBarItem(w: WarningItem): HTMLDivElement {
  const friendly = humanWarning(w.code, w.message);
  return el(
    "div",
    { class: "warning-item" },
    el(
      "div",
      { class: "warning-item__text" },
      el("strong", undefined, `${friendly.title}:`),
      " ",
      el("span", undefined, friendly.body)
    ),
    el(
      "button",
      { type: "button", class: "btn btn-sm btn-ghost", "data-dismiss-warn": w.id },
      "Dismiss"
    )
  );
}

function buildAlertEntryItem(w: WarningItem): HTMLDivElement {
  const friendly = humanWarning(w.code, w.message);
  return el(
    "div",
    { class: "alert-entry" },
    el(
      "div",
      { class: "alert-entry__copy" },
      el("span", { class: "alert-entry__title" }, friendly.title),
      el("span", { class: "alert-entry__body" }, friendly.body)
    ),
    el(
      "button",
      { type: "button", class: "btn btn-sm btn-ghost", "data-dismiss-warn": w.id },
      "Dismiss"
    )
  );
}

function renderWarningsAndAlerts(state: StoreState): void {
  const alertsDot = document.getElementById("alerts-dot");
  const alertsCount = document.getElementById("alerts-count");
  const alertsBody = document.getElementById("alerts-popover-body");
  const warningBar = document.getElementById("warning-bar");

  const hasAlerts = state.warnings.length > 0;
  alertsDot?.classList.toggle("hidden", !hasAlerts);
  if (alertsCount) {
    alertsCount.textContent = String(state.warnings.length);
    alertsCount.className = hasAlerts ? "badge badge--warm" : "badge badge-neutral";
  }
  warningBar?.classList.toggle("hidden", !hasAlerts);

  const warningsKey = state.warnings.map((w) => `${w.id}:${w.code}:${w.message}`).join("|");
  if (warningsKey === lastWarningsKey) {
    return;
  }
  lastWarningsKey = warningsKey;

  if (warningBar) {
    warningBar.replaceChildren(...state.warnings.map(buildWarningBarItem));
  }

  if (alertsBody) {
    if (!hasAlerts) {
      alertsBody.replaceChildren(
        el("p", { class: "popover__empty" }, "Everything looks normal. No active alerts.")
      );
    } else {
      alertsBody.replaceChildren(...state.warnings.map(buildAlertEntryItem));
    }
  }
}

function resolveModelName(state: StoreState): string {
  if (!state.connected) return "Detecting model...";
  return (
    state.deviceState?.device_info?.model_name?.trim() ||
    state.capabilities?.model_name.trim() ||
    "Detecting model..."
  );
}

function syncTabVisibility(activeTab: TabId): void {
  document.querySelectorAll<HTMLButtonElement>(".dock-btn[data-tab]").forEach((btn) => {
    const isActive = btn.dataset.tab === activeTab;
    btn.classList.toggle("active", isActive);
    btn.setAttribute("aria-selected", String(isActive));
    btn.tabIndex = isActive ? 0 : -1;
  });

  (Object.keys(TAB_PANES) as TabId[]).forEach((tab) => {
    const pane = document.getElementById(TAB_PANES[tab]);
    if (!pane) return;
    const hidden = tab !== activeTab;
    pane.classList.toggle("hidden", hidden);
    pane.hidden = hidden;
  });
}

function renderChrome(state: StoreState): void {
  document.getElementById("conn-banner")?.classList.toggle("hidden", state.connected);
  setElementText(document.getElementById("brand-model-name"), resolveModelName(state));

  if (state.backend !== "mock" && state.activeTab === "debug") {
    store.setState({ activeTab: "dashboard" });
    return;
  }

  renderKpiStrip(state);
  renderPowerInfoPopover(state);
  renderWarningsAndAlerts(state);
  syncTabVisibility(state.activeTab);
}

function applyDisconnectedStatus(status: GuiStatus): void {
  store.setState({
    connected: false,
    backend: null,
    capabilities: null,
    refreshHz: status.refresh_hz,
    display: status.display ?? null,
    deviceState: null,
    telemetryHistory: [],
  });
}

function applyDeviceSnapshot(ds: DeviceState, refreshHz: number): void {
  const shouldSeed = store.getState().telemetryHistory.length === 0;
  store.setState({
    deviceState: ds,
    refreshHz,
    ...(shouldSeed ? { telemetryHistory: [toTelemetrySample(ds.telemetry)] } : {}),
  });
}

async function fetchDaemonSnapshot(displayRefreshHz?: number): Promise<void> {
  try {
    const [ds, cfg] = await Promise.all([api.getState(), api.getConfig()]);
    const shouldSeed = store.getState().telemetryHistory.length === 0;
    store.setState({
      deviceState: ds,
      config: cfg,
      refreshHz: displayRefreshHz ?? ds.target_refresh_hz,
      ...(shouldSeed ? { telemetryHistory: [toTelemetrySample(ds.telemetry)] } : {}),
    });
  } catch (err) {
    store.pushEventLog("sync_error", String(err));
  }
}

async function hydrateMissingDeviceState(): Promise<void> {
  try {
    const ds = await api.getState();
    applyDeviceSnapshot(ds, ds.target_refresh_hz);
  } catch {
    // Ignore transient hydration failures; next telemetry tick or sync will recover.
  }
}

async function syncInitialData(): Promise<void> {
  const syncBtn = document.getElementById("btn-sync");
  syncBtn?.classList.add("is-spinning");
  try {
    const status = await api.guiStatus();
    if (!status.connected) {
      applyDisconnectedStatus(status);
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

function handleDaemonStatus(event: TauriEvent<GuiStatus>): void {
  const status = event.payload;
  if (!status.connected) {
    applyDisconnectedStatus(status);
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
  fetchDaemonSnapshot(status.display?.refresh_hz).catch(() => undefined);
}

function handleTelemetryEvent(event: TauriEvent<Telemetry>): void {
  const telemetry = event.payload;
  const hadDeviceState = store.getState().deviceState !== null;
  store.updateTelemetry(telemetry);
  if (!hadDeviceState) {
    hydrateMissingDeviceState().catch(() => undefined);
  }
  const gpuStr = telemetry.gpu_temp_c !== null ? `${telemetry.gpu_temp_c.toFixed(1)}C` : "None";
  store.pushEventLog(
    "telemetry",
    `src=${telemetry.power_source} mode=${telemetry.power_mode} cpu=${telemetry.cpu_temp_c.toFixed(
      1
    )}C gpu=${gpuStr}`
  );
}

function handleStateChanged(event: TauriEvent<DeviceState>): void {
  const ds = event.payload;
  applyDeviceSnapshot(ds, ds.target_refresh_hz);
  store.pushEventLog(
    "state_changed",
    `preset=${ds.active_preset ?? "None"} mode=${ds.telemetry.power_mode} src=${ds.telemetry.power_source}`
  );
}

function handleDgpuStatus(event: TauriEvent<DgpuStatus>): void {
  const dgpu = event.payload;
  store.updateDgpuStatus(dgpu);
  store.pushEventLog("dgpu_status", `state=${dgpu.state} procs=${dgpu.active_processes.length}`);
}

function handlePresetApplied(event: TauriEvent<{ preset_id: PresetId; reason: string }>): void {
  store.pushEventLog(
    "preset_applied",
    `preset=${event.payload.preset_id} reason=${event.payload.reason}`
  );
}

function handleThermalGuard(
  event: TauriEvent<{ step: number; active: boolean; cpu_temp_c: number; gpu_temp_c: number | null }>
): void {
  const p = event.payload;
  store.pushEventLog(
    "thermal_guard",
    `step=${p.step} active=${p.active} cpu=${p.cpu_temp_c.toFixed(1)}C`
  );
}

function handleWarningEvent(event: TauriEvent<{ code: string; message: string }>): void {
  store.addWarning(event.payload.code, event.payload.message);
  store.pushEventLog("warning", `[${event.payload.code}] ${event.payload.message}`);
}

function handleDisplayChanged(event: TauriEvent<DisplaySettings>): void {
  const display = event.payload;
  store.setState({ display, refreshHz: display.refresh_hz });
  store.pushEventLog(
    "display_changed",
    `brightness=${display.brightness_percent}% res=${display.width}x${display.height} scale=${display.scale_percent}% hz=${display.refresh_hz}`
  );
}

function handleAutomationExecuted(
  event: TauriEvent<{
    rule_id: string;
    trigger: AutomationTrigger;
    applied_steps: number;
    skipped_steps: number;
  }>
): void {
  const p = event.payload;
  const triggerStr = typeof p.trigger === "string" ? p.trigger : JSON.stringify(p.trigger);
  store.pushEventLog(
    "automation_executed",
    `rule=${p.rule_id} trigger=${triggerStr} applied=${p.applied_steps} skipped=${p.skipped_steps}`
  );
}

async function setupListeners(): Promise<void> {
  await Promise.all([
    listen<GuiStatus>("daemon_status", handleDaemonStatus),
    listen<Telemetry>("telemetry", handleTelemetryEvent),
    listen<DeviceState>("state_changed", handleStateChanged),
    listen<DgpuStatus>("dgpu_status", handleDgpuStatus),
    listen<{ preset_id: PresetId; reason: string }>("preset_applied", handlePresetApplied),
    listen<{ step: number; active: boolean; cpu_temp_c: number; gpu_temp_c: number | null }>(
      "thermal_guard",
      handleThermalGuard
    ),
    listen<{ code: string; message: string }>("warning", handleWarningEvent),
    listen<DisplaySettings>("display_changed", handleDisplayChanged),
    listen<{
      rule_id: string;
      trigger: AutomationTrigger;
      applied_steps: number;
      skipped_steps: number;
    }>("automation_executed", handleAutomationExecuted),
  ]);
}

function resolveNextTabIndex(key: string, currentIdx: number, count: number): number | null {
  if (key === "ArrowRight") return (currentIdx + 1) % count;
  if (key === "ArrowLeft") return (currentIdx - 1 + count) % count;
  if (key === "Home") return 0;
  if (key === "End") return count - 1;
  return null;
}

function handleTabClick(this: HTMLButtonElement): void {
  store.setState({ activeTab: this.dataset.tab as TabId });
}

function createTabKeydownHandler(tabs: HTMLButtonElement[]): (ev: KeyboardEvent) => void {
  return (ev: KeyboardEvent) => {
    const visibleTabs = tabs.filter((t) => !t.classList.contains("hidden"));
    if (visibleTabs.length === 0) return;

    const currentIdx = visibleTabs.indexOf(document.activeElement as HTMLButtonElement);
    if (currentIdx === -1) return;

    const nextIdx = resolveNextTabIndex(ev.key, currentIdx, visibleTabs.length);
    if (nextIdx === null) return;

    ev.preventDefault();
    const target = visibleTabs[nextIdx];
    target.focus();
    store.setState({ activeTab: target.dataset.tab as TabId });
  };
}

function setupTabNavigation(): void {
  const tablist = document.querySelector<HTMLElement>('.floating-dock[role="tablist"]');
  const tabs = Array.from(document.querySelectorAll<HTMLButtonElement>(".dock-btn[data-tab]"));

  for (const btn of tabs) {
    btn.addEventListener("click", handleTabClick);
  }
  tablist?.addEventListener("keydown", createTabKeydownHandler(tabs));
}

function handleSyncClick(): void {
  syncInitialData().catch(() => undefined);
}

function handleAlertsClick(ev: MouseEvent): void {
  ev.stopPropagation();
  setHeaderPopover(openHeaderPopover === "alerts" ? null : "alerts");
}

function handlePowerInfoClick(ev: MouseEvent): void {
  ev.stopPropagation();
  setHeaderPopover(openHeaderPopover === "power-info" ? null : "power-info");
}

function handleDocumentClick(ev: MouseEvent): void {
  if (!openHeaderPopover) return;
  const actionsWrap = document.querySelector<HTMLElement>(".kpi-actions");
  const target = ev.target as Node | null;
  if (actionsWrap && target && actionsWrap.contains(target)) {
    return;
  }
  setHeaderPopover(null);
}

function handleDocumentKeydown(ev: KeyboardEvent): void {
  if (ev.key === "Escape" && openHeaderPopover) {
    setHeaderPopover(null);
  }
}

function handleDismissWarningClick(ev: Event): void {
  const target = ev.target as HTMLElement | null;
  const btn = target?.closest<HTMLElement>("[data-dismiss-warn]");
  const idStr = btn?.dataset.dismissWarn;
  if (idStr) {
    store.dismissWarning(Number(idStr));
  }
}

function setupHeaderControls(): void {
  ensurePowerInfoBatteryRows();

  document.getElementById("btn-sync")?.addEventListener("click", handleSyncClick);
  document.getElementById("btn-alerts")?.addEventListener("click", handleAlertsClick);
  document.getElementById("btn-power-info")?.addEventListener("click", handlePowerInfoClick);
  document.addEventListener("click", handleDocumentClick);
  document.addEventListener("keydown", handleDocumentKeydown);
  document.getElementById("warning-bar")?.addEventListener("click", handleDismissWarningClick);
  document
    .getElementById("alerts-popover-body")
    ?.addEventListener("click", handleDismissWarningClick);
}

function renderAllViews(state: StoreState): void {
  renderChrome(state);
  dashboardView.update(state);
  tuningView.update(state);
  automationView.update(state);
  debugView.update(state);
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

  store.subscribe(renderAllViews);
  renderAllViews(store.getState());

  setupListeners()
    .then(() => syncInitialData())
    .catch((err) => store.pushEventLog("init_error", String(err)));
}

bootstrap();
