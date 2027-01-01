import { api } from "../api.ts";
import type { AppConfig, CloseAction, UiLanguage, UiTheme } from "../bindings";
import { el, infoTip, noteCallout } from "../dom.ts";
import { getLanguage, setLanguage, t } from "../i18n/index.ts";
import { rowIconBadge } from "../icons.ts";
import { store, type StoreState } from "../store.ts";
import { showToast } from "../toast.ts";

const THEME_ATTR: Record<UiTheme, string> = {
  Light: "light",
  System: "system",
  Dark: "dark",
};

export function applyThemeToDocument(theme: UiTheme): void {
  if (typeof document === "undefined" || !document.documentElement) return;
  document.documentElement.setAttribute("data-theme", THEME_ATTR[theme] ?? "dark");
}

export class SettingsView {
  private container: HTMLElement | null = null;
  private lastKey = "";

  mount(container: HTMLElement): void {
    this.container = container;
    this.update(store.getState());
  }

  update(state: StoreState): void {
    if (!this.container) return;
    if (state.activeTab !== "settings") return;

    const key = JSON.stringify({
      lang: getLanguage(),
      connected: state.connected,
      config: state.config,
      autostart: state.autostartEnabled,
      device: state.deviceState?.device_info ?? null,
      conflicts: state.deviceState?.device_info?.conflicting_services ?? null,
    });
    if (key === this.lastKey) return;
    this.lastKey = key;

    this.render(state);
  }

