import "./styles/fonts.css";
import "./styles/base.css";
import "./styles/components.css";

import { listen, type Event as TauriEvent } from "@tauri-apps/api/event";
import { api, type DisplaySettings, type GuiStatus } from "./api.ts";
import type {
  AutomationTrigger,
  DeviceState,
  DgpuStatus,
  GpuLeaseInfo,
  PresetId,
  RuntimeGpuMode,
  Telemetry,
} from "./bindings";
import { el } from "./dom.ts";
import {
  formatBatteryHealth,
  formatClockTime,
  formatDrainRange,
  formatDurationMins,
  humanWarning,
} from "./humanize.ts";
import { getLanguage, setLanguage, t } from "./i18n/index.ts";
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
import { HardwareView } from "./views/hardware.ts";
import { applyThemeToDocument, SettingsView } from "./views/settings.ts";
import { TuningView } from "./views/tuning.ts";

const dashboardView = new DashboardView();
const tuningView = new TuningView();
const hardwareView = new HardwareView();
const automationView = new AutomationView();
const settingsView = new SettingsView();
const debugView = new DebugView();

const TAB_PANES: Record<TabId, string> = {
  dashboard: "view-dashboard",
  tuning: "view-tuning",
  hardware: "view-hardware",
  automation: "view-automation",
  settings: "view-settings",
  debug: "view-debug",
};

let lastWarningsKey = "";
let openHeaderPopover: "alerts" | "power-info" | null = null;

function setElementText(elem: HTMLElement | null, text: string): void {
  if (elem && elem.textContent !== text) {
    elem.textContent = text;
  }
}

function applyStaticTranslations(): void {
  document.querySelectorAll<HTMLElement>("[data-i18n]").forEach((node) => {
    const key = node.dataset.i18n;
    if (!key) return;
    setElementText(node, t(key));
  });
  document.querySelectorAll<HTMLElement>("[data-i18n-title]").forEach((node) => {
    const key = node.dataset.i18nTitle;
    if (!key) return;
    const text = t(key);
    if (node.getAttribute("title") !== text) node.setAttribute("title", text);
    if (node.getAttribute("aria-label") !== text) node.setAttribute("aria-label", text);
  });
}

