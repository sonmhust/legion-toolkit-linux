import { svgEl } from "./dom.ts";

export type ToastKind = "success" | "warn" | "error";

const TOAST_CONTAINER_ID = "legion-toast-stack";
const TOAST_DISMISS_MS = 3500;
const TOAST_MAX_ITEMS = 3;

function createToastIconSvg(kind: ToastKind): SVGSVGElement {
  const attrs = {
    class: "legion-toast__icon",
    viewBox: "0 0 20 20",
    fill: "none",
    "aria-hidden": "true",
  };

  if (kind === "error") {
    return svgEl(
      "svg",
      attrs,
      svgEl("circle", { cx: 10, cy: 10, r: 8, stroke: "currentColor", "stroke-width": "1.8" }),
      svgEl("path", {
        d: "M7.2 7.2l5.6 5.6M12.8 7.2l-5.6 5.6",
        stroke: "currentColor",
        "stroke-width": "1.8",
        "stroke-linecap": "round",
      })
    );
  }
  if (kind === "warn") {
    return svgEl(
      "svg",
      attrs,
      svgEl("path", {
        d: "M10 3.2L17.6 16.5H2.4L10 3.2Z",
        stroke: "currentColor",
        "stroke-width": "1.8",
        "stroke-linejoin": "round",
      }),
      svgEl("path", {
        d: "M10 8v4M10 14.3h.01",
        stroke: "currentColor",
        "stroke-width": "1.8",
        "stroke-linecap": "round",
      })
    );
  }
  return svgEl(
    "svg",
    attrs,
    svgEl("circle", { cx: 10, cy: 10, r: 8, stroke: "currentColor", "stroke-width": "1.8" }),
    svgEl("path", {
      d: "M6.6 10.2l2.3 2.3 4.6-4.8",
      stroke: "currentColor",
      "stroke-width": "1.9",
      "stroke-linecap": "round",
      "stroke-linejoin": "round",
    })
  );
}

function getOrCreateContainer(): HTMLElement {
  let el = document.getElementById(TOAST_CONTAINER_ID);
  if (!el) {
    el = document.createElement("div");
    el.id = TOAST_CONTAINER_ID;
    el.className = "legion-toast-stack";
    el.setAttribute("role", "status");
    el.setAttribute("aria-live", "polite");
    document.body.appendChild(el);
  }
  return el;
}

export function showToast(message: string, kind: ToastKind = "success"): void {
  if (typeof document === "undefined") return;
  const container = getOrCreateContainer();

  while (container.children.length >= TOAST_MAX_ITEMS) {
    container.firstElementChild?.remove();
  }

  const toast = document.createElement("button");
  toast.type = "button";
  toast.className = `legion-toast legion-toast--${kind}`;
  toast.setAttribute("aria-label", `${message} (click to dismiss)`);

  const msgEl = document.createElement("span");
  msgEl.className = "legion-toast__msg";
  msgEl.textContent = message;

  toast.append(createToastIconSvg(kind), msgEl);
  container.appendChild(toast);

  let dismissed = false;
  const dismiss = () => {
    if (dismissed) return;
    dismissed = true;
    window.clearTimeout(timer);
    toast.classList.add("legion-toast--leaving");
    window.setTimeout(() => toast.remove(), 180);
  };

  const timer = window.setTimeout(dismiss, TOAST_DISMISS_MS);
  toast.addEventListener("click", dismiss);
}
