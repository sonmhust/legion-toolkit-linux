import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, it } from "node:test";
import type { AppConfig, FanCurve, FanCurvePoint, HardwareProfile } from "../bindings";
import { applyFeatureAvailability, el, noteCallout, svgEl } from "../dom.ts";
import { store } from "../store.ts";
import { showToast } from "../toast.ts";
import {
  automationComparableSlice,
  buildRecommendedAutomationRules,
  defaultActionForKind,
  defaultTriggerForKind,
  toggleStateFromDevice,
} from "../views/automation.ts";
import {
  buildHalfDialArcPath,
  buildHalfDialWedgePath,
  buildSmoothCurvePaths,
} from "../views/dashboard.ts";
import { DebugView } from "../views/debug.ts";
import {
  buildSmoothBezierPath,
  chargerWattageForPreset,
  validateFanCurveDraft,
} from "../views/tuning.ts";

class FakeNode {
  nodeName: string;
  namespaceURI: string | null;
  attributes = new Map<string, string>();
  children: FakeNode[] = [];
  textContent = "";
  value = "";
  checked = false;
  defaultChecked = false;
  selected = false;
  defaultSelected = false;
  disabled = false;
  hidden = false;
  open = false;

  constructor(nodeName: string, namespaceURI: string | null = null) {
    this.nodeName = nodeName;
    this.namespaceURI = namespaceURI;
  }

  setAttribute(name: string, val: string): void {
    this.attributes.set(name, val);
  }

  removeAttribute(name: string): void {
    this.attributes.delete(name);
  }

  getAttribute(name: string): string | null {
    return this.attributes.get(name) ?? null;
  }

  appendChild(child: FakeNode): FakeNode {
    this.children.push(child);
    return child;
  }

  private classes = new Set<string>();
  classList = {
    add: (cls: string) => this.classes.add(cls),
    remove: (cls: string) => this.classes.delete(cls),
    contains: (cls: string) => this.classes.has(cls),
    toggle: (cls: string, force?: boolean) => {
      const next = force === undefined ? !this.classes.has(cls) : force;
      if (next) this.classes.add(cls);
      else this.classes.delete(cls);
      return next;
    },
  };

  querySelector(selector: string): FakeNode | null {
    if (selector.includes(".feature-unavailable__veil")) {
      return (
        this.children.find((c) => c.getAttribute("class") === "feature-unavailable__veil") ?? null
      );
    }
    return null;
  }

  remove(): void {
    // No-op in minimal FakeNode.
  }
}

function makePoint(overrides: Partial<FanCurvePoint> = {}): FanCurvePoint {
  return {
    fan1_rpm: 2000,
    fan2_rpm: 2200,
    cpu_min_c: 40,
    cpu_max_c: 60,
    gpu_min_c: 40,
    gpu_max_c: 60,
    ic_min_c: 35,
    ic_max_c: 55,
    accel: 3,
    decel: 3,
    ...overrides,
  };
}

