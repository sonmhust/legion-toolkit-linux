import type { DisplaySettings } from "./api";
import type {
  AppConfig,
  Capabilities,
  DeviceState,
  DgpuStatus,
  GpuLeaseInfo,
  HardwareProfile,
  RuntimeGpuMode,
  Telemetry,
} from "./bindings";

export type TabId = "dashboard" | "tuning" | "hardware" | "automation" | "settings" | "debug";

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
  autostartEnabled: boolean;
  closeModalOpen: boolean;
  warnings: WarningItem[];
  eventLog: EventLogEntry[];
  telemetryHistory: TelemetrySample[];
  buildBoostExpiresAtMs: number | null;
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
    autostartEnabled: true,
    closeModalOpen: false,
    warnings: [],
    eventLog: [],
    telemetryHistory: [],
    buildBoostExpiresAtMs: null,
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

  updateRuntimeGpuMode(
    mode: RuntimeGpuMode,
    vfsLocked: boolean,
    activeLeases: GpuLeaseInfo[]
  ): void {
    const current = this.state.deviceState;
    if (!current) return;
    this.setState({
      deviceState: {
        ...current,
        runtime_gpu_mode: mode,
        gpu_vfs_locked: vfsLocked,
        active_gpu_leases: activeLeases,
      },
    });
  }

  updateBuildBoost(active: boolean, expiresAtMs: number | null): void {
    const current = this.state.deviceState;
    this.setState({
      buildBoostExpiresAtMs: active ? expiresAtMs : null,
      deviceState: current ? { ...current, build_boost_active: active } : current,
    });
  }

  updateHardwareProfile(profile: HardwareProfile): void {
    const current = this.state.deviceState;
    if (!current) return;
    this.setState({
      deviceState: { ...current, hardware_profile: profile },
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
    const next = this.state.warnings.filter((w) => w.code !== code);
    if (next.length !== this.state.warnings.length) {
      this.setState({ warnings: next });
    }
  }

  pushEventLog(kind: string, detail: string): void {
    const d = new Date();
    const hh = String(d.getHours()).padStart(2, "0");
    const mm = String(d.getMinutes()).padStart(2, "0");
    const ss = String(d.getSeconds()).padStart(2, "0");
    const entry: EventLogEntry = { time: `${hh}:${mm}:${ss}`, kind, detail };
    const eventLog = [...this.state.eventLog, entry].slice(-MAX_EVENT_LOG);
    this.setState({ eventLog });
  }
}

export const store = new Store();
