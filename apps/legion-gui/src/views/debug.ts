import { api } from "../api.ts";
import type { DebugSimAction, DgpuPowerState, DgpuStatus, PowerSource } from "../bindings";
import { el, mountStaticHtml } from "../dom.ts";
import { store, type EventLogEntry, type StoreState } from "../store.ts";

const DEBUG_LAYOUT_HTML = `
      <div class="debug-topbar">
        <div class="card__heading">
          <h2 class="card__title">Hardware Simulator</h2>
          <p class="card__subtitle">Synthetic hardware controls and live event log</p>
        </div>
        <button type="button" class="btn btn-pill" data-action="back-automation">
          Back to Automation
        </button>
      </div>

      <div class="bento-2col">
        <div class="bento-col">
          <section class="bento-card" aria-labelledby="debug-source-title">
            <div class="card__header">
              <div class="card__heading">
                <h2 class="card__title" id="debug-source-title">Power Source &amp; J2CN Simulator</h2>
                <p class="card__subtitle">Test charger transitions and parked custom mode recovery</p>
              </div>
              <button type="button" class="btn btn-sm btn-danger" data-action="parked-custom">
                Trigger Parked Custom Quirk
              </button>
            </div>
            <div class="card__body">
              <div class="sim-source-grid" role="group" aria-label="Simulated Power Source">
                <button type="button" class="btn btn-pill btn-option" data-sim-source="AcFull" aria-pressed="false">300W AC</button>
                <button type="button" class="btn btn-pill btn-option" data-sim-source="AcLowWattage" aria-pressed="false">170W AC</button>
                <button type="button" class="btn btn-pill btn-option" data-sim-source="AcUnknown" aria-pressed="false">Unknown AC</button>
                <button type="button" class="btn btn-pill btn-option" data-sim-source="Battery" aria-pressed="false">Battery</button>
              </div>
              <div class="sim-live-strip tabular" data-el="sim-live" role="status" aria-live="polite">
                Source: -- | Mode: -- | CPU: -- | GPU: -- | Guard: --
              </div>
            </div>
          </section>

          <section class="bento-card" aria-labelledby="debug-ext-title">
            <div class="card__header">
              <div class="card__heading">
                <h2 class="card__title" id="debug-ext-title">dGPU, Events &amp; Battery Health Simulator</h2>
                <p class="card__subtitle">Exercise dGPU sleep, wake-from-sleep, external monitor, and battery health badges</p>
              </div>
            </div>
            <div class="card__body">
              <div class="form-field">
                <span class="form-label">dGPU State</span>
                <div class="row-actions" role="group" aria-label="Simulated dGPU State">
                  <button type="button" class="btn btn-sm btn-option" data-sim-dgpu="Active" aria-pressed="false">dGPU Active</button>
                  <button type="button" class="btn btn-sm btn-option" data-sim-dgpu="Suspended" aria-pressed="false">dGPU Suspended</button>
                  <button type="button" class="btn btn-sm btn-option" data-sim-dgpu="NotPresent" aria-pressed="false">dGPU NotPresent</button>
                </div>
              </div>

              <div class="form-field">
                <span class="form-label">OS Events</span>
                <div class="row-actions">
                  <button type="button" class="btn btn-sm btn-pill" data-action="sim-resume">
                    Simulate Wake from Sleep
                  </button>
                  <button type="button" class="btn btn-sm btn-option" data-action="sim-ext-display" aria-pressed="false">
                    Simulate External Monitor: Off
                  </button>
                </div>
              </div>

              <div class="form-field">
                <div class="tick-slider">
                  <div class="tick-slider__top">
                    <label for="debug-bat-health-slider">Battery Health %</label>
                    <span class="tick-slider__val tabular" data-el="bat-health-val">90%</span>
                  </div>
                  <input
                    type="range"
                    id="debug-bat-health-slider"
                    class="tick-slider__input"
                    min="60"
                    max="100"
                    step="1"
                    value="90"
                    data-el="bat-health-slider"
                    aria-label="Simulated Battery Health Percentage"
                  />
                </div>
                <div class="row-actions" style="justify-content: space-between;">
                  <label class="pill-switch" for="debug-low-watt-chk">
                    <input type="checkbox" class="pill-switch__input" id="debug-low-watt-chk" data-el="low-watt-chk" />
                    <span class="pill-switch__track" aria-hidden="true"></span>
                    <span class="pill-switch__label">Low-Wattage Charger Flag</span>
                  </label>
                  <button type="button" class="btn btn-sm btn-charcoal" data-action="apply-bat-health">
                    Apply Battery Health
                  </button>
                </div>
              </div>
            </div>
          </section>

          <section class="bento-card" aria-labelledby="debug-err-title">
            <div class="card__header">
              <div class="card__heading">
                <h2 class="card__title" id="debug-err-title">Backend Error Injection</h2>
                <p class="card__subtitle">Verify warning banners and error recovery using a synthetic fault</p>
              </div>
            </div>
            <div class="card__body">
              <div class="slider-row">
                <input
                  type="text"
                  id="debug-err-msg"
                  class="slider-fluid"
                  data-el="err-msg"
                  value="Simulated hardware I/O error"
                  aria-label="Injected Backend Error Message"
                />
                <button type="button" class="btn btn-danger" data-action="inject-err">Inject Error</button>
                <button type="button" class="btn btn-pill" data-action="clear-err">Clear Error</button>
              </div>
            </div>
          </section>
        </div>

        <div class="bento-col">
          <section class="bento-card" aria-labelledby="debug-thermal-title">
            <div class="card__header">
              <div class="card__heading">
                <h2 class="card__title" id="debug-thermal-title">Thermal &amp; Load Overrides</h2>
                <p class="card__subtitle">Pin synthetic CPU and GPU temperatures, workload, and sensor noise</p>
              </div>
            </div>
            <div class="card__body">
              <div class="sim-sliders">
                <div class="form-field">
                  <div class="tick-slider">
                    <div class="tick-slider__top">
                      <label for="debug-cpu-slider">CPU Temp Override</label>
                      <span class="tick-slider__val tabular" data-el="cpu-val">96 °C</span>
                    </div>
                    <input
                      type="range"
                      id="debug-cpu-slider"
                      class="tick-slider__input"
                      min="30"
                      max="105"
                      value="96"
                      data-el="cpu-slider"
                      aria-label="CPU Temperature Override (°C)"
                    />
                  </div>
                  <div class="row-actions">
                    <button type="button" class="btn btn-sm btn-charcoal" data-action="apply-cpu">Set CPU</button>
                    <button type="button" class="btn btn-sm btn-pill" data-action="reset-cpu">Reset Auto</button>
                  </div>
                </div>

                <div class="form-field">
                  <div class="tick-slider">
                    <div class="tick-slider__top">
                      <label for="debug-gpu-slider">GPU Temp Override</label>
                      <span class="tick-slider__val tabular" data-el="gpu-val">88 °C</span>
                    </div>
                    <input
                      type="range"
                      id="debug-gpu-slider"
                      class="tick-slider__input"
                      min="30"
                      max="100"
                      value="88"
                      data-el="gpu-slider"
                      aria-label="GPU Temperature Override (°C)"
                    />
                  </div>
                  <div class="row-actions">
                    <button type="button" class="btn btn-sm btn-charcoal" data-action="apply-gpu">Set GPU</button>
                    <button type="button" class="btn btn-sm btn-pill" data-action="reset-gpu">Reset Auto</button>
                  </div>
                </div>

                <div class="form-field">
                  <div class="tick-slider">
                    <div class="tick-slider__top">
                      <label for="debug-load-slider">Simulated Load %</label>
                      <span class="tick-slider__val tabular" data-el="load-val">25%</span>
                    </div>
                    <input
                      type="range"
                      id="debug-load-slider"
                      class="tick-slider__input"
                      min="0"
                      max="100"
                      value="25"
                      data-el="load-slider"
                      aria-label="Simulated Load Percentage"
                    />
                  </div>
                  <label class="pill-switch" for="debug-noise-chk">
                    <input type="checkbox" class="pill-switch__input" id="debug-noise-chk" data-el="noise-chk" checked />
                    <span class="pill-switch__track" aria-hidden="true"></span>
                    <span class="pill-switch__label">Sensor Noise</span>
                  </label>
                </div>
              </div>
            </div>
          </section>
        </div>
      </div>

      <section class="bento-card" aria-labelledby="debug-log-title">
        <div class="card__header">
          <div class="card__heading">
            <h2 class="card__title" id="debug-log-title">Live Event Log</h2>
            <p class="card__subtitle">Recent daemon and IPC simulator events</p>
          </div>
          <button type="button" class="btn btn-sm btn-pill" data-action="clear-log">Clear Log</button>
        </div>
        <div class="card__body">
          <div class="event-log" data-el="event-log" role="log" aria-live="off" aria-label="Live Event Log"></div>
        </div>
      </section>
`;

