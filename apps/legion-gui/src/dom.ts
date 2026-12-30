const SVG_NS = "http://www.w3.org/2000/svg";

export type DomChild = Node | string | number | null | undefined | false;
export type DomAttrValue = string | number | boolean | null | undefined;
export type DomAttrs = Record<string, DomAttrValue>;

function applySingleAttr(elem: Element, key: string, val: DomAttrValue): void {
  if (val === null || val === undefined || val === false) return;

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
 * Mounts a compile-time static trusted HTML layout skeleton into a container
 * via DOMParser + importNode. Never pass interpolated dynamic data here.
 */
export function mountStaticHtml(container: HTMLElement, staticMarkup: string): void {
  const doc = new DOMParser().parseFromString(staticMarkup, "text/html");
  const nodes = Array.from(doc.body.childNodes, (node) => document.importNode(node, true));
  container.replaceChildren(...nodes);
}
