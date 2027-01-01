import { api } from "../api.ts";
import type { GpuWorkingMode, KeyboardBacklight, Toggle } from "../bindings";
import { applyFeatureAvailability, el, infoTip, noteCallout } from "../dom.ts";
import { applyCommandOutcome, isToggleSupported } from "../humanize.ts";
import { getLanguage, t } from "../i18n/index.ts";
import { rowIconBadge, type RowIconName } from "../icons.ts";
import { store, type StoreState } from "../store.ts";
import { showToast } from "../toast.ts";

const RESOLUTION_OPTIONS: ReadonlyArray<{ label: string; width: number; height: number }> = [
  { label: "2560 × 1600", width: 2560, height: 1600 },
  { label: "1920 × 1200", width: 1920, height: 1200 },
  { label: "1680 × 1050", width: 1680, height: 1050 },
];

const SCALE_OPTIONS: ReadonlyArray<number> = [100, 125, 150, 200];

const LOCK_TOGGLES: ReadonlyArray<Toggle> = [
  "FnLock",
  "WinKeyLock",
  "TouchpadLock",
  "CameraPower",
  "LidLogoLight",
];

function toggleValue(state: StoreState, toggle: Toggle): boolean {
  const tg = state.deviceState?.toggles;
  if (!tg) return false;
  switch (toggle) {
    case "Conservation":
      return tg.conservation;
    case "RapidCharge":
      return tg.rapid_charge;
    case "FnLock":
      return tg.fn_lock;
    case "UsbAlwaysOn":
      return tg.usb_always_on;
    case "OverDrive":
      return tg.overdrive;
    case "WinKeyLock":
      return tg.win_key_lock;
    case "TouchpadLock":
      return tg.touchpad_lock;
    case "CameraPower":
      return tg.camera_power;
    case "LidLogoLight":
      return tg.lid_logo_light;
    default:
      return false;
  }
}

function featureKeyForToggle(toggle: Toggle): string {
  switch (toggle) {
    case "Conservation":
      return "conservation";
    case "RapidCharge":
      return "rapid_charge";
    case "FnLock":
      return "fn_lock";
    case "UsbAlwaysOn":
      return "usb_always_on";
    case "OverDrive":
      return "overdrive";
    case "WinKeyLock":
      return "win_key_lock";
    case "TouchpadLock":
      return "touchpad_lock";
    case "CameraPower":
      return "camera_power";
    case "LidLogoLight":
      return "lid_logo_light";
    default:
      return "";
  }
}

export class HardwareView {
  private container: HTMLElement | null = null;
  private lastKey = "";

  mount(container: HTMLElement): void {
    this.container = container;
    this.update(store.getState());
  }

  update(state: StoreState): void {
    if (!this.container) return;
    if (state.activeTab !== "hardware") return;

    const ds = state.deviceState;
    const key = JSON.stringify({
      lang: getLanguage(),
      connected: state.connected,
      toggles: ds?.toggles ?? null,
      kbd: ds?.keyboard_backlight ?? null,
      gpuMode: ds?.gpu_mode ?? null,
      display: state.display ?? null,
      hz: state.refreshHz,
      caps: state.capabilities,
      features: ds?.hardware_profile?.features ?? null,
    });
    if (key === this.lastKey) return;
    this.lastKey = key;

    this.render(state);
  }

