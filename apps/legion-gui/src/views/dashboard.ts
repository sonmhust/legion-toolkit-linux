import { api } from "../api.ts";
import type { PowerMode, PresetId, RuntimeGpuMode, Toggle } from "../bindings";
import { applyFeatureAvailability, el, infoTip } from "../dom.ts";
import { applyCommandOutcome, isToggleSupported, powerModeBlockReason } from "../humanize.ts";
import { getLanguage, t } from "../i18n/index.ts";
import { rowIconBadge } from "../icons.ts";
import { store, type StoreState } from "../store.ts";
import { showToast } from "../toast.ts";

const DIAL_CX = 132;
const DIAL_CY = 128;
const DIAL_R_OUTER = 90;
const DIAL_R_INNER = 64;

function clamp(v: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, v));
}

export function buildHalfDialWedgePath(ratio: number): string {
  const r = clamp(ratio, 0, 1);
  if (r <= 0.005) return "";
  const theta = Math.PI * (1 - r);
  const cos = Math.cos(theta);
  const sin = Math.sin(theta);

  const sxOut = DIAL_CX - DIAL_R_OUTER;
  const syOut = DIAL_CY;
  const exOut = DIAL_CX + DIAL_R_OUTER * cos;
  const eyOut = DIAL_CY - DIAL_R_OUTER * sin;

  const exIn = DIAL_CX + DIAL_R_INNER * cos;
  const eyIn = DIAL_CY - DIAL_R_INNER * sin;
  const sxIn = DIAL_CX - DIAL_R_INNER;
  const syIn = DIAL_CY;

  return [
    `M ${sxOut.toFixed(2)} ${syOut.toFixed(2)}`,
    `A ${DIAL_R_OUTER} ${DIAL_R_OUTER} 0 0 1 ${exOut.toFixed(2)} ${eyOut.toFixed(2)}`,
    `L ${exIn.toFixed(2)} ${eyIn.toFixed(2)}`,
    `A ${DIAL_R_INNER} ${DIAL_R_INNER} 0 0 0 ${sxIn.toFixed(2)} ${syIn.toFixed(2)}`,
    "Z",
  ].join(" ");
}

export function buildHalfDialArcPath(ratio: number): string {
  const r = clamp(ratio, 0, 1);
  if (r <= 0.005) return "";
  const theta = Math.PI * (1 - r);
  const sx = DIAL_CX - DIAL_R_OUTER;
  const sy = DIAL_CY;
  const ex = DIAL_CX + DIAL_R_OUTER * Math.cos(theta);
  const ey = DIAL_CY - DIAL_R_OUTER * Math.sin(theta);
  return `M ${sx.toFixed(2)} ${sy.toFixed(2)} A ${DIAL_R_OUTER} ${DIAL_R_OUTER} 0 0 1 ${ex.toFixed(2)} ${ey.toFixed(2)}`;
}

export function buildSmoothCurvePaths(
  points: Array<{ x: number; y: number }>,
  yTop: number,
  yBottom: number
): { lineD: string; areaD: string } {
  if (points.length === 0) return { lineD: "", areaD: "" };
  if (points.length === 1) {
    const p = points[0];
    const lineD = `M 32 ${p.y.toFixed(1)} L 250 ${p.y.toFixed(1)}`;
    const areaD = `${lineD} L 250 ${yBottom} L 32 ${yBottom} Z`;
    return { lineD, areaD };
  }

  let lineD = `M ${points[0].x.toFixed(1)} ${points[0].y.toFixed(1)}`;
  for (let i = 0; i < points.length - 1; i++) {
    const p0 = points[Math.max(0, i - 1)];
    const p1 = points[i];
    const p2 = points[i + 1];
    const p3 = points[Math.min(points.length - 1, i + 2)];

    const segMinY = Math.min(p1.y, p2.y);
    const segMaxY = Math.max(p1.y, p2.y);

    const cp1x = p1.x + (p2.x - p0.x) / 6;
    const cp1y = clamp(p1.y + (p2.y - p0.y) / 6, segMinY, segMaxY);
    const cp2x = p2.x - (p3.x - p1.x) / 6;
    const cp2y = clamp(p2.y - (p3.y - p1.y) / 6, segMinY, segMaxY);

    lineD += ` C ${cp1x.toFixed(1)} ${cp1y.toFixed(1)}, ${cp2x.toFixed(1)} ${cp2y.toFixed(1)}, ${p2.x.toFixed(1)} ${p2.y.toFixed(1)}`;
  }

  const last = points[points.length - 1];
  const areaD = `${lineD} L ${last.x.toFixed(1)} ${yBottom} L ${points[0].x.toFixed(1)} ${yBottom} Z`;
  void yTop;
  return { lineD, areaD };
}

