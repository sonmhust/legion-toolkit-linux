import { api } from "../api.ts";
import type {
  DeviceState,
  GpuWorkingMode,
  KeyboardBacklight,
  PowerMode,
  PresetId,
  Toggle,
} from "../bindings";
import { el, mountStaticHtml, svgEl } from "../dom.ts";
import {
  applyCommandOutcome,
  formatBatteryHealth,
  formatClockTime,
  formatDrainRange,
  formatDurationMins,
  humanDgpuState,
  humanGpuMode,
  humanKeyboardLight,
  humanPowerMode,
  humanPowerSource,
  humanPresetName,
  humanThermalGuard,
  humanThermalTone,
  humanWarningMessage,
  powerModeBlockReason,
} from "../humanize.ts";
import {
  MAX_TELEMETRY_HISTORY,
  store,
  type StoreState,
  type TelemetrySample,
} from "../store.ts";
import { showToast } from "../toast.ts";

type PodId = "cpu" | "gpu" | "battery" | "kbd";
type SageMetric = "temp" | "power";

const DIAL_CX = 120;
const DIAL_CY = 112;
const DIAL_R_INNER = 60;
const DIAL_R_OUTER = 90;
const POD_TICK_COUNT = 6;
const SPARK_BAR_COUNT = MAX_TELEMETRY_HISTORY;

const MODES: PowerMode[] = ["Quiet", "Balanced", "Performance", "Custom"];
const PRESETS: PresetId[] = ["Full300W", "C245W", "Soft170W", "C140W", "BatterySaver"];
const GPU_MODES: GpuWorkingMode[] = ["Hybrid", "HybridIgpuOnly", "DedicatedGpu"];

function clamp(val: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, val));
}

