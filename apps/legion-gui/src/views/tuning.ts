import { api } from "../api.ts";
import type {
  AppConfig,
  FanCurve,
  FanCurvePoint,
  PowerMode,
  Preset,
  PresetId,
  SoftLimits,
} from "../bindings";
import { el, mountStaticHtml, noteCallout, svgEl } from "../dom.ts";
import {
  applyCommandOutcome,
  canonicalJson,
  humanPowerMode,
  humanPowerSource,
  humanPresetName,
  humanThermalGuard,
} from "../humanize.ts";
import { store, type StoreState } from "../store.ts";
import { showToast } from "../toast.ts";

const SYSTEM_OVERHEAD_W = 25;
const BUDGET_FACTOR = 0.95;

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
const SENTINEL_TEMP_C = 127;
const MIN_DRAG_TEMP_C = 20;
const MAX_FAN_RPM = 10000;
const MAX_DRAG_RPM = 5000;
const SVG_W = 760;
const SVG_H = 216;
const SVG_PAD_L = 54;
const SVG_PAD_R = 20;
const SVG_PAD_T = 30;
const SVG_PAD_B = 30;

function clonePresets(presets: Preset[]): Preset[] {
  return presets.map((p) => ({
    ...p,
    soft_limits: p.soft_limits ? { ...p.soft_limits } : null,
  }));
}

function cloneCurve(curve: FanCurve): FanCurve {
  return {
    points: curve.points.map((pt) => ({ ...pt })),
  };
}

function clampInt(val: number, min: number, max: number): number {
  if (!Number.isFinite(val)) return min;
  return Math.max(min, Math.min(max, Math.round(val)));
}

async function copyTextToClipboard(text: string): Promise<boolean> {
  if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // Fallback below.
    }
  }
  try {
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.focus();
    area.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(area);
    return ok;
  } catch {
    return false;
  }
}