const POWER_MODES: ReadonlyArray<{ mode: PowerMode; cls: string }> = [
  { mode: "Quiet", cls: "is-quiet" },
  { mode: "Balanced", cls: "is-balanced" },
  { mode: "Performance", cls: "is-perf" },
  { mode: "Custom", cls: "is-custom" },
];

const PRESET_IDS: ReadonlyArray<PresetId> = [
  "Full300W",
  "C245W",
  "Soft170W",
  "C140W",
  "BatterySaver",
];

const GPU_RUNTIME_MODES: ReadonlyArray<RuntimeGpuMode> = [
  "IntegratedOnly",
  "Hybrid",
  "DedicatedOffload",
];

export class DashboardView {
  private container: HTMLElement | null = null;
  private lastKey = "";

  mount(container: HTMLElement): void {
    this.container = container;
    this.update(store.getState());
  }

  update(state: StoreState): void {
    if (!this.container) return;
    if (state.activeTab !== "dashboard") return;

    const ds = state.deviceState;
    const key = JSON.stringify({
      lang: getLanguage(),
      connected: state.connected,
      mode: ds?.telemetry.power_mode ?? null,
      source: ds?.telemetry.power_source ?? null,
      preset: ds?.active_preset ?? null,
      gpuRuntime: ds?.runtime_gpu_mode ?? null,
      leases: ds?.active_gpu_leases.length ?? 0,
      boost: ds?.build_boost_active ?? false,
      boostPct: state.config?.power_optimizer.build_boost_battery_pct ?? 65,
      allowCustomLow: state.config?.allow_custom_on_low_wattage ?? false,
      allowPerfBat: state.config?.allow_performance_on_battery ?? false,
      batPct: ds?.telemetry.battery_percent ?? null,
      batHealth: ds?.telemetry.battery_health_percent ?? null,
      batWh: ds?.telemetry.battery_energy_now_wh ?? null,
      batCycles: ds?.telemetry.battery_cycle_count ?? null,
      batRate: ds?.telemetry.battery_rate_w ?? null,
      toggles: ds ? [ds.toggles.conservation, ds.toggles.rapid_charge, ds.toggles.fn_lock] : null,
      hz: state.display?.refresh_hz ?? ds?.target_refresh_hz ?? state.refreshHz,
      caps: state.capabilities,
      features: ds?.hardware_profile?.features ?? null,
    });
    if (key === this.lastKey) return;
    this.lastKey = key;

    this.render(state);
  }

  private async switchPowerMode(mode: PowerMode): Promise<void> {
    try {
      const outcome = await api.setPowerMode(mode);
      applyCommandOutcome(outcome);
    } catch {
      showToast(t("errors.powerMode"), "error");
    }
  }

  private async switchPreset(presetId: PresetId): Promise<void> {
    try {
      const outcome = await api.applyPreset(presetId);
      applyCommandOutcome(outcome);
    } catch {
      showToast(t("errors.powerMode"), "error");
    }
  }

