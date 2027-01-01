import { api, type DesktopAppEntry } from "../api.ts";
import type {
  AspmPolicy,
  CpuEppPolicy,
  FanCurve,
  FanCurvePoint,
  GpuAppProfile,
  PowerOptimizerConfig,
  PowerRoleTuning,
  PresetId,
  SoftLimits,
  ThermalGuardConfig,
} from "../bindings";
import { applyFeatureAvailability, el, infoTip, noteCallout, svgEl } from "../dom.ts";
import { applyCommandOutcome } from "../humanize.ts";
import { getLanguage, t } from "../i18n/index.ts";
import { rowIconBadge } from "../icons.ts";
import { store, type StoreState } from "../store.ts";
import { showToast } from "../toast.ts";

const EPP_POLICIES: CpuEppPolicy[] = [
  "Performance",
  "BalancePerformance",
  "BalancePower",
  "Power",
];
const ASPM_POLICIES: AspmPolicy[] = [
  "Default",
  "Performance",
  "Powersave",
  "Powersupersave",
];

const SENTINEL_TEMP_C = 127;
const MIN_DRAG_TEMP_C = 20;
const MAX_FAN_RPM = 10000;
const MAX_DRAG_RPM = 5000;
const SVG_W = 540;
const SVG_H = 175;
const SVG_PAD_L = 42;
const SVG_PAD_R = 16;
const SVG_PAD_T = 16;
const SVG_PAD_B = 24;

const RECOMMENDED_DEFAULT_CURVE: FanCurve = {
  points: [
    { fan1_rpm: 0, fan2_rpm: 0, cpu_min_c: 0, cpu_max_c: 50, gpu_min_c: 0, gpu_max_c: 50, ic_min_c: 0, ic_max_c: 45, accel: 3, decel: 3 },
    { fan1_rpm: 1800, fan2_rpm: 2000, cpu_min_c: 45, cpu_max_c: 56, gpu_min_c: 45, gpu_max_c: 55, ic_min_c: 40, ic_max_c: 49, accel: 3, decel: 3 },
    { fan1_rpm: 2600, fan2_rpm: 3000, cpu_min_c: 51, cpu_max_c: 62, gpu_min_c: 50, gpu_max_c: 60, ic_min_c: 44, ic_max_c: 53, accel: 3, decel: 3 },
    { fan1_rpm: 3400, fan2_rpm: 3900, cpu_min_c: 57, cpu_max_c: 68, gpu_min_c: 55, gpu_max_c: 65, ic_min_c: 48, ic_max_c: 57, accel: 4, decel: 4 },
    { fan1_rpm: 4200, fan2_rpm: 4600, cpu_min_c: 63, cpu_max_c: 74, gpu_min_c: 60, gpu_max_c: 70, ic_min_c: 52, ic_max_c: 61, accel: 4, decel: 4 },
    { fan1_rpm: 5000, fan2_rpm: 5000, cpu_min_c: 69, cpu_max_c: 80, gpu_min_c: 65, gpu_max_c: 75, ic_min_c: 56, ic_max_c: 65, accel: 5, decel: 5 },
    { fan1_rpm: 5000, fan2_rpm: 5000, cpu_min_c: 75, cpu_max_c: 110, gpu_min_c: 70, gpu_max_c: 100, ic_min_c: 60, ic_max_c: 75, accel: 5, decel: 5 },
    { fan1_rpm: 5000, fan2_rpm: 5000, cpu_min_c: 75, cpu_max_c: 127, gpu_min_c: 70, gpu_max_c: 127, ic_min_c: 60, ic_max_c: 127, accel: 5, decel: 5 },
  ],
};

export function chargerWattageForPreset(id: PresetId): number | null {
  switch (id) {
    case "Full300W":
      return 300;
    case "C245W":
      return 245;
    case "Soft170W":
      return 170;
    case "C140W":
      return 140;
    case "BatterySaver":
      return null;
    default:
      return null;
  }
}

function validatePointRange(pt: FanCurvePoint, num: number): string | null {
  if (pt.accel < 2 || pt.accel > 5 || pt.decel < 2 || pt.decel > 5) {
    return `Row ${num}: ramp accel and decel must stay between 2 and 5.`;
  }
  if (
    pt.fan1_rpm < 0 ||
    pt.fan1_rpm > MAX_FAN_RPM ||
    pt.fan2_rpm < 0 ||
    pt.fan2_rpm > MAX_FAN_RPM
  ) {
    return `Row ${num}: fan speed must stay between 0 and ${MAX_FAN_RPM} RPM.`;
  }
  const temps = [
    pt.cpu_min_c,
    pt.cpu_max_c,
    pt.gpu_min_c,
    pt.gpu_max_c,
    pt.ic_min_c,
    pt.ic_max_c,
  ];
  if (temps.some((val) => val < 0 || val > SENTINEL_TEMP_C)) {
    return `Row ${num}: temperatures must stay between 0°C and ${SENTINEL_TEMP_C}°C.`;
  }
  if (pt.cpu_min_c > pt.cpu_max_c) {
    return `Row ${num}: CPU min (${pt.cpu_min_c}°C) cannot exceed CPU max (${pt.cpu_max_c}°C).`;
  }
  if (pt.gpu_min_c > pt.gpu_max_c) {
    return `Row ${num}: GPU min (${pt.gpu_min_c}°C) cannot exceed GPU max (${pt.gpu_max_c}°C).`;
  }
  if (pt.ic_min_c > pt.ic_max_c) {
    return `Row ${num}: IC min (${pt.ic_min_c}°C) cannot exceed IC max (${pt.ic_max_c}°C).`;
  }
  return null;
}