function triggerDownload(filename: string, content: string, mime = "text/plain;charset=utf-8"): void {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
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
  if (temps.some((t) => t < 0 || t > SENTINEL_TEMP_C)) {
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

const TUNING_LAYOUT_HTML = `
      <section class="bento-card" aria-labelledby="tuning-curve-title">
        <div class="card__header">
          <div class="card__heading">
            <h2 class="card__title" id="tuning-curve-title">Cooling &amp; Fan Curve</h2>
            <p class="card__subtitle">Drag any node on the curve to adjust temperatures and target fan speeds</p>
          </div>
          <div class="row-actions">
            <button type="button" class="btn btn-sm btn-option hidden" data-action="toggle-fan-full-speed" aria-pressed="false">
              Fan Full Speed: Off
            </button>
            <button type="button" class="btn btn-sm btn-option" data-action="toggle-mini-curve" aria-pressed="false">
              Mini Fan Curve: Off
            </button>
            <button type="button" class="btn btn-sm" data-action="add-point">+ Add Point</button>
            <button type="button" class="btn btn-sm" data-action="remove-point">- Remove Last</button>
            <button type="button" class="btn btn-sm" data-action="default-curve">Default Curve</button>
            <button type="button" class="btn btn-sm" data-action="read-curve">Read from Device</button>
            <button type="button" class="btn btn-sm btn-charcoal" data-action="apply-curve">Apply Fan Curve</button>
          </div>
        </div>

        <div class="card__body">
          <div class="bento-pair--compact">
            <div class="stat-tile">
              <span class="stat-tile__label">Live Fan Speeds</span>
              <span class="stat-tile__value tabular" data-el="curve-live-fans">-- / -- RPM</span>
            </div>
            <div class="stat-tile">
              <span class="stat-tile__label">Curve Draft</span>
              <span class="stat-tile__value tabular" data-el="curve-points-meta">--</span>
            </div>
          </div>

          <div class="curve-toolbar">
            <label class="pill-switch" for="tuning-sync-fans">
              <input
                type="checkbox"
                class="pill-switch__input"
                id="tuning-sync-fans"
                data-el="sync-fans-toggle"
              />
              <span class="pill-switch__track" aria-hidden="true"></span>
              <span class="pill-switch__label">Sync Fan 1 &amp; 2</span>
            </label>

            <span class="curve-coord-pill" data-el="curve-coord-pill" aria-live="polite">
              Select or drag a point
            </span>
          </div>

          <p class="curve-hint">
            Fan 1 &amp; Fan 2 speeds are independent per row; the EC picks the highest row triggered by CPU, GPU, or IC temperature.
          </p>

          <div class="curve-svg-wrap" data-el="svg-wrap"></div>
        </div>
      </section>

      <section class="bento-card" aria-labelledby="tuning-limits-title">
        <div class="card__header">
          <div class="card__heading">
            <h2 class="card__title" id="tuning-limits-title">Preset Power Limits &amp; Charger Budget</h2>
            <p class="card__subtitle">Tune power mode, refresh rate, and processor or graphics power caps</p>
          </div>
          <div class="row-actions">
            <span class="badge badge--warm hidden" data-el="preset-dirty">Unsaved edits</span>
            <span class="badge badge--neutral" data-el="live-limits">Hardware default</span>
          </div>
        </div>

        <div class="card__body">
          <div class="segmented-track preset-tabs" data-el="preset-tabs" role="group" aria-label="Select Preset">
            <button type="button" class="btn btn-option" data-edit-preset="Full300W" aria-pressed="false">C300 / 300W Full</button>
            <button type="button" class="btn btn-option" data-edit-preset="C245W" aria-pressed="false">C245 / 245W</button>
            <button type="button" class="btn btn-option btn-active" data-edit-preset="Soft170W" aria-pressed="true">C170 / 170W Soft</button>
            <button type="button" class="btn btn-option" data-edit-preset="C140W" aria-pressed="false">C140 / 140W USB-C</button>
            <button type="button" class="btn btn-option" data-edit-preset="BatterySaver" aria-pressed="false">Battery Saver</button>
          </div>

          <div data-el="preset-editor">
            <div class="note-callout">Waiting for power settings...</div>
          </div>

          <div class="budget-bar">
            <div class="budget-box" data-el="budget-box" role="status" aria-live="polite">
              Charger budget check: waiting for preset data
            </div>
            <div class="budget-track" aria-hidden="true">
              <div class="budget-fill" data-el="budget-fill" style="width: 0%;"></div>
            </div>
          </div>

          <div class="row-actions">
            <button type="button" class="btn btn-charcoal" data-action="save-preset">Save Preset</button>
            <button type="button" class="btn btn-charcoal" data-action="apply-limits">Apply Now</button>
            <button type="button" class="btn btn-pill" data-action="clear-limits">Clear Limits</button>
            <button type="button" class="btn btn-pill" data-action="reload-config">Reload</button>
          </div>
        </div>
      </section>

      <details class="advanced-drawer" data-el="tuning-advanced-drawer">
        <summary class="advanced-drawer__summary">Advanced &amp; Diagnostics</summary>
        <div class="advanced-drawer__content">
          <!-- System & Driver Info -->
          <div class="card__heading">
            <h3 class="card__title">System &amp; Driver Info</h3>
            <p class="card__subtitle">Hardware identifiers, firmware version, kernel, and active Linux drivers</p>
          </div>
          <div class="diag-grid">
            <div class="stat-tile">
              <span class="stat-tile__label">Model</span>
              <span class="stat-tile__value" data-el="sys-model">—</span>
              <span class="stat-tile__sub mono" data-el="sys-product">Product: —</span>
            </div>
            <div class="stat-tile">
              <span class="stat-tile__label">BIOS &amp; Kernel</span>
              <span class="stat-tile__value mono" data-el="sys-bios">—</span>
              <span class="stat-tile__sub mono" data-el="sys-kernel">Kernel: —</span>
            </div>
          </div>
          <div class="driver-chips-wrap">
            <span class="stat-tile__label">Detected Drivers</span>
            <div class="driver-chips" data-el="sys-drivers">
              <span class="badge badge--neutral">None detected</span>
            </div>
          </div>

          <!-- Service Conflict Alerts -->
          <div class="conflict-section hidden" data-el="conflict-section">
            <div class="card__heading">
              <h3 class="card__title">Service Conflict Alerts</h3>
              <p class="card__subtitle">Background services that may compete with Legion Ctl power or fan settings</p>
            </div>
            <div class="conflict-list" data-el="conflict-list"></div>
          </div>

          <!-- Extended Sensors Strip -->
          <div class="card__heading">
            <h3 class="card__title">Extended Sensors</h3>
            <p class="card__subtitle">Live system utilization, clock speed, memory usage, and storage temperature</p>
          </div>
          <div class="sensor-strip">
            <div class="stat-tile">
              <span class="stat-tile__label">CPU Utilization</span>
              <span class="stat-tile__value tabular" data-el="sensor-cpu-usage">—</span>
            </div>
            <div class="stat-tile">
              <span class="stat-tile__label">CPU Freq</span>
              <span class="stat-tile__value tabular" data-el="sensor-cpu-freq">—</span>
            </div>
            <div class="stat-tile">
              <span class="stat-tile__label">RAM Used / Total</span>
              <span class="stat-tile__value tabular" data-el="sensor-ram">—</span>
            </div>
            <div class="stat-tile">
              <span class="stat-tile__label">NVMe Temp</span>
              <span class="stat-tile__value tabular" data-el="sensor-nvme">—</span>
            </div>
          </div>

          <!-- Config Tools -->
          <div class="card__heading">
            <h3 class="card__title">Config &amp; Diagnostics Tools</h3>
            <p class="card__subtitle">Back up or restore TOML settings, or copy a diagnostics snapshot</p>
          </div>
          <div class="row-actions">
            <button type="button" class="btn btn-pill" data-action="export-config">Export Config</button>
            <button type="button" class="btn btn-pill" data-action="import-config">Import Config</button>
            <button type="button" class="btn btn-pill" data-action="copy-diagnostics">Copy Diagnostics</button>
            <input
              type="file"
              accept=".toml,text/plain"
              class="hidden"
              data-el="import-config-file"
              aria-label="Choose TOML configuration file to import"
            />
          </div>
          <div class="note-callout hidden" data-el="config-tools-status" role="status" aria-live="polite"></div>

          <div class="card__heading">
            <h3 class="card__title">Full 10-Point Fan Curve Table</h3>
            <p class="card__subtitle">
              1 to 10 points, non-decreasing RPM and temperatures, ramp accel/decel 2 to 5, final point max temps locked to 127°C.
            </p>
          </div>
          <div class="curve-table-wrap" data-el="curve-table-wrap">
            <div class="note-callout">Waiting for fan curve data...</div>
          </div>

          <div class="card__heading">
            <h3 class="card__title">Exact Power Limit Values</h3>
            <p class="card__subtitle">Direct watt entries synced with the preset sliders above</p>
          </div>
          <div class="form-grid" data-el="advanced-limits-wrap"></div>

          <div class="card__heading">
            <h3 class="card__title">Live Firmware &amp; Cooling Diagnostics</h3>
          </div>
          <div class="bento-pair--compact" data-el="advanced-diag-wrap">
            <div class="stat-tile">
              <span class="stat-tile__label">Power Source &amp; Mode</span>
              <span class="stat-tile__value tabular" data-el="diag-source-mode">—</span>
              <span class="stat-tile__sub" data-el="diag-override">Manual override: —</span>
            </div>
            <div class="stat-tile">
              <span class="stat-tile__label">Cooling Protection &amp; Caps</span>
              <span class="stat-tile__value tabular" data-el="diag-guard">—</span>
              <span class="stat-tile__sub tabular" data-el="diag-soft-limits">Soft limits: —</span>
            </div>
          </div>
        </div>
      </details>
`;

function buildPresetEditorDom(preset: Preset): HTMLDivElement {
  const limits = preset.soft_limits;
  const hasLimits = limits !== null;
  const pl1 = limits?.cpu_pl1_w ?? 40;
  const pl2 = limits?.cpu_pl2_w ?? 55;
  const gpuEnabled = limits !== null && limits.gpu_w !== null;
  const gpuW = limits?.gpu_w ?? 80;

  const modes: PowerMode[] = ["Quiet", "Balanced", "Performance", "Custom"];
  const refreshRates = [60, 120, 165];

  return el(
    "div",
    { class: "form-grid" },
    el(
      "div",
      { class: "form-field" },
      el("label", { class: "form-label", for: "tuning-power-mode" }, "Power Mode"),
      el(
        "select",
        { id: "tuning-power-mode", "data-field": "power_mode" },
        ...modes.map((m) =>
          el("option", { value: m, selected: preset.power_mode === m }, m)
        )
      )
    ),
    el(
      "div",
      { class: "form-field" },
      el("label", { class: "form-label", for: "tuning-refresh-hz" }, "Screen Refresh"),
      el(
        "select",
        { id: "tuning-refresh-hz", "data-field": "refresh_hz" },
        ...refreshRates.map((hz) =>
          el("option", { value: hz, selected: preset.refresh_hz === hz }, `${hz} Hz`)
        )
      )
    ),
    el(
      "div",
      { class: "form-field form-field--full" },
      el(
        "label",
        { class: "pill-switch", for: "tuning-has-limits" },
        el("input", {
          type: "checkbox",
          class: "pill-switch__input",
          id: "tuning-has-limits",
          "data-field": "has_limits",
          checked: hasLimits,
        }),
        el("span", { class: "pill-switch__track", "aria-hidden": "true" }),
        el(
          "span",
          { class: "pill-switch__label" },
          "Apply custom processor and graphics caps (off uses hardware defaults)"
        )
      )
    ),
    el(
      "div",
      { class: "form-field form-field--full" },
      el(
        "div",
        { class: "tick-slider" },
        el(
          "div",
          { class: "tick-slider__top" },
          el("label", { for: "tuning-pl1-range" }, "Sustained (PL1)"),
          el("span", { class: "tick-slider__val", "data-el": "pl1-readout" }, hasLimits ? `${pl1} W` : "Auto")
        ),
        el("input", {
          type: "range",
          id: "tuning-pl1-range",
          class: "tick-slider__input",
          min: 5,
          max: 115,
          value: pl1,
          "data-field": "pl1-range",
          "aria-label": "Sustained processor limit PL1 in Watts",
          disabled: !hasLimits,
        }),
        el(
          "div",
          { class: "tick-slider__labels" },
          el("span", undefined, "5 W"),
          el("span", undefined, "60 W"),
          el("span", undefined, "115 W")
        )
      )
    ),
    el(
      "div",
      { class: "form-field form-field--full" },
      el(
        "div",
        { class: "tick-slider" },
        el(
          "div",
          { class: "tick-slider__top" },
          el("label", { for: "tuning-pl2-range" }, "Boost (PL2)"),
          el("span", { class: "tick-slider__val", "data-el": "pl2-readout" }, hasLimits ? `${pl2} W` : "Auto")
        ),
        el("input", {
          type: "range",
          id: "tuning-pl2-range",
          class: "tick-slider__input",
          min: pl1,
          max: 115,
          value: pl2,
          "data-field": "pl2-range",
          "aria-label": "Boost processor limit PL2 in Watts",
          disabled: !hasLimits,
        }),
        el(
          "div",
          { class: "tick-slider__labels" },
          el("span", { "data-el": "pl2-min-label" }, `${pl1} W`),
          el("span", undefined, "60 W"),
          el("span", undefined, "115 W")
        )
      ),
      el("div", { class: "field-error hidden", "data-el": "pl2-err", role: "alert" })
    ),
    el(
      "div",
      { class: "form-field form-field--full" },
      el(
        "div",
        { class: "tick-slider" },
        el(
          "div",
          { class: "tick-slider__top" },
          el(
            "label",
            { class: "pill-switch", for: "tuning-gpu-enabled" },
            el("input", {
              type: "checkbox",
              class: "pill-switch__input",
              id: "tuning-gpu-enabled",
              "data-field": "gpu-enabled",
              checked: gpuEnabled,
              disabled: !hasLimits,
            }),
            el("span", { class: "pill-switch__track", "aria-hidden": "true" }),
            el("span", { class: "pill-switch__label" }, "GPU Limit")
          ),
          el(
            "span",
            { class: "tick-slider__val", "data-el": "gpu-readout" },
            hasLimits && gpuEnabled ? `${gpuW} W` : "Auto"
          )
        ),
        el("input", {
          type: "range",
          class: "tick-slider__input",
          min: 40,
          max: 140,
          value: gpuW,
          "data-field": "gpu-range",
          "aria-label": "Graphics power limit in Watts",
          disabled: !hasLimits || !gpuEnabled,
        }),
        el(
          "div",
          { class: "tick-slider__labels" },
          el("span", undefined, "40 W"),
          el("span", undefined, "90 W"),
          el("span", undefined, "140 W")
        )
      )
    )
  );
}

function buildAdvancedLimitsDom(preset: Preset): HTMLDivElement[] {
  const limits = preset.soft_limits;
  const hasLimits = limits !== null;
  const pl1 = limits?.cpu_pl1_w ?? 40;
  const pl2 = limits?.cpu_pl2_w ?? 55;
  const gpuEnabled = limits !== null && limits.gpu_w !== null;
  const gpuW = limits?.gpu_w ?? 80;

  return [
    el(
      "div",
      { class: "form-field" },
      el("label", { class: "form-label", for: "tuning-pl1-num" }, "CPU PL1 (5 to 115 W)"),
      el(
        "div",
        { class: "slider-row" },
        el("input", {
          type: "number",
          id: "tuning-pl1-num",
          class: "num-input-sm",
          min: 5,
          max: 115,
          value: pl1,
          "data-field": "pl1-num",
          disabled: !hasLimits,
        }),
        el("span", { class: "unit-label" }, "W")
      )
    ),
    el(
      "div",
      { class: "form-field" },
      el("label", { class: "form-label", for: "tuning-pl2-num" }, "CPU PL2 (PL1 to 115 W)"),
      el(
        "div",
        { class: "slider-row" },
        el("input", {
          type: "number",
          id: "tuning-pl2-num",
          class: "num-input-sm",
          min: pl1,
          max: 115,
          value: pl2,
          "data-field": "pl2-num",
          disabled: !hasLimits,
        }),
        el("span", { class: "unit-label" }, "W")
      )
    ),
    el(
      "div",
      { class: "form-field" },
      el("label", { class: "form-label", for: "tuning-gpu-num" }, "GPU Limit (40 to 140 W)"),
      el(
        "div",
        { class: "slider-row" },
        el("input", {
          type: "number",
          id: "tuning-gpu-num",
          class: "num-input-sm",
          min: 40,
          max: 140,
          value: gpuW,
          "data-field": "gpu-num",
          disabled: !hasLimits || !gpuEnabled,
        }),
        el("span", { class: "unit-label" }, "W")
      )
    ),
  ];
}

function buildCurveTableDom(points: FanCurvePoint[]): HTMLTableElement {
  const headers = [
    "#",
    "Fan1 RPM",
    "Fan2 RPM",
    "CPU Min",
    "CPU Max",
    "GPU Min",
    "GPU Max",
    "IC Min",
    "IC Max",
    "Accel",
    "Decel",
  ];
  const lastIdx = points.length - 1;

  const numCell = (
    idx: number,
    col: keyof FanCurvePoint,
    value: number,
    min: number,
    max: number,
    ariaLabel: string,
    step?: number,
    disabled = false
  ): HTMLTableCellElement =>
    el(
      "td",
      undefined,
      el("input", {
        type: "number",
        min,
        max,
        step,
        "data-pt": idx,
        "data-col": col,
        value,
        "aria-label": ariaLabel,
        disabled,
      })
    );

  const rows = points.map((pt, idx) => {
    const isLast = idx === lastIdx;
    const n = idx + 1;
    return el(
      "tr",
      undefined,
      el("td", undefined, n),
      numCell(idx, "fan1_rpm", pt.fan1_rpm, 0, MAX_FAN_RPM, `Point ${n} Fan1 RPM`, 100),
      numCell(idx, "fan2_rpm", pt.fan2_rpm, 0, MAX_FAN_RPM, `Point ${n} Fan2 RPM`, 100),
      numCell(idx, "cpu_min_c", pt.cpu_min_c, 0, SENTINEL_TEMP_C, `Point ${n} CPU Min C`),
      numCell(idx, "cpu_max_c", pt.cpu_max_c, 0, SENTINEL_TEMP_C, `Point ${n} CPU Max C`, undefined, isLast),
      numCell(idx, "gpu_min_c", pt.gpu_min_c, 0, SENTINEL_TEMP_C, `Point ${n} GPU Min C`),
      numCell(idx, "gpu_max_c", pt.gpu_max_c, 0, SENTINEL_TEMP_C, `Point ${n} GPU Max C`, undefined, isLast),
      numCell(idx, "ic_min_c", pt.ic_min_c, 0, SENTINEL_TEMP_C, `Point ${n} IC Min C`),
      numCell(idx, "ic_max_c", pt.ic_max_c, 0, SENTINEL_TEMP_C, `Point ${n} IC Max C`, undefined, isLast),
      numCell(idx, "accel", pt.accel, 2, 5, `Point ${n} Accel`),
      numCell(idx, "decel", pt.decel, 2, 5, `Point ${n} Decel`)
    );
  });

  return el(
    "table",
    { class: "curve-table" },
    el("thead", undefined, el("tr", undefined, ...headers.map((h) => el("th", undefined, h)))),
    el("tbody", undefined, ...rows)
  );
}

export class TuningView {
  private root: HTMLElement | null = null;
  private presetDrafts: Preset[] | null = null;
  private selectedPresetId: PresetId = "Soft170W";
  private fanCurveDraft: FanCurve | null = null;
  private selectedPointIdx = 0;
  private selectedFan: 1 | 2 = 1;
  private syncFans = false;
  private activeDrag: { idx: number; fan: 1 | 2; pointerId: number } | null = null;
  private currentChartMaxRpm = MAX_DRAG_RPM;
  private lastCurveSvgKey = "";
  private lastCpuTempKey = "";
  private lastDriversKey = "";
  private lastConflictsKey = "";

  mount(root: HTMLElement): void {
    this.root = root;
    this.lastCurveSvgKey = "";
    this.lastCpuTempKey = "";
    this.lastDriversKey = "";
    this.lastConflictsKey = "";

    mountStaticHtml(root, TUNING_LAYOUT_HTML);

    root.querySelectorAll<HTMLButtonElement>("[data-edit-preset]").forEach((btn) => {
      btn.addEventListener("click", () => {
        this.selectedPresetId = btn.dataset.editPreset as PresetId;
        this.renderPresetSelector();
        this.renderPresetEditor();
        this.renderAdvancedLimits();
      });
    });

    root
      .querySelector<HTMLButtonElement>('[data-action="save-preset"]')
      ?.addEventListener("click", () => void this.savePresets());
    root
      .querySelector<HTMLButtonElement>('[data-action="apply-limits"]')
      ?.addEventListener("click", () => void this.applyCurrentSoftLimits());
    root
      .querySelector<HTMLButtonElement>('[data-action="clear-limits"]')
      ?.addEventListener("click", () => void this.clearSoftLimits());
    root
      .querySelector<HTMLButtonElement>('[data-action="reload-config"]')
      ?.addEventListener("click", () => void this.reloadFromDaemon());

    root
      .querySelector<HTMLButtonElement>('[data-action="toggle-fan-full-speed"]')
      ?.addEventListener("click", () => void this.toggleFanFullSpeed());
    root
      .querySelector<HTMLButtonElement>('[data-action="toggle-mini-curve"]')
      ?.addEventListener("click", () => void this.toggleMiniFanCurve());
    root
      .querySelector<HTMLButtonElement>('[data-action="add-point"]')
      ?.addEventListener("click", () => this.addCurvePoint());
    root
      .querySelector<HTMLButtonElement>('[data-action="remove-point"]')
      ?.addEventListener("click", () => this.removeLastCurvePoint());
    root
      .querySelector<HTMLButtonElement>('[data-action="default-curve"]')
      ?.addEventListener("click", () => this.loadDefaultCurve());
    root
      .querySelector<HTMLButtonElement>('[data-action="read-curve"]')
      ?.addEventListener("click", () => void this.readCurveFromDevice());
    root
      .querySelector<HTMLButtonElement>('[data-action="apply-curve"]')
      ?.addEventListener("click", () => void this.applyFanCurve());

    root
      .querySelector<HTMLButtonElement>('[data-action="export-config"]')
      ?.addEventListener("click", () => void this.handleExportConfig());
    const importFile = root.querySelector<HTMLInputElement>('[data-el="import-config-file"]');
    root
      .querySelector<HTMLButtonElement>('[data-action="import-config"]')
      ?.addEventListener("click", () => {
        if (importFile) {
          importFile.value = "";
          importFile.click();
        }
      });
    importFile?.addEventListener("change", () => {
      const file = importFile.files?.[0];
      if (file) {
        void this.handleImportConfigFile(file);
      }
    });
    root
      .querySelector<HTMLButtonElement>('[data-action="copy-diagnostics"]')
      ?.addEventListener("click", () => void this.handleCopyDiagnostics());

    const syncChk = root.querySelector<HTMLInputElement>('[data-el="sync-fans-toggle"]');
    syncChk?.addEventListener("change", () => {
      this.syncFans = syncChk.checked;
      if (this.syncFans && this.fanCurveDraft) {
        for (const pt of this.fanCurveDraft.points) {
          pt.fan2_rpm = pt.fan1_rpm;
        }
        this.selectedFan = 1;
        this.syncDirtyIndicators();
        this.updateCoordPill();
        this.renderCurveTable();
        this.renderSvgPreview(store.getState().deviceState?.telemetry.cpu_temp_c ?? null, true);
      }
    });
  }

  private setToolsStatus(message: string, warn = false): void {
    const el = this.root?.querySelector<HTMLElement>('[data-el="config-tools-status"]');
    if (!el) return;
    el.textContent = message;
    el.className = warn ? "note-callout note-callout--warn" : "note-callout";
    el.classList.remove("hidden");
  }

  private async handleExportConfig(): Promise<void> {
    try {
      const res = await api.exportConfig();
      triggerDownload("legion-ctl-config.toml", res.content);
      const copied = await copyTextToClipboard(res.content);
      this.setToolsStatus(
        copied
          ? "Config exported as legion-ctl-config.toml and copied to clipboard."
          : "Config exported as legion-ctl-config.toml."
      );
      showToast(
        copied
          ? "Config exported and copied to clipboard"
          : "Config exported as legion-ctl-config.toml"
      );
    } catch (err) {
      this.setToolsStatus(`Could not export config: ${String(err)}`, true);
      store.addWarning("ConfigExportError", String(err));
      showToast("Could not export config", "error");
    }
  }

  private async handleImportConfigFile(file: File): Promise<void> {
    try {
      const content = await file.text();
      const res = await api.importConfig(content);
      this.presetDrafts = clonePresets(res.config.presets);
      this.fanCurveDraft = cloneCurve(res.state.fan_curve);
      this.syncFansToggleUi();
      store.setState({
        config: res.config,
        deviceState: res.state,
        refreshHz: res.state.target_refresh_hz,
      });
      this.renderPresetEditor();
      this.renderAdvancedLimits();
      this.renderCurveTable();
      this.renderSvgPreview(res.state.telemetry.cpu_temp_c, true);
      this.syncDirtyIndicators();
      this.setToolsStatus(`Imported configuration from ${file.name} and applied.`);
      showToast(`Imported configuration from ${file.name}`);
    } catch (err) {
      this.setToolsStatus(`Could not import config: ${String(err)}`, true);
      store.addWarning("ConfigImportError", String(err));
      showToast("Could not import config", "error");
    }
  }

  private async handleCopyDiagnostics(): Promise<void> {
    try {
      const bundle = await api.getDiagnostics();
      const formatted = JSON.stringify(bundle, null, 2);
      const copied = await copyTextToClipboard(formatted);
      if (copied) {
        this.setToolsStatus("Diagnostics snapshot copied to clipboard.");
        showToast("Diagnostics snapshot copied to clipboard");
      } else {
        triggerDownload("legion-ctl-diagnostics.json", formatted, "application/json;charset=utf-8");
        this.setToolsStatus("Clipboard unavailable; downloaded legion-ctl-diagnostics.json.");
        showToast("Downloaded legion-ctl-diagnostics.json");
      }
    } catch (err) {
      this.setToolsStatus(`Could not collect diagnostics: ${String(err)}`, true);
      store.addWarning("DiagnosticsError", String(err));
      showToast("Could not collect diagnostics", "error");
    }
  }

  private setText(selector: string, text: string): void {
    const el = this.root?.querySelector<HTMLElement>(selector);
    if (el && el.textContent !== text) {
      el.textContent = text;
    }
  }

  private updateDiagnosticsDrawer(state: StoreState): void {
    if (!this.root) return;
    const ds = state.deviceState;
    const info = ds?.device_info ?? null;
    const t = ds?.telemetry ?? null;

    const modelName =
      info?.model_name?.trim() || state.capabilities?.model_name?.trim() || "—";
    this.setText('[data-el="sys-model"]', modelName);
    this.setText(
      '[data-el="sys-product"]',
      `Product: ${info?.product_name?.trim() || "—"}`
    );
    this.setText('[data-el="sys-bios"]', info?.bios_version?.trim() || "—");
    this.setText(
      '[data-el="sys-kernel"]',
      `Kernel: ${info?.kernel_version?.trim() || "—"}`
    );

    const drivers = info?.drivers_detected ?? [];
    const driversKey = drivers.join("|");
    if (driversKey !== this.lastDriversKey) {
      this.lastDriversKey = driversKey;
      const driversEl = this.root.querySelector<HTMLElement>('[data-el="sys-drivers"]');
      if (driversEl) {
        if (drivers.length === 0) {
          driversEl.replaceChildren(el("span", { class: "badge badge--neutral" }, "None detected"));
        } else {
          driversEl.replaceChildren(
            ...drivers.map((d) => el("span", { class: "badge badge--sage mono" }, d))
          );
        }
      }
    }

    const conflicts = info?.conflicting_services ?? [];
    const conflictsKey = conflicts
      .map((c) => `${c.name}:${c.version ?? ""}:${c.reason}`)
      .join("|");
    const conflictSection = this.root.querySelector<HTMLElement>('[data-el="conflict-section"]');
    if (conflictSection) {
      conflictSection.classList.toggle("hidden", conflicts.length === 0);
    }
    if (conflictsKey !== this.lastConflictsKey) {
      this.lastConflictsKey = conflictsKey;
      const listEl = this.root.querySelector<HTMLElement>('[data-el="conflict-list"]');
      if (listEl) {
        listEl.replaceChildren(
          ...conflicts.map((c) => {
            const label = c.version ? `${c.name} ${c.version}` : c.name;
            return el(
              "div",
              { class: "conflict-card" },
              el(
                "div",
                { class: "conflict-card__head" },
                el("strong", { class: "mono" }, label),
                el("span", { class: "badge badge--warm" }, "Potential conflict")
              ),
              el("p", { class: "conflict-card__reason" }, c.reason)
            );
          })
        );
      }
    }

    // Extended Sensors strip
    this.setText(
      '[data-el="sensor-cpu-usage"]',
      t && t.cpu_usage_percent !== null && Number.isFinite(t.cpu_usage_percent)
        ? `${t.cpu_usage_percent.toFixed(1)}%`
        : "—"
    );
    this.setText(
      '[data-el="sensor-cpu-freq"]',
      t && t.cpu_freq_mhz !== null && Number.isFinite(t.cpu_freq_mhz)
        ? `${Math.round(t.cpu_freq_mhz)} MHz`
        : "—"
    );
    this.setText(
      '[data-el="sensor-ram"]',
      t &&
        t.ram_used_mb !== null &&
        t.ram_total_mb !== null &&
        Number.isFinite(t.ram_used_mb) &&
        Number.isFinite(t.ram_total_mb) &&
        t.ram_total_mb > 0
        ? `${(t.ram_used_mb / 1024).toFixed(1)} / ${(t.ram_total_mb / 1024).toFixed(1)} GB`
        : "—"
    );
    this.setText(
      '[data-el="sensor-nvme"]',
      t && t.nvme_temp_c !== null && Number.isFinite(t.nvme_temp_c)
        ? `${Math.round(t.nvme_temp_c)} °C`
        : "—"
    );
  }

  update(state: StoreState): void {
    if (!this.root) return;

    if (!this.presetDrafts && state.config) {
      this.presetDrafts = clonePresets(state.config.presets);
      this.renderPresetSelector();
      this.renderPresetEditor();
      this.renderAdvancedLimits();
    }

    if (!this.fanCurveDraft) {
      const sourceCurve = state.deviceState?.fan_curve ?? state.config?.saved_fan_curve ?? null;
      if (sourceCurve) {
        this.fanCurveDraft = cloneCurve(sourceCurve);
        this.syncFansToggleUi();
        this.selectedPointIdx = Math.min(
          this.selectedPointIdx,
          Math.max(0, this.fanCurveDraft.points.length - 1)
        );
        this.updateCoordPill();
        this.renderCurveTable();
      }
    }

    const ds = state.deviceState;
    const liveEl = this.root.querySelector<HTMLElement>('[data-el="live-limits"]');
    if (liveEl) {
      if (!ds) {
        liveEl.textContent = "Waiting for status";
        liveEl.className = "badge badge--neutral";
      } else if (ds.soft_limits) {
        const gpuPart =
          ds.soft_limits.gpu_w !== null ? `${ds.soft_limits.gpu_w}W GPU` : "Auto GPU";
        liveEl.textContent = `Active: ${ds.soft_limits.cpu_pl1_w}W / ${ds.soft_limits.cpu_pl2_w}W CPU, ${gpuPart}`;
        liveEl.className = ds.thermal_guard_step > 0 ? "badge badge--warm" : "badge badge--sage";
      } else {
        liveEl.textContent = "Active: Hardware default";
        liveEl.className = ds.thermal_guard_step > 0 ? "badge badge--warm" : "badge badge--neutral";
      }
    }

    const liveFansEl = this.root.querySelector<HTMLElement>('[data-el="curve-live-fans"]');
    if (liveFansEl) {
      const nextFansText = ds
        ? `${ds.telemetry.fan1_rpm} / ${ds.telemetry.fan2_rpm} RPM`
        : "-- / -- RPM";
      if (liveFansEl.textContent !== nextFansText) {
        liveFansEl.textContent = nextFansText;
      }
    }

    this.updateDiagnosticsDrawer(state);

    const diagSrcEl = this.root.querySelector<HTMLElement>('[data-el="diag-source-mode"]');
    const diagOverrideEl = this.root.querySelector<HTMLElement>('[data-el="diag-override"]');
    const diagGuardEl = this.root.querySelector<HTMLElement>('[data-el="diag-guard"]');
    const diagLimitsEl = this.root.querySelector<HTMLElement>('[data-el="diag-soft-limits"]');
    if (ds) {
      const srcInfo = humanPowerSource(ds.telemetry.power_source);
      const modeInfo = humanPowerMode(ds.telemetry.power_mode);
      const guardInfo = humanThermalGuard(
        ds.thermal_guard_step,
        ds.telemetry.cpu_temp_c,
        ds.telemetry.gpu_temp_c,
        state.config?.thermal_guard.step_w
      );
      if (diagSrcEl) diagSrcEl.textContent = `${srcInfo.short}, ${modeInfo.title}`;
      if (diagOverrideEl) {
        diagOverrideEl.textContent = `Manual override: ${ds.manual_override ? "Yes" : "No"}, preset: ${humanPresetName(ds.active_preset)}`;
      }
      if (diagGuardEl) {
        diagGuardEl.textContent = `${guardInfo.pill} (step ${ds.thermal_guard_step} of ${state.config?.thermal_guard.max_steps ?? 3})`;
      }
      if (diagLimitsEl) {
        diagLimitsEl.textContent = ds.soft_limits
          ? `PL1 ${ds.soft_limits.cpu_pl1_w}W, PL2 ${ds.soft_limits.cpu_pl2_w}W, GPU ${ds.soft_limits.gpu_w !== null ? `${ds.soft_limits.gpu_w}W` : "Auto"}`
          : "Power caps: Hardware default";
      }
    } else {
      if (diagSrcEl) diagSrcEl.textContent = "—";
      if (diagOverrideEl) diagOverrideEl.textContent = "Manual override: —";
      if (diagGuardEl) diagGuardEl.textContent = "—";
      if (diagLimitsEl) diagLimitsEl.textContent = "Power caps: —";
    }

    const ipcButtons = [
      '[data-action="save-preset"]',
      '[data-action="apply-limits"]',
      '[data-action="clear-limits"]',
      '[data-action="reload-config"]',
      '[data-action="read-curve"]',
      '[data-action="apply-curve"]',
      '[data-action="export-config"]',
      '[data-action="import-config"]',
      '[data-action="copy-diagnostics"]',
    ];
    for (const sel of ipcButtons) {
      const btn = this.root.querySelector<HTMLButtonElement>(sel);
      if (btn) btn.disabled = !state.connected;
    }

    const fullSpeedBtn = this.root.querySelector<HTMLButtonElement>(
      '[data-action="toggle-fan-full-speed"]'
    );
    if (fullSpeedBtn) {
      const supported = Boolean(state.capabilities?.fan_full_speed);
      fullSpeedBtn.classList.toggle("hidden", !supported);
      const fullOn = ds?.toggles.fan_full_speed ?? false;
      fullSpeedBtn.textContent = `Fan Full Speed: ${fullOn ? "On" : "Off"}`;
      fullSpeedBtn.classList.toggle("btn-active", fullOn);
      fullSpeedBtn.setAttribute("aria-pressed", String(fullOn));
      fullSpeedBtn.disabled = !state.connected || !supported;
    }

    const miniBtn = this.root.querySelector<HTMLButtonElement>(
      '[data-action="toggle-mini-curve"]'
    );
    if (miniBtn) {
      const miniOn = ds?.toggles.mini_fan_curve ?? false;
      miniBtn.textContent = `Mini Fan Curve: ${miniOn ? "On" : "Off"}`;
      miniBtn.classList.toggle("btn-active", miniOn);
      miniBtn.setAttribute("aria-pressed", String(miniOn));
      miniBtn.disabled = !state.connected;
    }

    this.syncDirtyIndicators(state);
    this.syncCurvePointButtons();
    this.renderSvgPreview(ds?.telemetry.cpu_temp_c ?? null);
  }

  private syncDirtyIndicators(state: StoreState = store.getState()): void {
    if (!this.root) return;
    const dirtyBadge = this.root.querySelector<HTMLElement>('[data-el="preset-dirty"]');
    if (dirtyBadge) {
      const savedPresets = state.config?.presets ?? null;
      const isDirty =
        this.presetDrafts !== null &&
        savedPresets !== null &&
        canonicalJson(this.presetDrafts) !== canonicalJson(savedPresets);
      dirtyBadge.classList.toggle("hidden", !isDirty);
      if (isDirty) {
        dirtyBadge.className = "badge badge--warm";
        dirtyBadge.textContent = "Unsaved edits";
      }
    }

    const curveMetaEl = this.root.querySelector<HTMLElement>('[data-el="curve-points-meta"]');
    if (curveMetaEl) {
      const len = this.fanCurveDraft?.points.length ?? 0;
      const refCurve = state.deviceState?.fan_curve ?? state.config?.saved_fan_curve ?? null;
      const curveDirty =
        this.fanCurveDraft !== null &&
        refCurve !== null &&
        canonicalJson(this.fanCurveDraft) !== canonicalJson(refCurve);
      const nextMeta =
        len === 0
          ? "--"
          : `${len} point${len === 1 ? "" : "s"}, ${curveDirty ? "Modified" : "Synced"}`;
      if (curveMetaEl.textContent !== nextMeta) {
        curveMetaEl.textContent = nextMeta;
      }
    }
  }

  private syncCurvePointButtons(): void {
    if (!this.root) return;
    const len = this.fanCurveDraft?.points.length ?? 0;
    const addBtn = this.root.querySelector<HTMLButtonElement>('[data-action="add-point"]');
    const remBtn = this.root.querySelector<HTMLButtonElement>('[data-action="remove-point"]');
    if (addBtn) addBtn.disabled = len === 0 || len >= 10;
    if (remBtn) remBtn.disabled = len <= 1;
  }

  private renderPresetSelector(): void {
    if (!this.root) return;
    this.root.querySelectorAll<HTMLButtonElement>("[data-edit-preset]").forEach((btn) => {
      const active = btn.dataset.editPreset === this.selectedPresetId;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });
  }

  private currentPreset(): Preset | null {
    if (!this.presetDrafts) return null;
    return this.presetDrafts.find((p) => p.id === this.selectedPresetId) ?? null;
  }

  private renderPresetEditor(): void {
    if (!this.root) return;
    const editor = this.root.querySelector<HTMLElement>('[data-el="preset-editor"]');
    if (!editor) return;

    const preset = this.currentPreset();
    if (!preset) {
      editor.replaceChildren(noteCallout("Waiting for power settings..."));
      this.updateBudgetIndicator(null);
      return;
    }

    editor.replaceChildren(buildPresetEditorDom(preset));

    const modeSel = editor.querySelector<HTMLSelectElement>('[data-field="power_mode"]');
    modeSel?.addEventListener("change", () => {
      preset.power_mode = modeSel.value as PowerMode;
      this.syncDirtyIndicators();
    });

    const hzSel = editor.querySelector<HTMLSelectElement>('[data-field="refresh_hz"]');
    hzSel?.addEventListener("change", () => {
      preset.refresh_hz = Number(hzSel.value) || 165;
      this.syncDirtyIndicators();
    });

    const hasLimitsChk = editor.querySelector<HTMLInputElement>('[data-field="has_limits"]');
    hasLimitsChk?.addEventListener("change", () => {
      if (hasLimitsChk.checked) {
        preset.soft_limits = { cpu_pl1_w: 40, cpu_pl2_w: 55, gpu_w: 80 };
      } else {
        preset.soft_limits = null;
      }
      this.renderPresetEditor();
      this.renderAdvancedLimits();
      this.syncDirtyIndicators();
    });

    const pl1Range = editor.querySelector<HTMLInputElement>('[data-field="pl1-range"]');
    const pl2Range = editor.querySelector<HTMLInputElement>('[data-field="pl2-range"]');
    const gpuChk = editor.querySelector<HTMLInputElement>('[data-field="gpu-enabled"]');
    const gpuRange = editor.querySelector<HTMLInputElement>('[data-field="gpu-range"]');

    pl1Range?.addEventListener("input", () => this.applyPl1Value(Number(pl1Range.value)));
    pl2Range?.addEventListener("input", () => this.applyPl2Value(Number(pl2Range.value)));
    gpuChk?.addEventListener("change", () => {
      if (!preset.soft_limits) return;
      preset.soft_limits.gpu_w = gpuChk.checked ? 80 : null;
      this.renderPresetEditor();
      this.renderAdvancedLimits();
      this.syncDirtyIndicators();
    });
    gpuRange?.addEventListener("input", () => this.applyGpuValue(Number(gpuRange.value)));

    this.updateBudgetIndicator(preset.soft_limits);
  }

  private renderAdvancedLimits(): void {
    if (!this.root) return;
    const wrap = this.root.querySelector<HTMLElement>('[data-el="advanced-limits-wrap"]');
    if (!wrap) return;

    const preset = this.currentPreset();
    if (!preset) {
      wrap.replaceChildren(noteCallout("Waiting for preset data..."));
      return;
    }

    wrap.replaceChildren(...buildAdvancedLimitsDom(preset));

    const pl1Num = wrap.querySelector<HTMLInputElement>('[data-field="pl1-num"]');
    const pl2Num = wrap.querySelector<HTMLInputElement>('[data-field="pl2-num"]');
    const gpuNum = wrap.querySelector<HTMLInputElement>('[data-field="gpu-num"]');

    pl1Num?.addEventListener("change", () => this.applyPl1Value(Number(pl1Num.value)));
    pl2Num?.addEventListener("change", () => this.applyPl2Value(Number(pl2Num.value)));
    gpuNum?.addEventListener("change", () => this.applyGpuValue(Number(gpuNum.value)));
  }

  private applyPl1Value(raw: number): void {
    const preset = this.currentPreset();
    if (!preset?.soft_limits || !this.root) return;
    const val = clampInt(raw, 5, 115);
    preset.soft_limits.cpu_pl1_w = val;

    const pl1Range = this.root.querySelector<HTMLInputElement>('[data-field="pl1-range"]');
    const pl1Num = this.root.querySelector<HTMLInputElement>('[data-field="pl1-num"]');
    const pl1Readout = this.root.querySelector<HTMLElement>('[data-el="pl1-readout"]');
    if (pl1Range) pl1Range.value = String(val);
    if (pl1Num) pl1Num.value = String(val);
    if (pl1Readout) pl1Readout.textContent = `${val} W`;

    const pl2Range = this.root.querySelector<HTMLInputElement>('[data-field="pl2-range"]');
    const pl2Num = this.root.querySelector<HTMLInputElement>('[data-field="pl2-num"]');
    const pl2MinLabel = this.root.querySelector<HTMLElement>('[data-el="pl2-min-label"]');
    if (pl2Range) pl2Range.min = String(val);
    if (pl2Num) pl2Num.min = String(val);
    if (pl2MinLabel) pl2MinLabel.textContent = `${val} W`;

    if (preset.soft_limits.cpu_pl2_w < val) {
      preset.soft_limits.cpu_pl2_w = val;
      const pl2Readout = this.root.querySelector<HTMLElement>('[data-el="pl2-readout"]');
      if (pl2Range) pl2Range.value = String(val);
      if (pl2Num) pl2Num.value = String(val);
      if (pl2Readout) pl2Readout.textContent = `${val} W`;
    }

    const pl2Err = this.root.querySelector<HTMLElement>('[data-el="pl2-err"]');
    if (pl2Err && preset.soft_limits.cpu_pl2_w >= val) {
      pl2Err.textContent = "";
      pl2Err.classList.add("hidden");
    }

    this.updateBudgetIndicator(preset.soft_limits);
    this.syncDirtyIndicators();
  }

  private applyPl2Value(raw: number): void {
    const preset = this.currentPreset();
    if (!preset?.soft_limits || !this.root) return;
    const val = clampInt(raw, 5, 115);
    preset.soft_limits.cpu_pl2_w = val;

    const pl2Range = this.root.querySelector<HTMLInputElement>('[data-field="pl2-range"]');
    const pl2Num = this.root.querySelector<HTMLInputElement>('[data-field="pl2-num"]');
    const pl2Readout = this.root.querySelector<HTMLElement>('[data-el="pl2-readout"]');
    const pl2Err = this.root.querySelector<HTMLElement>('[data-el="pl2-err"]');
    if (pl2Range) pl2Range.value = String(val);
    if (pl2Num) pl2Num.value = String(val);
    if (pl2Readout) pl2Readout.textContent = `${val} W`;

    if (pl2Err) {
      const invalid = val < preset.soft_limits.cpu_pl1_w;
      pl2Err.textContent = invalid ? "Boost (PL2) must be at least equal to Sustained (PL1)." : "";
      pl2Err.classList.toggle("hidden", !invalid);
    }

    this.updateBudgetIndicator(preset.soft_limits);
    this.syncDirtyIndicators();
  }

  private applyGpuValue(raw: number): void {
    const preset = this.currentPreset();
    if (!preset?.soft_limits || !this.root) return;
    const val = clampInt(raw, 40, 140);
    preset.soft_limits.gpu_w = val;

    const gpuRange = this.root.querySelector<HTMLInputElement>('[data-field="gpu-range"]');
    const gpuNum = this.root.querySelector<HTMLInputElement>('[data-field="gpu-num"]');
    const gpuReadout = this.root.querySelector<HTMLElement>('[data-el="gpu-readout"]');
    if (gpuRange) gpuRange.value = String(val);
    if (gpuNum) gpuNum.value = String(val);
    if (gpuReadout) gpuReadout.textContent = `${val} W`;

    this.updateBudgetIndicator(preset.soft_limits);
    this.syncDirtyIndicators();
  }

  private updateBudgetIndicator(limits: SoftLimits | null): void {
    const box = this.root?.querySelector<HTMLElement>('[data-el="budget-box"]');
    const fill = this.root?.querySelector<HTMLElement>('[data-el="budget-fill"]');
    if (!box) return;

    const adapterW = chargerWattageForPreset(this.selectedPresetId);
    if (adapterW === null) {
      box.className = "budget-box";
      box.textContent = limits
        ? `Battery preset — no wall charger limit (CPU PL1 ${limits.cpu_pl1_w} W / PL2 ${limits.cpu_pl2_w} W).`
        : "Battery preset — no wall charger limit (hardware defaults).";
      if (fill) {
        fill.className = "budget-fill";
        fill.style.width = "0%";
      }
      return;
    }

    if (!limits) {
      box.className = "budget-box";
      box.textContent = `Hardware default power limits for your ${adapterW}W charger preset.`;
      if (fill) {
        fill.className = "budget-fill";
        fill.style.width = "0%";
      }
      return;
    }

    const cap = Math.floor(adapterW * BUDGET_FACTOR);
    const gpu = limits.gpu_w ?? 0;
    const total = limits.cpu_pl2_w + gpu + SYSTEM_OVERHEAD_W;
    const exceeds = total > cap;
    const pct = Math.max(0, Math.min(100, Math.round((total / cap) * 100)));
    box.className = exceeds ? "budget-box budget-warn" : "budget-box budget-ok";
    box.textContent = exceeds
      ? `Over your ${adapterW}W charger budget (${total}W estimated exceeds ${cap}W safe cap).`
      : `Within your ${adapterW}W charger budget (${total}W estimated of ${cap}W safe cap).`;
    if (fill) {
      fill.className = exceeds ? "budget-fill budget-fill--warn" : "budget-fill budget-fill--ok";
      fill.style.width = `${pct}%`;
    }
  }

  private async savePresets(): Promise<void> {
    const baseCfg = store.getState().config;
    if (!baseCfg || !this.presetDrafts) return;
    const nextConfig: AppConfig = {
      ...baseCfg,
      presets: clonePresets(this.presetDrafts),
    };
    try {
      const saved = await api.updateConfig(nextConfig);
      this.presetDrafts = clonePresets(saved.presets);
      store.setState({ config: saved });
      this.renderPresetEditor();
      this.renderAdvancedLimits();
      this.syncDirtyIndicators();
      showToast("Preset settings saved");
    } catch (err) {
      store.addWarning("ConfigSaveError", String(err));
      showToast("Could not save preset settings", "error");
    }
  }

  private async applyCurrentSoftLimits(): Promise<void> {
    const preset = this.currentPreset();
    if (!preset) return;
    try {
      const outcome = preset.soft_limits
        ? await api.setSoftLimits(preset.soft_limits)
        : await api.clearSoftLimits();
      applyCommandOutcome(outcome);
      showToast(`Applied power limits for ${humanPresetName(preset.id)}`);
    } catch (err) {
      store.addWarning("SoftLimitsError", String(err));
      showToast("Could not apply power limits", "error");
    }
  }

  private async clearSoftLimits(): Promise<void> {
    try {
      const outcome = await api.clearSoftLimits();
      applyCommandOutcome(outcome);
      showToast("Cleared custom power limits (hardware defaults)");
    } catch (err) {
      store.addWarning("ClearLimitsError", String(err));
      showToast("Could not clear power limits", "error");
    }
  }

  private async reloadFromDaemon(): Promise<void> {
    try {
      const cfg = await api.getConfig();
      this.presetDrafts = clonePresets(cfg.presets);
      store.setState({ config: cfg });
      this.renderPresetEditor();
      this.renderAdvancedLimits();
      this.syncDirtyIndicators();
      showToast("Reloaded presets from daemon");
    } catch (err) {
      store.addWarning("ReloadError", String(err));
      showToast("Could not reload presets", "error");
    }
  }

  private async toggleFanFullSpeed(): Promise<void> {
    const current = store.getState().deviceState?.toggles.fan_full_speed ?? false;
    try {
      const outcome = await api.setToggle("FanFullSpeed", !current);
      applyCommandOutcome(outcome);
    } catch (err) {
      store.addWarning("ToggleError", String(err));
    }
  }

  private async toggleMiniFanCurve(): Promise<void> {
    const current = store.getState().deviceState?.toggles.mini_fan_curve ?? false;
    try {
      const outcome = await api.setToggle("MiniFanCurve", !current);
      applyCommandOutcome(outcome);
      const cfg = store.getState().config;
      if (cfg) {
        store.setState({
          config: { ...cfg, mini_fan_curve: outcome.state.toggles.mini_fan_curve },
        });
      }
    } catch (err) {
      store.addWarning("ToggleError", String(err));
    }
  }

  private enforceFinalSentinel(): void {
    if (!this.fanCurveDraft || this.fanCurveDraft.points.length === 0) return;
    const last = this.fanCurveDraft.points[this.fanCurveDraft.points.length - 1];
    last.cpu_max_c = SENTINEL_TEMP_C;
    last.gpu_max_c = SENTINEL_TEMP_C;
    last.ic_max_c = SENTINEL_TEMP_C;
    last.cpu_min_c = Math.min(last.cpu_min_c, SENTINEL_TEMP_C);
    last.gpu_min_c = Math.min(last.gpu_min_c, SENTINEL_TEMP_C);
    last.ic_min_c = Math.min(last.ic_min_c, SENTINEL_TEMP_C);
  }

  private syncFansToggleUi(): void {
    const syncChk = this.root?.querySelector<HTMLInputElement>('[data-el="sync-fans-toggle"]');
    if (syncChk && syncChk.checked !== this.syncFans) {
      syncChk.checked = this.syncFans;
    }
  }

  private updateCoordPill(): void {
    const pill = this.root?.querySelector<HTMLElement>('[data-el="curve-coord-pill"]');
    if (!pill) return;
    const pts = this.fanCurveDraft?.points ?? [];
    if (pts.length === 0) {
      pill.textContent = "Waiting for fan curve data";
      return;
    }
    const idx = Math.max(0, Math.min(pts.length - 1, this.selectedPointIdx));
    const pt = pts[idx];
    const rpm = this.selectedFan === 2 && !this.syncFans ? pt.fan2_rpm : pt.fan1_rpm;
    const fanLabel = this.syncFans ? "Fans 1 & 2" : `Fan ${this.selectedFan}`;
    pill.textContent = `${fanLabel}: ${pt.cpu_max_c}°C, ${rpm} RPM`;
  }

  private addCurvePoint(): void {
    if (!this.fanCurveDraft || this.fanCurveDraft.points.length >= 10) return;
    const pts = this.fanCurveDraft.points;
    const last = pts[pts.length - 1];

    if (pts.length >= 2) {
      const prev = pts[pts.length - 2];
      const inserted: FanCurvePoint = {
        ...prev,
        cpu_max_c: Math.min(SENTINEL_TEMP_C, prev.cpu_max_c),
        gpu_max_c: Math.min(SENTINEL_TEMP_C, prev.gpu_max_c),
        ic_max_c: Math.min(SENTINEL_TEMP_C, prev.ic_max_c),
      };
      if (this.syncFans) {
        inserted.fan2_rpm = inserted.fan1_rpm;
      }
      pts.splice(pts.length - 1, 0, inserted);
      this.selectedPointIdx = pts.length - 2;
    } else {
      const cloned: FanCurvePoint = { ...last };
      if (this.syncFans) {
        cloned.fan2_rpm = cloned.fan1_rpm;
      }
      pts.push(cloned);
      this.selectedPointIdx = pts.length - 1;
    }

    this.enforceFinalSentinel();
    this.syncCurvePointButtons();
    this.syncDirtyIndicators();
    this.updateCoordPill();
    this.renderCurveTable();
    this.renderSvgPreview(store.getState().deviceState?.telemetry.cpu_temp_c ?? null, true);
  }

  private removeLastCurvePoint(): void {
    if (!this.fanCurveDraft || this.fanCurveDraft.points.length <= 1) return;
    this.fanCurveDraft.points.pop();
    this.enforceFinalSentinel();
    this.selectedPointIdx = Math.min(this.selectedPointIdx, this.fanCurveDraft.points.length - 1);
    this.syncCurvePointButtons();
    this.syncDirtyIndicators();
    this.updateCoordPill();
    this.renderCurveTable();
    this.renderSvgPreview(store.getState().deviceState?.telemetry.cpu_temp_c ?? null, true);
  }

  private loadDefaultCurve(): void {
    this.fanCurveDraft = cloneCurve(RECOMMENDED_DEFAULT_CURVE);
    this.syncFansToggleUi();
    this.selectedPointIdx = Math.min(
      this.selectedPointIdx,
      this.fanCurveDraft.points.length - 1
    );
    this.syncCurvePointButtons();
    this.syncDirtyIndicators();
    this.updateCoordPill();
    this.renderCurveTable();
    this.renderSvgPreview(store.getState().deviceState?.telemetry.cpu_temp_c ?? null, true);
    showToast("Loaded recommended 8-point default curve — click Apply Fan Curve to save");
  }

  private async readCurveFromDevice(): Promise<void> {
    try {
      const ds = await api.getState();
      this.fanCurveDraft = cloneCurve(ds.fan_curve);
      this.syncFansToggleUi();
      this.selectedPointIdx = Math.min(
        this.selectedPointIdx,
        Math.max(0, this.fanCurveDraft.points.length - 1)
      );
      store.setState({ deviceState: ds });
      this.syncCurvePointButtons();
      this.syncDirtyIndicators();
      this.updateCoordPill();
      this.renderCurveTable();
      this.renderSvgPreview(ds.telemetry.cpu_temp_c, true);
      showToast("Read live fan curve from device");
    } catch (err) {
      store.addWarning("FanCurveReadError", String(err));
      showToast("Could not read fan curve from device", "error");
    }
  }

  private async applyFanCurve(): Promise<void> {
    if (!this.fanCurveDraft) return;
    const validationErr = validateFanCurveDraft(this.fanCurveDraft);
    if (validationErr) {
      store.clearWarningsByCode("InvalidFanCurve");
      store.addWarning("InvalidFanCurve", validationErr);
      showToast("Fan curve validation failed", "warn");
      return;
    }

    try {
      const outcome = await api.setFanCurve(this.fanCurveDraft);
      store.clearWarningsByCode("InvalidFanCurve");
      this.fanCurveDraft = cloneCurve(outcome.state.fan_curve);
      this.syncFansToggleUi();
      this.selectedPointIdx = Math.min(
        this.selectedPointIdx,
        Math.max(0, this.fanCurveDraft.points.length - 1)
      );
      applyCommandOutcome(outcome);
      const cfg = store.getState().config;
      if (cfg) {
        store.setState({
          config: { ...cfg, saved_fan_curve: cloneCurve(outcome.state.fan_curve) },
        });
      }
      this.syncCurvePointButtons();
      this.syncDirtyIndicators();
      this.updateCoordPill();
      this.renderCurveTable();
      this.renderSvgPreview(outcome.state.telemetry.cpu_temp_c, true);
      showToast("Fan curve applied and saved");
    } catch (err) {
      store.clearWarningsByCode("InvalidFanCurve");
      store.addWarning("InvalidFanCurve", String(err));
      showToast("Could not apply fan curve", "error");
    }
  }

  private applyMonotonicDrag(idx: number, fan: 1 | 2, rawTemp: number, rawRpm: number): void {
    if (!this.fanCurveDraft) return;
    const pts = this.fanCurveDraft.points;
    if (idx < 0 || idx >= pts.length) return;

    const pt = pts[idx];
    const minTemp = Math.max(
      MIN_DRAG_TEMP_C,
      idx === 0 ? MIN_DRAG_TEMP_C : Math.max(pts[idx - 1].cpu_max_c, pts[idx - 1].gpu_max_c)
    );
    let maxTemp =
      idx === pts.length - 1
        ? SENTINEL_TEMP_C
        : Math.min(SENTINEL_TEMP_C, pts[idx + 1].cpu_max_c, pts[idx + 1].gpu_max_c);
    if (maxTemp < minTemp) maxTemp = minTemp;

    const newTemp =
      idx === pts.length - 1 ? SENTINEL_TEMP_C : clampInt(rawTemp, minTemp, maxTemp);

    pt.cpu_max_c = newTemp;
    pt.gpu_max_c = newTemp;
    if (idx === pts.length - 1) {
      pt.ic_max_c = SENTINEL_TEMP_C;
    }

    pt.cpu_min_c = Math.max(
      idx === 0 ? 0 : pts[idx - 1].cpu_min_c,
      Math.min(pt.cpu_min_c, newTemp)
    );
    pt.gpu_min_c = Math.max(
      idx === 0 ? 0 : pts[idx - 1].gpu_min_c,
      Math.min(pt.gpu_min_c, newTemp)
    );
    if (idx + 1 < pts.length) {
      pts[idx + 1].cpu_min_c = clampInt(
        pts[idx + 1].cpu_min_c,
        pt.cpu_min_c,
        pts[idx + 1].cpu_max_c
      );
      pts[idx + 1].gpu_min_c = clampInt(
        pts[idx + 1].gpu_min_c,
        pt.gpu_min_c,
        pts[idx + 1].gpu_max_c
      );
    }

    const useFan1 = fan === 1 || this.syncFans;
    const prevRpm = idx === 0 ? 0 : useFan1 ? pts[idx - 1].fan1_rpm : pts[idx - 1].fan2_rpm;
    const nextRpm =
      idx === pts.length - 1
        ? MAX_DRAG_RPM
        : useFan1
          ? pts[idx + 1].fan1_rpm
          : pts[idx + 1].fan2_rpm;

    const minRpm = idx === 0 ? 0 : Math.min(MAX_DRAG_RPM, prevRpm);
    let maxRpm = idx === pts.length - 1 ? MAX_DRAG_RPM : Math.min(MAX_DRAG_RPM, nextRpm);
    if (maxRpm < minRpm) maxRpm = minRpm;

    const snappedRpm = Math.round(rawRpm / 50) * 50;
    const newRpm = clampInt(snappedRpm, minRpm, maxRpm);

    if (useFan1) {
      pt.fan1_rpm = newRpm;
      if (this.syncFans) {
        pt.fan2_rpm = newRpm;
      }
    } else {
      pt.fan2_rpm = newRpm;
    }
  }

  private updateSvgGeometryInPlace(): void {
    if (!this.root || !this.fanCurveDraft) return;
    const svg = this.root.querySelector<SVGSVGElement>('[data-el="svg-wrap"] svg');
    if (!svg) return;

    const pts = this.fanCurveDraft.points;
    if (pts.length === 0) return;

    const plotW = SVG_W - SVG_PAD_L - SVG_PAD_R;
    const plotH = SVG_H - SVG_PAD_T - SVG_PAD_B;
    const maxRpm = this.currentChartMaxRpm;

    const xForTemp = (temp: number) =>
      SVG_PAD_L + (Math.min(SENTINEL_TEMP_C, Math.max(0, temp)) / SENTINEL_TEMP_C) * plotW;
    const yForRpm = (rpm: number) =>
      SVG_PAD_T + plotH - (Math.min(maxRpm, Math.max(0, rpm)) / maxRpm) * plotH;

    const fan1Coords = pts.map((p) => ({
      x: xForTemp(p.cpu_max_c),
      y: yForRpm(p.fan1_rpm),
    }));
    const fan2Coords = pts.map((p) => ({
      x: xForTemp(p.cpu_max_c),
      y: yForRpm(p.fan2_rpm),
    }));

    const fan1Path = buildSmoothBezierPath(fan1Coords, SVG_PAD_T, SVG_PAD_T + plotH);
    const fan2Path = buildSmoothBezierPath(fan2Coords, SVG_PAD_T, SVG_PAD_T + plotH);
    const areaPath =
      fan1Coords.length > 1
        ? `${fan1Path} L ${fan1Coords[fan1Coords.length - 1].x.toFixed(1)} ${(SVG_PAD_T + plotH).toFixed(1)} L ${fan1Coords[0].x.toFixed(1)} ${(SVG_PAD_T + plotH).toFixed(1)} Z`
        : "";

    const areaEl = svg.querySelector<SVGPathElement>('[data-el="svg-area"]');
    const fan1Line = svg.querySelector<SVGPathElement>('[data-el="svg-fan1-line"]');
    const fan2Line = svg.querySelector<SVGPathElement>('[data-el="svg-fan2-line"]');
    if (areaEl) areaEl.setAttribute("d", areaPath);
    if (fan1Line) fan1Line.setAttribute("d", fan1Path);
    if (fan2Line) fan2Line.setAttribute("d", fan2Path);

    svg.querySelectorAll<SVGGElement>('[data-node-fan="1"]').forEach((g) => {
      const idx = Number(g.dataset.nodeIdx);
      const coord = fan1Coords[idx];
      if (!coord) return;
      const active = idx === this.selectedPointIdx;
      const cx = coord.x.toFixed(1);
      const cy = coord.y.toFixed(1);
      g.querySelectorAll<SVGCircleElement>("circle").forEach((c) => {
        c.setAttribute("cx", cx);
        c.setAttribute("cy", cy);
        if (c.dataset.role === "ring") {
          c.setAttribute("visibility", active ? "visible" : "hidden");
        } else if (c.dataset.role === "dot") {
          c.setAttribute("r", active ? "6.5" : "4.8");
        }
      });
    });

    svg.querySelectorAll<SVGGElement>('[data-node-fan="2"]').forEach((g) => {
      const idx = Number(g.dataset.nodeIdx);
      const coord = fan2Coords[idx];
      if (!coord) return;
      const active = idx === this.selectedPointIdx;
      const cx = coord.x.toFixed(1);
      const cy = coord.y.toFixed(1);
      g.querySelectorAll<SVGCircleElement>("circle").forEach((c) => {
        c.setAttribute("cx", cx);
        c.setAttribute("cy", cy);
        if (c.dataset.role === "dot") {
          c.setAttribute("r", active ? "6" : "4.2");
          c.setAttribute("stroke-width", active ? "2" : "1.4");
        }
      });
    });
  }

  private renderCurveTable(): void {
    if (!this.root) return;
    const wrap = this.root.querySelector<HTMLElement>('[data-el="curve-table-wrap"]');
    if (!wrap) return;
    if (!this.fanCurveDraft) {
      wrap.replaceChildren(noteCallout("Waiting for fan curve data..."));
      return;
    }

    wrap.replaceChildren(buildCurveTableDom(this.fanCurveDraft.points));

    wrap.querySelectorAll<HTMLInputElement>("input[data-pt]").forEach((inp) => {
      inp.addEventListener("change", () => {
        if (!this.fanCurveDraft) return;
        const idx = Number(inp.dataset.pt);
        const col = inp.dataset.col as keyof FanCurvePoint;
        const raw = Number(inp.value);
        if (!Number.isFinite(raw)) return;

        let clamped = Math.max(0, Math.round(raw));
        if (col === "fan1_rpm" || col === "fan2_rpm") {
          clamped = clampInt(raw, 0, MAX_FAN_RPM);
        } else if (col === "accel" || col === "decel") {
          clamped = clampInt(raw, 2, 5);
        } else {
          clamped = clampInt(raw, 0, SENTINEL_TEMP_C);
        }

        const point = this.fanCurveDraft.points[idx];
        point[col] = clamped;
        if (col === "fan1_rpm" && this.syncFans) {
          point.fan2_rpm = clamped;
          const f2Inp = wrap.querySelector<HTMLInputElement>(
            `input[data-pt="${idx}"][data-col="fan2_rpm"]`
          );
          if (f2Inp) f2Inp.value = String(clamped);
        }
        if (col === "fan2_rpm" && clamped !== point.fan1_rpm) {
          this.syncFans = false;
          this.syncFansToggleUi();
        }
        if (col === "cpu_max_c" && point.cpu_min_c > point.cpu_max_c) {
          point.cpu_min_c = point.cpu_max_c;
        }
        if (col === "gpu_max_c" && point.gpu_min_c > point.gpu_max_c) {
          point.gpu_min_c = point.gpu_max_c;
        }
        if (col === "ic_max_c" && point.ic_min_c > point.ic_max_c) {
          point.ic_min_c = point.ic_max_c;
        }
        this.enforceFinalSentinel();
        inp.value = String(this.fanCurveDraft.points[idx][col]);

        this.syncDirtyIndicators();
        this.updateCoordPill();
        this.renderSvgPreview(store.getState().deviceState?.telemetry.cpu_temp_c ?? null, true);
      });
    });
  }

  private renderSvgPreview(currentCpuTemp: number | null, force = false): void {
    const wrap = this.root?.querySelector<HTMLElement>('[data-el="svg-wrap"]');
    if (!wrap) return;
    if (this.activeDrag && !force) return;

    const pts = this.fanCurveDraft?.points ?? [];
    const curveKey = `${this.selectedPointIdx}:${this.syncFans}:${pts
      .map((p) => `${p.cpu_max_c}:${p.fan1_rpm}:${p.fan2_rpm}`)
      .join("|")}`;
    const tempKey = currentCpuTemp !== null ? currentCpuTemp.toFixed(1) : "none";

    if (!force && curveKey === this.lastCurveSvgKey) {
      if (tempKey !== this.lastCpuTempKey) {
        this.lastCpuTempKey = tempKey;
        this.updateCpuMarkerOnly(currentCpuTemp, pts);
      }
      return;
    }

    this.lastCurveSvgKey = curveKey;
    this.lastCpuTempKey = tempKey;

    const w = SVG_W;
    const h = SVG_H;
    const padL = SVG_PAD_L;
    const padR = SVG_PAD_R;
    const padT = SVG_PAD_T;
    const padB = SVG_PAD_B;
    const plotW = w - padL - padR;
    const plotH = h - padT - padB;

    if (pts.length === 0) {
      wrap.replaceChildren(
        svgEl("svg", {
          class: "curve-svg",
          viewBox: `0 0 ${w} ${h}`,
          role: "img",
          "aria-label": "Fan Curve Chart",
        })
      );
      return;
    }

    const maxRpm = Math.max(MAX_DRAG_RPM, ...pts.map((p) => Math.max(p.fan1_rpm, p.fan2_rpm)));
    this.currentChartMaxRpm = maxRpm;

    const xForTemp = (temp: number) =>
      padL + (Math.min(SENTINEL_TEMP_C, Math.max(0, temp)) / SENTINEL_TEMP_C) * plotW;
    const yForRpm = (rpm: number) =>
      padT + plotH - (Math.min(maxRpm, Math.max(0, rpm)) / maxRpm) * plotH;

    const fan1Coords = pts.map((p) => ({
      x: xForTemp(p.cpu_max_c),
      y: yForRpm(p.fan1_rpm),
    }));
    const fan2Coords = pts.map((p) => ({
      x: xForTemp(p.cpu_max_c),
      y: yForRpm(p.fan2_rpm),
    }));

    const fan1Path = buildSmoothBezierPath(fan1Coords, padT, padT + plotH);
    const fan2Path = buildSmoothBezierPath(fan2Coords, padT, padT + plotH);
    const areaPath =
      fan1Coords.length > 1
        ? `${fan1Path} L ${fan1Coords[fan1Coords.length - 1].x.toFixed(1)} ${(padT + plotH).toFixed(1)} L ${fan1Coords[0].x.toFixed(1)} ${(padT + plotH).toFixed(1)} Z`
        : "";

    const gridNodes = [0, 0.25, 0.5, 0.75, 1].flatMap((frac) => {
      const y = padT + plotH * (1 - frac);
      const rpmLabel = Math.round(maxRpm * frac);
      return [
        svgEl("line", {
          x1: padL,
          y1: y.toFixed(1),
          x2: w - padR,
          y2: y.toFixed(1),
          stroke: "rgba(255,255,255,0.28)",
          "stroke-width": 1,
          "stroke-dasharray": "3,3",
        }),
        svgEl(
          "text",
          {
            x: padL - 8,
            y: (y + 4).toFixed(1),
            fill: "#222527",
            "font-size": 11,
            "font-weight": 500,
            "text-anchor": "end",
          },
          String(rpmLabel)
        ),
      ];
    });

    const tempTickNodes = [0, 30, 60, 90, 110, 127].flatMap((t) => {
      const x = xForTemp(t);
      return [
        svgEl("line", {
          x1: x.toFixed(1),
          y1: padT,
          x2: x.toFixed(1),
          y2: padT + plotH,
          stroke: "rgba(255,255,255,0.22)",
          "stroke-width": 1,
          "stroke-dasharray": "3,3",
        }),
        svgEl(
          "text",
          {
            x: x.toFixed(1),
            y: h - 8,
            fill: "#222527",
            "font-size": 11,
            "font-weight": 500,
            "text-anchor": "middle",
          },
          `${t}°C`
        ),
      ];
    });

    const fan2Nodes = fan2Coords.map((c, idx) => {
      const active = idx === this.selectedPointIdx;
      const r = active ? 6 : 4.2;
      return svgEl(
        "g",
        {
          class: "curve-node",
          role: "button",
          tabindex: 0,
          "data-node-fan": 2,
          "data-node-idx": idx,
          "aria-label": `Fan 2 node ${idx + 1}, ${pts[idx].fan2_rpm} RPM at ${pts[idx].cpu_max_c}°C`,
          style: "cursor:grab;",
        },
        svgEl("circle", {
          "data-role": "hit",
          cx: c.x.toFixed(1),
          cy: c.y.toFixed(1),
          r: 10,
          fill: "transparent",
        }),
        svgEl("circle", {
          "data-role": "dot",
          cx: c.x.toFixed(1),
          cy: c.y.toFixed(1),
          r,
          fill: "#DDE3D6",
          stroke: "#222527",
          "stroke-width": active ? 2 : 1.4,
        })
      );
    });

    const fan1Nodes = fan1Coords.map((c, idx) => {
      const active = idx === this.selectedPointIdx;
      const r = active ? 6.5 : 4.8;
      return svgEl(
        "g",
        {
          class: "curve-node",
          role: "button",
          tabindex: 0,
          "data-node-fan": 1,
          "data-node-idx": idx,
          "aria-label": `Fan 1 node ${idx + 1}, ${pts[idx].fan1_rpm} RPM at ${pts[idx].cpu_max_c}°C`,
          style: "cursor:grab;",
        },
        svgEl("circle", {
          "data-role": "hit",
          cx: c.x.toFixed(1),
          cy: c.y.toFixed(1),
          r: 11,
          fill: "transparent",
        }),
        svgEl("circle", {
          "data-role": "ring",
          cx: c.x.toFixed(1),
          cy: c.y.toFixed(1),
          r: 9.5,
          fill: "none",
          stroke: "#222527",
          "stroke-width": 1.6,
          visibility: active ? "visible" : "hidden",
        }),
        svgEl("circle", {
          "data-role": "dot",
          cx: c.x.toFixed(1),
          cy: c.y.toFixed(1),
          r,
          fill: "#FFFFFF",
          stroke: "#222527",
          "stroke-width": 1.8,
        })
      );
    });

    const cpuMarkerNodes = this.buildCpuMarkerNodes(
      currentCpuTemp,
      padL,
      padT,
      plotW,
      plotH,
      w - padR
    );

    const svgElNode = svgEl(
      "svg",
      {
        class: "curve-svg",
        viewBox: `0 0 ${w} ${h}`,
        role: "img",
        "aria-label": "Interactive Fan Curve Chart",
      },
      svgEl(
        "defs",
        undefined,
        svgEl(
          "linearGradient",
          { id: "tuning-curve-fill", x1: 0, y1: 0, x2: 0, y2: 1 },
          svgEl("stop", { offset: "0%", "stop-color": "#FFFFFF", "stop-opacity": "0.28" }),
          svgEl("stop", { offset: "100%", "stop-color": "#FFFFFF", "stop-opacity": "0.02" })
        )
      ),
      ...gridNodes,
      ...tempTickNodes,
      svgEl("path", { "data-el": "svg-area", d: areaPath, fill: "url(#tuning-curve-fill)" }),
      svgEl("path", {
        "data-el": "svg-fan2-line",
        d: pts.length > 1 ? fan2Path : "",
        fill: "none",
        stroke: "#222527",
        "stroke-width": 1.8,
        "stroke-dasharray": "5,4",
        "stroke-linecap": "round",
      }),
      svgEl("path", {
        "data-el": "svg-fan1-line",
        d: pts.length > 1 ? fan1Path : "",
        fill: "none",
        stroke: "#FFFFFF",
        "stroke-width": 2.6,
        "stroke-linecap": "round",
      }),
      ...cpuMarkerNodes,
      ...fan2Nodes,
      ...fan1Nodes,
      svgEl("rect", { x: padL, y: 5, width: 96, height: 18, rx: 9, fill: "#4D5E50" }),
      svgEl("circle", { cx: padL + 12, cy: 14, r: 3.5, fill: "#FFFFFF" }),
      svgEl(
        "text",
        { x: padL + 21, y: 17.5, fill: "#FFFFFF", "font-size": 11, "font-weight": 500 },
        "Fan 1 (solid)"
      ),
      svgEl("rect", { x: padL + 104, y: 5, width: 112, height: 18, rx: 9, fill: "#FFFFFF" }),
      svgEl("line", {
        x1: padL + 114,
        y1: 14,
        x2: padL + 128,
        y2: 14,
        stroke: "#222527",
        "stroke-width": 1.8,
        "stroke-dasharray": "3,2",
      }),
      svgEl(
        "text",
        { x: padL + 134, y: 17.5, fill: "#222527", "font-size": 11, "font-weight": 500 },
        "Fan 2 (dashed)"
      )
    );

    wrap.replaceChildren(svgElNode);

    const clientToValues = (clientX: number, clientY: number): { temp: number; rpm: number } => {
      let svgX = 0;
      let svgY = 0;
      const ctm = svgElNode.getScreenCTM();
      if (ctm) {
        const pt = svgElNode.createSVGPoint();
        pt.x = clientX;
        pt.y = clientY;
        const mapped = pt.matrixTransform(ctm.inverse());
        svgX = mapped.x;
        svgY = mapped.y;
      } else {
        const rect = svgElNode.getBoundingClientRect();
        svgX = ((clientX - rect.left) / Math.max(1, rect.width)) * w;
        svgY = ((clientY - rect.top) / Math.max(1, rect.height)) * h;
      }
      const temp = ((svgX - padL) / plotW) * SENTINEL_TEMP_C;
      const rpm = (1 - (svgY - padT) / plotH) * maxRpm;
      return { temp, rpm };
    };

    svgElNode.querySelectorAll<SVGGElement>("[data-node-idx]").forEach((node) => {
      node.addEventListener("pointerdown", (ev: PointerEvent) => {
        if (ev.pointerType === "mouse" && ev.button !== 0) return;
        const idx = Number(node.dataset.nodeIdx);
        const fan = node.dataset.nodeFan === "2" ? 2 : 1;
        if (!Number.isFinite(idx)) return;

        ev.preventDefault();
        try {
          node.setPointerCapture(ev.pointerId);
        } catch {
          // Pointer capture may fail in synthetic test environments.
        }

        this.activeDrag = { idx, fan, pointerId: ev.pointerId };
        this.selectedPointIdx = idx;
        this.selectedFan = this.syncFans ? 1 : fan;
        node.style.cursor = "grabbing";
        this.updateCoordPill();
        this.updateSvgGeometryInPlace();
      });

      node.addEventListener("pointermove", (ev: PointerEvent) => {
        if (!this.activeDrag || ev.pointerId !== this.activeDrag.pointerId) return;
        const { temp, rpm } = clientToValues(ev.clientX, ev.clientY);
        this.applyMonotonicDrag(this.activeDrag.idx, this.activeDrag.fan, temp, rpm);
        this.updateCoordPill();
        this.updateSvgGeometryInPlace();
      });

      const finishDrag = (ev: PointerEvent) => {
        if (!this.activeDrag || ev.pointerId !== this.activeDrag.pointerId) return;
        try {
          if (node.hasPointerCapture(ev.pointerId)) {
            node.releasePointerCapture(ev.pointerId);
          }
        } catch {
          // Ignore release failures.
        }
        node.style.cursor = "grab";
        this.activeDrag = null;
        this.lastCurveSvgKey = `${this.selectedPointIdx}:${this.syncFans}:${(this.fanCurveDraft?.points ?? [])
          .map((p) => `${p.cpu_max_c}:${p.fan1_rpm}:${p.fan2_rpm}`)
          .join("|")}`;
        this.syncDirtyIndicators();
        this.updateCoordPill();
        this.renderCurveTable();
      };

      node.addEventListener("pointerup", finishDrag);
      node.addEventListener("pointercancel", finishDrag);

      node.addEventListener("keydown", (ev: KeyboardEvent) => {
        if (!this.fanCurveDraft) return;
        const idx = Number(node.dataset.nodeIdx);
        const fan = node.dataset.nodeFan === "2" ? 2 : 1;
        const pt = this.fanCurveDraft.points[idx];
        if (!pt) return;

        let dTemp = 0;
        let dRpm = 0;
        if (ev.key === "ArrowLeft") dTemp = -1;
        else if (ev.key === "ArrowRight") dTemp = 1;
        else if (ev.key === "ArrowUp") dRpm = 100;
        else if (ev.key === "ArrowDown") dRpm = -100;
        else if (ev.key === "Enter" || ev.key === " ") {
          ev.preventDefault();
          this.selectedPointIdx = idx;
          this.selectedFan = this.syncFans ? 1 : fan;
          this.updateCoordPill();
          this.updateSvgGeometryInPlace();
          return;
        } else {
          return;
        }

        ev.preventDefault();
        this.selectedPointIdx = idx;
        this.selectedFan = this.syncFans ? 1 : fan;
        const curRpm = fan === 2 && !this.syncFans ? pt.fan2_rpm : pt.fan1_rpm;
        this.applyMonotonicDrag(idx, fan, pt.cpu_max_c + dTemp, curRpm + dRpm);
        this.syncDirtyIndicators();
        this.updateCoordPill();
        this.updateSvgGeometryInPlace();
        this.renderCurveTable();
      });
    });
  }

  private buildCpuMarkerNodes(
    currentCpuTemp: number | null,
    padL: number,
    padT: number,
    plotW: number,
    plotH: number,
    rightEdge: number
  ): SVGElement[] {
    if (currentCpuTemp === null) {
      return [
        svgEl("line", {
          "data-el": "svg-cpu-line",
          x1: padL,
          y1: padT,
          x2: padL,
          y2: padT + plotH,
          stroke: "#222527",
          "stroke-width": 1.5,
          "stroke-dasharray": "4,3",
          visibility: "hidden",
        }),
        svgEl("rect", {
          "data-el": "svg-cpu-pill",
          x: padL,
          y: padT + 2,
          width: 84,
          height: 18,
          rx: 9,
          fill: "#4D5E50",
          visibility: "hidden",
        }),
        svgEl("text", {
          "data-el": "svg-cpu-text",
          x: padL + 42,
          y: padT + 14.5,
          fill: "#FFFFFF",
          "font-size": 10.5,
          "font-weight": 600,
          "text-anchor": "middle",
          visibility: "hidden",
        }),
      ];
    }
    const x =
      padL + (Math.min(SENTINEL_TEMP_C, Math.max(0, currentCpuTemp)) / SENTINEL_TEMP_C) * plotW;
    const pillW = 84;
    const pillX = x > rightEdge - pillW - 6 ? Math.max(padL, x - pillW - 6) : x + 6;
    const label = `CPU ${currentCpuTemp.toFixed(1)}°C`;
    return [
      svgEl("line", {
        "data-el": "svg-cpu-line",
        x1: x.toFixed(1),
        y1: padT,
        x2: x.toFixed(1),
        y2: padT + plotH,
        stroke: "#222527",
        "stroke-width": 1.5,
        "stroke-dasharray": "4,3",
      }),
      svgEl("rect", {
        "data-el": "svg-cpu-pill",
        x: pillX.toFixed(1),
        y: padT + 2,
        width: pillW,
        height: 18,
        rx: 9,
        fill: "#4D5E50",
      }),
      svgEl(
        "text",
        {
          "data-el": "svg-cpu-text",
          x: (pillX + pillW / 2).toFixed(1),
          y: padT + 14.5,
          fill: "#FFFFFF",
          "font-size": 10.5,
          "font-weight": 600,
          "text-anchor": "middle",
        },
        label
      ),
    ];
  }

  private updateCpuMarkerOnly(currentCpuTemp: number | null, pts: FanCurvePoint[]): void {
    if (!this.root || pts.length === 0) return;
    const svg = this.root.querySelector<SVGSVGElement>('[data-el="svg-wrap"] svg');
    if (!svg) return;

    const line = svg.querySelector<SVGLineElement>('[data-el="svg-cpu-line"]');
    const pill = svg.querySelector<SVGRectElement>('[data-el="svg-cpu-pill"]');
    const text = svg.querySelector<SVGTextElement>('[data-el="svg-cpu-text"]');
    if (!line || !pill || !text) return;

    if (currentCpuTemp === null) {
      line.setAttribute("visibility", "hidden");
      pill.setAttribute("visibility", "hidden");
      text.setAttribute("visibility", "hidden");
      return;
    }

    const w = SVG_W;
    const padL = SVG_PAD_L;
    const padR = SVG_PAD_R;
    const plotW = w - padL - padR;
    const rightEdge = w - padR;
    const pillW = 84;
    const x = padL + (Math.min(SENTINEL_TEMP_C, Math.max(0, currentCpuTemp)) / SENTINEL_TEMP_C) * plotW;
    const pillX = x > rightEdge - pillW - 6 ? Math.max(padL, x - pillW - 6) : x + 6;

    line.setAttribute("visibility", "visible");
    line.setAttribute("x1", x.toFixed(1));
    line.setAttribute("x2", x.toFixed(1));

    pill.setAttribute("visibility", "visible");
    pill.setAttribute("x", pillX.toFixed(1));

    text.setAttribute("visibility", "visible");
    text.setAttribute("x", (pillX + pillW / 2).toFixed(1));
    text.textContent = `CPU ${currentCpuTemp.toFixed(1)}°C`;
  }
}