describe("dom, toast, and view helpers", () => {
  const origDocument = globalThis.document;

  afterEach(() => {
    if (origDocument === undefined) {
      delete (globalThis as Record<string, unknown>).document;
    } else {
      globalThis.document = origDocument;
    }
  });

  it("builds safe DOM and SVG elements without HTML parsing", () => {
    const fakeDoc = {
      createElement: (tag: string) => new FakeNode(tag.toUpperCase()),
      createElementNS: (ns: string, tag: string) => new FakeNode(tag, ns),
      createTextNode: (text: string) => {
        const t = new FakeNode("#text");
        t.textContent = text;
        return t;
      },
    };
    (globalThis as Record<string, unknown>).document = fakeDoc;

    const callout = noteCallout("<img src=x onerror=alert(1)>", true) as unknown as FakeNode;
    assert.equal(callout.getAttribute("class"), "note-callout note-callout--warn");
    assert.equal(callout.children.length, 1);
    assert.equal(callout.children[0].nodeName, "#text");
    assert.equal(callout.children[0].textContent, "<img src=x onerror=alert(1)>");

    const range = el("input", {
      type: "range",
      value: 110,
      min: 5,
      max: 115,
      disabled: true,
    }) as unknown as FakeNode;
    assert.equal(range.getAttribute("min"), "5");
    assert.equal(range.getAttribute("max"), "115");
    assert.equal(range.value, "110");
    assert.equal(range.disabled, true);

    const circle = svgEl("circle", { cx: 10, cy: 10, r: 5 }) as unknown as FakeNode;
    assert.equal(circle.namespaceURI, "http://www.w3.org/2000/svg");
    assert.equal(circle.getAttribute("r"), "5");
  });

  it("handles showToast safely when document is unavailable", () => {
    delete (globalThis as Record<string, unknown>).document;
    showToast("No-op outside browser", "success");
    assert.ok(true);
  });

  it("generates dashboard dial and smooth trend SVG paths", () => {
    assert.equal(buildHalfDialWedgePath(0), "");
    assert.match(buildHalfDialWedgePath(0.5), /^M .* Z$/);
    assert.equal(buildHalfDialArcPath(0), "");
    assert.match(buildHalfDialArcPath(1), /^M .* A 90 90/);

    assert.deepEqual(buildSmoothCurvePaths([], 16, 100), { lineD: "", areaD: "" });
    const single = buildSmoothCurvePaths([{ x: 100, y: 50 }], 16, 100);
    assert.match(single.lineD, /^M 32 50\.0 L 250 50\.0$/);

    const multi = buildSmoothCurvePaths(
      [
        { x: 32, y: 90 },
        { x: 140, y: 40 },
        { x: 250, y: 60 },
      ],
      16,
      100
    );
    assert.match(multi.lineD, /C /);
    assert.match(multi.areaD, /Z$/);
  });

  it("validates tuning fan curves and computes preset wattages", () => {
    assert.equal(chargerWattageForPreset("Full300W"), 300);
    assert.equal(chargerWattageForPreset("Soft170W"), 170);
    assert.equal(chargerWattageForPreset("BatterySaver"), null);

    const validCurve: FanCurve = {
      points: [
        makePoint({ fan1_rpm: 1500, fan2_rpm: 1500, cpu_max_c: 55, gpu_max_c: 55, ic_max_c: 50 }),
        makePoint({ fan1_rpm: 4500, fan2_rpm: 4500, cpu_max_c: 127, gpu_max_c: 127, ic_max_c: 127 }),
      ],
    };
    assert.equal(validateFanCurveDraft(validCurve), null);
    assert.equal(validateFanCurveDraft(null), null);

    assert.match(validateFanCurveDraft({ points: [] }) ?? "", /1 to 10 points/);
    assert.match(
      validateFanCurveDraft({ points: [makePoint({ accel: 1, cpu_max_c: 127, gpu_max_c: 127, ic_max_c: 127 })] }) ?? "",
      /accel and decel/
    );
    assert.match(
      validateFanCurveDraft({
        points: [
          makePoint({ fan1_rpm: 3000, cpu_max_c: 55, gpu_max_c: 55, ic_max_c: 50 }),
          makePoint({ fan1_rpm: 2000, cpu_max_c: 127, gpu_max_c: 127, ic_max_c: 127 }),
        ],
      }) ?? "",
      /fan speeds cannot drop/
    );
    assert.match(
      validateFanCurveDraft({ points: [makePoint({ cpu_max_c: 100, gpu_max_c: 127, ic_max_c: 127 })] }) ?? "",
      /127°C/
    );

    assert.equal(buildSmoothBezierPath([], 0, 100), "");
    assert.match(
      buildSmoothBezierPath(
        [
          { x: 0, y: 100 },
          { x: 50, y: 50 },
          { x: 100, y: 20 },
        ],
        0,
        100
      ),
      /^M 0\.0 100\.0 C /
    );
  });

  it("constructs default automation triggers/actions and reads device toggles", () => {
    assert.deepEqual(defaultTriggerForKind("BatteryPercentBelow"), {
      BatteryPercentBelow: { threshold: 25 },
    });
    assert.equal(defaultTriggerForKind("OnResume"), "OnResume");
    assert.deepEqual(defaultActionForKind("PowerMode", null, true), {
      PowerMode: { mode: "Balanced" },
    });
    assert.deepEqual(defaultActionForKind("PowerMode", null, false), {
      PowerMode: { mode: "Quiet" },
    });
    assert.equal(defaultActionForKind("DeactivateGpu", null, false), "DeactivateGpu");
    assert.equal(defaultActionForKind("ApplyPowerOptimizer", null, true), "ApplyPowerOptimizer");
    assert.deepEqual(defaultActionForKind("SetRuntimeGpuMode", null, true), {
      SetRuntimeGpuMode: { mode: "Hybrid" },
    });
    assert.deepEqual(defaultActionForKind("SetRuntimeGpuMode", null, false), {
      SetRuntimeGpuMode: { mode: "IntegratedOnly" },
    });

    const recommended = buildRecommendedAutomationRules();
    assert.equal(recommended.length, 2);
    assert.equal(recommended[0].id, "ac_connected");
    assert.equal(recommended[1].id, "battery_disconnected");
    const acDelays = recommended[0].actions
      .filter((a): a is { Delay: { ms: number } } => typeof a === "object" && "Delay" in a)
      .map((a) => a.Delay.ms);
    const batDelays = recommended[1].actions
      .filter((a): a is { Delay: { ms: number } } => typeof a === "object" && "Delay" in a)
      .map((a) => a.Delay.ms);
    assert.deepEqual(acDelays, [300, 300, 800, 300]);
    assert.deepEqual(batDelays, [400, 300, 300, 800, 300]);
    assert.equal(toggleStateFromDevice(store.getState(), "Conservation"), false);

    const cfg = {
      allow_performance_on_battery: false,
      allow_custom_on_low_wattage: true,
      auto_switch_preset: true,
      auto_switch_refresh_rate: true,
      power_source_debounce_ms: 1500,
      telemetry_active_interval_ms: 1000,
      telemetry_idle_interval_ms: 5000,
      thermal_guard: { enabled: true },
      automation: { enabled: true, rules: [] },
      quick_actions: [],
      notifications: { enabled: true },
      presets: [],
    } as unknown as AppConfig;
    const slice = automationComparableSlice(cfg);
    assert.equal(slice.allow_custom_on_low_wattage, true);
    assert.equal("presets" in slice, false);
  });

  it("renders matte unavailable veil when hardware feature is unsupported", () => {
    const fakeDoc = {
      createElement: (tag: string) => new FakeNode(tag.toUpperCase()),
      createElementNS: (ns: string, tag: string) => new FakeNode(tag, ns),
      createTextNode: (text: string) => {
        const t = new FakeNode("#text");
        t.textContent = text;
        return t;
      },
    };
    (globalThis as Record<string, unknown>).document = fakeDoc;

    const host = new FakeNode("DIV");
    const profile = {
      features: {
        overdrive: { supported: false, reason: "Panel does not expose OverDrive" },
        conservation: { supported: true, reason: null },
      },
    } as unknown as HardwareProfile;

    assert.equal(applyFeatureAvailability(host as unknown as HTMLElement, profile, "conservation"), true);
    assert.equal(host.classList.contains("feature-unavailable"), false);

    assert.equal(applyFeatureAvailability(host as unknown as HTMLElement, profile, "overdrive"), false);
    assert.equal(host.classList.contains("feature-unavailable"), true);
    assert.equal(host.getAttribute("aria-disabled"), "true");
    const veil = host.querySelector(".feature-unavailable__veil");
    assert.ok(veil);
    assert.equal(veil.children[0].children[0].textContent, "Unavailable on this hardware");
    assert.equal(veil.children[1].children[0].textContent, "Panel does not expose OverDrive");

    // Re-applying is idempotent (no duplicate veil).
    applyFeatureAvailability(host as unknown as HTMLElement, profile, "overdrive");
    assert.equal(host.children.length, 1);

    // Clearing restores enabled state.
    const supportedProfile = {
      features: { overdrive: { supported: true, reason: null } },
    } as unknown as HardwareProfile;
    assert.equal(
      applyFeatureAvailability(host as unknown as HTMLElement, supportedProfile, "overdrive"),
      true
    );
    assert.equal(host.classList.contains("feature-unavailable"), false);
    assert.equal(host.getAttribute("aria-disabled"), null);
  });

  it("enforces LegionLinuxToolkit branding, zero backdrop-filter, and zero innerHTML invariants", () => {
    const guiRoot = path.resolve(import.meta.dirname, "../..");
    const indexHtml = fs.readFileSync(path.join(guiRoot, "index.html"), "utf8");
    assert.ok(indexHtml.includes("<title>LegionLinuxToolkit</title>"));
    assert.ok(indexHtml.includes("LEGIONLINUXTOOLKIT"));
    assert.ok(!indexHtml.includes("Legion Ctl"));

    const cssDir = path.join(guiRoot, "src/styles");
    const cssFiles = fs.readdirSync(cssDir).filter((f) => f.endsWith(".css"));
    let foundVeil = false;
    for (const file of cssFiles) {
      const content = fs.readFileSync(path.join(cssDir, file), "utf8");
      assert.equal(
        /backdrop-filter\s*:/i.test(content),
        false,
        `${file} must not contain backdrop-filter`
      );
      if (content.includes(".feature-unavailable__veil") && content.includes("rgba(248, 249, 247, 0.86)")) {
        foundVeil = true;
      }
    }
    assert.equal(foundVeil, true, "components.css must define matte white .feature-unavailable__veil");

    const tsFiles: string[] = [];
    const walk = (dir: string) => {
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          if (entry.name !== "bindings" && entry.name !== "__tests__") walk(full);
        } else if (entry.name.endsWith(".ts")) {
          tsFiles.push(full);
        }
      }
    };
    walk(path.join(guiRoot, "src"));
    for (const file of tsFiles) {
      const content = fs.readFileSync(file, "utf8");
      assert.equal(
        /\.innerHTML\s*=/.test(content),
        false,
        `${file} must not assign .innerHTML`
      );
    }
  });

  it("safely updates an unmounted DebugView without throwing", () => {
    const view = new DebugView();
    view.update(store.getState());
    assert.ok(true);
  });
});