function validatePointMonotonicity(
  prev: FanCurvePoint,
  pt: FanCurvePoint,
  num: number
): string | null {
  if (pt.fan1_rpm < prev.fan1_rpm || pt.fan2_rpm < prev.fan2_rpm) {
    return `Row ${num}: fan speeds cannot drop below Row ${num - 1}.`;
  }
  const tempsDropped =
    pt.cpu_max_c < prev.cpu_max_c ||
    pt.cpu_min_c < prev.cpu_min_c ||
    pt.gpu_max_c < prev.gpu_max_c ||
    pt.gpu_min_c < prev.gpu_min_c ||
    pt.ic_max_c < prev.ic_max_c ||
    pt.ic_min_c < prev.ic_min_c;
  if (tempsDropped) {
    return `Row ${num}: temperature thresholds cannot drop below Row ${num - 1}.`;
  }
  return null;
}

function validateFinalSentinel(last: FanCurvePoint): string | null {
  if (
    last.cpu_max_c !== SENTINEL_TEMP_C ||
    last.gpu_max_c !== SENTINEL_TEMP_C ||
    last.ic_max_c !== SENTINEL_TEMP_C
  ) {
    return "Final point must end at 127°C for CPU, GPU, and IC max temperatures.";
  }
  return null;
}

export function validateFanCurveDraft(curve: FanCurve | null): string | null {
  if (!curve) return null;
  const pts = curve.points;
  if (pts.length === 0 || pts.length > 10) {
    return `Fan curve must have 1 to 10 points (currently ${pts.length}).`;
  }

  for (let i = 0; i < pts.length; i++) {
    const num = i + 1;
    const rangeErr = validatePointRange(pts[i], num);
    if (rangeErr) return rangeErr;
    if (i > 0) {
      const monoErr = validatePointMonotonicity(pts[i - 1], pts[i], num);
      if (monoErr) return monoErr;
    }
  }

  return validateFinalSentinel(pts[pts.length - 1]);
}

export function buildSmoothBezierPath(
  coords: Array<{ x: number; y: number }>,
  minY: number,
  maxY: number
): string {
  if (coords.length === 0) return "";
  if (coords.length === 1) {
    return `M ${coords[0].x.toFixed(1)} ${coords[0].y.toFixed(1)}`;
  }

  const clampY = (y: number) => Math.max(minY, Math.min(maxY, y));
  let d = `M ${coords[0].x.toFixed(1)} ${coords[0].y.toFixed(1)}`;

  for (let i = 0; i < coords.length - 1; i++) {
    const p0 = coords[Math.max(0, i - 1)];
    const p1 = coords[i];
    const p2 = coords[i + 1];
    const p3 = coords[Math.min(coords.length - 1, i + 2)];

    const segMinY = Math.min(p1.y, p2.y);
    const segMaxY = Math.max(p1.y, p2.y);

    const cp1x = p1.x + (p2.x - p0.x) / 6;
    const rawCp1y = p1.y + (p2.y - p0.y) / 6;
    const cp1y = clampY(Math.max(segMinY, Math.min(segMaxY, rawCp1y)));

    const cp2x = p2.x - (p3.x - p1.x) / 6;
    const rawCp2y = p2.y - (p3.y - p1.y) / 6;
    const cp2y = clampY(Math.max(segMinY, Math.min(segMaxY, rawCp2y)));

    d += ` C ${cp1x.toFixed(1)} ${cp1y.toFixed(1)}, ${cp2x.toFixed(1)} ${cp2y.toFixed(1)}, ${p2.x.toFixed(1)} ${p2.y.toFixed(1)}`;
  }
  return d;
}

function cloneCurve(curve: FanCurve): FanCurve {
  return { points: curve.points.map((pt) => ({ ...pt })) };
}

function cloneOptimizer(cfg: PowerOptimizerConfig): PowerOptimizerConfig {
  return {
    enabled: cfg.enabled,
    ac: { ...cfg.ac },
    battery: { ...cfg.battery },
    build_boost_battery_pct: cfg.build_boost_battery_pct,
  };
}

function clampInt(val: number, min: number, max: number): number {
  if (!Number.isFinite(val)) return min;
  return Math.max(min, Math.min(max, Math.round(val)));
}

export class TuningView {
  private container: HTMLElement | null = null;
  private lastKey = "";
  private tlpRole: "ac" | "battery" = "battery";
  private pl1Draft = 55;
  private pl2Draft = 85;
  private gpuCapDraft = 80;
  private limitsDirty = false;
  private curveDraft: FanCurve | null = null;
  private curveDirty = false;
  private optimizerDraft: PowerOptimizerConfig | null = null;
  private optimizerDirty = false;
  private gpuAppsDraft: GpuAppProfile[] = [];
  private desktopApps: DesktopAppEntry[] = [];
  private gpuAppsDirty = false;
  private gpuAppsLoaded = false;

