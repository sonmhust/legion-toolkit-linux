import type { UiLanguage } from "../bindings";
import en from "./en.json" with { type: "json" };
import vi from "./vi.json" with { type: "json" };

export type LocaleDict = typeof vi;

const DICTS: Record<UiLanguage, LocaleDict> = {
  Vi: vi,
  En: en,
};

let currentLanguage: UiLanguage = "Vi";

export function getLanguage(): UiLanguage {
  return currentLanguage;
}

export function setLanguage(lang: UiLanguage): void {
  currentLanguage = lang in DICTS ? lang : "Vi";
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.lang = currentLanguage === "Vi" ? "vi" : "en";
  }
}

export function getDict(): LocaleDict {
  return DICTS[currentLanguage];
}

export function t(key: string, params?: Record<string, string | number>): string {
  const parts = key.split(".");
  let node: unknown = DICTS[currentLanguage];
  for (const part of parts) {
    if (node && typeof node === "object" && part in node) {
      node = (node as Record<string, unknown>)[part];
    } else {
      node = undefined;
      break;
    }
  }

  let text = typeof node === "string" ? node : key;
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      text = text.split(`{${k}}`).join(String(v));
    }
  }
  return text;
}
