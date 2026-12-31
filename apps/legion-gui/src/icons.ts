import { el, svgEl } from "./dom.ts";

export type RowIconName =
  | "batteryShield"
  | "bolt"
  | "refresh"
  | "keyboard"
  | "usb"
  | "lock"
  | "cpu"
  | "gauge"
  | "wifi"
  | "chip"
  | "activity"
  | "power"
  | "tray"
  | "palette"
  | "bell"
  | "sliders"
  | "disk"
  | "spark";

function buildIconSvg(name: RowIconName): SVGSVGElement {
  const attrs = {
    width: 15,
    height: 15,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    "stroke-width": 1.75,
    "stroke-linecap": "round",
    "stroke-linejoin": "round",
    "aria-hidden": "true",
  };

  switch (name) {
    case "batteryShield":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M12 3l7 3v5c0 4.8-3 8.8-7 10-4-1.2-7-5.2-7-10V6l7-3Z" }),
        svgEl("path", { d: "M9.5 12.2l1.8 1.8 3.6-3.8" })
      );
    case "bolt":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M13 2L4.5 13H11l-1 9 8.5-11H12l1-9Z" })
      );
    case "refresh":
      return svgEl(
        "svg",
        attrs,
        svgEl("rect", { x: 2.5, y: 4, width: 19, height: 13, rx: 2 }),
        svgEl("path", { d: "M8.5 20h7M12 17v3" }),
        svgEl("path", { d: "M9.5 11.5l1.7-2 1.8 2 1.7-2" })
      );
    case "keyboard":
      return svgEl(
        "svg",
        attrs,
        svgEl("rect", { x: 2.5, y: 6, width: 19, height: 12, rx: 2 }),
        svgEl("path", { d: "M6.5 10h.01M10 10h.01M13.5 10h.01M17 10h.01M7.5 14h9" })
      );
    case "usb":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M12 3v14M12 3l-2.5 3h5L12 3Z" }),
        svgEl("circle", { cx: 12, cy: 19, r: 2 }),
        svgEl("path", { d: "M7 11v2a3 3 0 0 0 3 3h2M17 9v2a3 3 0 0 1-3 3h-2" })
      );
    case "lock":
      return svgEl(
        "svg",
        attrs,
        svgEl("rect", { x: 5, y: 11, width: 14, height: 9.5, rx: 2 }),
        svgEl("path", { d: "M8 11V8a4 4 0 1 1 8 0v3" })
      );
    case "cpu":
      return svgEl(
        "svg",
        attrs,
        svgEl("rect", { x: 6, y: 6, width: 12, height: 12, rx: 2 }),
        svgEl("rect", { x: 9.5, y: 9.5, width: 5, height: 5, rx: 0.8 }),
        svgEl("path", { d: "M9 2.5V6M15 2.5V6M9 18v3.5M15 18v3.5M2.5 9H6M2.5 15H6M18 9h3.5M18 15h3.5" })
      );
    case "gauge":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M4.5 16.5a8.5 8.5 0 1 1 15 0" }),
        svgEl("path", { d: "M12 13l4-4" }),
        svgEl("circle", { cx: 12, cy: 13.5, r: 1.4 })
      );
    case "wifi":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M3 9a13 13 0 0 1 18 0" }),
        svgEl("path", { d: "M6.5 12.8a8.2 8.2 0 0 1 11 0" }),
        svgEl("path", { d: "M10 16.5a3.2 3.2 0 0 1 4 0" }),
        svgEl("circle", { cx: 12, cy: 19.5, r: 0.7, fill: "currentColor" })
      );
    case "chip":
      return svgEl(
        "svg",
        attrs,
        svgEl("rect", { x: 5, y: 4.5, width: 14, height: 15, rx: 2 }),
        svgEl("path", { d: "M9 9h6M9 12.5h6M9 16h3.5" })
      );
    case "activity":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M3 12h4l2.5-6 4.5 12 2.5-6H21" })
      );
    case "power":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M12 3.5v7" }),
        svgEl("path", { d: "M7.2 6.8a7 7 0 1 0 9.6 0" })
      );
    case "tray":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M4 13l2.2-6.5A2 2 0 0 1 8.1 5h7.8a2 2 0 0 1 1.9 1.5L20 13" }),
        svgEl("path", { d: "M4 13h4.2l1.3 2.5h5l1.3-2.5H20v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-4Z" })
      );
    case "palette":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", {
          d: "M12 3a9 9 0 0 0 0 18h1.5a2 2 0 0 0 1.4-3.4c-.5-.5-.2-1.4.5-1.5H17a4 4 0 0 0 4-4A9 9 0 0 0 12 3Z",
        }),
        svgEl("circle", { cx: 8.5, cy: 10, r: 0.9, fill: "currentColor" }),
        svgEl("circle", { cx: 12, cy: 7.5, r: 0.9, fill: "currentColor" }),
        svgEl("circle", { cx: 15.8, cy: 10, r: 0.9, fill: "currentColor" })
      );
    case "bell":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M18 9a6 6 0 1 0-12 0c0 6-2.5 7.5-2.5 7.5h17S18 15 18 9Z" }),
        svgEl("path", { d: "M10.2 19.2a2 2 0 0 0 3.6 0" })
      );
    case "sliders":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", { d: "M4 7h9M17 7h3M4 12h4M12 12h8M4 17h11M19 17h1" }),
        svgEl("circle", { cx: 15, cy: 7, r: 2 }),
        svgEl("circle", { cx: 10, cy: 12, r: 2 }),
        svgEl("circle", { cx: 17, cy: 17, r: 2 })
      );
    case "disk":
      return svgEl(
        "svg",
        attrs,
        svgEl("rect", { x: 4, y: 4.5, width: 16, height: 15, rx: 2.2 }),
        svgEl("path", { d: "M4 14.5h16" }),
        svgEl("circle", { cx: 16, cy: 17, r: 0.7, fill: "currentColor" })
      );
    case "spark":
      return svgEl(
        "svg",
        attrs,
        svgEl("path", {
          d: "M12 3l1.9 5.3L19.2 10l-5.3 1.9L12 17.2l-1.9-5.3L4.8 10l5.3-1.7L12 3Z",
        }),
        svgEl("path", { d: "M18.5 16.5l.8 2 2 .8-2 .8-.8 2-.8-2-2-.8 2-.8.8-2Z" })
      );
  }
}

export function rowIconBadge(name: RowIconName): HTMLSpanElement {
  return el("span", { class: "row-icon-badge", "aria-hidden": "true" }, buildIconSvg(name));
}