  mount(container: HTMLElement): void {
    this.container = container;
    this.update(store.getState());
  }

  update(state: StoreState): void {
    if (!this.container) return;
    if (state.activeTab !== "tuning") return;

    const ds = state.deviceState;
    if (ds && !this.limitsDirty) {
      const sl = ds.soft_limits;
      this.pl1Draft = sl?.cpu_pl1_w ?? 55;
      this.pl2Draft = Math.max(this.pl1Draft, sl?.cpu_pl2_w ?? 85);
      this.gpuCapDraft = sl?.gpu_w ?? 80;
    }
    if (ds && !this.curveDirty && ds.fan_curve.points.length > 0) {
      this.curveDraft = cloneCurve(ds.fan_curve);
    }
    if (state.config && !this.optimizerDirty) {
      this.optimizerDraft = cloneOptimizer(state.config.power_optimizer);
    }
    if (state.config && !this.gpuAppsDirty) {
      this.gpuAppsDraft = state.config.gpu_apps.map((a) => ({ ...a }));
    }
    if (state.connected && !this.gpuAppsLoaded) {
      this.gpuAppsLoaded = true;
      void this.loadDesktopApps();
    }

    const key = JSON.stringify({
      lang: getLanguage(),
      connected: state.connected,
      tlpRole: this.tlpRole,
      pl1: this.pl1Draft,
      pl2: this.pl2Draft,
      gpuCap: this.gpuCapDraft,
      cpuTemp: ds ? Math.round(ds.telemetry.cpu_temp_c) : null,
      toggles: ds ? [ds.toggles.fan_full_speed, ds.toggles.mini_fan_curve] : null,
      curvePts: this.curveDraft?.points ?? null,
      opt: this.optimizerDraft,
      gpuApps: this.gpuAppsDraft,
      desktopLen: this.desktopApps.length,
      boost: ds?.build_boost_active ?? false,
      boostPct: state.config?.power_optimizer.build_boost_battery_pct ?? 65,
      guard: state.config?.thermal_guard ?? null,
      caps: state.capabilities,
      features: ds?.hardware_profile?.features ?? null,
    });
    if (key === this.lastKey) return;
    this.lastKey = key;

    this.render(state);
  }

  private async loadDesktopApps(): Promise<void> {
    try {
      const [installed, configured] = await Promise.all([
        api.listInstalledDesktopApps(),
        api.listGpuApps(),
      ]);
      this.desktopApps = installed;
      if (!this.gpuAppsDirty) {
        const enabledById = new Map(configured.map((c) => [c.app_id, c.enabled]));
        const merged: GpuAppProfile[] = installed.map((entry) => ({
          app_id: entry.app_id,
          name: entry.name,
          exec_preview: entry.exec_preview,
          desktop_file: entry.desktop_file,
          custom_binary: null,
          enabled: enabledById.get(entry.app_id) ?? false,
        }));
        for (const extra of configured) {
          if (!merged.some((m) => m.app_id === extra.app_id)) {
            merged.push({ ...extra });
          }
        }
        this.gpuAppsDraft = merged.slice(0, 30);
      }
      this.lastKey = "";
      this.update(store.getState());
    } catch {
      // Non-fatal in mock/browser environments.
    }
  }

  private async applyPowerOptimizerSettings(): Promise<boolean> {
    const cfgBase = store.getState().config;
    if (!this.optimizerDraft || !cfgBase) return false;
    const cfg = structuredClone(cfgBase);
    cfg.power_optimizer = cloneOptimizer(this.optimizerDraft);
    try {
      const saved = await api.updateConfig(cfg);
      store.setState({ config: saved });
      await api.applyPowerOptimizer();
      this.optimizerDirty = false;
      this.lastKey = "";
      this.render(store.getState());
      return true;
    } catch {
      showToast(t("errors.generic"), "error");
      return false;
    }
  }

  private async applyLimitsAndCurve(): Promise<void> {
    let hadError = false;
    const anythingDirty = this.limitsDirty || this.curveDirty || this.optimizerDirty;

    if (this.limitsDirty) {
      const limits: SoftLimits = {
        cpu_pl1_w: clampInt(this.pl1Draft, 5, 115),
        cpu_pl2_w: clampInt(Math.max(this.pl1Draft, this.pl2Draft), 5, 115),
        gpu_w: clampInt(this.gpuCapDraft, 40, 140),
      };
      try {
        const outcome = await api.setSoftLimits(limits);
        applyCommandOutcome(outcome);
        this.limitsDirty = false;
      } catch {
        showToast(t("errors.softLimits"), "error");
        hadError = true;
      }
    }

    if (this.curveDraft && this.curveDirty) {
      const err = validateFanCurveDraft(this.curveDraft);
      if (err) {
        showToast(t("errors.fanCurve"), "error");
        hadError = true;
      } else {
        try {
          const outcome = await api.setFanCurve(this.curveDraft);
          applyCommandOutcome(outcome);
          this.curveDirty = false;
        } catch {
          showToast(t("errors.fanCurve"), "error");
          hadError = true;
        }
      }
    }

    if (this.optimizerDirty || !anythingDirty) {
      const ok = await this.applyPowerOptimizerSettings();
      if (!ok) hadError = true;
    }

    if (!hadError) {
      showToast(t("tuning.toastApplied"), "success");
    }
  }

