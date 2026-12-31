import type { HardwareProfile } from "./bindings";

const SVG_NS = "http://www.w3.org/2000/svg";

export type DomChild = Node | string | number | null | undefined | false;
export type DomAttrValue =
  | string
  | number
  | boolean
  | null
  | undefined
  | ((ev: never) => void);
export type DomAttrs = Record<string, DomAttrValue>;

function applySingleAttr(elem: Element, key: string, val: DomAttrValue): void {
  if (val === null || val === undefined || val === false) return;

  if (typeof val === "function") {
    if (key.startsWith("on") && key.length > 2) {
      elem.addEventListener(key.slice(2).toLowerCase(), val as EventListener);
    }
    return;
  }

  if (val === true) {
    if (key === "checked" && "checked" in elem) {
      const inp = elem as HTMLInputElement;
      inp.defaultChecked = true;
      inp.checked = true;
      elem.setAttribute("checked", "");
      return;
    }
    if (key === "selected" && "selected" in elem) {
      const opt = elem as HTMLOptionElement;
      opt.defaultSelected = true;
      opt.selected = true;
      elem.setAttribute("selected", "");
      return;
    }
    if (key === "open" && "open" in elem) {
      (elem as HTMLDetailsElement).open = true;
      elem.setAttribute("open", "");
      return;
    }
    if (key === "disabled" && "disabled" in elem) {
      (elem as HTMLButtonElement).disabled = true;
      elem.setAttribute("disabled", "");
      return;
    }
    if (key === "hidden" && "hidden" in elem) {
      (elem as HTMLElement).hidden = true;
      elem.setAttribute("hidden", "");
      return;
    }
    elem.setAttribute(key, "");
    return;
  }

  const str = String(val);
  elem.setAttribute(key, str);
  if (key === "value" && "value" in elem) {
    (elem as HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement | HTMLOptionElement).value =
      str;
  }
}

function applyAttrs(elem: Element, attrs?: DomAttrs): void {
  if (!attrs) return;
  let deferredValue: DomAttrValue = undefined;
  let hasDeferredValue = false;

  for (const [key, val] of Object.entries(attrs)) {
    if (key === "value") {
      deferredValue = val;
      hasDeferredValue = true;
      continue;
    }
    applySingleAttr(elem, key, val);
  }

  if (hasDeferredValue) {
    applySingleAttr(elem, "value", deferredValue);
  }
}

function appendChildren(parent: Element, children: DomChild[]): void {
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    if (typeof child === "string" || typeof child === "number") {
      parent.appendChild(document.createTextNode(String(child)));
    } else {
      parent.appendChild(child);
    }
  }
}

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attrs?: DomAttrs,
  ...children: DomChild[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  applyAttrs(node, attrs);
  appendChildren(node, children);
  return node;
}

export function svgEl<K extends keyof SVGElementTagNameMap>(
  tag: K,
  attrs?: DomAttrs,
  ...children: DomChild[]
): SVGElementTagNameMap[K] {
  const node = document.createElementNS(SVG_NS, tag);
  applyAttrs(node, attrs);
  appendChildren(node, children);
  return node;
}

export function noteCallout(text: string, warn = false): HTMLDivElement {
  return el("div", { class: warn ? "note-callout note-callout--warn" : "note-callout" }, text);
}

/**
 * Renders a plain-language `(i)` tooltip badge for advanced/technical controls.
 */
function positionTooltip(
  trigger: HTMLElement,
  pop: HTMLElement,
  preferDown: boolean
): void {
  if (typeof window === "undefined") return;
  const rect = trigger.getBoundingClientRect();
  const popWidth = pop.offsetWidth || 264;
  const popHeight = pop.offsetHeight || 68;
  const margin = 10;

  let top: number;
  if (preferDown) {
    top = rect.bottom + 8;
    if (top + popHeight + margin > window.innerHeight) {
      top = Math.max(margin, rect.top - popHeight - 8);
    }
  } else {
    top = rect.top - popHeight - 8;
    if (top < margin) {
      top = Math.min(window.innerHeight - popHeight - margin, rect.bottom + 8);
    }
  }

  let left = rect.left + rect.width / 2 - popWidth / 2;
  left = Math.max(margin, Math.min(Math.max(margin, window.innerWidth - popWidth - margin), left));

  pop.style.left = `${Math.round(left)}px`;
  pop.style.top = `${Math.round(top)}px`;
}