  private async switchRuntimeGpuMode(mode: RuntimeGpuMode): Promise<void> {
    try {
      const res = await api.setRuntimeGpuMode(mode);
      store.updateRuntimeGpuMode(res.mode, res.vfs_locked, res.active_leases);
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private async runToggle(toggle: Toggle, next: boolean): Promise<void> {
    try {
      const outcome = await api.setToggle(toggle, next);
      applyCommandOutcome(outcome);
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private render(state: StoreState): void {
    if (!this.container) return;
    const ds = state.deviceState;
    const caps = state.capabilities;
    const cfg = state.config;
    const profile = ds?.hardware_profile ?? null;
    const disabled = !state.connected || !ds;

    const boostActive = Boolean(ds?.build_boost_active);
    const boostPct = cfg?.power_optimizer.build_boost_battery_pct ?? 65;

    const head = el(
      "div",
      { class: "page-head" },
      el(
        "div",
        undefined,
        el("h1", { class: "page-title" }, t("overview.title")),
        el("p", { class: "page-sub" }, t("overview.subtitle"))
      ),
      el(
        "div",
        { style: "display:inline-flex;align-items:center" },
        el(
          "button",
          {
            type: "button",
            class: `btn${boostActive ? " btn--primary" : ""}`,
            disabled,
            onclick: () =>
              void api
                .setBuildBoost(!boostActive, 900)
                .then((res) => {
                  store.updateBuildBoost(res.active, res.expires_at_ms);
                  showToast(
                    res.active
                      ? t("overview.toastBoostOn", { pct: boostPct })
                      : t("overview.toastBoostOff"),
                    "success"
                  );
                })
                .catch(() => showToast(t("errors.generic"), "error")),
          },
          boostActive ? t("overview.boostOn", { pct: boostPct }) : t("overview.boostOff")
        ),
        infoTip(t("overview.boostInfo"), "down-right")
      )
    );

    // Power Mode + Preset Card
    const curMode = ds?.telemetry.power_mode ?? "Balanced";
    const curSource = ds?.telemetry.power_source ?? "AcFull";
    const curPreset = ds?.active_preset ?? null;

    const modeCard = el(
      "div",
      { class: "card card--padded" },
      el(
        "div",
        { class: "card__head" },
        el(
          "div",
          undefined,
          el("h2", { class: "card__title" }, t("overview.powerModeTitle")),
          el("p", { class: "card__sub" }, t("overview.powerModeSub"))
        )
      ),
      el(
        "div",
        { class: "seg-pill", role: "group", "aria-label": t("overview.powerModeTitle") },
        ...POWER_MODES.map(({ mode, cls }) => {
          const blockReason = powerModeBlockReason(mode, curSource, cfg, caps);
          const ledClass =
            mode === "Quiet"
              ? "led-dot--quiet"
              : mode === "Balanced"
                ? "led-dot--balanced"
                : mode === "Performance"
                  ? "led-dot--perf"
                  : "led-dot--custom";
          return el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn ${cls}${curMode === mode ? " is-active" : ""}`,
              disabled: disabled || blockReason !== null,
              title: blockReason ?? undefined,
              onclick: () => void this.switchPowerMode(mode),
            },
            el("span", { class: `led-dot ${ledClass}` }),
            t(`powerModes.${mode}`)
          );
        })
      ),
      el(
        "div",
        { class: "pill-row" },
        ...PRESET_IDS.map((id) =>
          el(
            "button",
            {
              type: "button",
              class: `chip-btn${curPreset === id ? " is-active" : ""}`,
              disabled,
              onclick: () => void this.switchPreset(id),
            },
            t(`presets.${id}`)
          )
        )
      )
    );

    // GPU Mode Card (Zero Jargon: GPU rời / GPU tích hợp)
    const runtimeGpu: RuntimeGpuMode = ds?.runtime_gpu_mode ?? "Hybrid";
    const activeLeases = ds?.active_gpu_leases.length ?? 0;
    const gpuBlocked = runtimeGpu !== "DedicatedOffload";
    const gpuCard = el(
      "div",
      { class: "card card--padded" },
      el(
        "div",
        { class: "card__head" },
        el(
          "div",
          undefined,
          el(
            "h2",
            { class: "card__title" },
            t("overview.gpuModeTitle"),
            infoTip(t("overview.gpuModeInfo"), "down")
          ),
          el("p", { class: "card__sub" }, t("overview.gpuModeSub"))
        )
      ),
      el(
        "div",
        { class: "seg-pill" },
        ...GPU_RUNTIME_MODES.map((mode) =>
          el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn${runtimeGpu === mode ? " is-active" : ""}`,
              disabled,
              onclick: () => void this.switchRuntimeGpuMode(mode),
            },
            t(`gpuModes.${mode}`)
          )
        )
      ),
      el(
        "div",
        {
          style:
            "display:flex;align-items:center;justify-content:space-between;font-size:12px;color:var(--ink-secondary)",
        },
        el(
          "span",
          undefined,
          `${t("overview.gpuBlockWakeLabel")}: `,
          el(
            "strong",
            { style: "color:var(--ink-primary)" },
            gpuBlocked ? t("status.on") : t("status.off")
          )
        ),
        el(
          "span",
          undefined,
          `${t("overview.gpuActiveAppsLabel")}: `,
          el("strong", { class: "tabular", style: "color:var(--ink-primary)" }, String(activeLeases))
        )
      )
    );
    applyFeatureAvailability(gpuCard, profile, "runtime_gpu_switch", t("status.unavailable"));

    // Battery & Charger KPI Card
    const tel = ds?.telemetry;
    const hasHealth =
      tel?.battery_health_percent !== null && tel?.battery_health_percent !== undefined;
    const healthBadgeText = hasHealth
      ? t("overview.batteryHealth", { pct: tel.battery_health_percent!.toFixed(1) })
      : t("overview.batteryHealthUnknown");
    const whStr =
      tel?.battery_energy_now_wh !== null && tel?.battery_energy_now_wh !== undefined
        ? `${tel.battery_energy_now_wh.toFixed(1)} Wh`
        : "--";
    const cyclesStr =
      tel?.battery_cycle_count !== null && tel?.battery_cycle_count !== undefined
        ? String(tel.battery_cycle_count)
        : "--";
    const rateStr = tel ? `${tel.battery_rate_w.toFixed(1)} W` : "--";

    const chargeLabel = ds?.toggles.conservation
      ? t("toggles.Conservation.label")
      : ds?.toggles.rapid_charge
        ? t("toggles.RapidCharge.label")
        : t("overview.batteryStandard");

    const batteryCard = el(
      "div",
      { class: "card card--padded" },
      el(
        "div",
        { class: "card__head" },
        el(
          "div",
          undefined,
          el("h2", { class: "card__title" }, t("overview.batteryTitle")),
          el(
            "p",
            { class: "card__sub tabular" },
            tel ? `${Math.round(tel.battery_percent)}% · ${chargeLabel}` : "--"
          )
        ),
        el("span", { class: "badge badge--cool tabular" }, healthBadgeText)
      ),
      el(
        "div",
        { class: "kpi-row" },
        el(
          "div",
          { class: "kpi-box" },
          el("div", { class: "kpi-box__label" }, t("overview.batteryCapacity")),
          el("div", { class: "kpi-box__val" }, whStr)
        ),
        el(
          "div",
          { class: "kpi-box" },
          el("div", { class: "kpi-box__label" }, t("overview.batteryCycles")),
          el("div", { class: "kpi-box__val" }, cyclesStr)
        ),
        el(
          "div",
          { class: "kpi-box" },
          el("div", { class: "kpi-box__label" }, t("overview.batteryRate")),
          el("div", { class: "kpi-box__val" }, rateStr)
        )
      )
    );

    // Quick Controls Card (2-column responsive grid on wide viewports)
    const curHz = state.display?.refresh_hz ?? ds?.target_refresh_hz ?? state.refreshHz;
    const quickCard = el("div", { class: "card quick-grid" });

    for (const toggle of ["Conservation", "RapidCharge"] as Toggle[]) {
      const active =
        toggle === "Conservation" ? Boolean(ds?.toggles.conservation) : Boolean(ds?.toggles.rapid_charge);
      const supported = isToggleSupported(toggle, caps);
      const row = el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge(toggle === "Conservation" ? "batteryShield" : "bolt"),
          el(
            "div",
            undefined,
            el("div", { class: "card-row__label" }, t(`toggles.${toggle}.label`)),
            el("div", { class: "card-row__desc" }, t(`toggles.${toggle}.desc`))
          )
        ),
        el("button", {
          type: "button",
          class: `toggle-switch${active ? " is-on" : ""}`,
          "aria-pressed": String(active),
          "aria-label": t(`toggles.${toggle}.label`),
          disabled: disabled || !supported,
          onclick: () => void this.runToggle(toggle, !active),
        })
      );
      applyFeatureAvailability(
        row,
        profile,
        toggle === "Conservation" ? "conservation" : "rapid_charge",
        t("status.unavailable")
      );
      quickCard.appendChild(row);
    }

    quickCard.appendChild(
      el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge("refresh"),
          el(
            "div",
            undefined,
            el("div", { class: "card-row__label" }, t("overview.quickToggles.refreshLabel")),
            el("div", { class: "card-row__desc" }, t("overview.quickToggles.refreshDesc"))
          )
        ),
        el(
          "div",
          { class: "seg-pill", style: "width:152px" },
          el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn${curHz === 60 ? " is-active" : ""}`,
              disabled,
              onclick: () =>
                void api.setDisplayRefreshHz(60).catch(() => showToast(t("errors.generic"), "error")),
            },
            "60 Hz"
          ),
          el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn${curHz === 165 ? " is-active" : ""}`,
              disabled,
              onclick: () =>
                void api.setDisplayRefreshHz(165).catch(() => showToast(t("errors.generic"), "error")),
            },
            "165 Hz"
          )
        )
      )
    );

    const fnActive = Boolean(ds?.toggles.fn_lock);
    const fnRow = el(
      "div",
      { class: "card-row" },
      el(
        "div",
        { class: "card-row__info" },
        rowIconBadge("keyboard"),
        el(
          "div",
          undefined,
          el("div", { class: "card-row__label" }, t("toggles.FnLock.label")),
          el("div", { class: "card-row__desc" }, t("toggles.FnLock.desc"))
        )
      ),
      el("button", {
        type: "button",
        class: `toggle-switch${fnActive ? " is-on" : ""}`,
        "aria-pressed": String(fnActive),
        "aria-label": t("toggles.FnLock.label"),
        disabled: disabled || !isToggleSupported("FnLock", caps),
        onclick: () => void this.runToggle("FnLock", !fnActive),
      })
    );
    applyFeatureAvailability(fnRow, profile, "fn_lock", t("status.unavailable"));
    quickCard.appendChild(fnRow);

    this.container.replaceChildren(
      head,
      modeCard,
      el("div", { class: "grid-2" }, gpuCard, batteryCard),
      quickCard
    );
  }
}