  private async saveGpuApps(): Promise<void> {
    try {
      const saved = await api.setGpuApps(this.gpuAppsDraft);
      await api.syncGpuAppDesktopOverrides(saved);
      this.gpuAppsDirty = false;
      if (store.getState().config) {
        const cfg = structuredClone(store.getState().config!);
        cfg.gpu_apps = saved;
        store.setState({ config: cfg });
      }
      showToast(t("tuning.toastAppsSaved"), "success");
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private renderFanCurveSvg(state: StoreState, disabled: boolean): SVGSVGElement {
    const curve = this.curveDraft ?? RECOMMENDED_DEFAULT_CURVE;
    const pts = curve.points;
    const xOf = (tempC: number) =>
      SVG_PAD_L +
      ((Math.max(MIN_DRAG_TEMP_C, Math.min(100, tempC)) - MIN_DRAG_TEMP_C) /
        (100 - MIN_DRAG_TEMP_C)) *
        (SVG_W - SVG_PAD_L - SVG_PAD_R);
    const yOf = (rpm: number) =>
      SVG_H - SVG_PAD_B - (Math.min(MAX_DRAG_RPM, Math.max(0, rpm)) / MAX_DRAG_RPM) * (SVG_H - SVG_PAD_T - SVG_PAD_B);

    const coords1 = pts.map((p) => ({
      x: xOf(p.cpu_max_c >= SENTINEL_TEMP_C ? 100 : p.cpu_max_c),
      y: yOf(p.fan1_rpm),
    }));
    const coords2 = pts.map((p) => ({
      x: xOf(p.cpu_max_c >= SENTINEL_TEMP_C ? 100 : p.cpu_max_c),
      y: yOf(p.fan2_rpm),
    }));

    const svg = svgEl("svg", {
      class: "curve-svg",
      viewBox: `0 0 ${SVG_W} ${SVG_H}`,
    });

    for (const rpm of [0, 1250, 2500, 3750, 5000]) {
      const y = yOf(rpm);
      svg.appendChild(
        svgEl("line", {
          x1: SVG_PAD_L,
          y1: y,
          x2: SVG_W - SVG_PAD_R,
          y2: y,
          stroke: "var(--border-subtle)",
          "stroke-width": 1,
        })
      );
      svg.appendChild(
        svgEl(
          "text",
          {
            x: SVG_PAD_L - 6,
            y: y + 4,
            "text-anchor": "end",
            fill: "var(--ink-muted)",
            "font-size": 10.5,
            class: "tabular",
          },
          String(rpm)
        )
      );
    }

    for (const temp of [30, 50, 70, 90]) {
      const x = xOf(temp);
      svg.appendChild(
        svgEl("line", {
          x1: x,
          y1: SVG_PAD_T,
          x2: x,
          y2: SVG_H - SVG_PAD_B,
          stroke: "var(--border-subtle)",
          "stroke-width": 1,
        })
      );
      svg.appendChild(
        svgEl(
          "text",
          {
            x,
            y: SVG_H - 7,
            "text-anchor": "middle",
            fill: "var(--ink-muted)",
            "font-size": 10.5,
            class: "tabular",
          },
          `${temp}°C`
        )
      );
    }

    const cpuTemp = state.deviceState?.telemetry.cpu_temp_c;
    if (cpuTemp !== undefined && Number.isFinite(cpuTemp)) {
      const cx = xOf(cpuTemp);
      svg.appendChild(
        svgEl("line", {
          x1: cx,
          y1: SVG_PAD_T,
          x2: cx,
          y2: SVG_H - SVG_PAD_B,
          stroke: "var(--state-warm-ink)",
          "stroke-width": 1.2,
          "stroke-dasharray": "3 3",
        })
      );
    }

    svg.appendChild(
      svgEl("path", {
        d: buildSmoothBezierPath(coords2, SVG_PAD_T, SVG_H - SVG_PAD_B),
        fill: "none",
        stroke: "var(--mode-custom)",
        "stroke-width": 1.8,
        "stroke-dasharray": "5 4",
      })
    );
    svg.appendChild(
      svgEl("path", {
        d: buildSmoothBezierPath(coords1, SVG_PAD_T, SVG_H - SVG_PAD_B),
        fill: "none",
        stroke: "var(--accent-primary)",
        "stroke-width": 2.2,
      })
    );

    pts.forEach((pt, idx) => {
      const c = coords1[idx];
      const circle = svgEl("circle", {
        class: "curve-node",
        cx: c.x.toFixed(1),
        cy: c.y.toFixed(1),
        r: 5.5,
        fill: "var(--bg-surface-1)",
        stroke: "var(--accent-primary)",
        "stroke-width": 2.2,
      });
      circle.appendChild(
        svgEl("title", undefined, `${pt.cpu_max_c}°C → ${pt.fan1_rpm} / ${pt.fan2_rpm} RPM`)
      );
      if (!disabled && idx < pts.length - 1) {
        circle.addEventListener("pointerdown", (downEv: PointerEvent) => {
          downEv.preventDefault();
          const onMove = (moveEv: PointerEvent) => {
            const rect = svg.getBoundingClientRect();
            const relY = ((moveEv.clientY - rect.top) / rect.height) * SVG_H;
            const norm = 1 - (relY - SVG_PAD_T) / (SVG_H - SVG_PAD_T - SVG_PAD_B);
            const rawRpm = clampInt(norm * MAX_DRAG_RPM, 0, MAX_DRAG_RPM);
            const rounded = Math.round(rawRpm / 100) * 100;
            if (!this.curveDraft) return;
            const next = cloneCurve(this.curveDraft);
            const minPrev = idx > 0 ? next.points[idx - 1].fan1_rpm : 0;
            const maxNext = next.points[idx + 1]?.fan1_rpm ?? MAX_DRAG_RPM;
            const rpm = Math.max(minPrev, Math.min(maxNext, rounded));
            next.points[idx].fan1_rpm = rpm;
            next.points[idx].fan2_rpm = Math.max(
              idx > 0 ? next.points[idx - 1].fan2_rpm : 0,
              Math.min(next.points[idx + 1]?.fan2_rpm ?? MAX_DRAG_RPM, rpm)
            );
            this.curveDraft = next;
            this.curveDirty = true;
            this.lastKey = "";
            this.render(store.getState());
          };
          const onUp = () => {
            window.removeEventListener("pointermove", onMove);
            window.removeEventListener("pointerup", onUp);
          };
          window.addEventListener("pointermove", onMove);
          window.addEventListener("pointerup", onUp);
        });
      }
      svg.appendChild(circle);
    });

    return svg;
  }

  private render(state: StoreState): void {
    if (!this.container) return;
    const ds = state.deviceState;
    const caps = state.capabilities;
    const profile = ds?.hardware_profile ?? null;
    const disabled = !state.connected || !ds;

    const head = el(
      "div",
      { class: "page-head" },
      el(
        "div",
        undefined,
        el("h1", { class: "page-title" }, t("tuning.title")),
        el("p", { class: "page-sub" }, t("tuning.subtitle"))
      ),
      el(
        "button",
        {
          type: "button",
          class: "btn btn--primary",
          disabled,
          onclick: () => void this.applyLimitsAndCurve(),
        },
        t("tuning.apply")
      )
    );

    // 1. Soft Power Limits Card
    const pl1Val = el("span", { class: "slider-row__val" }, `${this.pl1Draft} W`);
    const pl2Val = el("span", { class: "slider-row__val" }, `${this.pl2Draft} W`);
    const gpuCapVal = el("span", { class: "slider-row__val" }, `${this.gpuCapDraft} W`);

    const limitsCard = el(
      "div",
      { class: "card card--padded" },
      el(
        "div",
        { class: "card__head" },
        el(
          "div",
          undefined,
          el("h2", { class: "card__title" }, t("tuning.limitsTitle")),
          el("p", { class: "card__sub" }, t("tuning.limitsSub"))
        )
      ),
      el(
        "div",
        { class: "slider-row" },
        el(
          "div",
          { class: "slider-row__top" },
          el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.pl1"), infoTip(t("tuning.pl1Info"))),
          pl1Val
        ),
        el("input", {
          type: "range",
          class: "range",
          min: 15,
          max: 115,
          value: this.pl1Draft,
          disabled: disabled || (caps ? !caps.soft_limits_cpu : false),
          oninput: (ev: Event) => {
            this.pl1Draft = Number((ev.target as HTMLInputElement).value);
            if (this.pl2Draft < this.pl1Draft) this.pl2Draft = this.pl1Draft;
            this.limitsDirty = true;
            pl1Val.textContent = `${this.pl1Draft} W`;
            pl2Val.textContent = `${this.pl2Draft} W`;
          },
        })
      ),
      el(
        "div",
        { class: "slider-row" },
        el(
          "div",
          { class: "slider-row__top" },
          el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.pl2"), infoTip(t("tuning.pl2Info"))),
          pl2Val
        ),
        el("input", {
          type: "range",
          class: "range",
          min: 20,
          max: 115,
          value: this.pl2Draft,
          disabled: disabled || (caps ? !caps.soft_limits_cpu : false),
          oninput: (ev: Event) => {
            this.pl2Draft = Math.max(this.pl1Draft, Number((ev.target as HTMLInputElement).value));
            this.limitsDirty = true;
            pl2Val.textContent = `${this.pl2Draft} W`;
          },
        })
      ),
      el(
        "div",
        { class: "slider-row" },
        el(
          "div",
          { class: "slider-row__top" },
          el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.gpuCap"), infoTip(t("tuning.gpuCapInfo"))),
          gpuCapVal
        ),
        el("input", {
          type: "range",
          class: "range",
          min: 40,
          max: 140,
          value: this.gpuCapDraft,
          disabled: disabled || (caps ? !caps.soft_limits_gpu : false),
          oninput: (ev: Event) => {
            this.gpuCapDraft = Number((ev.target as HTMLInputElement).value);
            this.limitsDirty = true;
            gpuCapVal.textContent = `${this.gpuCapDraft} W`;
          },
        })
      ),
      noteCallout(t("tuning.limitsNote170"))
    );
    applyFeatureAvailability(limitsCard, profile, "soft_limits_cpu", t("status.unavailable"));

    // 2. Dual Fan Curve Card
    const fanFull = Boolean(ds?.toggles.fan_full_speed);
    const miniCurve = Boolean(ds?.toggles.mini_fan_curve);
    const curveCard = el(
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
            t("tuning.curveTitle"),
            infoTip(t("tuning.curveInfo"), "down")
          ),
          el("p", { class: "card__sub" }, t("tuning.curveSub"))
        ),
        el(
          "div",
          { style: "display:flex;gap:6px;flex-wrap:wrap" },
          el(
            "button",
            {
              type: "button",
              class: `btn btn-sm${fanFull ? " btn--primary" : ""}`,
              disabled: disabled || (caps ? !caps.fan_full_speed : false),
              onclick: () =>
                void api
                  .setToggle("FanFullSpeed", !fanFull)
                  .then(applyCommandOutcome)
                  .catch(() => showToast(t("errors.generic"), "error")),
            },
            t("tuning.fanFullSpeed")
          ),
          el(
            "button",
            {
              type: "button",
              class: `btn btn-sm${miniCurve ? " btn--primary" : ""}`,
              disabled: disabled || (caps ? !caps.mini_fan_curve : false),
              title: t("tuning.miniCurveInfo"),
              onclick: () =>
                void api
                  .setToggle("MiniFanCurve", !miniCurve)
                  .then(applyCommandOutcome)
                  .catch(() => showToast(t("errors.generic"), "error")),
            },
            t("tuning.miniCurve")
          ),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              disabled,
              onclick: () => {
                this.curveDraft = cloneCurve(RECOMMENDED_DEFAULT_CURVE);
                this.curveDirty = true;
                this.lastKey = "";
                this.render(store.getState());
              },
            },
            t("tuning.resetDefault")
          )
        )
      ),
      el("div", { class: "curve-box" }, this.renderFanCurveSvg(state, disabled))
    );
    applyFeatureAvailability(curveCard, profile, "fan_curve", t("status.unavailable"));

    // 3. Built-in Power Optimizer (TLP Replacement)
    const opt = this.optimizerDraft;
    const roleTuning: PowerRoleTuning | null = opt
      ? this.tlpRole === "ac"
        ? opt.ac
        : opt.battery
      : null;

    const updateRole = (mutator: (rt: PowerRoleTuning) => void) => {
      if (!this.optimizerDraft) return;
      const target = this.tlpRole === "ac" ? this.optimizerDraft.ac : this.optimizerDraft.battery;
      mutator(target);
      this.optimizerDirty = true;
      this.lastKey = "";
      this.render(store.getState());
    };

    const optCard = el(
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
            t("tuning.tlpTitle"),
            infoTip(t("tuning.tlpInfo"))
          ),
          el("p", { class: "card__sub" }, t("tuning.tlpSub"))
        ),
        el(
          "div",
          { class: "seg-pill", style: "flex-shrink:0" },
          el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn${this.tlpRole === "ac" ? " is-active" : ""}`,
              onclick: () => {
                this.tlpRole = "ac";
                this.lastKey = "";
                this.render(store.getState());
              },
            },
            t("tuning.roleAc")
          ),
          el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn${this.tlpRole === "battery" ? " is-active" : ""}`,
              onclick: () => {
                this.tlpRole = "battery";
                this.lastKey = "";
                this.render(store.getState());
              },
            },
            t("tuning.roleBattery")
          )
        )
      )
    );

    if (roleTuning) {
      optCard.appendChild(
        el(
          "div",
          { class: "card", style: "border:1px solid var(--border-subtle)" },
          el(
            "div",
            { class: "card-row" },
            el(
              "span",
              { class: "card-row__info", style: "font-size:13px" },
              rowIconBadge("spark"),
              el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.turbo"), infoTip(t("tuning.turboInfo")))
            ),
            el("button", {
              type: "button",
              class: `toggle-switch${roleTuning.cpu_turbo_enabled ? " is-on" : ""}`,
              disabled,
              onclick: () => updateRole((rt) => (rt.cpu_turbo_enabled = !rt.cpu_turbo_enabled)),
            })
          ),
          el(
            "div",
            { class: "card-row" },
            el(
              "span",
              { class: "card-row__info", style: "font-size:13px" },
              rowIconBadge("cpu"),
              el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.epp"), infoTip(t("tuning.eppInfo")))
            ),
            el(
              "select",
              {
                class: "select",
                disabled,
                onchange: (ev: Event) =>
                  updateRole(
                    (rt) => (rt.cpu_epp = (ev.target as HTMLSelectElement).value as CpuEppPolicy)
                  ),
              },
              ...EPP_POLICIES.map((p) =>
                el("option", { value: p, selected: roleTuning.cpu_epp === p }, t(`tuning.eppPolicies.${p}`))
              )
            )
          ),
          el(
            "div",
            { class: "card-row" },
            el(
              "span",
              { class: "card-row__info", style: "font-size:13px" },
              rowIconBadge("gauge"),
              el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.maxPerf"), infoTip(t("tuning.maxPerfInfo")))
            ),
            el(
              "select",
              {
                class: "select",
                disabled,
                onchange: (ev: Event) =>
                  updateRole((rt) => (rt.cpu_max_perf_pct = Number((ev.target as HTMLSelectElement).value))),
              },
              ...[20, 30, 40, 50, 65, 75, 85, 100].map((pct) =>
                el("option", { value: pct, selected: roleTuning.cpu_max_perf_pct === pct }, `${pct}%`)
              )
            )
          ),
          el(
            "div",
            { class: "card-row" },
            el(
              "span",
              { class: "card-row__info", style: "font-size:13px" },
              rowIconBadge("chip"),
              el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.pcoreCap"), infoTip(t("tuning.pcoreCapInfo")))
            ),
            el(
              "select",
              {
                class: "select",
                disabled,
                onchange: (ev: Event) => {
                  const val = (ev.target as HTMLSelectElement).value;
                  updateRole((rt) => (rt.pcore_max_freq_mhz = val === "" ? null : Number(val)));
                },
              },
              el("option", { value: "", selected: roleTuning.pcore_max_freq_mhz === null }, t("tuning.uncapped")),
              ...[1600, 2000, 2200, 2600, 3200, 4000].map((mhz) =>
                el(
                  "option",
                  { value: mhz, selected: roleTuning.pcore_max_freq_mhz === mhz },
                  `${mhz} MHz`
                )
              )
            )
          ),
          el(
            "div",
            { class: "card-row" },
            el(
              "span",
              { class: "card-row__info", style: "font-size:13px" },
              rowIconBadge("disk"),
              el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.aspm"), infoTip(t("tuning.aspmInfo")))
            ),
            el(
              "select",
              {
                class: "select",
                disabled,
                onchange: (ev: Event) =>
                  updateRole(
                    (rt) => (rt.pcie_aspm = (ev.target as HTMLSelectElement).value as AspmPolicy)
                  ),
              },
              ...ASPM_POLICIES.map((p) =>
                el("option", { value: p, selected: roleTuning.pcie_aspm === p }, t(`tuning.aspmPolicies.${p}`))
              )
            )
          ),
          el(
            "div",
            { class: "card-row" },
            el(
              "span",
              { class: "card-row__info", style: "font-size:13px" },
              rowIconBadge("usb"),
              el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.usbSuspend"), infoTip(t("tuning.usbSuspendInfo")))
            ),
            el("button", {
              type: "button",
              class: `toggle-switch${roleTuning.usb_autosuspend ? " is-on" : ""}`,
              disabled,
              onclick: () => updateRole((rt) => (rt.usb_autosuspend = !rt.usb_autosuspend)),
            })
          ),
          el(
            "div",
            { class: "card-row" },
            el(
              "span",
              { class: "card-row__info", style: "font-size:13px" },
              rowIconBadge("wifi"),
              el("span", undefined, t("tuning.wifiPs"))
            ),
            el("button", {
              type: "button",
              class: `toggle-switch${roleTuning.wifi_power_save ? " is-on" : ""}`,
              disabled,
              onclick: () => updateRole((rt) => (rt.wifi_power_save = !rt.wifi_power_save)),
            })
          ),
          el(
            "div",
            { class: "card-row" },
            el(
              "span",
              { class: "card-row__info", style: "font-size:13px" },
              rowIconBadge("activity"),
              el("span", { style: "display:inline-flex;align-items:center" }, t("tuning.nmiOff"), infoTip(t("tuning.nmiOffInfo")))
            ),
            el("button", {
              type: "button",
              class: `toggle-switch${roleTuning.disable_nmi_watchdog ? " is-on" : ""}`,
              disabled,
              onclick: () => updateRole((rt) => (rt.disable_nmi_watchdog = !rt.disable_nmi_watchdog)),
            })
          )
        )
      );
      if (opt) {
        optCard.appendChild(
          el(
            "details",
            { class: "adv-details", style: "margin-top:4px" },
            el(
              "summary",
              undefined,
              el("span", undefined, t("tuning.advancedPowerTitle")),
              el("span", { class: "badge badge-neutral tabular" }, `${opt.build_boost_battery_pct}%`)
            ),
            el(
              "div",
              { class: "adv-details__body card" },
              el(
                "div",
                { class: "card-row" },
                el("span", { style: "font-size:12.5px" }, t("tuning.hwp")),
                el("button", {
                  type: "button",
                  class: `toggle-switch${roleTuning.hwp_dynamic_boost ? " is-on" : ""}`,
                  disabled,
                  onclick: () => updateRole((rt) => (rt.hwp_dynamic_boost = !rt.hwp_dynamic_boost)),
                })
              ),
              el(
                "div",
                { class: "card-row" },
                el("span", { style: "font-size:12.5px" }, t("tuning.diskPm")),
                el("button", {
                  type: "button",
                  class: `toggle-switch${roleTuning.sata_nvme_power_save ? " is-on" : ""}`,
                  disabled,
                  onclick: () =>
                    updateRole((rt) => (rt.sata_nvme_power_save = !rt.sata_nvme_power_save)),
                })
              ),
              el(
                "div",
                { class: "card-row" },
                el("span", { style: "font-size:12.5px" }, t("tuning.pciPm")),
                el("button", {
                  type: "button",
                  class: `toggle-switch${roleTuning.pci_runtime_pm_auto ? " is-on" : ""}`,
                  disabled,
                  onclick: () =>
                    updateRole((rt) => (rt.pci_runtime_pm_auto = !rt.pci_runtime_pm_auto)),
                })
              ),
              el(
                "div",
                { class: "card-row" },
                el("span", { style: "font-size:12.5px" }, t("overview.boostOff")),
                el(
                  "select",
                  {
                    class: "select",
                    disabled,
                    onchange: (ev: Event) => {
                      opt.build_boost_battery_pct = Number(
                        (ev.target as HTMLSelectElement).value
                      );
                      this.optimizerDirty = true;
                      this.lastKey = "";
                      this.render(store.getState());
                    },
                  },
                  ...[40, 50, 65, 80, 100].map((pct) =>
                    el(
                      "option",
                      { value: pct, selected: opt.build_boost_battery_pct === pct },
                      `${pct}%`
                    )
                  )
                )
              )
            )
          )
        );
      }
      const boostActive = Boolean(ds?.build_boost_active);
      const boostPct = opt?.build_boost_battery_pct ?? 65;
      optCard.appendChild(
        el(
          "div",
          {
            style:
              "display:flex;align-items:center;justify-content:space-between;gap:10px;margin-top:4px;flex-wrap:wrap",
          },
          el(
            "div",
            { style: "display:inline-flex;align-items:center" },
            el(
              "button",
              {
                type: "button",
                class: `btn btn-sm${boostActive ? " btn--primary" : ""}`,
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
            infoTip(t("overview.boostInfo"))
          ),
          el(
            "button",
            {
              type: "button",
              class: `btn btn-sm${this.optimizerDirty ? " btn--primary" : ""}`,
              disabled,
              onclick: () => {
                void this.applyPowerOptimizerSettings().then((ok) => {
                  if (ok) showToast(t("tuning.toastOptimizerSaved"), "success");
                });
              },
            },
            t("tuning.applyOptimizer")
          )
        )
      );
    }
    applyFeatureAvailability(optCard, profile, "power_optimizer", t("status.unavailable"));

    // 4. Per-App Discrete GPU Routing
    const gpuAppsCard = el(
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
            t("tuning.gpuAppsTitle"),
            infoTip(t("tuning.gpuAppsInfo"), "down-right")
          ),
          el("p", { class: "card__sub" }, t("tuning.gpuAppsSub"))
        ),
        el(
          "div",
          { style: "display:flex;gap:6px" },
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              disabled,
              onclick: () => void this.loadDesktopApps(),
            },
            t("tuning.scanApps")
          ),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm btn--primary",
              disabled,
              onclick: () => void this.saveGpuApps(),
            },
            t("tuning.saveApps")
          )
        )
      ),
      el(
        "div",
        { class: "card", style: "max-height:260px;overflow-y:auto" },
        ...this.gpuAppsDraft.map((app) =>
          el(
            "div",
            { class: "card-row", style: "min-height:42px;padding:7px 12px" },
            el(
              "div",
              { style: "min-width:0" },
              el("div", { class: "card-row__label", style: "font-size:12.5px" }, app.name),
              el(
                "div",
                { class: "mono muted", style: "font-size:11px;overflow:hidden;text-overflow:ellipsis" },
                app.exec_preview
              )
            ),
            el("button", {
              type: "button",
              class: `toggle-switch${app.enabled ? " is-on" : ""}`,
              disabled,
              "aria-label": app.name,
              onclick: () => {
                app.enabled = !app.enabled;
                this.gpuAppsDirty = true;
                this.lastKey = "";
                this.render(store.getState());
              },
            })
          )
        )
      )
    );
    applyFeatureAvailability(gpuAppsCard, profile, "per_app_gpu_offload", t("status.unavailable"));

    // 5. Collapsible Thermal Guard Config
    const guard: ThermalGuardConfig | undefined = state.config?.thermal_guard;
    const guardBox = el(
      "details",
      { class: "adv-details" },
      el(
        "summary",
        undefined,
        el(
          "span",
          { style: "display:inline-flex;align-items:center" },
          t("tuning.thermalGuardTitle"),
          infoTip(t("tuning.thermalGuardInfo"))
        ),
        el(
          "span",
          { class: `badge ${guard?.enabled ? "badge--cool" : "badge-neutral"}` },
          guard?.enabled ? t("status.on") : t("status.off")
        )
      ),
      el(
        "div",
        { class: "adv-details__body" },
        guard
          ? el(
              "div",
              { class: "kpi-row" },
              el(
                "div",
                { class: "kpi-box" },
                el("div", { class: "kpi-box__label" }, t("tuning.thermalCpuTrigger")),
                el("div", { class: "kpi-box__val" }, `${guard.cpu_trigger_c}°C`)
              ),
              el(
                "div",
                { class: "kpi-box" },
                el("div", { class: "kpi-box__label" }, t("tuning.thermalGpuTrigger")),
                el("div", { class: "kpi-box__val" }, `${guard.gpu_trigger_c}°C`)
              ),
              el(
                "div",
                { class: "kpi-box" },
                el("div", { class: "kpi-box__label" }, t("tuning.thermalStepDown")),
                el("div", { class: "kpi-box__val" }, `-${guard.step_w} W`)
              )
            )
          : noteCallout("--")
      )
    );

    this.container.replaceChildren(
      head,
      el("div", { class: "grid-2" }, optCard, gpuAppsCard),
      el("div", { class: "grid-2" }, limitsCard, curveCard),
      guardBox
    );
  }
}