export function infoTip(
  text: string,
  pos: "default" | "down" | "down-right" | "right" = "default"
): HTMLSpanElement {
  const preferDown = pos === "down" || pos === "down-right";
  const icon = svgEl(
    "svg",
    {
      class: "info-tip__icon",
      width: 14,
      height: 14,
      viewBox: "0 0 16 16",
      fill: "none",
      "aria-hidden": "true",
    },
    svgEl("circle", {
      cx: 8,
      cy: 8,
      r: 6.4,
      stroke: "currentColor",
      "stroke-width": 1.35,
    }),
    svgEl("path", {
      d: "M8 7.3v3.5",
      stroke: "currentColor",
      "stroke-width": 1.4,
      "stroke-linecap": "round",
    }),
    svgEl("circle", {
      cx: 8,
      cy: 4.9,
      r: 0.85,
      fill: "currentColor",
    })
  );
  const pop = el("span", { class: "info-tip__pop", role: "tooltip" }, text);
  const trigger = el(
    "span",
    {
      class: "info-tip",
      tabindex: "0",
      role: "button",
      "aria-label": text,
    },
    icon,
    pop
  );
  const updatePos = () => positionTooltip(trigger, pop, preferDown);
  trigger.addEventListener("mouseenter", updatePos);
  trigger.addEventListener("focus", updatePos);
  return trigger;
}

/**
 * Applies a matte-white unavailable veil over a control/card/pod when
 * `profile.features[key]?.supported === false`. Returns true when supported.
 */
export function applyFeatureAvailability(
  target: HTMLElement | null,
  profile: HardwareProfile | null | undefined,
  key: string,
  fallbackLabel = "Unavailable on this hardware"
): boolean {
  if (!target) return true;
  const avail = profile?.features?.[key];
  const isUnsupported = avail !== undefined && avail.supported === false;
  const existingVeil =
    typeof target.querySelector === "function"
      ? target.querySelector<HTMLElement>(':scope > .feature-unavailable__veil')
      : null;

  if (!isUnsupported) {
    target.classList?.remove("feature-unavailable");
    existingVeil?.remove?.();
    if (typeof target.removeAttribute === "function") {
      target.removeAttribute("aria-disabled");
    }
    return true;
  }

  target.classList?.add("feature-unavailable");
  if (typeof target.setAttribute === "function") {
    target.setAttribute("aria-disabled", "true");
  }
  const reason = avail.reason?.trim() || "";
  if (existingVeil) {
    const pillEl = existingVeil.querySelector<HTMLElement>(".feature-unavailable__pill");
    if (pillEl && pillEl.textContent !== fallbackLabel) {
      pillEl.textContent = fallbackLabel;
    }
    const reasonEl = existingVeil.querySelector<HTMLElement>(".feature-unavailable__reason");
    if (reasonEl) {
      if (reasonEl.textContent !== reason) {
        reasonEl.textContent = reason;
      }
      reasonEl.classList.toggle("hidden", reason.length === 0);
    } else if (reason) {
      existingVeil.appendChild(el("span", { class: "feature-unavailable__reason" }, reason));
    }
    existingVeil.setAttribute("title", reason || fallbackLabel);
    return false;
  }

  const veil = el(
    "div",
    {
      class: "feature-unavailable__veil",
      role: "status",
      "aria-live": "polite",
      title: reason || fallbackLabel,
    },
    el("span", { class: "feature-unavailable__pill" }, fallbackLabel),
    reason ? el("span", { class: "feature-unavailable__reason" }, reason) : null
  );
  target.appendChild(veil);
  return false;
}

/**
 * Mounts a compile-time static trusted HTML layout skeleton into a container
 * via DOMParser + importNode. Never pass interpolated dynamic data here.
 */
export function mountStaticHtml(container: HTMLElement, staticMarkup: string): void {
  const doc = new DOMParser().parseFromString(staticMarkup, "text/html");
  const nodes = Array.from(doc.body.childNodes, (node) => document.importNode(node, true));
  container.replaceChildren(...nodes);
}
