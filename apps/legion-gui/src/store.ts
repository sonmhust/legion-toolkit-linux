import type { DisplaySettings } from "./api";
import type { AppConfig, Capabilities, DeviceState, DgpuStatus, Telemetry } from "./bindings";

export type TabId = "dashboard" | "tuning" | "automation" | "debug";

export interface TelemetrySample {
  cpuTemp: number;
  totalW: number;
}

export interface WarningItem {
  id: number;
  code: string;
  message: string;
}

export interface EventLogEntry {
  time: string;
  kind: string;
  detail: string;
}

export interface StoreState {
  connected: boolean;
  backend: string | null;
  capabilities: Capabilities | null;
  refreshHz: number;
  display: DisplaySettings | null;
  deviceState: DeviceState | null;
  config: AppConfig | null;
  activeTab: TabId;
  warnings: WarningItem[];
  eventLog: EventLogEntry[];
  telemetryHistory: TelemetrySample[];
}

export type StoreListener = (state: StoreState, prev: StoreState) => void;

export const MAX_TELEMETRY_HISTORY = 24;
const MAX_EVENT_LOG = 150;

export function toTelemetrySample(telemetry: Telemetry): TelemetrySample {
  const cpuTemp = Number.isFinite(telemetry.cpu_temp_c) ? telemetry.cpu_temp_c : 0;
  const cpuW =
    telemetry.cpu_package_w !== null && Number.isFinite(telemetry.cpu_package_w)
      ? telemetry.cpu_package_w
      : 0;
  const gpuW =
    telemetry.gpu_w !== null && Number.isFinite(telemetry.gpu_w) ? telemetry.gpu_w : 0;
  return {
    cpuTemp,
    totalW: Math.max(0, cpuW + gpuW),
  };
}

class Store {
  private state: StoreState = {
    connected: false,
    backend: null,
    capabilities: null,
    refreshHz: 165,
    display: null,
    deviceState: null,
    config: null,
    activeTab: "dashboard",
    warnings: [],
    eventLog: [],
    telemetryHistory: [],
  };

  private listeners = new Set<StoreListener>();
  private nextWarningId = 1;

  getState(): StoreState {
    return this.state;
  }

  setState(patch: Partial<StoreState>): void {
    const prev = this.state;
    this.state = { ...prev, ...patch };
    for (const listener of this.listeners) {
      listener(this.state, prev);
    }
  }

  subscribe(listener: StoreListener): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  updateTelemetry(telemetry: Telemetry): void {
    const current = this.state.deviceState;
    const telemetryHistory = [
      ...this.state.telemetryHistory,
      toTelemetrySample(telemetry),
    ].slice(-MAX_TELEMETRY_HISTORY);
    this.setState({
      deviceState: current ? { ...current, telemetry } : current,
      telemetryHistory,
    });
  }

  updateDgpuStatus(dgpuStatus: DgpuStatus): void {
    const current = this.state.deviceState;
    if (!current) return;
    this.setState({
      deviceState: { ...current, dgpu_status: dgpuStatus },
    });
  }

  patchDeviceState(mutator: (ds: DeviceState) => DeviceState): void {
    const current = this.state.deviceState;
    if (!current) return;
    this.setState({
      deviceState: mutator(current),
    });
  }

  clearTelemetryHistory(): void {
    this.setState({ telemetryHistory: [] });
  }

  seedTelemetryHistoryIfEmpty(ds: DeviceState): void {
    if (this.state.telemetryHistory.length === 0) {
      this.setState({ telemetryHistory: [toTelemetrySample(ds.telemetry)] });
    }
  }

  addWarning(code: string, message: string): void {
    const item: WarningItem = { id: this.nextWarningId++, code, message };
    const warnings = [...this.state.warnings, item].slice(-6);
    this.setState({ warnings });
  }

  dismissWarning(id: number): void {
    this.setState({
      warnings: this.state.warnings.filter((w) => w.id !== id),
    });
  }

  clearWarningsByCode(code: string): void {
    const warnings = this.state.warnings.filter((w) => w.code !== code);
    if (warnings.length !== this.state.warnings.length) {
      this.setState({ warnings });
    }
  }

  pushEventLog(kind: string, detail: string): void {
    const now = new Date();
    const time = now.toTimeString().slice(0, 8);
    const next = [...this.state.eventLog, { time, kind, detail }];
    if (next.length > MAX_EVENT_LOG) {
      next.splice(0, next.length - MAX_EVENT_LOG);
    }
    this.setState({ eventLog: next });
  }
}

export const store = new Store();