function buildEventLogRow(entry: EventLogEntry): HTMLDivElement {
  return el(
    "div",
    { class: "event-log-row" },
    el("span", { class: "event-log-time" }, `[${entry.time}]`),
    " ",
    el("span", { class: "event-log-kind" }, entry.kind),
    ` ${entry.detail}`
  );
}

export class DebugView {
  private root: HTMLElement | null = null;
  private lastEventLogRef: EventLogEntry[] | null = null;
  private logInitialized = false;
  private extDisplaySimulated = false;

  mount(root: HTMLElement): void {
    this.root = root;
    this.lastEventLogRef = null;
    this.logInitialized = false;

    mountStaticHtml(root, DEBUG_LAYOUT_HTML);

    root
      .querySelector<HTMLButtonElement>('[data-action="back-automation"]')
      ?.addEventListener("click", () => {
        store.setState({ activeTab: "automation" });
      });

    root.querySelectorAll<HTMLButtonElement>("[data-sim-source]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const src = btn.dataset.simSource as PowerSource;
        void this.sendSim({ SetPowerSource: src });
      });
    });

    root
      .querySelector<HTMLButtonElement>('[data-action="parked-custom"]')
      ?.addEventListener("click", () => void this.sendSim("TriggerParkedCustomQuirk"));

    // Extended Simulator controls
    root.querySelectorAll<HTMLButtonElement>("[data-sim-dgpu]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const state = btn.dataset.simDgpu as DgpuPowerState;
        void this.simulateDgpuState(state);
      });
    });

    root
      .querySelector<HTMLButtonElement>('[data-action="sim-resume"]')
      ?.addEventListener("click", () => void this.simulateResume());

    root
      .querySelector<HTMLButtonElement>('[data-action="sim-ext-display"]')
      ?.addEventListener("click", () => void this.simulateExternalMonitor());

    const batHealthSlider = root.querySelector<HTMLInputElement>('[data-el="bat-health-slider"]');
    const batHealthVal = root.querySelector<HTMLElement>('[data-el="bat-health-val"]');
    batHealthSlider?.addEventListener("input", () => {
      if (batHealthVal) batHealthVal.textContent = `${batHealthSlider.value}%`;
    });

    const lowWattChk = root.querySelector<HTMLInputElement>('[data-el="low-watt-chk"]');
    lowWattChk?.addEventListener("change", () => {
      void this.simulateBatteryHealth(Number(batHealthSlider?.value ?? 90), lowWattChk.checked);
    });

    root
      .querySelector<HTMLButtonElement>('[data-action="apply-bat-health"]')
      ?.addEventListener("click", () => {
        void this.simulateBatteryHealth(
          Number(batHealthSlider?.value ?? 90),
          lowWattChk?.checked ?? false
        );
      });

    const cpuSlider = root.querySelector<HTMLInputElement>('[data-el="cpu-slider"]');
    const cpuVal = root.querySelector<HTMLElement>('[data-el="cpu-val"]');
    cpuSlider?.addEventListener("input", () => {
      if (cpuVal) cpuVal.textContent = `${cpuSlider.value} °C`;
    });
    root
      .querySelector<HTMLButtonElement>('[data-action="apply-cpu"]')
      ?.addEventListener("click", () => {
        void this.sendSim({ SetCpuTempOverride: Number(cpuSlider?.value ?? 96) });
      });
    root
      .querySelector<HTMLButtonElement>('[data-action="reset-cpu"]')
      ?.addEventListener("click", () => void this.sendSim({ SetCpuTempOverride: null }));

    const gpuSlider = root.querySelector<HTMLInputElement>('[data-el="gpu-slider"]');
    const gpuVal = root.querySelector<HTMLElement>('[data-el="gpu-val"]');
    gpuSlider?.addEventListener("input", () => {
      if (gpuVal) gpuVal.textContent = `${gpuSlider.value} °C`;
    });
    root
      .querySelector<HTMLButtonElement>('[data-action="apply-gpu"]')
      ?.addEventListener("click", () => {
        void this.sendSim({ SetGpuTempOverride: Number(gpuSlider?.value ?? 88) });
      });
    root
      .querySelector<HTMLButtonElement>('[data-action="reset-gpu"]')
      ?.addEventListener("click", () => void this.sendSim({ SetGpuTempOverride: null }));

    const loadSlider = root.querySelector<HTMLInputElement>('[data-el="load-slider"]');
    const loadVal = root.querySelector<HTMLElement>('[data-el="load-val"]');
    loadSlider?.addEventListener("input", () => {
      if (loadVal) loadVal.textContent = `${loadSlider.value}%`;
    });
    loadSlider?.addEventListener("change", () => {
      void this.sendSim({ SetLoadPercent: Number(loadSlider.value) });
    });

    const noiseChk = root.querySelector<HTMLInputElement>('[data-el="noise-chk"]');
    noiseChk?.addEventListener("change", () => {
      void this.sendSim({ SetNoiseEnabled: noiseChk.checked });
    });

    const errInput = root.querySelector<HTMLInputElement>('[data-el="err-msg"]');
    root
      .querySelector<HTMLButtonElement>('[data-action="inject-err"]')
      ?.addEventListener("click", () => {
        const msg = errInput?.value.trim() || "Simulated hardware I/O error";
        void this.sendSim({ InjectBackendError: msg });
      });
    root
      .querySelector<HTMLButtonElement>('[data-action="clear-err"]')
      ?.addEventListener("click", () => void this.sendSim({ InjectBackendError: null }));

    root
      .querySelector<HTMLButtonElement>('[data-action="clear-log"]')
      ?.addEventListener("click", () => {
        store.setState({ eventLog: [] });
      });
  }

  private async sendSim(action: DebugSimAction): Promise<void> {
    try {
      await api.debugSimulate(action);
      store.pushEventLog("debug_simulate", JSON.stringify(action));
    } catch (err) {
      store.addWarning("DebugSimError", String(err));
    }
  }

  private async simulateDgpuState(dgpuState: DgpuPowerState): Promise<void> {
    const nextStatus: DgpuStatus =
      dgpuState === "Active"
        ? {
            state: "Active",
            pstate: "P0",
            active_processes: [
              { pid: 4242, name: "vkcube", memory_mb: 128 },
              { pid: 5110, name: "blender", memory_mb: 512 },
            ],
          }
        : {
            state: dgpuState,
            pstate: dgpuState === "Suspended" ? "P8" : null,
            active_processes: [],
          };

    try {
      await api.debugSimulateRaw({
        simulate_dgpu_state: dgpuState,
        simulate_dgpu_active: dgpuState === "Active",
      });
      store.pushEventLog("debug_simulate", `dgpu_state=${dgpuState} (daemon)`);
    } catch {
      store.updateDgpuStatus(nextStatus);
      store.pushEventLog("debug_simulate", `dgpu_state=${dgpuState} (local mock preview)`);
    }
  }

  private async simulateResume(): Promise<void> {
    try {
      await api.debugSimulateRaw({ simulate_resume: true });
      store.pushEventLog("debug_simulate", "simulate_resume=true (daemon)");
    } catch {
      store.pushEventLog("debug_simulate", "simulate_resume=true (local mock event)");
    }
  }

  private async simulateExternalMonitor(): Promise<void> {
    this.extDisplaySimulated = !this.extDisplaySimulated;
    const connected = this.extDisplaySimulated;
    try {
      await api.debugSimulateRaw({ simulate_external_display: connected });
      store.pushEventLog(
        "debug_simulate",
        `external_monitor=${connected ? "connected" : "disconnected"} (daemon)`
      );
    } catch {
      store.pushEventLog(
        "debug_simulate",
        `external_monitor=${connected ? "connected" : "disconnected"} (local mock event)`
      );
    }
    this.update(store.getState());
  }

  private async simulateBatteryHealth(healthPercent: number, lowWattage: boolean): Promise<void> {
    const designWh = 80.0;
    const fullWh = Number(((designWh * healthPercent) / 100).toFixed(1));
    const nowWh = Number((fullWh * 0.85).toFixed(1));

    try {
      await api.debugSimulateRaw({
        simulate_battery_health: healthPercent,
        simulate_charger_low_wattage: lowWattage,
      });
      store.pushEventLog(
        "debug_simulate",
        `battery_health=${healthPercent}% low_wattage=${lowWattage} (daemon)`
      );
    } catch {
      store.patchDeviceState((ds) => ({
        ...ds,
        telemetry: {
          ...ds.telemetry,
          battery_health_percent: healthPercent,
          battery_energy_now_wh: nowWh,
          battery_energy_full_wh: fullWh,
          battery_energy_design_wh: designWh,
          battery_cycle_count: Math.max(12, Math.round((100 - healthPercent) * 22)),
          battery_time_remaining_mins: 210,
          on_battery_since_ms:
            ds.telemetry.power_source === "Battery"
              ? (ds.telemetry.on_battery_since_ms ?? Date.now() - 45 * 60_000)
              : Date.now() - 45 * 60_000,
          battery_min_discharge_w: 8.2,
          battery_max_discharge_w: 32.5,
          charger_low_wattage: lowWattage,
        },
      }));
      store.pushEventLog(
        "debug_simulate",
        `battery_health=${healthPercent}% (${fullWh}/${designWh} Wh) low_wattage=${lowWattage} (local mock preview)`
      );
    }
  }

  update(state: StoreState): void {
    if (!this.root) return;
    const ds = state.deviceState;

    const liveEl = this.root.querySelector<HTMLElement>('[data-el="sim-live"]');
    if (liveEl) {
      const nextLive = !ds
        ? "Source: -- | Mode: -- | CPU: -- | GPU: -- | Guard: --"
        : `Source: ${ds.telemetry.power_source} | Mode: ${ds.telemetry.power_mode} | CPU: ${ds.telemetry.cpu_temp_c.toFixed(1)}°C | GPU: ${
            ds.telemetry.gpu_temp_c !== null ? `${ds.telemetry.gpu_temp_c.toFixed(1)}°C` : "None"
          } | dGPU: ${ds.dgpu_status?.state ?? "NotPresent"} | Guard: ${ds.thermal_guard_step}/3`;
      if (liveEl.textContent !== nextLive) {
        liveEl.textContent = nextLive;
      }
    }

    this.root.querySelectorAll<HTMLButtonElement>("[data-sim-source]").forEach((btn) => {
      const active = ds?.telemetry.power_source === btn.dataset.simSource;
      btn.disabled = !state.connected;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });

    this.root.querySelectorAll<HTMLButtonElement>("[data-sim-dgpu]").forEach((btn) => {
      const active = ds?.dgpu_status?.state === btn.dataset.simDgpu;
      btn.disabled = !state.connected;
      btn.classList.toggle("btn-active", active);
      btn.setAttribute("aria-pressed", String(active));
    });

    const extBtn = this.root.querySelector<HTMLButtonElement>('[data-action="sim-ext-display"]');
    if (extBtn) {
      extBtn.textContent = `Simulate External Monitor: ${this.extDisplaySimulated ? "On" : "Off"}`;
      extBtn.classList.toggle("btn-active", this.extDisplaySimulated);
      extBtn.setAttribute("aria-pressed", String(this.extDisplaySimulated));
      extBtn.disabled = !state.connected;
    }

    const lowWattChk = this.root.querySelector<HTMLInputElement>('[data-el="low-watt-chk"]');
    if (lowWattChk && ds && ds.telemetry.charger_low_wattage !== null) {
      lowWattChk.checked = ds.telemetry.charger_low_wattage;
    }

    const ipcSelectors = [
      '[data-action="parked-custom"]',
      '[data-action="sim-resume"]',
      '[data-action="apply-bat-health"]',
      '[data-el="bat-health-slider"]',
      '[data-el="low-watt-chk"]',
      '[data-el="cpu-slider"]',
      '[data-action="apply-cpu"]',
      '[data-action="reset-cpu"]',
      '[data-el="gpu-slider"]',
      '[data-action="apply-gpu"]',
      '[data-action="reset-gpu"]',
      '[data-el="load-slider"]',
      '[data-el="noise-chk"]',
      '[data-el="err-msg"]',
      '[data-action="inject-err"]',
      '[data-action="clear-err"]',
    ];
    for (const sel of ipcSelectors) {
      const el = this.root.querySelector<HTMLButtonElement | HTMLInputElement>(sel);
      if (el) el.disabled = !state.connected;
    }

    if (this.lastEventLogRef !== state.eventLog) {
      this.lastEventLogRef = state.eventLog;
      const logEl = this.root.querySelector<HTMLElement>('[data-el="event-log"]');
      if (logEl) {
        const wasAtBottom =
          !this.logInitialized || logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 24;
        logEl.replaceChildren(...state.eventLog.map(buildEventLogRow));
        this.logInitialized = true;
        if (wasAtBottom) {
          logEl.scrollTop = logEl.scrollHeight;
        }
      }
    }
  }
}