function syncPopoverState(btnId: string, popoverId: string, isOpen: boolean): void {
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

  const rows: Array<{ rowId: string; valId: string; i18nKey: string }> = [
    { rowId: "power-info-row-health", valId: "power-info-health", i18nKey: "telemetry.batteryHealthLabel" },
    { rowId: "power-info-row-cycles", valId: "power-info-cycles", i18nKey: "overview.batteryCycles" },
    { rowId: "power-info-row-remaining", valId: "power-info-remaining", i18nKey: "telemetry.timeRemaining" },
    { rowId: "power-info-row-since", valId: "power-info-since", i18nKey: "telemetry.onBatterySince" },
    { rowId: "power-info-row-drain", valId: "power-info-drain", i18nKey: "overview.batteryRate" },
  ];

  const ext = el(
    "div",
    { id: "power-info-battery-ext", class: "popover-ext-group" },
    ...rows.map(({ rowId, valId, i18nKey }) =>
      el(
        "div",
        { id: rowId, class: "popover-kv hidden" },
        el("span", { class: "popover-kv__key", "data-i18n": i18nKey }, t(i18nKey)),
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

function renderTelemetryStrip(state: StoreState): void {
  const ds = state.deviceState;
  const tel = ds?.telemetry ?? null;
  const gpuEl = document.querySelector<HTMLElement>('[data-kpi="gpu-temp"]');
  const gpuUnit = document.querySelector<HTMLElement>('[data-kpi-unit="gpu-temp"]');

  if (!tel || !state.connected) {
    setElementText(document.querySelector<HTMLElement>('[data-kpi="cpu-temp"]'), "--");
    setElementText(gpuEl, "--");
    gpuEl?.classList.remove("tel-item__val--asleep");
    gpuUnit?.classList.remove("hidden");
    setElementText(document.querySelector<HTMLElement>('[data-kpi="fan-rpm"]'), "--");
    setElementText(document.querySelector<HTMLElement>('[data-kpi="wall-power"]'), "--");
    setElementText(document.querySelector<HTMLElement>('[data-kpi="battery"]'), "--");
    return;
  }

  setElementText(
    document.querySelector<HTMLElement>('[data-kpi="cpu-temp"]'),
    String(Math.round(tel.cpu_temp_c))
  );

  if (tel.gpu_temp_c !== null && Number.isFinite(tel.gpu_temp_c)) {
    setElementText(gpuEl, String(Math.round(tel.gpu_temp_c)));
    gpuEl?.classList.remove("tel-item__val--asleep");
    gpuUnit?.classList.remove("hidden");
  } else {
    setElementText(gpuEl, t("telemetry.gpuAsleep"));
    gpuEl?.classList.add("tel-item__val--asleep");
    gpuUnit?.classList.add("hidden");
  }

  const maxFan = Math.max(tel.fan1_rpm, tel.fan2_rpm);
  setElementText(document.querySelector<HTMLElement>('[data-kpi="fan-rpm"]'), String(maxFan));

  const cpuW = tel.cpu_package_w !== null && Number.isFinite(tel.cpu_package_w) ? tel.cpu_package_w : 0;
  const gpuW = tel.gpu_w !== null && Number.isFinite(tel.gpu_w) ? tel.gpu_w : 0;
  const hasPower = tel.cpu_package_w !== null || tel.gpu_w !== null;
  setElementText(
    document.querySelector<HTMLElement>('[data-kpi="wall-power"]'),
    hasPower ? String(Math.round(Math.max(0, cpuW + gpuW))) : "--"
  );
  setElementText(
    document.querySelector<HTMLElement>('[data-kpi="battery"]'),
    String(Math.round(tel.battery_percent))
  );
}

function renderSidebarFooterAndGpuBadge(state: StoreState): void {
  const ds = state.deviceState;
  const modeLed = document.getElementById("sidebar-mode-led");
  const modeVal = document.getElementById("sidebar-mode-val");
  const srcVal = document.getElementById("sidebar-source-val");
  const gpuVal = document.getElementById("sidebar-gpu-val");
  const badge = document.getElementById("header-gpu-badge");

  if (!ds || !state.connected) {
    setElementText(modeVal, "--");
    setElementText(srcVal, "--");
    setElementText(gpuVal, "--");
    setElementText(badge, "--");
    return;
  }

  const mode = ds.telemetry.power_mode;
  if (modeLed) {
    const cls =
      mode === "Quiet"
        ? "led-dot--quiet"
        : mode === "Balanced"
          ? "led-dot--balanced"
          : mode === "Performance"
            ? "led-dot--perf"
            : "led-dot--custom";
    modeLed.className = `led-dot ${cls}`;
  }
  setElementText(modeVal, t(`powerModes.${mode}`));

  const srcLabel = t(`powerSources.${ds.telemetry.power_source}`);
  setElementText(srcVal, `${srcLabel} · ${Math.round(ds.telemetry.battery_percent)}%`);

  const gpuAwake = ds.dgpu_status.state === "Active";
  setElementText(gpuVal, gpuAwake ? t("telemetry.gpuSidebarActive") : t("telemetry.gpuSidebarOff"));

  if (badge) {
    if (ds.runtime_gpu_mode === "IntegratedOnly") {
      badge.className = "badge badge--cool";
      setElementText(badge, t("telemetry.gpuBadgeOff"));
    } else if (ds.runtime_gpu_mode === "Hybrid") {
      badge.className = gpuAwake ? "badge badge--warm" : "badge badge--info";
      setElementText(badge, gpuAwake ? t("telemetry.gpuBadgeActive") : t("telemetry.gpuBadgeHybrid"));
    } else {
      badge.className = gpuAwake ? "badge badge--warm" : "badge badge--info";
      setElementText(badge, gpuAwake ? t("telemetry.gpuBadgeActive") : t("telemetry.gpuBadgeReady"));
    }
  }
}

function renderPowerInfoPopover(state: StoreState): void {
  const connEl = document.getElementById("power-info-conn");
  if (connEl) {
    if (state.connected) {
      setElementText(
        connEl,
        state.backend === "mock" ? t("telemetry.simulator") : t("telemetry.connected")
      );
      connEl.className = "badge badge--cool";
    } else {
      setElementText(connEl, t("telemetry.reconnectingShort"));
      connEl.className = "badge badge--hot";
    }
  }

  const ds = state.deviceState;
  if (!ds || !state.connected) {
    setElementText(document.getElementById("power-info-source"), "--");
    setElementText(document.getElementById("power-info-hz"), `${state.refreshHz} Hz`);
    setElementText(document.getElementById("power-info-mode"), "--");
    setElementText(document.getElementById("power-info-summary"), "--");
    return;
  }

  const tel = ds.telemetry;
  const srcLabel = t(`powerSources.${tel.power_source}`);
  setElementText(document.getElementById("power-info-source"), srcLabel);
  setElementText(
    document.getElementById("power-info-hz"),
    `${state.display?.refresh_hz ?? ds.target_refresh_hz} Hz`
  );
  setElementText(document.getElementById("power-info-mode"), t(`powerModes.${tel.power_mode}`));
  setElementText(
    document.getElementById("power-info-summary"),
    `${srcLabel} · ${t(`powerModes.${tel.power_mode}`)}`
  );

  setPopoverKvRow("power-info-row-health", "power-info-health", formatBatteryHealth(tel));
  setPopoverKvRow(
    "power-info-row-cycles",
    "power-info-cycles",
    tel.battery_cycle_count !== null ? `${tel.battery_cycle_count}` : null
  );
  setPopoverKvRow(
    "power-info-row-remaining",
    "power-info-remaining",
    tel.battery_time_remaining_mins !== null ? formatDurationMins(tel.battery_time_remaining_mins) : null
  );
  setPopoverKvRow(
    "power-info-row-since",
    "power-info-since",
    tel.on_battery_since_ms !== null ? formatClockTime(tel.on_battery_since_ms) : null
  );
  setPopoverKvRow(
    "power-info-row-drain",
    "power-info-drain",
    formatDrainRange(tel.battery_min_discharge_w, tel.battery_max_discharge_w)
  );
}

function localizedWarning(code: string, rawMessage: string): { title: string; body: string } {
  const key =
    code === "PolicyWarning"
      ? rawMessage.toLowerCase().includes("custom")
        ? "PolicyWarningCustom"
        : "PolicyWarningPerf"
      : code;
  const titleKey = `warnings.${key}.title`;
  const bodyKey = `warnings.${key}.body`;
  const locTitle = t(titleKey);
  const locBody = t(bodyKey);
  if (locTitle !== titleKey && locBody !== bodyKey) {
    return { title: locTitle, body: locBody };
  }
  return humanWarning(code, rawMessage);
}

function buildWarningItem(w: WarningItem, popover: boolean): HTMLDivElement {
  const friendly = localizedWarning(w.code, w.message);
  return el(
    "div",
    { class: popover ? "alert-entry" : "warning-item" },
    el(
      "div",
      { class: popover ? "alert-entry__copy" : undefined },
      el("strong", undefined, `${friendly.title}: `),
      el("span", { class: popover ? "alert-entry__body" : undefined }, friendly.body)
    ),
    el(
      "button",
      { type: "button", class: "btn btn-sm btn-ghost", "data-dismiss-warn": w.id },
      t("errors.dismiss")
    )
  );
}

function renderWarnings(state: StoreState): void {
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

  const key = `${getLanguage()}|${state.warnings.map((w) => `${w.id}:${w.code}:${w.message}`).join("|")}`;
  if (key === lastWarningsKey) return;
  lastWarningsKey = key;

  if (warningBar) {
    warningBar.replaceChildren(...state.warnings.map((w) => buildWarningItem(w, false)));
  }
  if (alertsBody) {
    if (!hasAlerts) {
      alertsBody.replaceChildren(el("p", { class: "popover__empty" }, t("telemetry.noAlerts")));
    } else {
      alertsBody.replaceChildren(...state.warnings.map((w) => buildWarningItem(w, true)));
    }
  }
}

function syncTabVisibility(state: StoreState): void {
  document.getElementById("tab-debug")?.classList.toggle("hidden", state.backend !== "mock");

  document.querySelectorAll<HTMLButtonElement>(".nav-btn[data-tab]").forEach((btn) => {
    const isActive = btn.dataset.tab === state.activeTab;
    btn.classList.toggle("is-active", isActive);
    btn.setAttribute("aria-selected", String(isActive));
    btn.tabIndex = isActive ? 0 : -1;
  });

  (Object.keys(TAB_PANES) as TabId[]).forEach((tab) => {
    const pane = document.getElementById(TAB_PANES[tab]);
    if (!pane) return;
    const hidden = tab !== state.activeTab;
    pane.classList.toggle("hidden", hidden);
    pane.hidden = hidden;
  });
}

function syncCloseModal(open: boolean): void {
  const modal = document.getElementById("close-confirm-modal");
  if (!modal) return;
  modal.classList.toggle("hidden", !open);
  modal.hidden = !open;
}

function renderChrome(state: StoreState): void {
  if (state.config) {
    applyThemeToDocument(state.config.ui_theme);
    if (state.config.ui_language !== getLanguage()) {
      setLanguage(state.config.ui_language);
    }
  }
  applyStaticTranslations();

  document.getElementById("conn-banner")?.classList.toggle("hidden", state.connected);
  const modelName = state.connected
    ? state.deviceState?.device_info?.model_name?.trim() ||
      state.capabilities?.model_name.trim() ||
      t("app.detectingModel")
    : t("app.detectingModel");
  setElementText(document.getElementById("brand-model-name"), modelName);

  if (state.backend !== "mock" && state.activeTab === "debug") {
    store.setState({ activeTab: "dashboard" });
    return;
  }

  renderTelemetryStrip(state);
  renderSidebarFooterAndGpuBadge(state);
  renderPowerInfoPopover(state);
  renderWarnings(state);
  syncTabVisibility(state);
  syncCloseModal(state.closeModalOpen);
}

function applyDeviceSnapshot(ds: DeviceState, refreshHz: number): void {
  const shouldSeed = store.getState().telemetryHistory.length === 0;
  store.setState({
    deviceState: ds,
    refreshHz,
    ...(shouldSeed ? { telemetryHistory: [toTelemetrySample(ds.telemetry)] } : {}),
  });
}

async function syncInitialData(): Promise<void> {
  try {
    const [status, autostart] = await Promise.all([
      api.guiStatus(),
      api.getAutostartEnabled().catch(() => true),
    ]);
    store.setState({ autostartEnabled: autostart });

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
  }
}

async function setupListeners(): Promise<void> {
  await Promise.all([
    listen<GuiStatus>("daemon_status", (event: TauriEvent<GuiStatus>) => {
      const status = event.payload;
      if (!status.connected) {
        store.setState({
          connected: false,
          backend: null,
          capabilities: null,
          deviceState: null,
          telemetryHistory: [],
        });
        return;
      }
      store.setState({
        connected: true,
        backend: status.backend,
        capabilities: status.capabilities,
        refreshHz: status.refresh_hz,
        display: status.display ?? store.getState().display,
      });
      void Promise.all([api.getState(), api.getConfig()]).then(([ds, cfg]) => {
        store.setState({ config: cfg });
        applyDeviceSnapshot(ds, status.display?.refresh_hz ?? ds.target_refresh_hz);
      });
    }),
    listen<Telemetry>("telemetry", (event: TauriEvent<Telemetry>) => {
      const had = store.getState().deviceState !== null;
      store.updateTelemetry(event.payload);
      if (!had) {
        void api.getState().then((ds) => applyDeviceSnapshot(ds, ds.target_refresh_hz));
      }
    }),
    listen<DeviceState>("state_changed", (event: TauriEvent<DeviceState>) => {
      applyDeviceSnapshot(event.payload, event.payload.target_refresh_hz);
    }),
    listen<DgpuStatus>("dgpu_status", (event: TauriEvent<DgpuStatus>) => {
      store.updateDgpuStatus(event.payload);
    }),
    listen<{ mode: RuntimeGpuMode; vfs_locked: boolean; active_leases: GpuLeaseInfo[] }>(
      "runtime_gpu_mode_changed",
      (event) => {
        store.updateRuntimeGpuMode(
          event.payload.mode,
          event.payload.vfs_locked,
          event.payload.active_leases
        );
      }
    ),
    listen<{ active: boolean; expires_at_ms: number | null }>("build_boost_changed", (event) => {
      store.updateBuildBoost(event.payload.active, event.payload.expires_at_ms);
    }),
    listen<{ code: string; message: string }>("warning", (event) => {
      store.addWarning(event.payload.code, event.payload.message);
    }),
    listen<DisplaySettings>("display_changed", (event) => {
      store.setState({ display: event.payload, refreshHz: event.payload.refresh_hz });
    }),
    listen<{ preset_id: PresetId; reason: string }>("preset_applied", (event) => {
      store.pushEventLog("preset_applied", event.payload.preset_id);
    }),
    listen<{ rule_id: string; trigger: AutomationTrigger; applied_steps: number; skipped_steps: number }>(
      "automation_executed",
      (event) => {
        store.pushEventLog("automation_executed", event.payload.rule_id);
      }
    ),
    listen("close_requested_ask", () => {
      store.setState({ closeModalOpen: true });
    }),
  ]);
}

function setupControls(): void {
  ensurePowerInfoBatteryRows();

  document.querySelectorAll<HTMLButtonElement>(".nav-btn[data-tab]").forEach((btn) => {
    btn.addEventListener("click", () => {
      store.setState({ activeTab: btn.dataset.tab as TabId });
    });
  });

  document.getElementById("btn-sync")?.addEventListener("click", () => {
    void syncInitialData();
  });
  document.getElementById("btn-alerts")?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    setHeaderPopover(openHeaderPopover === "alerts" ? null : "alerts");
  });
  document.getElementById("btn-power-info")?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    setHeaderPopover(openHeaderPopover === "power-info" ? null : "power-info");
  });

  document.addEventListener("click", (ev) => {
    if (!openHeaderPopover) return;
    const wrap = document.querySelector<HTMLElement>(".kpi-actions");
    if (wrap && ev.target instanceof Node && wrap.contains(ev.target)) return;
    setHeaderPopover(null);
  });

  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape") {
      if (store.getState().closeModalOpen) {
        store.setState({ closeModalOpen: false });
      }
      if (openHeaderPopover) {
        setHeaderPopover(null);
      }
    }
  });

  const dismissHandler = (ev: Event) => {
    const btn = (ev.target as HTMLElement | null)?.closest<HTMLElement>("[data-dismiss-warn]");
    if (btn?.dataset.dismissWarn) {
      store.dismissWarning(Number(btn.dataset.dismissWarn));
    }
  };
  document.getElementById("warning-bar")?.addEventListener("click", dismissHandler);
  document.getElementById("alerts-popover-body")?.addEventListener("click", dismissHandler);

  document.getElementById("close-modal-cancel")?.addEventListener("click", () => {
    store.setState({ closeModalOpen: false });
  });
  document.getElementById("close-modal-minimize")?.addEventListener("click", () => {
    const remember = Boolean(
      (document.getElementById("close-modal-remember") as HTMLInputElement | null)?.checked
    );
    store.setState({ closeModalOpen: false });
    void api.confirmCloseAction("Minimize", remember);
  });
  document.getElementById("close-modal-quit")?.addEventListener("click", () => {
    const remember = Boolean(
      (document.getElementById("close-modal-remember") as HTMLInputElement | null)?.checked
    );
    store.setState({ closeModalOpen: false });
    void api.confirmCloseAction("Quit", remember);
  });
}

function renderAllViews(state: StoreState): void {
  renderChrome(state);
  dashboardView.update(state);
  tuningView.update(state);
  hardwareView.update(state);
  automationView.update(state);
  settingsView.update(state);
  debugView.update(state);
}

function bootstrap(): void {
  setLanguage("Vi");
  applyThemeToDocument("Dark");

  const dashEl = document.getElementById("view-dashboard");
  const tuningEl = document.getElementById("view-tuning");
  const hwEl = document.getElementById("view-hardware");
  const autoEl = document.getElementById("view-automation");
  const settingsEl = document.getElementById("view-settings");
  const debugEl = document.getElementById("view-debug");

  if (dashEl) dashboardView.mount(dashEl);
  if (tuningEl) tuningView.mount(tuningEl);
  if (hwEl) hardwareView.mount(hwEl);
  if (autoEl) automationView.mount(autoEl);
  if (settingsEl) settingsView.mount(settingsEl);
  if (debugEl) debugView.mount(debugEl);

  setupControls();
  store.subscribe(renderAllViews);
  renderAllViews(store.getState());

  setupListeners()
    .then(() => syncInitialData())
    .catch((err) => store.pushEventLog("init_error", String(err)));
}

bootstrap();