  private async saveConfig(mutator: (cfg: AppConfig) => AppConfig): Promise<void> {
    const cfg = store.getState().config;
    if (!cfg) return;
    const next = mutator(structuredClone(cfg));
    try {
      const updated = await api.updateConfig(next);
      store.setState({ config: updated });
      applyThemeToDocument(updated.ui_theme);
      setLanguage(updated.ui_language);
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private async toggleAutostart(next: boolean): Promise<void> {
    const startMin = store.getState().config?.start_minimized ?? true;
    try {
      const applied = await api.setAutostartEnabled(next, startMin);
      store.setState({ autostartEnabled: applied });
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private async toggleStartMinimized(next: boolean): Promise<void> {
    await this.saveConfig((cfg) => ({ ...cfg, start_minimized: next }));
    if (store.getState().autostartEnabled) {
      try {
        await api.setAutostartEnabled(true, next);
      } catch {
        // Ignore if desktop file cannot be rewritten outside user session.
      }
    }
  }

  private async handleReprobeHardware(): Promise<void> {
    try {
      const res = await api.reprobeHardware();
      store.updateHardwareProfile(res.profile);
      showToast(t("settings.toastReprobed"), "success");
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private async handleExportConfig(): Promise<void> {
    try {
      const res = await api.exportConfig();
      const blob = new Blob([res.content], { type: "text/plain;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = el("a", { href: url, download: "legion-linux-toolkit-config.toml" });
      a.click();
      URL.revokeObjectURL(url);
      showToast(t("settings.toastExported"), "success");
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private handleImportConfig(): void {
    const input = el("input", {
      type: "file",
      accept: ".toml,text/plain",
      onchange: async () => {
        const file = input.files?.[0];
        if (!file) return;
        try {
          const text = await file.text();
          const res = await api.importConfig(text);
          store.setState({ config: res.config });
          applyThemeToDocument(res.config.ui_theme);
          setLanguage(res.config.ui_language);
          showToast(t("settings.toastImported"), "success");
        } catch {
          showToast(t("errors.generic"), "error");
        }
      },
    });
    input.click();
  }

  private async handleDiagnostics(): Promise<void> {
    try {
      const bundle = await api.getDiagnostics();
      const json = JSON.stringify(bundle, null, 2);
      const blob = new Blob([json], { type: "application/json;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const a = el("a", { href: url, download: "legion-diagnostics.json" });
      a.click();
      URL.revokeObjectURL(url);
      showToast(t("settings.toastDiagnostics"), "success");
    } catch {
      showToast(t("errors.generic"), "error");
    }
  }

  private render(state: StoreState): void {
    if (!this.container) return;
    const cfg = state.config;
    const disabled = !state.connected || !cfg;
    const closeAction: CloseAction = cfg?.close_action ?? "Ask";

    const head = el(
      "div",
      { class: "page-head" },
      el(
        "div",
        undefined,
        el("h1", { class: "page-title" }, t("settings.title")),
        el("p", { class: "page-sub" }, t("settings.subtitle"))
      )
    );

    // Close Window Behavior Card
    const closeOptions: Array<{ val: CloseAction; label: string; desc: string }> = [
      { val: "Minimize", label: t("settings.closeMinimize"), desc: t("settings.closeMinimizeDesc") },
      { val: "Quit", label: t("settings.closeQuit"), desc: t("settings.closeQuitDesc") },
      { val: "Ask", label: t("settings.closeAsk"), desc: t("settings.closeAskDesc") },
    ];
    const closeCard = el(
      "div",
      { class: "card card--padded" },
      el("h2", { class: "card__title" }, t("settings.closeTitle")),
      el(
        "div",
        { class: "radio-stack" },
        ...closeOptions.map((opt) =>
          el(
            "label",
            { class: `radio-opt${closeAction === opt.val ? " is-selected" : ""}` },
            el("input", {
              type: "radio",
              name: "close_action",
              value: opt.val,
              checked: closeAction === opt.val,
              disabled,
              onchange: () => void this.saveConfig((c) => ({ ...c, close_action: opt.val })),
            }),
            el(
              "div",
              undefined,
              el("div", { style: "font-weight:500;font-size:12.5px" }, opt.label),
              el("div", { style: "font-size:11.5px;color:var(--ink-secondary)" }, opt.desc)
            )
          )
        )
      )
    );

    // Startup, Polling, Appearance & Language Card
    const startMin = cfg?.start_minimized ?? true;
    const pollKey = `${cfg?.telemetry_active_interval_ms ?? 1000}-${cfg?.telemetry_idle_interval_ms ?? 5000}`;
    const curTheme: UiTheme = cfg?.ui_theme ?? "Dark";
    const curLang: UiLanguage = cfg?.ui_language ?? getLanguage();

    const behaviorCard = el(
      "div",
      { class: "card" },
      el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge("power"),
          el(
            "div",
            undefined,
            el("div", { class: "card-row__label" }, t("settings.autostart")),
            el("div", { class: "card-row__desc" }, t("settings.autostartDesc"))
          )
        ),
        el("button", {
          type: "button",
          class: `toggle-switch${state.autostartEnabled ? " is-on" : ""}`,
          "aria-pressed": String(state.autostartEnabled),
          "aria-label": t("settings.autostart"),
          onclick: () => void this.toggleAutostart(!state.autostartEnabled),
        })
      ),
      el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge("tray"),
          el(
            "div",
            undefined,
            el("div", { class: "card-row__label" }, t("settings.startMinimized")),
            el("div", { class: "card-row__desc" }, t("settings.startMinimizedDesc"))
          )
        ),
        el("button", {
          type: "button",
          class: `toggle-switch${startMin ? " is-on" : ""}`,
          "aria-pressed": String(startMin),
          "aria-label": t("settings.startMinimized"),
          disabled,
          onclick: () => void this.toggleStartMinimized(!startMin),
        })
      ),
      el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge("activity"),
          el(
            "div",
            undefined,
            el(
              "div",
              { class: "card-row__label" },
              t("settings.polling"),
              infoTip(t("settings.pollingInfo"))
            ),
            el("div", { class: "card-row__desc" }, t("settings.pollingDesc"))
          )
        ),
        el(
          "select",
          {
            class: "select",
            disabled,
            onchange: (ev: Event) => {
              const [activeMs, idleMs] = (ev.target as HTMLSelectElement).value
                .split("-")
                .map(Number);
              void this.saveConfig((c) => ({
                ...c,
                telemetry_active_interval_ms: activeMs || 1000,
                telemetry_idle_interval_ms: idleMs || 5000,
              }));
            },
          },
          el("option", { value: "1000-5000", selected: pollKey === "1000-5000" }, "1s / 5s"),
          el("option", { value: "2000-10000", selected: pollKey === "2000-10000" }, "2s / 10s"),
          el("option", { value: "500-2000", selected: pollKey === "500-2000" }, "0.5s / 2s")
        )
      ),
      el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge("palette"),
          el(
            "div",
            undefined,
            el("div", { class: "card-row__label" }, t("settings.themeAndLang")),
            el("div", { class: "card-row__desc" }, t("settings.themeAndLangDesc"))
          )
        ),
        el(
          "div",
          { style: "display:flex;gap:6px;flex-wrap:wrap" },
          el(
            "select",
            {
              class: "select",
              "aria-label": t("settings.themeAndLang"),
              disabled,
              onchange: (ev: Event) => {
                const theme = (ev.target as HTMLSelectElement).value as UiTheme;
                applyThemeToDocument(theme);
                void this.saveConfig((c) => ({ ...c, ui_theme: theme }));
              },
            },
            el("option", { value: "Dark", selected: curTheme === "Dark" }, t("settings.themeDark")),
            el("option", { value: "Light", selected: curTheme === "Light" }, t("settings.themeLight")),
            el("option", { value: "System", selected: curTheme === "System" }, t("settings.themeSystem"))
          ),
          el(
            "select",
            {
              class: "select",
              "aria-label": "Language",
              disabled,
              onchange: (ev: Event) => {
                const lang = (ev.target as HTMLSelectElement).value as UiLanguage;
                setLanguage(lang);
                void this.saveConfig((c) => ({ ...c, ui_language: lang }));
              },
            },
            el("option", { value: "Vi", selected: curLang === "Vi" }, "Tiếng Việt"),
            el("option", { value: "En", selected: curLang === "En" }, "English")
          )
        )
      )
    );

    // Notifications & Safety Card
    const notifCard = el(
      "div",
      { class: "card" },
      el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge("bell"),
          el(
            "div",
            undefined,
            el("div", { class: "card-row__label" }, t("settings.notificationsTitle")),
            el("div", { class: "card-row__desc" }, t("settings.notificationsDesc"))
          )
        ),
        el("button", {
          type: "button",
          class: `toggle-switch${cfg?.notifications.enabled ? " is-on" : ""}`,
          disabled,
          "aria-label": t("settings.notificationsTitle"),
          onclick: () =>
            void this.saveConfig((c) => ({
              ...c,
              notifications: { ...c.notifications, enabled: !c.notifications.enabled },
            })),
        })
      ),
      el(
        "div",
        { class: "card-row" },
        el(
          "div",
          { class: "card-row__info" },
          rowIconBadge("sliders"),
          el(
            "div",
            undefined,
            el("div", { class: "card-row__label" }, t("settings.autoSwitchTitle")),
            el("div", { class: "card-row__desc" }, t("settings.autoSwitchDesc"))
          )
        ),
        el(
          "div",
          { class: "pill-row" },
          el(
            "button",
            {
              type: "button",
              class: `chip-btn${cfg?.auto_switch_preset ? " is-active" : ""}`,
              disabled,
              onclick: () =>
                void this.saveConfig((c) => ({ ...c, auto_switch_preset: !c.auto_switch_preset })),
            },
            t("settings.autoSwitchPreset")
          ),
          el(
            "button",
            {
              type: "button",
              class: `chip-btn${cfg?.auto_switch_refresh_rate ? " is-active" : ""}`,
              disabled,
              onclick: () =>
                void this.saveConfig((c) => ({
                  ...c,
                  auto_switch_refresh_rate: !c.auto_switch_refresh_rate,
                })),
            },
            t("settings.autoSwitchRefresh")
          )
        )
      )
    );

    // Device & Backup Card (NO unnecessary 30/30 badge when normal)
    const devInfo = state.deviceState?.device_info;
    const devSummary = devInfo
      ? `${devInfo.model_name || "Legion"} · BIOS ${devInfo.bios_version || "N/A"}`
      : t("app.detectingModel");

    const backupCard = el(
      "div",
      { class: "card card--padded" },
      el(
        "div",
        { class: "card__head" },
        el(
          "div",
          undefined,
          el("h2", { class: "card__title" }, t("settings.deviceCardTitle")),
          el("p", { class: "card__sub" }, devSummary)
        ),
        el(
          "div",
          { style: "display:flex;gap:6px;flex-wrap:wrap" },
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              disabled,
              onclick: () => void this.handleReprobeHardware(),
            },
            t("settings.reprobe")
          ),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              disabled,
              onclick: () => void this.handleExportConfig(),
            },
            t("settings.exportCfg")
          ),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              disabled,
              onclick: () => this.handleImportConfig(),
            },
            t("settings.importCfg")
          ),
          el(
            "button",
            {
              type: "button",
              class: "btn btn-sm",
              disabled,
              onclick: () => void this.handleDiagnostics(),
            },
            t("settings.diagnostics")
          )
        )
      )
    );

    const children: HTMLElement[] = [
      head,
      el("div", { class: "grid-2" }, closeCard, behaviorCard),
      notifCard,
      backupCard,
    ];

    // Only surface Conflicting Service Alerts when an actual active conflict exists
    const activeConflicts = state.deviceState?.device_info?.conflicting_services ?? [];
    if (activeConflicts.length > 0) {
      children.push(
        noteCallout(
          `${t("settings.conflictsTitle")}: ${activeConflicts
            .map((c) => `${c.name}${c.version ? ` v${c.version}` : ""} (${c.reason})`)
            .join(", ")}`,
          true
        )
      );
    }

    this.container.replaceChildren(...children);
  }
}