  private async runToggle(toggle: Toggle, next: boolean): Promise<void> {
    try {
      const outcome = await api.setToggle(toggle, next);
      applyCommandOutcome(outcome);
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private async runKbdLight(level: KeyboardBacklight): Promise<void> {
    try {
      const outcome = await api.setKeyboardBacklight(level);
      applyCommandOutcome(outcome);
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private async runBiosGpuMode(mode: GpuWorkingMode): Promise<void> {
    try {
      const outcome = await api.setGpuMode(mode);
      applyCommandOutcome(outcome);
      showToast(t("hardware.biosMuxSwitched", { mode: t(`hardware.biosModes.${mode}`) }), "warn");
    } catch {
      showToast(t("errors.generic"), "error");
    }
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
        el("h1", { class: "page-title" }, t("hardware.title")),
        el("p", { class: "page-sub" }, t("hardware.subtitle"))
      )
    );

    // Battery & USB Power Card
    const batteryCard = el("div", { class: "card" });
    const BATTERY_ICON: Partial<Record<Toggle, RowIconName>> = {
      Conservation: "batteryShield",
      RapidCharge: "bolt",
      UsbAlwaysOn: "usb",
    };
    const batteryIconFor = (toggle: Toggle): RowIconName => BATTERY_ICON[toggle] ?? "usb";
    for (const toggle of ["Conservation", "RapidCharge", "UsbAlwaysOn"] as Toggle[]) {
      const active = toggleValue(state, toggle);
      const supported = isToggleSupported(toggle, caps);
      const row = el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge(batteryIconFor(toggle)),
          el(
            "div",
            undefined,
            el("div", { class: "card-row__label" }, t(`toggles.${toggle}.label`)),
            el("div", { class: "card-row__desc" }, t(`toggles.${toggle}.desc`))
          )
        ),
        el("button", {
          type: "button",
          class: `toggle-switch${active ? " is-on" : ""}`,
          "aria-pressed": String(active),
          "aria-label": t(`toggles.${toggle}.label`),
          disabled: disabled || !supported,
          onclick: () => void this.runToggle(toggle, !active),
        })
      );
      applyFeatureAvailability(row, profile, featureKeyForToggle(toggle), t("status.unavailable"));
      batteryCard.appendChild(row);
    }

    // Built-in Display Card
    const curBrightness = state.display?.brightness_percent ?? 75;
    const curHz = state.display?.refresh_hz ?? ds?.target_refresh_hz ?? state.refreshHz;
    const curRes = state.display ? `${state.display.width}x${state.display.height}` : "2560x1600";
    const curScale = state.display?.scale_percent ?? 100;
    const overdriveOn = toggleValue(state, "OverDrive");
    const overdriveSupported = isToggleSupported("OverDrive", caps);

    const brightnessVal = el("span", { class: "slider-row__val tabular" }, `${curBrightness}%`);
    const brightnessInput = el("input", {
      type: "range",
      class: "range",
      min: 5,
      max: 100,
      value: curBrightness,
      disabled,
      oninput: (ev: Event) => {
        const val = Number((ev.target as HTMLInputElement).value);
        brightnessVal.textContent = `${val}%`;
      },
      onchange: (ev: Event) => {
        const val = Number((ev.target as HTMLInputElement).value);
        void api.setDisplayBrightness(val).catch(() => showToast(t("errors.generic"), "error"));
      },
    });

    const resSelect = el(
      "select",
      {
        class: "select",
        disabled,
        onchange: (ev: Event) => {
          const [w, h] = (ev.target as HTMLSelectElement).value.split("x").map(Number);
          if (w && h) {
            void api.setDisplayResolution(w, h).catch(() => showToast(t("errors.generic"), "error"));
          }
        },
      },
      ...RESOLUTION_OPTIONS.map((opt) =>
        el(
          "option",
          {
            value: `${opt.width}x${opt.height}`,
            selected: curRes === `${opt.width}x${opt.height}`,
          },
          opt.label
        )
      )
    );

    const scaleSelect = el(
      "select",
      {
        class: "select",
        disabled,
        onchange: (ev: Event) => {
          const pct = Number((ev.target as HTMLSelectElement).value);
          void api.setDisplayScale(pct).catch(() => showToast(t("errors.generic"), "error"));
        },
      },
      ...SCALE_OPTIONS.map((pct) =>
        el("option", { value: pct, selected: curScale === pct }, `${pct}%`)
      )
    );

    const overdriveRow = el(
      "div",
      { style: "display:flex;align-items:center;justify-content:space-between;gap:8px" },
      el(
        "span",
        { class: "secondary", style: "font-size:12px;display:inline-flex;align-items:center" },
        t("hardware.overdrive"),
        infoTip(t("hardware.overdriveInfo"))
      ),
      el("button", {
        type: "button",
        class: `toggle-switch${overdriveOn ? " is-on" : ""}`,
        "aria-pressed": String(overdriveOn),
        "aria-label": t("hardware.overdrive"),
        disabled: disabled || !overdriveSupported,
        onclick: () => void this.runToggle("OverDrive", !overdriveOn),
      })
    );
    applyFeatureAvailability(overdriveRow, profile, "overdrive", t("status.unavailable"));

    const displayCard = el(
      "div",
      { class: "card card--padded" },
      el(
        "div",
        { class: "card__head" },
        el(
          "div",
          undefined,
          el("h2", { class: "card__title" }, t("hardware.displayTitle")),
          el("p", { class: "card__sub" }, t("hardware.displaySub"))
        )
      ),
      el(
        "div",
        { class: "slider-row" },
        el("div", { class: "slider-row__top" }, el("span", undefined, t("hardware.brightness")), brightnessVal),
        brightnessInput
      ),
      el(
        "div",
        { style: "display:flex;align-items:center;justify-content:space-between;gap:8px" },
        el("span", { class: "secondary", style: "font-size:12px" }, t("hardware.refreshRate")),
        el(
          "div",
          { class: "seg-pill", style: "width:160px" },
          el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn${curHz === 60 ? " is-active" : ""}`,
              disabled,
              onclick: () =>
                void api.setDisplayRefreshHz(60).catch(() => showToast(t("errors.generic"), "error")),
            },
            "60 Hz"
          ),
          el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn${curHz === 165 ? " is-active" : ""}`,
              disabled,
              onclick: () =>
                void api.setDisplayRefreshHz(165).catch(() => showToast(t("errors.generic"), "error")),
            },
            "165 Hz"
          )
        )
      ),
      el(
        "div",
        { style: "display:flex;align-items:center;justify-content:space-between;gap:8px" },
        el("span", { class: "secondary", style: "font-size:12px" }, t("hardware.resolution")),
        resSelect
      ),
      el(
        "div",
        { style: "display:flex;align-items:center;justify-content:space-between;gap:8px" },
        el("span", { class: "secondary", style: "font-size:12px" }, t("hardware.scale")),
        scaleSelect
      ),
      overdriveRow
    );
    applyFeatureAvailability(displayCard, profile, "display_brightness", t("status.unavailable"));

    // Keyboard & Locks Card
    const kbdLevel: KeyboardBacklight = ds?.keyboard_backlight ?? "Off";
    const kbdRow = el(
      "div",
      { class: "card-row" },
      el(
        "div",
        { class: "card-row__info" },
        rowIconBadge("keyboard"),
        el(
          "div",
          undefined,
          el("div", { class: "card-row__label" }, t("hardware.kbdLight")),
          el("div", { class: "card-row__desc" }, t("hardware.kbdLightDesc"))
        )
      ),
      el(
        "div",
        { class: "seg-pill", style: "width:210px" },
        ...(
          [
            ["Off", t("hardware.kbdOff")],
            ["Low", t("hardware.kbdLow")],
            ["High", t("hardware.kbdHigh")],
          ] as Array<[KeyboardBacklight, string]>
        ).map(([lvl, label]) =>
          el(
            "button",
            {
              type: "button",
              class: `seg-pill__btn${kbdLevel === lvl ? " is-active" : ""}`,
              disabled: disabled || (caps ? !caps.keyboard_backlight : false),
              onclick: () => void this.runKbdLight(lvl),
            },
            label
          )
        )
      )
    );
    applyFeatureAvailability(kbdRow, profile, "keyboard_backlight", t("status.unavailable"));

    const locksRow = el(
      "div",
      { class: "card-row" },
      el(
        "div",
        { class: "card-row__info" },
        rowIconBadge("lock"),
        el(
          "div",
          undefined,
          el("div", { class: "card-row__label" }, t("hardware.locksTitle")),
          el("div", { class: "card-row__desc" }, t("hardware.locksDesc"))
        )
      ),
      el(
        "div",
        { class: "pill-row" },
        ...LOCK_TOGGLES.map((toggle) => {
          const active = toggleValue(state, toggle);
          const supported = isToggleSupported(toggle, caps);
          return el(
            "button",
            {
              type: "button",
              class: `chip-btn${active ? " is-active" : ""}`,
              disabled: disabled || !supported,
              title: t(`toggles.${toggle}.desc`),
              onclick: () => void this.runToggle(toggle, !active),
            },
            t(`toggles.${toggle}.label`)
          );
        })
      )
    );

    const peripheralsCard = el("div", { class: "card" }, kbdRow, locksRow);

    // Collapsible BIOS MUX section with calm Linux warning
    const biosMode = ds?.gpu_mode ?? "Hybrid";
    const biosMuxBox = el(
      "details",
      { class: "adv-details" },
      el(
        "summary",
        undefined,
        el(
          "span",
          { style: "display:inline-flex;align-items:center" },
          t("hardware.biosMuxTitle"),
          infoTip(t("hardware.biosMuxInfo"))
        ),
        el("span", { class: "badge badge-neutral" }, t(`hardware.biosModes.${biosMode}`))
      ),
      el(
        "div",
        { class: "adv-details__body", style: "display:flex;flex-direction:column;gap:10px" },
        noteCallout(t("hardware.biosMuxWarn", { mode: t(`hardware.biosModes.${biosMode}`) }), true),
        el(
          "div",
          { class: "seg-pill" },
          ...(
            [
              ["Hybrid", t("hardware.biosModes.Hybrid")],
              ["HybridIgpuOnly", t("hardware.biosModes.HybridIgpuOnly")],
              ["DedicatedGpu", t("hardware.biosModes.DedicatedGpu")],
            ] as Array<[GpuWorkingMode, string]>
          ).map(([mode, label]) =>
            el(
              "button",
              {
                type: "button",
                class: `seg-pill__btn${biosMode === mode ? " is-active" : ""}`,
                disabled: disabled || (caps ? !caps.gpu_mode : false),
                onclick: () => void this.runBiosGpuMode(mode),
              },
              label
            )
          )
        )
      )
    );
    applyFeatureAvailability(biosMuxBox, profile, "gpu_mode_bios_mux", t("status.unavailable"));

    this.container.replaceChildren(
      head,
      el("div", { class: "grid-2" }, batteryCard, displayCard),
      peripheralsCard,
      biosMuxBox
    );
  }
}