function buildHalfDialTickNodes(): SVGLineElement[] {
  const lines: SVGLineElement[] = [];
  const total = 36;
  for (let i = 0; i <= total; i++) {
    const theta = Math.PI * (1 - i / total);
    const isMajor = i % 6 === 0;
    const r1 = isMajor ? 96 : 97;
    const r2 = isMajor ? 105 : 102;
    const x1 = DIAL_CX + r1 * Math.cos(theta);
    const y1 = DIAL_CY - r1 * Math.sin(theta);
    const x2 = DIAL_CX + r2 * Math.cos(theta);
    const y2 = DIAL_CY - r2 * Math.sin(theta);
    const stroke = isMajor ? "rgba(34, 37, 39, 0.28)" : "rgba(34, 37, 39, 0.14)";
    lines.push(
      svgEl("line", {
        x1: x1.toFixed(1),
        y1: y1.toFixed(1),
        x2: x2.toFixed(1),
        y2: y2.toFixed(1),
        stroke,
        "stroke-width": isMajor ? "1.3" : "1",
        "stroke-linecap": "round",
      })
    );
  }
  return lines;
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

function buildHubTickNodes(): SVGLineElement[] {
  const cx = 118;
  const cy = 118;
  const lines: SVGLineElement[] = [];
  const total = 72;
  for (let i = 0; i < total; i++) {
    const theta = (i / total) * Math.PI * 2 - Math.PI / 2;
    const isMajor = i % 6 === 0;
    const r1 = isMajor ? 105 : 107;
    const r2 = 111;
    const x1 = cx + r1 * Math.cos(theta);
    const y1 = cy + r1 * Math.sin(theta);
    const x2 = cx + r2 * Math.cos(theta);
    const y2 = cy + r2 * Math.sin(theta);
    const stroke = isMajor ? "rgba(34, 37, 39, 0.34)" : "rgba(34, 37, 39, 0.16)";
    lines.push(
      svgEl("line", {
        x1: x1.toFixed(1),
        y1: y1.toFixed(1),
        x2: x2.toFixed(1),
        y2: y2.toFixed(1),
        stroke,
        "stroke-width": isMajor ? "1.3" : "1",
        "stroke-linecap": "round",
      })
    );
  }
  return lines;
}

function createLockIconSvg(): SVGSVGElement {
  return svgEl(
    "svg",
    {
      class: "mode-arc-lock hidden",
      "data-el": "custom-lock-icon",
      width: 13,
      height: 13,
      viewBox: "0 0 24 24",
      fill: "none",
      "aria-hidden": "true",
    },
    svgEl("rect", {
      x: 5,
      y: 11,
      width: 14,
      height: 9.5,
      rx: 2.5,
      stroke: "currentColor",
      "stroke-width": "1.8",
    }),
    svgEl("path", {
      d: "M8.5 11V7.8a3.5 3.5 0 0 1 7 0V11",
      stroke: "currentColor",
      "stroke-width": "1.8",
      "stroke-linecap": "round",
    })
  );
}

export function buildSmoothCurvePaths(
  points: Array<{ x: number; y: number }>,
  yTop: number,
  yBottom: number
): { lineD: string; areaD: string } {
  if (points.length === 0) {
    return { lineD: "", areaD: "" };
  }
  if (points.length === 1) {
    const p = points[0];
    const xStart = 32;
    const xEnd = 250;
    const lineD = `M ${xStart} ${p.y.toFixed(1)} L ${xEnd} ${p.y.toFixed(1)}`;
    const areaD = `${lineD} L ${xEnd} ${yBottom} L ${xStart} ${yBottom} Z`;
    return { lineD, areaD };
  }

  let lineD = `M ${points[0].x.toFixed(1)} ${points[0].y.toFixed(1)}`;
  for (let i = 0; i < points.length - 1; i++) {
    const p0 = points[Math.max(0, i - 1)];
    const p1 = points[i];
    const p2 = points[i + 1];
    const p3 = points[Math.min(points.length - 1, i + 2)];

    const cp1x = p1.x + (p2.x - p0.x) / 6;
    const cp1y = clamp(p1.y + (p2.y - p0.y) / 6, yTop, yBottom);
    const cp2x = p2.x - (p3.x - p1.x) / 6;
    const cp2y = clamp(p2.y - (p3.y - p1.y) / 6, yTop, yBottom);

    lineD += ` C ${cp1x.toFixed(1)} ${cp1y.toFixed(1)}, ${cp2x.toFixed(1)} ${cp2y.toFixed(1)}, ${p2.x.toFixed(1)} ${p2.y.toFixed(1)}`;
  }

  const first = points[0];
  const last = points[points.length - 1];
  const areaD = `${lineD} L ${last.x.toFixed(1)} ${yBottom} L ${first.x.toFixed(1)} ${yBottom} Z`;
  return { lineD, areaD };
}

const DASHBOARD_LAYOUT_HTML = `
      <div class="bento-3col">
        <!-- LEFT COLUMN -->
        <div class="bento-col--left">
          <section class="bento-card" aria-labelledby="dash-power-title">
            <div class="card__header">
              <div class="card__heading">
                <h2 class="card__title" id="dash-power-title">Power Draw</h2>
                <p class="card__subtitle" data-el="power-source-label">Checking charger</p>
              </div>
              <span class="badge badge--neutral" data-el="power-source-badge">--</span>
            </div>

            <div class="half-dial-wrap">
              <svg
                class="half-dial-svg"
                viewBox="0 0 240 124"
                role="img"
                aria-label="Power draw half-circle dial"
              >
                <defs>
                  <linearGradient id="half-dial-wedge-grad" x1="0%" y1="100%" x2="100%" y2="0%">
                    <stop offset="0%" stop-color="#DDE3D6" />
                    <stop offset="100%" stop-color="#909D92" />
                  </linearGradient>
                </defs>
                <g data-el="half-dial-ticks"></g>
                <path
                  data-el="half-dial-bg"
                  d=""
                  fill="#F2F3F1"
                  stroke="rgba(34, 37, 39, 0.06)"
                  stroke-width="1"
                />
                <path data-el="half-dial-wedge" d="" fill="url(#half-dial-wedge-grad)" />
                <path
                  data-el="half-dial-arc"
                  d=""
                  fill="none"
                  stroke="#909D92"
                  stroke-width="2.5"
                  stroke-linecap="round"
                />
                <line
                  data-el="half-dial-needle"
                  x1="62"
                  y1="112"
                  x2="15"
                  y2="112"
                  stroke="#222527"
                  stroke-width="1.6"
                  stroke-linecap="round"
                  opacity="0"
                />
              </svg>

              <div class="half-dial-readout">
                <div class="half-dial-val-row">
                  <span class="half-dial-val" data-el="power-dial-val">--</span>
                  <span class="half-dial-unit">W</span>
                </div>
              </div>
              <p class="half-dial-caption" data-el="power-dial-caption">Waiting for power readings</p>
              <div class="badge badge--warm hidden" data-el="power-low-wattage-badge" style="margin-top: 8px;">
                Lower-wattage charger connected
              </div>
            </div>
          </section>

          <div class="pod-list" role="region" aria-label="Power and Device Controls">
            <!-- Pod 1: Processor Limit -->
            <div class="pod" data-pod="cpu">
              <button
                type="button"
                class="pod__header"
                data-pod-toggle="cpu"
                aria-expanded="false"
                aria-controls="pod-body-cpu"
              >
                <span class="pod__title-group">
                  <span class="pod__title">Processor Limit</span>
                </span>
                <span class="pod__meta">
                  <span class="pod__ticks" data-pod-ticks="cpu" aria-hidden="true"></span>
                  <span class="pod__value" data-el="pod-cpu-summary">Auto</span>
                  <svg class="pod__chevron" viewBox="0 0 20 20" fill="none" aria-hidden="true">
                    <path d="M5.5 7.5L10 12l4.5-4.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
                  </svg>
                </span>
              </button>
              <div class="pod__body" id="pod-body-cpu">
                <div class="pod__focal">
                  <span class="pod__focal-num" data-el="cpu-focal">40 / 55 W</span>
                  <span class="badge badge--neutral" data-el="cpu-status-badge">Auto</span>
                </div>

                <div class="tick-slider">
                  <div class="tick-slider__top">
                    <label for="dash-cpu-pl1">Sustained (PL1)</label>
                    <span class="tick-slider__val" data-el="cpu-pl1-readout">40 W</span>
                  </div>
                  <input
                    id="dash-cpu-pl1"
                    class="tick-slider__input"
                    data-el="cpu-pl1-slider"
                    type="range"
                    min="5"
                    max="115"
                    step="1"
                    value="40"
                  />
                  <div class="tick-slider__labels">
                    <span>5 W</span>
                    <span>115 W</span>
                  </div>
                </div>

                <div class="tick-slider">
                  <div class="tick-slider__top">
                    <label for="dash-cpu-pl2">Boost (PL2)</label>
                    <span class="tick-slider__val" data-el="cpu-pl2-readout">55 W</span>
                  </div>
                  <input
                    id="dash-cpu-pl2"
                    class="tick-slider__input"
                    data-el="cpu-pl2-slider"
                    type="range"
                    min="5"
                    max="115"
                    step="1"
                    value="55"
                  />
                  <div class="tick-slider__labels">
                    <span data-el="cpu-pl2-min-label">5 W</span>
                    <span>115 W</span>
                  </div>
                </div>

                <div class="pod__actions">
                  <button type="button" class="btn btn-charcoal btn-pill" data-action="apply-cpu">
                    Apply Limit
                  </button>
                  <button
                    type="button"
                    class="btn-circle"
                    data-action="reset-cpu"
                    aria-label="Reset processor limit"
                    title="Reset processor limit"
                  >
                    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                      <path d="M3.5 12a8.5 8.5 0 1 0 2.5-6M3.5 4.5v4h4" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
                    </svg>
                  </button>
                </div>
              </div>
            </div>

            <!-- Pod 2: Graphics Limit -->
            <div class="pod" data-pod="gpu">
              <button
                type="button"
                class="pod__header"
                data-pod-toggle="gpu"
                aria-expanded="false"
                aria-controls="pod-body-gpu"
              >
                <span class="pod__title-group">
                  <span class="pod__title">Graphics Limit</span>
                </span>
                <span class="pod__meta">
                  <span class="pod__ticks" data-pod-ticks="gpu" aria-hidden="true"></span>
                  <span class="pod__value" data-el="pod-gpu-summary">Auto</span>
                  <svg class="pod__chevron" viewBox="0 0 20 20" fill="none" aria-hidden="true">
                    <path d="M5.5 7.5L10 12l4.5-4.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
                  </svg>
                </span>
              </button>
              <div class="pod__body" id="pod-body-gpu">
                <div class="pod__focal">
                  <span class="pod__focal-num" data-el="gpu-focal">80 W</span>
                  <span class="badge badge--neutral" data-el="gpu-status-badge">Auto</span>
                </div>

                <div class="tick-slider">
                  <div class="tick-slider__top">
                    <label for="dash-gpu-w">Graphics Cap</label>
                    <span class="tick-slider__val" data-el="gpu-w-readout">80 W</span>
                  </div>
                  <input
                    id="dash-gpu-w"
                    class="tick-slider__input"
                    data-el="gpu-w-slider"
                    type="range"
                    min="40"
                    max="140"
                    step="1"
                    value="80"
                  />
                  <div class="tick-slider__labels">
                    <span>40 W</span>
                    <span>140 W</span>
                  </div>
                </div>

                <div class="pod__actions">
                  <button type="button" class="btn btn-charcoal btn-pill" data-action="apply-gpu">
                    Apply Limit
                  </button>
                  <button
                    type="button"
                    class="btn-circle"
                    data-action="reset-gpu"
                    aria-label="Reset graphics limit"
                    title="Reset graphics limit"
                  >
                    <svg width="15" height="15" viewBox="0 0 24 24" fill="none" aria-hidden="true">
                      <path d="M3.5 12a8.5 8.5 0 1 0 2.5-6M3.5 4.5v4h4" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />
                    </svg>
                  </button>
                </div>

                <!-- Graphics Mode Selector (capability-gated) -->
                <div class="pod-section hidden" data-el="gpu-mode-section">
                  <div class="pod-section__head">
                    <span class="pod-section__title">Graphics Mode</span>
                    <span class="pod-section__val" data-el="gpu-mode-val">Hybrid</span>
                  </div>
                  <div class="segmented-pill segmented-pill--wrap" data-el="gpu-mode-group" role="group" aria-label="Graphics Mode"></div>
                  <p class="rule-note" style="margin: 0;">Switch takes effect after reboot</p>
                </div>

                <!-- Compact dGPU Status Row -->
                <div class="pod-section" data-el="dgpu-section">
                  <div class="dgpu-row">
                    <div class="dgpu-row__info">
                      <span class="pod-section__title">dGPU Status</span>
                      <span class="badge badge--neutral" data-el="dgpu-state-badge">Not Present</span>
                    </div>
                    <button
                      type="button"
                      class="btn btn-sm btn-pill hidden"
                      data-action="deactivate-dgpu"
                    >
                      Kill / Sleep dGPU
                    </button>
                  </div>
                  <p class="rule-note dgpu-hint hidden" data-el="dgpu-hint" style="margin: 0;">
                    Suspends the RTX GPU or disconnects an unbound zombie GPU from PCI to save battery.
                  </p>
                  <p class="dgpu-procs hidden" data-el="dgpu-procs"></p>
                </div>
              </div>
            </div>

            <!-- Pod 3: Battery Care -->
            <div class="pod" data-pod="battery">
              <button
                type="button"
                class="pod__header"
                data-pod-toggle="battery"
                aria-expanded="false"
                aria-controls="pod-body-battery"
              >
                <span class="pod__title-group">
                  <span class="pod__title">Battery Care</span>
                </span>
                <span class="pod__meta">
                  <span class="pod__ticks" data-pod-ticks="battery" aria-hidden="true"></span>
                  <span class="pod__value" data-el="pod-battery-summary">Standard</span>
                  <svg class="pod__chevron" viewBox="0 0 20 20" fill="none" aria-hidden="true">
                    <path d="M5.5 7.5L10 12l4.5-4.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
                  </svg>
                </span>
              </button>
              <div class="pod__body" id="pod-body-battery">
                <div class="note-callout note-callout--warn hidden" data-el="bat-low-wattage-note" style="margin-top: 6px;">
                  Lower-wattage charger connected
                </div>

                <label class="pill-switch" style="margin-top: 4px;">
                  <input
                    type="checkbox"
                    class="pill-switch__input"
                    data-toggle-switch="Conservation"
                  />
                  <span class="pill-switch__track" aria-hidden="true"></span>
                  <span class="pill-switch__label">Battery Care (60% Cap)</span>
                </label>

                <label class="pill-switch">
                  <input
                    type="checkbox"
                    class="pill-switch__input"
                    data-toggle-switch="RapidCharge"
                  />
                  <span class="pill-switch__track" aria-hidden="true"></span>
                  <span class="pill-switch__label">Fast Charge</span>
                </label>

                <p class="rule-note" style="margin: 0;">
                  Fast Charge pauses while Battery Care protects your battery.
                </p>

                <div class="pod-section hidden" data-el="bat-stats-section">
                  <div class="pod-kv hidden" data-el="bat-row-health">
                    <span class="pod-kv__key">Battery Health</span>
                    <span class="pod-kv__val tabular" data-el="bat-val-health">--</span>
                  </div>
                  <div class="pod-kv hidden" data-el="bat-row-cycles">
                    <span class="pod-kv__key">Cycle Count</span>
                    <span class="pod-kv__val tabular" data-el="bat-val-cycles">--</span>
                  </div>
                  <div class="pod-kv hidden" data-el="bat-row-remaining">
                    <span class="pod-kv__key">Time Remaining</span>
                    <span class="pod-kv__val tabular" data-el="bat-val-remaining">--</span>
                  </div>
                  <div class="pod-kv hidden" data-el="bat-row-since">
                    <span class="pod-kv__key">On battery since</span>
                    <span class="pod-kv__val tabular" data-el="bat-val-since">--</span>
                  </div>
                  <div class="pod-kv hidden" data-el="bat-row-drain">
                    <span class="pod-kv__key">Min / Max drain</span>
                    <span class="pod-kv__val tabular" data-el="bat-val-drain">--</span>
                  </div>
                </div>
              </div>
            </div>

            <!-- Pod 4: Keyboard Light -->
            <div class="pod" data-pod="kbd">
              <button
                type="button"
                class="pod__header"
                data-pod-toggle="kbd"
                aria-expanded="false"
                aria-controls="pod-body-kbd"
              >
                <span class="pod__title-group">
                  <span class="pod__title">Keyboard Light</span>
                </span>
                <span class="pod__meta">
                  <span class="pod__ticks" data-pod-ticks="kbd" aria-hidden="true"></span>
                  <span class="pod__value" data-el="pod-kbd-summary">--</span>
                  <svg class="pod__chevron" viewBox="0 0 20 20" fill="none" aria-hidden="true">
                    <path d="M5.5 7.5L10 12l4.5-4.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" />
                  </svg>
                </span>
              </button>
              <div class="pod__body" id="pod-body-kbd">
                <p class="card__subtitle" data-el="kbd-status-text" style="padding-top: 6px;">
                  Waiting for keyboard backlight state
                </p>
                <div class="segmented-pill" role="group" aria-label="Keyboard Light Level">
                  <button type="button" class="segmented-pill__btn" data-kbd="Off" aria-pressed="false">Off</button>
                  <button type="button" class="segmented-pill__btn" data-kbd="Low" aria-pressed="false">Dim</button>
                  <button type="button" class="segmented-pill__btn" data-kbd="High" aria-pressed="false">Bright</button>
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- CENTER CANVAS -->
        <div class="bento-col--center">
          <section class="mode-hub" aria-label="Power Mode Hub">
            <div class="mode-hub__top" data-el="preset-wrap">
              <button
                type="button"
                class="btn btn-charcoal btn-pill"
                data-el="preset-trigger"
                aria-haspopup="true"
                aria-expanded="false"
                aria-controls="dash-preset-popover"
              >
                + Switch Preset
              </button>

              <div
                id="dash-preset-popover"
                class="popover popover--center hidden"
                data-el="preset-popover"
                role="dialog"
                aria-label="Power Presets and Quick Actions"
                hidden
              >
                <div class="popover__header">
                  <span class="popover__title">Power Presets</span>
                </div>
                <div class="popover__body" data-el="preset-popover-body">
                  <div class="popover-section hidden" data-el="preset-qa-section">
                    <div class="popover-section__title">Quick Actions</div>
                    <div class="popover-qa-list" data-el="preset-qa-list"></div>
                  </div>
                </div>
              </div>
            </div>

            <div class="mode-hub__center">
              <div class="mode-hub__dial">
                <svg class="mode-hub__svg" viewBox="0 0 236 236" aria-hidden="true">
                  <g data-el="hub-ticks"></g>
                  <line
                    x1="118"
                    y1="14"
                    x2="118"
                    y2="56"
                    stroke="#222527"
                    stroke-width="1.4"
                    stroke-linecap="round"
                  />
                </svg>
                <span class="mode-hub__eyebrow">Current Mode</span>
                <h2 class="mode-hub__title" data-el="mode-title">--</h2>
                <p class="mode-hub__summary" data-el="mode-summary">Waiting for power mode</p>
              </div>

              <div class="mode-arc-tabs" data-el="mode-arc-tabs" role="group" aria-label="Power Modes"></div>
            </div>

            <div class="note-lock hidden" data-el="mode-policy-note" role="status" aria-live="polite"></div>

            <div class="mode-satellites" aria-label="Cooling and Display Telemetry">
              <div class="satellite-bubble">
                <span class="satellite-bubble__label">Fan 1</span>
                <span class="satellite-bubble__val" data-el="sat-fan1">-- RPM</span>
              </div>
              <div class="satellite-bubble">
                <span class="satellite-bubble__label">Fan 2</span>
                <span class="satellite-bubble__val" data-el="sat-fan2">-- RPM</span>
              </div>
              <div class="satellite-wrap" data-el="screen-wrap">
                <button
                  type="button"
                  class="satellite-bubble satellite-bubble--btn"
                  data-el="screen-trigger"
                  aria-haspopup="true"
                  aria-expanded="false"
                  aria-controls="dash-screen-popover"
                  title="Quick display controls"
                >
                  <span class="satellite-bubble__label">Screen</span>
                  <span class="satellite-bubble__val" data-el="sat-hz">-- Hz</span>
                </button>

                <div
                  id="dash-screen-popover"
                  class="popover popover--center popover--above hidden"
                  data-el="screen-popover"
                  role="dialog"
                  aria-label="Screen Controls"
                  hidden
                >
                  <div class="popover__header">
                    <span class="popover__title">Screen Controls</span>
                    <span class="badge badge--neutral tabular" data-el="screen-hz-badge">-- Hz</span>
                  </div>
                  <div class="popover__body">
                    <div class="screen-ctl-group">
                      <span class="pod-section__title">Refresh Rate</span>
                      <div class="segmented-pill" role="group" aria-label="Refresh Rate">
                        <button type="button" class="segmented-pill__btn" data-screen-hz="60" aria-pressed="false">60Hz</button>
                        <button type="button" class="segmented-pill__btn" data-screen-hz="165" aria-pressed="false">165Hz</button>
                      </div>
                    </div>

                    <div class="tick-slider">
                      <div class="tick-slider__top">
                        <label for="dash-screen-brightness">Brightness</label>
                        <span class="tick-slider__val tabular" data-el="screen-brightness-val">80%</span>
                      </div>
                      <input
                        id="dash-screen-brightness"
                        class="tick-slider__input"
                        data-el="screen-brightness-slider"
                        type="range"
                        min="5"
                        max="100"
                        step="5"
                        value="80"
                      />
                    </div>

                    <div class="screen-ctl-row hidden" data-el="screen-overdrive-row">
                      <label class="pill-switch" for="dash-screen-overdrive">
                        <input
                          type="checkbox"
                          class="pill-switch__input"
                          id="dash-screen-overdrive"
                          data-el="screen-overdrive-switch"
                        />
                        <span class="pill-switch__track" aria-hidden="true"></span>
                        <span class="pill-switch__label">Panel OverDrive</span>
                      </label>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </section>
        </div>

        <!-- RIGHT COLUMN -->
        <div class="bento-col--right">
          <section class="bento-card bento-card--sage" aria-labelledby="dash-sage-title">
            <div class="card__header">
              <div class="card__heading">
                <h2 class="card__title" id="dash-sage-title">Thermal Trend</h2>
                <p class="card__subtitle" data-el="sage-subtitle">Last 24 readings</p>
              </div>
              <div class="segmented-pill" role="group" aria-label="Trend Metric">
                <button
                  type="button"
                  class="segmented-pill__btn btn-active"
                  data-sage-metric="temp"
                  aria-pressed="true"
                >Temp</button>
                <button
                  type="button"
                  class="segmented-pill__btn"
                  data-sage-metric="power"
                  aria-pressed="false"
                >Power</button>
              </div>
            </div>

            <div class="sage-stats-row">
              <div class="sage-stat">
                <span class="sage-stat__label">Avg Temp</span>
                <div>
                  <span class="sage-stat__value" data-el="sage-avg-temp">--</span>
                  <span class="sage-stat__unit">°C</span>
                </div>
              </div>
              <div class="sage-stat">
                <span class="sage-stat__label">Cool Headroom</span>
                <div>
                  <span class="sage-stat__value" data-el="sage-headroom">--</span>
                  <span class="sage-stat__unit">°C</span>
                </div>
              </div>
            </div>

            <div class="sage-chart-wrap">
              <svg
                class="sage-chart-svg"
                viewBox="0 0 260 124"
                role="img"
                aria-label="Smooth temperature and power trend chart"
              >
                <defs>
                  <linearGradient id="sage-curve-fill" x1="0" y1="0" x2="0" y2="1">
                    <stop offset="0%" stop-color="#FFFFFF" stop-opacity="0.34" />
                    <stop offset="100%" stop-color="#FFFFFF" stop-opacity="0.0" />
                  </linearGradient>
                </defs>
                <!-- Horizontal dashed gridlines -->
                <line x1="32" y1="16" x2="250" y2="16" stroke="rgba(255,255,255,0.28)" stroke-dasharray="3 3" />
                <line x1="32" y1="44" x2="250" y2="44" stroke="rgba(255,255,255,0.28)" stroke-dasharray="3 3" />
                <line x1="32" y1="72" x2="250" y2="72" stroke="rgba(255,255,255,0.28)" stroke-dasharray="3 3" />
                <line x1="32" y1="100" x2="250" y2="100" stroke="rgba(255,255,255,0.28)" stroke-dasharray="3 3" />
                <!-- Vertical subtle gridlines -->
                <line x1="86" y1="14" x2="86" y2="102" stroke="rgba(255,255,255,0.18)" stroke-dasharray="2 3" />
                <line x1="141" y1="14" x2="141" y2="102" stroke="rgba(255,255,255,0.18)" stroke-dasharray="2 3" />
                <line x1="196" y1="14" x2="196" y2="102" stroke="rgba(255,255,255,0.18)" stroke-dasharray="2 3" />
                <!-- Y-axis labels (#222527 for >= 4.5:1 AA contrast on #909D92) -->
                <text data-el="sage-y3" x="28" y="19" text-anchor="end" font-size="9.5" fill="#222527">100°</text>
                <text data-el="sage-y2" x="28" y="47" text-anchor="end" font-size="9.5" fill="#222527">75°</text>
                <text data-el="sage-y1" x="28" y="75" text-anchor="end" font-size="9.5" fill="#222527">50°</text>
                <text data-el="sage-y0" x="28" y="103" text-anchor="end" font-size="9.5" fill="#222527">25°</text>
                <!-- Bezier area and stroke -->
                <path data-el="sage-area" d="" fill="url(#sage-curve-fill)" />
                <path
                  data-el="sage-line"
                  d=""
                  fill="none"
                  stroke="#FFFFFF"
                  stroke-width="2.2"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                />
                <circle data-el="sage-dot" cx="250" cy="100" r="3.5" fill="#FFFFFF" opacity="0" />
              </svg>

              <div class="sage-callout-pill">
                <span class="sage-callout-pill__title" data-el="sage-callout-title">Cool and steady</span>
                <span class="sage-callout-pill__body" data-el="sage-callout-body">Waiting for temperature data</span>
              </div>
            </div>

            <button
              type="button"
              class="btn btn-charcoal btn-pill"
              data-el="sage-cta"
              style="width: 100%;"
            >
              Tune Cooling Curve
            </button>

            <div class="sage-sparkline-row">
              <div class="sage-footer-stats">
                <div class="sage-footer-stat">
                  <span class="sage-footer-stat__label">Avg</span>
                  <span class="sage-footer-stat__val" data-el="sage-avg-w">-- W</span>
                </div>
                <div class="sage-footer-stat">
                  <span class="sage-footer-stat__label">Peak</span>
                  <span class="sage-footer-stat__val" data-el="sage-peak-w">-- W</span>
                </div>
              </div>
              <div class="mini-bars" data-el="sage-mini-bars" aria-hidden="true"></div>
            </div>
          </section>
        </div>
      </div>
`;

export class DashboardView {
  private root: HTMLElement | null = null;
  private busy = false;
  private openPod: PodId | null = null;
  private presetPopoverOpen = false;
  private screenPopoverOpen = false;
  private sageMetric: SageMetric = "temp";

  private cpuPl1Draft = 40;
  private cpuPl2Draft = 55;
  private gpuDraftW = 80;
  private brightnessDraft = 80;
  private cpuDraftDirty = false;
  private gpuDraftDirty = false;
  private brightnessDraftDirty = false;

  private lastHistoryRef: TelemetrySample[] | null = null;
  private lastSageMetric: SageMetric | null = null;
  private lastDialMaxW = 0;
  private lastQuickActionsKey = "";
  private sparkBars: HTMLDivElement[] = [];

  private docClickHandler: ((ev: MouseEvent) => void) | null = null;
  private docKeyHandler: ((ev: KeyboardEvent) => void) | null = null;

  mount(root: HTMLElement): void {
    this.detachGlobalListeners();
    this.root = root;
    this.lastHistoryRef = null;
    this.lastSageMetric = null;
    this.lastDialMaxW = 0;
    this.lastQuickActionsKey = "";

    mountStaticHtml(root, DASHBOARD_LAYOUT_HTML);
    this.hydrateStaticControls(root);
    this.initSparklineBars();
    this.wireEvents();
    this.syncPodOpenClasses();
  }

  private hydrateStaticControls(root: HTMLElement): void {
    root.querySelector<SVGGElement>('[data-el="half-dial-ticks"]')?.replaceChildren(
      ...buildHalfDialTickNodes()
    );
    root
      .querySelector<SVGPathElement>('[data-el="half-dial-bg"]')
      ?.setAttribute("d", buildHalfDialWedgePath(1));
    root
      .querySelector<SVGGElement>('[data-el="hub-ticks"]')
      ?.replaceChildren(...buildHubTickNodes());

    for (const podId of ["cpu", "gpu", "battery", "kbd"] as const) {
      const container = root.querySelector<HTMLElement>(`[data-pod-ticks="${podId}"]`);
      if (!container) continue;
      const bars = Array.from({ length: POD_TICK_COUNT }, (_, i) =>
        el("span", { class: "pod__tick-bar", "data-pod-tick": `${podId}-${i}` })
      );
      container.replaceChildren(...bars);
    }

    const gpuGroup = root.querySelector<HTMLElement>('[data-el="gpu-mode-group"]');
    gpuGroup?.replaceChildren(
      ...GPU_MODES.map((m) =>
        el(
          "button",
          {
            type: "button",
            class: "segmented-pill__btn",
            "data-gpu-mode": m,
            "aria-pressed": "false",
          },
          humanGpuMode(m)
        )
      )
    );

    const presetBody = root.querySelector<HTMLElement>('[data-el="preset-popover-body"]');
    const qaSection = root.querySelector<HTMLElement>('[data-el="preset-qa-section"]');
    if (presetBody) {
      for (const id of PRESETS) {
        const btn = el(
          "button",
          {
            type: "button",
            class: "btn btn-option",
            "data-preset": id,
            "aria-pressed": "false",
          },
          humanPresetName(id)
        );
        if (qaSection && qaSection.parentElement === presetBody) {
          presetBody.insertBefore(btn, qaSection);
        } else {
          presetBody.appendChild(btn);
        }
      }
    }

    const modeTabs = root.querySelector<HTMLElement>('[data-el="mode-arc-tabs"]');
    modeTabs?.replaceChildren(
      ...MODES.map((mode) =>
        el(
          "button",
          {
            type: "button",
            class: "mode-arc-tab",
            "data-mode": mode,
            "aria-pressed": "false",
          },
          el("span", undefined, mode),
          mode === "Custom" ? createLockIconSvg() : null
        )
      )
    );
  }

  private initSparklineBars(): void {
    const container = this.root?.querySelector<HTMLElement>('[data-el="sage-mini-bars"]');
    if (!container) return;
    container.replaceChildren();
    this.sparkBars = [];

    for (let i = 0; i < SPARK_BAR_COUNT; i++) {
      const bar = document.createElement("div");
      bar.className = "mini-bar";
      bar.style.height = "12%";
      container.appendChild(bar);
      this.sparkBars.push(bar);
    }
  }

  private wireEvents(): void {
    if (!this.root) return;

    this.root.querySelectorAll<HTMLButtonElement>("[data-pod-toggle]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const pod = btn.dataset.podToggle as PodId;
        this.openPod = this.openPod === pod ? null : pod;
        this.syncPodOpenClasses();
      });
    });

    const pl1Input = this.root.querySelector<HTMLInputElement>('[data-el="cpu-pl1-slider"]');
    const pl2Input = this.root.querySelector<HTMLInputElement>('[data-el="cpu-pl2-slider"]');
    const gpuInput = this.root.querySelector<HTMLInputElement>('[data-el="gpu-w-slider"]');

    pl1Input?.addEventListener("input", () => {
      this.cpuDraftDirty = true;
      this.cpuPl1Draft = clamp(Math.round(Number(pl1Input.value)), 5, 115);
      if (this.cpuPl2Draft < this.cpuPl1Draft) {
        this.cpuPl2Draft = this.cpuPl1Draft;
      }
      if (pl2Input) {
        pl2Input.min = String(this.cpuPl1Draft);
        pl2Input.value = String(this.cpuPl2Draft);
      }
      this.syncCpuDraftReadouts();
    });

    pl2Input?.addEventListener("input", () => {
      this.cpuDraftDirty = true;
      this.cpuPl2Draft = clamp(Math.round(Number(pl2Input.value)), this.cpuPl1Draft, 115);
      if (pl2Input.value !== String(this.cpuPl2Draft)) {
        pl2Input.value = String(this.cpuPl2Draft);
      }
      this.syncCpuDraftReadouts();
    });

    gpuInput?.addEventListener("input", () => {
      this.gpuDraftDirty = true;
      this.gpuDraftW = clamp(Math.round(Number(gpuInput.value)), 40, 140);
      this.syncGpuDraftReadouts();
    });

    this.root
      .querySelector<HTMLButtonElement>('[data-action="apply-cpu"]')
      ?.addEventListener("click", () => {
        const ds = store.getState().deviceState;
        if (!ds) return;
        void this.runAction(async () => {
          const outcome = await api.setSoftLimits({
            cpu_pl1_w: this.cpuPl1Draft,
            cpu_pl2_w: this.cpuPl2Draft,
            gpu_w: ds.soft_limits?.gpu_w ?? null,
          });
          this.cpuDraftDirty = false;
          applyCommandOutcome(outcome);
        });
      });

    this.root
      .querySelector<HTMLButtonElement>('[data-action="reset-cpu"]')
      ?.addEventListener("click", () => {
        void this.runAction(async () => {
          const outcome = await api.clearSoftLimits();
          this.cpuDraftDirty = false;
          this.gpuDraftDirty = false;
          applyCommandOutcome(outcome);
        });
      });

    this.root
      .querySelector<HTMLButtonElement>('[data-action="apply-gpu"]')
      ?.addEventListener("click", () => {
        const ds = store.getState().deviceState;
        if (!ds) return;
        void this.runAction(async () => {
          const outcome = await api.setSoftLimits({
            cpu_pl1_w: ds.soft_limits?.cpu_pl1_w ?? 40,
            cpu_pl2_w: ds.soft_limits?.cpu_pl2_w ?? 55,
            gpu_w: this.gpuDraftW,
          });
          this.gpuDraftDirty = false;
          applyCommandOutcome(outcome);
        });
      });

    this.root
      .querySelector<HTMLButtonElement>('[data-action="reset-gpu"]')
      ?.addEventListener("click", () => {
        const ds = store.getState().deviceState;
        void this.runAction(async () => {
          const outcome = ds?.soft_limits
            ? await api.setSoftLimits({
                cpu_pl1_w: ds.soft_limits.cpu_pl1_w,
                cpu_pl2_w: ds.soft_limits.cpu_pl2_w,
                gpu_w: null,
              })
            : await api.clearSoftLimits();
          this.gpuDraftDirty = false;
          applyCommandOutcome(outcome);
        });
      });

    this.root.querySelectorAll<HTMLButtonElement>("[data-gpu-mode]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const mode = btn.dataset.gpuMode as GpuWorkingMode;
        void this.runAction(async () => {
          const outcome = await api.setGpuMode(mode);
          applyCommandOutcome(outcome);
        });
      });
    });

    this.root
      .querySelector<HTMLButtonElement>('[data-action="deactivate-dgpu"]')
      ?.addEventListener("click", () => {
        void this.runAction(async () => {
          try {
            const res = await api.deactivateDgpu();
            store.setState({ deviceState: res.state });
            store.pushEventLog(
              "deactivate_dgpu",
              `terminated=${res.terminated_pids.length} state=${res.dgpu_status.state}`
            );
            if (res.dgpu_status.state === "NotPresent") {
              showToast("Disconnected unbound dGPU from PCI to save battery");
            } else if (
              res.dgpu_status.state === "Suspended" ||
              res.dgpu_status.state === "PoweredOff"
            ) {
              showToast("dGPU put to sleep to save battery");
            } else if (res.terminated_pids.length > 0) {
              showToast(
                `Stopped ${res.terminated_pids.length} dGPU app${res.terminated_pids.length === 1 ? "" : "s"} — state: ${res.dgpu_status.state}`
              );
            } else {
              showToast(`dGPU action completed — state: ${res.dgpu_status.state}`);
            }
          } catch (err) {
            store.addWarning("DgpuDeactivateError", String(err));
            showToast(`Could not sleep/kill dGPU: ${String(err)}`, "error");
          }
        });
      });

    this.root.querySelectorAll<HTMLInputElement>("[data-toggle-switch]").forEach((input) => {
      input.addEventListener("change", () => {
        const toggle = input.dataset.toggleSwitch as Toggle;
        const targetVal = input.checked;
        void this.runAction(async () => {
          const outcome = await api.setToggle(toggle, targetVal);
          applyCommandOutcome(outcome);
        });
      });
    });

    this.root.querySelectorAll<HTMLButtonElement>("[data-kbd]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const level = btn.dataset.kbd as KeyboardBacklight;
        void this.runAction(async () => {
          const outcome = await api.setKeyboardBacklight(level);
          applyCommandOutcome(outcome);
          const cfg = store.getState().config;
          if (cfg) {
            store.setState({
              config: { ...cfg, keyboard_backlight: outcome.state.keyboard_backlight },
            });
          }
        });
      });
    });

    const presetTrigger = this.root.querySelector<HTMLButtonElement>('[data-el="preset-trigger"]');
    const presetWrap = this.root.querySelector<HTMLElement>('[data-el="preset-wrap"]');
    presetTrigger?.addEventListener("click", (ev) => {
      ev.stopPropagation();
      const next = !this.presetPopoverOpen;
      this.setScreenPopoverOpen(false);
      this.setPresetPopoverOpen(next);
    });

    this.root.querySelectorAll<HTMLButtonElement>("[data-preset]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const presetId = btn.dataset.preset as PresetId;
        this.setPresetPopoverOpen(false);
        void this.runAction(async () => {
          const outcome = await api.applyPreset(presetId);
          applyCommandOutcome(outcome);
          showToast(`Applied ${humanPresetName(presetId)}`);
        });
      });
    });

    const qaList = this.root.querySelector<HTMLElement>('[data-el="preset-qa-list"]');
    qaList?.addEventListener("click", (ev) => {
      const target = ev.target as HTMLElement | null;
      const btn = target?.closest<HTMLButtonElement>("[data-run-qa]");
      const qaId = btn?.dataset.runQa;
      if (!qaId) return;
      const qaName =
        store.getState().config?.quick_actions.find((q) => q.id === qaId)?.name ??
        btn.textContent?.trim() ??
        qaId;
      this.setPresetPopoverOpen(false);
      void this.runAction(async () => {
        const outcome = await api.runQuickAction(qaId);
        store.setState({ deviceState: outcome.state });
        for (const w of outcome.warnings) {
          store.addWarning("QuickActionNotice", humanWarningMessage(w));
        }
        if (outcome.skipped_steps > 0 || outcome.warnings.length > 0) {
          showToast(
            `Ran ${qaName} (${outcome.applied_steps} applied, ${outcome.skipped_steps} skipped)`,
            "warn"
          );
        } else {
          showToast(`Ran ${qaName} (${outcome.applied_steps} steps)`);
        }
      });
    });

    // Screen satellite bubble popover
    const screenTrigger = this.root.querySelector<HTMLButtonElement>('[data-el="screen-trigger"]');
    const screenWrap = this.root.querySelector<HTMLElement>('[data-el="screen-wrap"]');
    screenTrigger?.addEventListener("click", (ev) => {
      ev.stopPropagation();
      const next = !this.screenPopoverOpen;
      this.setPresetPopoverOpen(false);
      this.setScreenPopoverOpen(next);
    });

    this.root.querySelectorAll<HTMLButtonElement>("[data-screen-hz]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const hz = Number(btn.dataset.screenHz);
        if (!Number.isFinite(hz)) return;
        void this.runAction(async () => {
          const display = await api.setDisplayRefreshHz(hz);
          store.setState({
            display,
            refreshHz: display.refresh_hz,
          });
        });
      });
    });

    const brightnessSlider = this.root.querySelector<HTMLInputElement>(
      '[data-el="screen-brightness-slider"]'
    );
    brightnessSlider?.addEventListener("input", () => {
      this.brightnessDraftDirty = true;
      this.brightnessDraft = clamp(Math.round(Number(brightnessSlider.value)), 5, 100);
      this.setText('[data-el="screen-brightness-val"]', `${this.brightnessDraft}%`);
    });
    brightnessSlider?.addEventListener("change", () => {
      const val = clamp(Math.round(Number(brightnessSlider.value)), 5, 100);
      this.brightnessDraft = val;
      this.setText('[data-el="screen-brightness-val"]', `${val}%`);
      void this.runAction(async () => {
        const display = await api.setDisplayBrightness(val);
        this.brightnessDraftDirty = false;
        store.setState({
          display,
          refreshHz: display.refresh_hz,
        });
      });
    });

    const odSwitch = this.root.querySelector<HTMLInputElement>(
      '[data-el="screen-overdrive-switch"]'
    );
    odSwitch?.addEventListener("change", () => {
      const on = odSwitch.checked;
      void this.runAction(async () => {
        const outcome = await api.setToggle("OverDrive", on);
        applyCommandOutcome(outcome);
      });
    });

    this.docClickHandler = (ev: MouseEvent) => {
      const target = ev.target as Node | null;
      if (this.presetPopoverOpen && (!presetWrap || !target || !presetWrap.contains(target))) {
        this.setPresetPopoverOpen(false);
      }
      if (this.screenPopoverOpen && (!screenWrap || !target || !screenWrap.contains(target))) {
        this.setScreenPopoverOpen(false);
      }
    };
    this.docKeyHandler = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        if (this.presetPopoverOpen) this.setPresetPopoverOpen(false);
        if (this.screenPopoverOpen) this.setScreenPopoverOpen(false);
      }
    };
    document.addEventListener("click", this.docClickHandler);
    document.addEventListener("keydown", this.docKeyHandler);

    this.root.querySelectorAll<HTMLButtonElement>("[data-mode]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const mode = btn.dataset.mode as PowerMode;
        void this.runAction(async () => {
          applyCommandOutcome(await api.setPowerMode(mode));
        });
      });
    });

    this.root.querySelectorAll<HTMLButtonElement>("[data-sage-metric]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const metric = btn.dataset.sageMetric as SageMetric;
        if (metric !== this.sageMetric) {
          this.sageMetric = metric;
          this.syncSageMetricButtons();
          this.updateSageChartAndSparkline(store.getState());
        }
      });
    });

    this.root
      .querySelector<HTMLButtonElement>('[data-el="sage-cta"]')
      ?.addEventListener("click", () => {
        const state = store.getState();
        const ds = state.deviceState;
        if (!ds) {
          store.setState({ activeTab: "tuning" });
          return;
        }
        const t = ds.telemetry;
        const tone = humanThermalTone(t.cpu_temp_c, t.gpu_temp_c);
        const shouldSwitchQuiet =
          t.power_mode !== "Quiet" && (tone !== "cool" || t.power_mode === "Performance");

        if (shouldSwitchQuiet) {
          void this.runAction(async () => {
            applyCommandOutcome(await api.setPowerMode("Quiet"));
          });
        } else {
          store.setState({ activeTab: "tuning" });
        }
      });
  }

  private detachGlobalListeners(): void {
    if (this.docClickHandler) {
      document.removeEventListener("click", this.docClickHandler);
      this.docClickHandler = null;
    }
    if (this.docKeyHandler) {
      document.removeEventListener("keydown", this.docKeyHandler);
      this.docKeyHandler = null;
    }
  }

  private setPresetPopoverOpen(open: boolean): void {
    this.presetPopoverOpen = open;
    const trigger = this.root?.querySelector<HTMLButtonElement>('[data-el="preset-trigger"]');
    const popover = this.root?.querySelector<HTMLElement>('[data-el="preset-popover"]');
    if (trigger) {
      trigger.setAttribute("aria-expanded", String(open));
    }
    if (popover) {
      popover.classList.toggle("hidden", !open);
      popover.hidden = !open;
    }
  }

  private setScreenPopoverOpen(open: boolean): void {
    this.screenPopoverOpen = open;
    const trigger = this.root?.querySelector<HTMLButtonElement>('[data-el="screen-trigger"]');
    const popover = this.root?.querySelector<HTMLElement>('[data-el="screen-popover"]');
    if (trigger) {
      trigger.setAttribute("aria-expanded", String(open));
      trigger.classList.toggle("satellite-bubble--active", open);
    }
    if (popover) {
      popover.classList.toggle("hidden", !open);
      popover.hidden = !open;
    }
  }

  private syncPodOpenClasses(): void {
    const pods: PodId[] = ["cpu", "gpu", "battery", "kbd"];
    for (const podId of pods) {
      const podEl = this.root?.querySelector<HTMLElement>(`[data-pod="${podId}"]`);
      const toggleBtn = this.root?.querySelector<HTMLButtonElement>(
        `[data-pod-toggle="${podId}"]`
      );
      const isOpen = this.openPod === podId;
      podEl?.classList.toggle("pod--open", isOpen);
      toggleBtn?.setAttribute("aria-expanded", String(isOpen));
    }
  }

  private syncCpuDraftReadouts(): void {
    this.setText('[data-el="cpu-focal"]', `${this.cpuPl1Draft} / ${this.cpuPl2Draft} W`);
    this.setText('[data-el="cpu-pl1-readout"]', `${this.cpuPl1Draft} W`);
    this.setText('[data-el="cpu-pl2-readout"]', `${this.cpuPl2Draft} W`);
    this.setText('[data-el="cpu-pl2-min-label"]', `${this.cpuPl1Draft} W`);
  }

  private syncGpuDraftReadouts(): void {
    this.setText('[data-el="gpu-focal"]', `${this.gpuDraftW} W`);
    this.setText('[data-el="gpu-w-readout"]', `${this.gpuDraftW} W`);
  }

  private syncSageMetricButtons(): void {
    this.root?.querySelectorAll<HTMLButtonElement>("[data-sage-metric]").forEach((btn) => {
      const active = btn.dataset.sageMetric === this.sageMetric;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });
  }

  private setText(selector: string, text: string): void {
    const el = this.root?.querySelector<HTMLElement>(selector);
    if (el && el.textContent !== text) {
      el.textContent = text;
    }
  }

  private setPodKv(rowSel: string, valSel: string, value: string | null): boolean {
    const row = this.root?.querySelector<HTMLElement>(rowSel);
    const val = this.root?.querySelector<HTMLElement>(valSel);
    if (!row || !val) return false;
    if (value === null) {
      row.classList.add("hidden");
      return false;
    }
    row.classList.remove("hidden");
    if (val.textContent !== value) {
      val.textContent = value;
    }
    return true;
  }

  private setPodTicks(podId: PodId, activeCount: number): void {
    for (let i = 0; i < POD_TICK_COUNT; i++) {
      const bar = this.root?.querySelector<HTMLElement>(`[data-pod-tick="${podId}-${i}"]`);
      bar?.classList.toggle("pod__tick-bar--on", i < activeCount);
    }
  }

  private syncQuickActionsPopover(state: StoreState): void {
    const section = this.root?.querySelector<HTMLElement>('[data-el="preset-qa-section"]');
    const list = this.root?.querySelector<HTMLElement>('[data-el="preset-qa-list"]');
    if (!section || !list) return;

    const quickActions = state.config?.quick_actions ?? [];
    const key = quickActions.map((qa) => `${qa.id}:${qa.name}:${qa.actions.length}`).join("|");
    section.classList.toggle("hidden", quickActions.length === 0);

    if (key !== this.lastQuickActionsKey) {
      this.lastQuickActionsKey = key;
      list.replaceChildren(
        ...quickActions.map((qa) =>
          el(
            "button",
            {
              type: "button",
              class: "btn btn-option popover-qa-btn",
              "data-run-qa": qa.id,
            },
            el("span", undefined, qa.name),
            el(
              "span",
              { class: "badge badge--neutral" },
              `${qa.actions.length} step${qa.actions.length === 1 ? "" : "s"}`
            )
          )
        )
      );
    }

    list.querySelectorAll<HTMLButtonElement>("[data-run-qa]").forEach((btn) => {
      btn.disabled = !state.connected;
    });
  }

  private updateHalfDial(ratio: number, valText: string, captionText: string): void {
    const wedge = this.root?.querySelector<SVGPathElement>('[data-el="half-dial-wedge"]');
    const arc = this.root?.querySelector<SVGPathElement>('[data-el="half-dial-arc"]');
    const needle = this.root?.querySelector<SVGLineElement>('[data-el="half-dial-needle"]');

    const clamped = clamp(ratio, 0, 1);
    const wedgeD = buildHalfDialWedgePath(clamped);
    const arcD = buildHalfDialArcPath(clamped);

    if (wedge && wedge.getAttribute("d") !== wedgeD) {
      wedge.setAttribute("d", wedgeD);
    }
    if (arc && arc.getAttribute("d") !== arcD) {
      arc.setAttribute("d", arcD);
    }
    if (needle) {
      if (clamped <= 0.005) {
        needle.setAttribute("opacity", "0");
      } else {
        const theta = Math.PI * (1 - clamped);
        const cos = Math.cos(theta);
        const sin = Math.sin(theta);
        needle.setAttribute("x1", (DIAL_CX + (DIAL_R_INNER - 2) * cos).toFixed(1));
        needle.setAttribute("y1", (DIAL_CY - (DIAL_R_INNER - 2) * sin).toFixed(1));
        needle.setAttribute("x2", (DIAL_CX + (DIAL_R_OUTER + 15) * cos).toFixed(1));
        needle.setAttribute("y2", (DIAL_CY - (DIAL_R_OUTER + 15) * sin).toFixed(1));
        needle.setAttribute("opacity", "1");
      }
    }

    this.setText('[data-el="power-dial-val"]', valText);
    this.setText('[data-el="power-dial-caption"]', captionText);
  }

  private updateSageChartAndSparkline(state: StoreState): void {
    if (!this.root) return;
    const ds = state.deviceState;
    const dialMaxW = ds ? humanPowerSource(ds.telemetry.power_source).dialMaxW : 170;
    const history = state.telemetryHistory;

    if (
      this.lastHistoryRef === history &&
      this.lastSageMetric === this.sageMetric &&
      this.lastDialMaxW === dialMaxW
    ) {
      return;
    }
    this.lastHistoryRef = history;
    this.lastSageMetric = this.sageMetric;
    this.lastDialMaxW = dialMaxW;

    const lineEl = this.root.querySelector<SVGPathElement>('[data-el="sage-line"]');
    const areaEl = this.root.querySelector<SVGPathElement>('[data-el="sage-area"]');
    const dotEl = this.root.querySelector<SVGCircleElement>('[data-el="sage-dot"]');

    if (this.sageMetric === "temp") {
      this.setText('[data-el="sage-y3"]', "100°");
      this.setText('[data-el="sage-y2"]', "75°");
      this.setText('[data-el="sage-y1"]', "50°");
      this.setText('[data-el="sage-y0"]', "25°");
      this.setText('[data-el="sage-subtitle"]', "Temperature over last 24s");
    } else {
      const step = Math.round(dialMaxW / 3);
      this.setText('[data-el="sage-y3"]', `${dialMaxW}W`);
      this.setText('[data-el="sage-y2"]', `${step * 2}W`);
      this.setText('[data-el="sage-y1"]', `${step}W`);
      this.setText('[data-el="sage-y0"]', "0W");
      this.setText('[data-el="sage-subtitle"]', "Power draw over last 24s");
    }

    if (history.length === 0) {
      if (lineEl) lineEl.setAttribute("d", "");
      if (areaEl) areaEl.setAttribute("d", "");
      if (dotEl) dotEl.setAttribute("opacity", "0");
      this.setText('[data-el="sage-avg-temp"]', "--");
      this.setText('[data-el="sage-avg-w"]', "-- W");
      this.setText('[data-el="sage-peak-w"]', "-- W");
      for (const bar of this.sparkBars) {
        bar.style.height = "12%";
        bar.classList.remove("mini-bar--peak");
      }
      return;
    }

    const avgTemp =
      history.reduce((sum, s) => sum + s.cpuTemp, 0) / history.length;
    this.setText('[data-el="sage-avg-temp"]', String(Math.round(avgTemp)));

    const totalPowers = history.map((s) => s.totalW);
    const avgW = totalPowers.reduce((sum, w) => sum + w, 0) / totalPowers.length;
    const peakW = Math.max(...totalPowers);

    this.setText('[data-el="sage-avg-w"]', `${Math.round(avgW)} W`);
    this.setText('[data-el="sage-peak-w"]', `${Math.round(peakW)} W`);

    const xLeft = 32;
    const xRight = 250;
    const yTop = 16;
    const yBottom = 100;

    const pts = history.map((sample, idx) => {
      const x =
        history.length === 1
          ? xRight
          : xLeft + (idx / (history.length - 1)) * (xRight - xLeft);
      const norm =
        this.sageMetric === "temp"
          ? clamp((sample.cpuTemp - 25) / 75, 0, 1)
          : clamp(sample.totalW / Math.max(100, dialMaxW), 0, 1);
      const y = yBottom - norm * (yBottom - yTop);
      return { x, y };
    });

    const { lineD, areaD } = buildSmoothCurvePaths(pts, yTop, yBottom);
    if (lineEl) lineEl.setAttribute("d", lineD);
    if (areaEl) areaEl.setAttribute("d", areaD);
    if (dotEl) {
      const lastPt = pts[pts.length - 1];
      dotEl.setAttribute("cx", lastPt.x.toFixed(1));
      dotEl.setAttribute("cy", lastPt.y.toFixed(1));
      dotEl.setAttribute("opacity", "1");
    }

    // 24-bar white mini sparkline aligned to the right
    const startIdx = SPARK_BAR_COUNT - history.length;
    const barScale = Math.max(40, peakW, dialMaxW * 0.6);
    for (let i = 0; i < this.sparkBars.length; i++) {
      const bar = this.sparkBars[i];
      const sampleIdx = i - startIdx;
      if (sampleIdx < 0 || sampleIdx >= history.length) {
        bar.style.height = "12%";
        bar.classList.remove("mini-bar--peak");
      } else {
        const w = history[sampleIdx].totalW;
        const pct = Math.max(14, Math.min(100, Math.round((w / barScale) * 100)));
        bar.style.height = `${pct}%`;
        bar.classList.toggle("mini-bar--peak", peakW > 0 && w >= peakW * 0.96);
      }
    }
  }

  private async runAction(fn: () => Promise<void>): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    try {
      await fn();
    } catch (err) {
      store.addWarning("CommandError", String(err));
    } finally {
      this.busy = false;
    }
  }

  private setInteractiveDisabled(disabled: boolean): void {
    if (!this.root) return;
    this.root
      .querySelectorAll<HTMLButtonElement>(
        '[data-action="apply-cpu"], [data-action="reset-cpu"], [data-action="apply-gpu"], [data-action="reset-gpu"], [data-action="deactivate-dgpu"], [data-gpu-mode], [data-kbd], [data-el="preset-trigger"], [data-preset]'
      )
      .forEach((btn) => {
        btn.disabled = disabled;
      });
    this.root
      .querySelectorAll<HTMLInputElement>(
        '[data-el="cpu-pl1-slider"], [data-el="cpu-pl2-slider"], [data-el="gpu-w-slider"], [data-toggle-switch], [data-el="screen-overdrive-switch"]'
      )
      .forEach((input) => {
        input.disabled = disabled;
      });
  }

  private updateScreenPopover(state: StoreState): void {
    if (!this.root) return;
    const currentHz = state.display?.refresh_hz ?? state.deviceState?.target_refresh_hz ?? state.refreshHz;
    this.setText('[data-el="sat-hz"]', `${currentHz} Hz`);
    this.setText('[data-el="screen-hz-badge"]', `${currentHz} Hz`);

    this.root.querySelectorAll<HTMLButtonElement>("[data-screen-hz]").forEach((btn) => {
      const hz = Number(btn.dataset.screenHz);
      const active = Math.abs(currentHz - hz) <= 1;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });

    const brightSlider = this.root.querySelector<HTMLInputElement>(
      '[data-el="screen-brightness-slider"]'
    );
    if (!this.brightnessDraftDirty && state.display) {
      const pct = clamp(Math.round(state.display.brightness_percent), 5, 100);
      this.brightnessDraft = pct;
      if (brightSlider && brightSlider.value !== String(pct)) {
        brightSlider.value = String(pct);
      }
      this.setText('[data-el="screen-brightness-val"]', `${pct}%`);
    }

    const odRow = this.root.querySelector<HTMLElement>('[data-el="screen-overdrive-row"]');
    const odSwitch = this.root.querySelector<HTMLInputElement>(
      '[data-el="screen-overdrive-switch"]'
    );
    const supportsOd = Boolean(state.capabilities?.overdrive);
    if (odRow) {
      odRow.classList.toggle("hidden", !supportsOd);
    }
    if (odSwitch && state.deviceState) {
      odSwitch.checked = state.deviceState.toggles.overdrive;
      odSwitch.disabled = !state.connected || !supportsOd;
    }
  }

  update(state: StoreState): void {
    if (!this.root) return;
    this.updateSageChartAndSparkline(state);
    this.syncQuickActionsPopover(state);
    this.updateScreenPopover(state);

    const ds: DeviceState | null = state.deviceState;
    if (!ds || !state.connected) {
      this.updateHalfDial(0, "--", "Waiting for power readings");
      this.setText('[data-el="power-source-label"]', "Checking charger");
      const badgeEl = this.root.querySelector<HTMLElement>('[data-el="power-source-badge"]');
      if (badgeEl) {
        badgeEl.textContent = "--";
        badgeEl.className = "badge badge--neutral";
      }
      this.root.querySelector<HTMLElement>('[data-el="power-low-wattage-badge"]')?.classList.add("hidden");
      this.root.querySelector<HTMLElement>('[data-el="bat-low-wattage-note"]')?.classList.add("hidden");
      this.root.querySelector<HTMLElement>('[data-el="bat-stats-section"]')?.classList.add("hidden");
      this.root.querySelector<HTMLElement>('[data-el="gpu-mode-section"]')?.classList.add("hidden");
      this.root.querySelector<HTMLElement>('[data-action="deactivate-dgpu"]')?.classList.add("hidden");
      this.root.querySelector<HTMLElement>('[data-el="dgpu-hint"]')?.classList.add("hidden");
      this.root.querySelector<HTMLElement>('[data-el="dgpu-procs"]')?.classList.add("hidden");

      this.setText('[data-el="pod-cpu-summary"]', "Auto");
      this.setText('[data-el="pod-gpu-summary"]', "Auto");
      this.setText('[data-el="pod-battery-summary"]', "Standard");
      this.setText('[data-el="pod-kbd-summary"]', "--");
      this.setPodTicks("cpu", 0);
      this.setPodTicks("gpu", 0);
      this.setPodTicks("battery", 0);
      this.setPodTicks("kbd", 0);

      const presetBtn = this.root.querySelector<HTMLButtonElement>('[data-el="preset-trigger"]');
      if (presetBtn) presetBtn.textContent = "+ Switch Preset";

      this.setText('[data-el="mode-title"]', "--");
      this.setText('[data-el="mode-summary"]', "Waiting for power mode");
      this.setText('[data-el="sat-fan1"]', "-- RPM");
      this.setText('[data-el="sat-fan2"]', "-- RPM");
      this.setText('[data-el="sage-headroom"]', "--");
      this.setText('[data-el="sage-callout-title"]', "Cool and steady");
      this.setText('[data-el="sage-callout-body"]', "Waiting for temperature data");
      this.setText('[data-el="sage-cta"]', "Tune Cooling Curve");

      const policyNote = this.root.querySelector<HTMLElement>('[data-el="mode-policy-note"]');
      if (policyNote) {
        policyNote.classList.add("hidden");
        policyNote.textContent = "";
      }

      this.root.querySelectorAll<HTMLButtonElement>("[data-mode]").forEach((btn) => {
        btn.disabled = true;
        btn.classList.remove("mode-arc-tab--active", "mode-arc-tab--locked");
        btn.setAttribute("aria-pressed", "false");
        btn.removeAttribute("title");
      });
      this.root
        .querySelector<HTMLElement>('[data-el="custom-lock-icon"]')
        ?.classList.add("hidden");

      this.setInteractiveDisabled(true);
      return;
    }

    this.setInteractiveDisabled(false);

    const t = ds.telemetry;
    const srcInfo = humanPowerSource(t.power_source);

    // 1. Half-Circle Power Draw Dial
    this.setText('[data-el="power-source-label"]', srcInfo.label);
    const srcBadgeEl = this.root.querySelector<HTMLElement>('[data-el="power-source-badge"]');
    if (srcBadgeEl) {
      srcBadgeEl.textContent = srcInfo.badgeText;
      srcBadgeEl.className =
        t.power_source === "AcFull"
          ? "badge badge--cool"
          : t.power_source === "Battery"
            ? "badge badge--sage"
            : "badge badge--warm";
    }

    const lowWattage = t.charger_low_wattage === true;
    this.root
      .querySelector<HTMLElement>('[data-el="power-low-wattage-badge"]')
      ?.classList.toggle("hidden", !lowWattage);

    if (t.cpu_package_w === null && t.gpu_w === null) {
      this.updateHalfDial(0, "--", "Waiting for power readings");
    } else {
      const totalW = Math.max(0, (t.cpu_package_w ?? 0) + (t.gpu_w ?? 0));
      const ratio = totalW / srcInfo.dialMaxW;
      this.updateHalfDial(ratio, String(Math.round(totalW)), srcInfo.headroomNote(totalW));
    }

    // 2. Accordion Pods (never reset this.openPod or overwrite dirty drafts)
    const cpuUnsupported = Boolean(state.capabilities && !state.capabilities.soft_limits_cpu);
    const gpuUnsupported = Boolean(state.capabilities && !state.capabilities.soft_limits_gpu);
    const pl1Input = this.root.querySelector<HTMLInputElement>('[data-el="cpu-pl1-slider"]');
    const pl2Input = this.root.querySelector<HTMLInputElement>('[data-el="cpu-pl2-slider"]');
    const gpuInput = this.root.querySelector<HTMLInputElement>('[data-el="gpu-w-slider"]');

    if (!this.cpuDraftDirty) {
      this.cpuPl1Draft = ds.soft_limits?.cpu_pl1_w ?? 40;
      this.cpuPl2Draft = ds.soft_limits?.cpu_pl2_w ?? 55;
      if (pl1Input) pl1Input.value = String(this.cpuPl1Draft);
      if (pl2Input) {
        pl2Input.min = String(this.cpuPl1Draft);
        pl2Input.value = String(this.cpuPl2Draft);
      }
      this.syncCpuDraftReadouts();
    }

    if (!this.gpuDraftDirty) {
      this.gpuDraftW = ds.soft_limits?.gpu_w ?? 80;
      if (gpuInput) gpuInput.value = String(this.gpuDraftW);
      this.syncGpuDraftReadouts();
    }

    const cpuSummary = ds.soft_limits
      ? `${ds.soft_limits.cpu_pl1_w}/${ds.soft_limits.cpu_pl2_w} W`
      : "Auto";
    this.setText('[data-el="pod-cpu-summary"]', cpuSummary);
    this.setPodTicks(
      "cpu",
      ds.soft_limits ? Math.max(1, Math.round(((ds.soft_limits.cpu_pl2_w - 5) / 110) * POD_TICK_COUNT)) : 2
    );
    const cpuStatusBadge = this.root.querySelector<HTMLElement>('[data-el="cpu-status-badge"]');
    if (cpuStatusBadge) {
      cpuStatusBadge.textContent = ds.soft_limits ? "Active" : "Auto";
      cpuStatusBadge.className = ds.soft_limits ? "badge badge--sage" : "badge badge--neutral";
    }

    const gpuCap = ds.soft_limits?.gpu_w ?? null;
    this.setText('[data-el="pod-gpu-summary"]', gpuCap !== null ? `${gpuCap} W` : "Auto");
    this.setPodTicks(
      "gpu",
      gpuCap !== null ? Math.max(1, Math.round(((gpuCap - 40) / 100) * POD_TICK_COUNT)) : 2
    );
    const gpuStatusBadge = this.root.querySelector<HTMLElement>('[data-el="gpu-status-badge"]');
    if (gpuStatusBadge) {
      gpuStatusBadge.textContent = gpuCap !== null ? "Active" : "Auto";
      gpuStatusBadge.className = gpuCap !== null ? "badge badge--sage" : "badge badge--neutral";
    }

    if (cpuUnsupported) {
      if (pl1Input) pl1Input.disabled = true;
      if (pl2Input) pl2Input.disabled = true;
      this.root
        .querySelectorAll<HTMLButtonElement>(
          '[data-action="apply-cpu"], [data-action="reset-cpu"]'
        )
        .forEach((btn) => {
          btn.disabled = true;
        });
    }

    if (gpuUnsupported) {
      if (gpuInput) gpuInput.disabled = true;
      this.root
        .querySelectorAll<HTMLButtonElement>(
          '[data-action="apply-gpu"], [data-action="reset-gpu"]'
        )
        .forEach((btn) => {
          btn.disabled = true;
        });
    }

    // Graphics Mode selector (capability-gated)
    const gpuModeSupported = Boolean(state.capabilities?.gpu_mode);
    const gpuModeSection = this.root.querySelector<HTMLElement>('[data-el="gpu-mode-section"]');
    if (gpuModeSection) {
      gpuModeSection.classList.toggle("hidden", !gpuModeSupported);
    }
    this.setText('[data-el="gpu-mode-val"]', humanGpuMode(ds.gpu_mode));
    this.root.querySelectorAll<HTMLButtonElement>("[data-gpu-mode]").forEach((btn) => {
      const m = btn.dataset.gpuMode as GpuWorkingMode;
      const active = ds.gpu_mode === m;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
      btn.disabled = !gpuModeSupported;
    });

    // dGPU Status row
    const dgpu = ds.dgpu_status;
    const dgpuInfo = humanDgpuState(dgpu?.state ?? "NotPresent");
    const dgpuBadge = this.root.querySelector<HTMLElement>('[data-el="dgpu-state-badge"]');
    if (dgpuBadge) {
      if (dgpuBadge.textContent !== dgpuInfo.label) {
        dgpuBadge.textContent = dgpuInfo.label;
      }
      dgpuBadge.className = `badge badge--${dgpuInfo.tone}`;
    }

    const dgpuActive = dgpu?.state === "Active";
    const dgpuSleepBtn = this.root.querySelector<HTMLButtonElement>(
      '[data-action="deactivate-dgpu"]'
    );
    if (dgpuSleepBtn) {
      const canDeactivate = dgpuActive && (state.capabilities?.dgpu_control ?? true);
      dgpuSleepBtn.classList.toggle("hidden", !dgpuActive);
      dgpuSleepBtn.disabled = !canDeactivate;
    }

    const dgpuHintEl = this.root.querySelector<HTMLElement>('[data-el="dgpu-hint"]');
    if (dgpuHintEl) {
      dgpuHintEl.classList.toggle("hidden", !dgpuActive);
    }

    const dgpuProcsEl = this.root.querySelector<HTMLElement>('[data-el="dgpu-procs"]');
    if (dgpuProcsEl) {
      const names = (dgpu?.active_processes ?? [])
        .map((p) => p.name.trim())
        .filter((n) => n.length > 0);
      if (dgpuActive && names.length > 0) {
        const nextText = `Active apps: ${names.slice(0, 4).join(", ")}${
          names.length > 4 ? ` +${names.length - 4} more` : ""
        }`;
        if (dgpuProcsEl.textContent !== nextText) {
          dgpuProcsEl.textContent = nextText;
        }
        dgpuProcsEl.classList.remove("hidden");
      } else {
        dgpuProcsEl.classList.add("hidden");
      }
    }

    // Battery Care pod
    const batteryLabel = ds.toggles.conservation
      ? "60% Cap"
      : ds.toggles.rapid_charge
        ? "Fast"
        : "Standard";
    this.setText('[data-el="pod-battery-summary"]', batteryLabel);
    this.setPodTicks(
      "battery",
      ds.toggles.conservation ? 4 : ds.toggles.rapid_charge ? 6 : 2
    );

    this.root
      .querySelector<HTMLElement>('[data-el="bat-low-wattage-note"]')
      ?.classList.toggle("hidden", !lowWattage);

    const consSwitch = this.root.querySelector<HTMLInputElement>(
      '[data-toggle-switch="Conservation"]'
    );
    const rapidSwitch = this.root.querySelector<HTMLInputElement>(
      '[data-toggle-switch="RapidCharge"]'
    );
    if (consSwitch) {
      consSwitch.checked = ds.toggles.conservation;
      consSwitch.disabled = Boolean(state.capabilities && !state.capabilities.conservation);
    }
    if (rapidSwitch) {
      rapidSwitch.checked = ds.toggles.rapid_charge;
      rapidSwitch.disabled = Boolean(state.capabilities && !state.capabilities.rapid_charge);
    }

    const hasHealth = this.setPodKv(
      '[data-el="bat-row-health"]',
      '[data-el="bat-val-health"]',
      formatBatteryHealth(t)
    );
    const hasCycles = this.setPodKv(
      '[data-el="bat-row-cycles"]',
      '[data-el="bat-val-cycles"]',
      t.battery_cycle_count !== null && Number.isFinite(t.battery_cycle_count)
        ? `${t.battery_cycle_count} cycles`
        : null
    );
    const hasRemaining = this.setPodKv(
      '[data-el="bat-row-remaining"]',
      '[data-el="bat-val-remaining"]',
      t.battery_time_remaining_mins !== null && Number.isFinite(t.battery_time_remaining_mins)
        ? formatDurationMins(t.battery_time_remaining_mins)
        : null
    );
    const hasSince = this.setPodKv(
      '[data-el="bat-row-since"]',
      '[data-el="bat-val-since"]',
      t.on_battery_since_ms !== null && Number.isFinite(t.on_battery_since_ms)
        ? formatClockTime(t.on_battery_since_ms)
        : null
    );
    const hasDrain = this.setPodKv(
      '[data-el="bat-row-drain"]',
      '[data-el="bat-val-drain"]',
      formatDrainRange(t.battery_min_discharge_w, t.battery_max_discharge_w)
    );
    this.root
      .querySelector<HTMLElement>('[data-el="bat-stats-section"]')
      ?.classList.toggle(
        "hidden",
        !(hasHealth || hasCycles || hasRemaining || hasSince || hasDrain)
      );

    // Keyboard Light pod
    const kbdLabel = humanKeyboardLight(ds.keyboard_backlight);
    this.setText('[data-el="pod-kbd-summary"]', kbdLabel);
    this.setPodTicks(
      "kbd",
      ds.keyboard_backlight === "High" ? 6 : ds.keyboard_backlight === "Low" ? 3 : 0
    );
    const kbdSentence =
      ds.keyboard_backlight === "Off"
        ? "Keyboard light is off"
        : ds.keyboard_backlight === "Low"
          ? "Keyboard light is dim"
          : "Keyboard light is bright";
    this.setText('[data-el="kbd-status-text"]', kbdSentence);

    const kbdUnsupported = Boolean(state.capabilities && !state.capabilities.keyboard_backlight);
    this.root.querySelectorAll<HTMLButtonElement>("[data-kbd]").forEach((btn) => {
      const level = btn.dataset.kbd as KeyboardBacklight;
      const active = level === ds.keyboard_backlight;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
      btn.disabled = kbdUnsupported;
    });

    // 3. Center Radial Mode Hub
    const presetTrigger = this.root.querySelector<HTMLButtonElement>('[data-el="preset-trigger"]');
    if (presetTrigger) {
      presetTrigger.textContent = ds.active_preset
        ? humanPresetName(ds.active_preset)
        : "+ Switch Preset";
    }
    this.root.querySelectorAll<HTMLButtonElement>("[data-preset]").forEach((btn) => {
      const active = (btn.dataset.preset as PresetId) === ds.active_preset;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });

    const modeInfo = humanPowerMode(t.power_mode);
    this.setText('[data-el="mode-title"]', modeInfo.title);
    this.setText('[data-el="mode-summary"]', modeInfo.summary);

    let blockedMessage: string | null = null;
    for (const mode of MODES) {
      const btn = this.root.querySelector<HTMLButtonElement>(`[data-mode="${mode}"]`);
      if (!btn) continue;
      const reason = powerModeBlockReason(
        mode,
        t.power_source,
        state.config,
        state.capabilities
      );
      const isActive = t.power_mode === mode;
      const isBlocked = reason !== null;

      btn.classList.toggle("mode-arc-tab--active", isActive);
      btn.classList.toggle("mode-arc-tab--locked", isBlocked);
      btn.setAttribute("aria-pressed", String(isActive));
      btn.disabled = isBlocked;

      if (reason) {
        btn.title = reason;
        if (mode === "Custom" || !blockedMessage) {
          blockedMessage = reason;
        }
      } else {
        btn.removeAttribute("title");
      }

      if (mode === "Custom") {
        this.root
          .querySelector<HTMLElement>('[data-el="custom-lock-icon"]')
          ?.classList.toggle("hidden", !isBlocked);
      }
    }

    const policyNote = this.root.querySelector<HTMLElement>('[data-el="mode-policy-note"]');
    if (policyNote) {
      if (blockedMessage) {
        policyNote.textContent = blockedMessage;
        policyNote.classList.remove("hidden");
      } else {
        policyNote.textContent = "";
        policyNote.classList.add("hidden");
      }
    }

    this.setText('[data-el="sat-fan1"]', `${t.fan1_rpm} RPM`);
    this.setText('[data-el="sat-fan2"]', `${t.fan2_rpm} RPM`);

    // 4. Right Sage Trend Card
    const headroom = Math.max(0, Math.round(95 - t.cpu_temp_c));
    this.setText('[data-el="sage-headroom"]', String(headroom));

    const guard = humanThermalGuard(
      ds.thermal_guard_step,
      t.cpu_temp_c,
      t.gpu_temp_c,
      state.config?.thermal_guard.step_w
    );
    this.setText('[data-el="sage-callout-title"]', guard.pill);
    this.setText('[data-el="sage-callout-body"]', guard.summary);

    const tone = humanThermalTone(t.cpu_temp_c, t.gpu_temp_c);
    const shouldSwitchQuiet =
      t.power_mode !== "Quiet" && (tone !== "cool" || t.power_mode === "Performance");
    this.setText(
      '[data-el="sage-cta"]',
      shouldSwitchQuiet ? "Switch to Quiet Mode" : "Tune Cooling Curve"
    );
  }
}
