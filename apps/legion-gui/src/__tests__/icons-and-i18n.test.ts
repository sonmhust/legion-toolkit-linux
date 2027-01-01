import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, it } from "node:test";
import { getLanguage, setLanguage, t } from "../i18n/index.ts";
import { rowIconBadge, type RowIconName } from "../icons.ts";
import { applyThemeToDocument } from "../views/settings.ts";

class MiniNode {
  nodeName: string;
  namespaceURI: string | null;
  attributes = new Map<string, string>();
  children: MiniNode[] = [];
  textContent = "";
  lang = "";

  constructor(nodeName: string, namespaceURI: string | null = null) {
    this.nodeName = nodeName;
    this.namespaceURI = namespaceURI;
  }

  setAttribute(name: string, val: string): void {
    this.attributes.set(name, val);
  }

  getAttribute(name: string): string | null {
    return this.attributes.get(name) ?? null;
  }

  appendChild(child: MiniNode): MiniNode {
    this.children.push(child);
    return child;
  }
}

function flattenKeys(obj: Record<string, unknown>, prefix = ""): string[] {
  const keys: string[] = [];
  for (const [k, v] of Object.entries(obj)) {
    const full = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === "object" && !Array.isArray(v)) {
      keys.push(...flattenKeys(v as Record<string, unknown>, full));
    } else {
      keys.push(full);
    }
  }
  return keys.sort();
}

const ALL_ICON_NAMES: RowIconName[] = [
  "batteryShield",
  "bolt",
  "refresh",
  "keyboard",
  "usb",
  "lock",
  "cpu",
  "gauge",
  "wifi",
  "chip",
  "activity",
  "power",
  "tray",
  "palette",
  "bell",
  "sliders",
  "disk",
  "spark",
];

describe("icons, i18n, and theme helpers", () => {
  const origDocument = globalThis.document;

  afterEach(() => {
    setLanguage("Vi");
    if (origDocument === undefined) {
      delete (globalThis as Record<string, unknown>).document;
    } else {
      globalThis.document = origDocument;
    }
  });

  it("renders every RowIconName inside a row-icon-badge SVG wrapper", () => {
    (globalThis as Record<string, unknown>).document = {
      createElement: (tag: string) => new MiniNode(tag.toUpperCase()),
      createElementNS: (ns: string, tag: string) => new MiniNode(tag, ns),
      createTextNode: (text: string) => {
        const n = new MiniNode("#text");
        n.textContent = text;
        return n;
      },
    };

    for (const name of ALL_ICON_NAMES) {
      const badge = rowIconBadge(name) as unknown as MiniNode;
      assert.equal(badge.getAttribute("class"), "row-icon-badge");
      assert.equal(badge.children.length, 1);
      const svg = badge.children[0];
      assert.equal(svg.nodeName, "svg");
      assert.equal(svg.namespaceURI, "http://www.w3.org/2000/svg");
      assert.ok(svg.children.length >= 1, `icon '${name}' should contain SVG primitives`);
    }
  });

  it("translates keys, interpolates params, and keeps vi.json/en.json key parity", () => {
    const docEl = new MiniNode("HTML");
    (globalThis as Record<string, unknown>).document = { documentElement: docEl };

    setLanguage("En");
    assert.equal(getLanguage(), "En");
    assert.equal(docEl.lang, "en");
    assert.equal(t("telemetry.gpuSidebarOff"), "Sleeping");
    assert.equal(t("overview.batteryHealth", { pct: "89.8" }), "Health 89.8%");
    assert.equal(t("nonexistent.missing.key"), "nonexistent.missing.key");

    setLanguage("Vi");
    assert.equal(getLanguage(), "Vi");
    assert.equal(docEl.lang, "vi");
    assert.equal(t("telemetry.gpuSidebarOff"), "Đang nghỉ");

    const viPath = path.resolve("src/i18n/vi.json");
    const enPath = path.resolve("src/i18n/en.json");
    const viKeys = flattenKeys(JSON.parse(fs.readFileSync(viPath, "utf8")) as Record<string, unknown>);
    const enKeys = flattenKeys(JSON.parse(fs.readFileSync(enPath, "utf8")) as Record<string, unknown>);
    assert.deepEqual(viKeys, enKeys);
  });

  it("maps UiTheme values to data-theme attributes without nested ternaries", () => {
    const docEl = new MiniNode("HTML");
    (globalThis as Record<string, unknown>).document = { documentElement: docEl };

    applyThemeToDocument("Light");
    assert.equal(docEl.getAttribute("data-theme"), "light");
    applyThemeToDocument("System");
    assert.equal(docEl.getAttribute("data-theme"), "system");
    applyThemeToDocument("Dark");
    assert.equal(docEl.getAttribute("data-theme"), "dark");
  });
});
