use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

#[cfg(not(unix))]
use legion_core::DEFAULT_TCP_ADDR;
#[cfg(unix)]
use legion_core::{DEFAULT_UNIX_SOCKET, LEGACY_UNIX_SOCKET};
use legion_core::{
    AppConfig, AutomationAction, Capabilities, DeviceState, DgpuStatus, HelloInfo, IpcEvent,
    IpcRequest, IpcResponse, PowerSource, QuickAction,
};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
#[cfg(not(unix))]
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot, Notify};

use crate::display::{env_flag_truthy, DisplayBackend, DisplaySettings};
use crate::tray::TrayController;
use crate::window;

const ACTIVE_INTERVAL_MS: u64 = 1000;
const IDLE_INTERVAL_MS: u64 = 5000;
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Default)]
struct ConnectionStatus {
    connected: bool,
    backend: Option<String>,
    capabilities: Option<Capabilities>,
    dgpu_status: Option<DgpuStatus>,
}

pub fn resolve_socket_endpoint(cli_override: Option<&str>) -> String {
    let toolkit_env = std::env::var("LEGION_TOOLKIT_SOCKET").ok();
    let legacy_env = std::env::var("LEGION_CTL_SOCKET").ok();
    #[cfg(unix)]
    let primary_exists = std::path::Path::new(DEFAULT_UNIX_SOCKET).exists();
    #[cfg(not(unix))]
    let primary_exists = false;
    resolve_socket_endpoint_with_env(
        cli_override,
        toolkit_env.as_deref(),
        legacy_env.as_deref(),
        primary_exists,
    )
}

pub(crate) fn resolve_socket_endpoint_with_env(
    cli_override: Option<&str>,
    toolkit_env: Option<&str>,
    legacy_env: Option<&str>,
    primary_exists: bool,
) -> String {
    if let Some(path) = cli_override.map(str::trim).filter(|s| !s.is_empty()) {
        return path.to_string();
    }
    if let Some(path) = toolkit_env.map(str::trim).filter(|s| !s.is_empty()) {
        return path.to_string();
    }
    if let Some(path) = legacy_env.map(str::trim).filter(|s| !s.is_empty()) {
        return path.to_string();
    }
    #[cfg(unix)]
    {
        if primary_exists || !std::path::Path::new(LEGACY_UNIX_SOCKET).exists() {
            DEFAULT_UNIX_SOCKET.to_string()
        } else {
            LEGACY_UNIX_SOCKET.to_string()
        }
    }
    #[cfg(not(unix))]
    {
        let _ = primary_exists;
        DEFAULT_TCP_ADDR.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DisplayOp {
    Refresh(u32),
    Brightness(u8),
    Resolution { width: u32, height: u32 },
    Scale(u16),
}

fn collect_startup_display_ops(config: &AppConfig, power_source: PowerSource) -> Vec<DisplayOp> {
    if !config.automation.enabled {
        return Vec::new();
    }
    let coarse = power_source.automation_trigger();
    let specific = power_source.specific_automation_trigger();
    let mut ops = Vec::new();
    for rule in &config.automation.rules {
        if !rule.enabled || !rule.run_on_startup {
            continue;
        }
        if rule.trigger != coarse && specific.as_ref() != Some(&rule.trigger) {
            continue;
        }
        for action in &rule.actions {
            match *action {
                AutomationAction::DisplayResolution { width, height } => {
                    ops.push(DisplayOp::Resolution { width, height });
                }
                AutomationAction::DisplayRefreshRate { hz } => {
                    ops.push(DisplayOp::Refresh(hz));
                }
                AutomationAction::DisplayScale { percent } => {
                    ops.push(DisplayOp::Scale(percent));
                }
                AutomationAction::DisplayBrightness { percent } => {
                    ops.push(DisplayOp::Brightness(percent));
                }
                _ => {}
            }
        }
    }
    ops
}

struct DisplayJob {
    op: DisplayOp,
    reply: Option<oneshot::Sender<Result<DisplaySettings, String>>>,
}

fn spawn_display_worker<F>(
    display: Arc<dyn DisplayBackend>,
    mut rx: mpsc::UnboundedReceiver<DisplayJob>,
    on_updated: F,
) where
    F: Fn(DisplaySettings) + Send + Sync + 'static,
{
    let future = async move {
        while let Some(job) = rx.recv().await {
            let backend = Arc::clone(&display);
            let op = job.op;
            let res = tauri::async_runtime::spawn_blocking(move || {
                match op {
                    DisplayOp::Refresh(hz) => backend.set_refresh_hz(hz)?,
                    DisplayOp::Brightness(percent) => backend.set_brightness(percent)?,
                    DisplayOp::Resolution { width, height } => {
                        backend.set_resolution(width, height)?
                    }
                    DisplayOp::Scale(percent) => backend.set_scale(percent)?,
                }
                backend.current_display_settings()
            })
            .await
            .map_err(|err| format!("display task failed: {err}"))
            .and_then(|inner| inner);

            match &res {
                Ok(settings) => on_updated(settings.clone()),
                Err(err) => eprintln!("legion-gui: display op failed: {err}"),
            }

            if let Some(reply) = job.reply {
                let _ = reply.send(res);
            }
        }
    };
    tauri::async_runtime::spawn(future);
}

pub struct IpcClient {
    display: Arc<dyn DisplayBackend>,
    socket_endpoint: String,
    next_id: AtomicU64,
    window_open: AtomicBool,
    startup_display_replayed: AtomicBool,
    sub_notify: Notify,
    status: RwLock<ConnectionStatus>,
    tray: Mutex<Option<Arc<TrayController>>>,
    outgoing_tx: Mutex<Option<mpsc::Sender<String>>>,
    display_tx: Mutex<Option<mpsc::UnboundedSender<DisplayJob>>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<serde_json::Value, String>>>>,
}

impl IpcClient {
    pub fn new_with_socket(
        display: Arc<dyn DisplayBackend>,
        socket_endpoint: String,
    ) -> Arc<Self> {
        Arc::new(Self {
            display,
            socket_endpoint,
            next_id: AtomicU64::new(1),
            window_open: AtomicBool::new(false),
            startup_display_replayed: AtomicBool::new(false),
            sub_notify: Notify::new(),
            status: RwLock::new(ConnectionStatus::default()),
            tray: Mutex::new(None),
            outgoing_tx: Mutex::new(None),
            display_tx: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
        })
    }

    pub fn start(self: &Arc<Self>, app: AppHandle, tray: Arc<TrayController>) {
        {
            let mut guard = self.tray.lock().unwrap_or_else(PoisonError::into_inner);
            *guard = Some(Arc::clone(&tray));
        }
        let (disp_tx, disp_rx) = mpsc::unbounded_channel::<DisplayJob>();
        {
            let mut guard = self
                .display_tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *guard = Some(disp_tx);
        }
        let disp_app = app.clone();
        spawn_display_worker(Arc::clone(&self.display), disp_rx, move |settings| {
            emit_if_main_open(&disp_app, "display_changed", settings);
        });
        let client = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            client.reconnect_loop(app, tray).await;
        });
    }

    fn enqueue_display_op(&self, op: DisplayOp) {
        if let Some(tx) = self
            .display_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            let _ = tx.send(DisplayJob { op, reply: None });
        }
    }

    async fn run_display_op_queued(
        &self,
        app: &AppHandle,
        op: DisplayOp,
    ) -> Result<DisplaySettings, String> {
        let maybe_tx = self
            .display_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(tx) = maybe_tx {
            let (reply_tx, reply_rx) = oneshot::channel();
            if tx
                .send(DisplayJob {
                    op: op.clone(),
                    reply: Some(reply_tx),
                })
                .is_ok()
            {
                return reply_rx
                    .await
                    .map_err(|_| "display worker channel closed".to_string())?;
            }
        }

        let display = Arc::clone(&self.display);
        let updated = tokio::task::spawn_blocking(move || {
            match op {
                DisplayOp::Refresh(hz) => display.set_refresh_hz(hz)?,
                DisplayOp::Brightness(percent) => display.set_brightness(percent)?,
                DisplayOp::Resolution { width, height } => display.set_resolution(width, height)?,
                DisplayOp::Scale(percent) => display.set_scale(percent)?,
            }
            display.current_display_settings()
        })
        .await
        .map_err(|err| format!("display task failed: {err}"))??;
        emit_if_main_open(app, "display_changed", updated.clone());
        Ok(updated)
    }

    pub fn sync_tray_quick_actions(&self, app: &AppHandle, actions: &[QuickAction]) {
        let tray = {
            let guard = self.tray.lock().unwrap_or_else(PoisonError::into_inner);
            guard.clone()
        };
        if let Some(tray) = tray {
            tray.update_quick_actions(app, actions);
        }
    }

    pub fn notify_window_state(&self, open: bool) {
        self.window_open.store(open, Ordering::SeqCst);
        self.sub_notify.notify_one();
    }

    pub fn current_subscribe_interval_ms(&self) -> u64 {
        if self.window_open.load(Ordering::SeqCst) {
            ACTIVE_INTERVAL_MS
        } else {
            IDLE_INTERVAL_MS
        }
    }

    pub fn gui_status_json(&self) -> serde_json::Value {
        let status = self
            .status
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let display = self.display.current_display_settings().ok();
        let refresh_hz = display
            .as_ref()
            .map(|d| d.refresh_hz)
            .or_else(|| self.display.current_refresh_hz().ok())
            .unwrap_or(165);
        serde_json::json!({
            "connected": status.connected,
            "backend": status.backend,
            "capabilities": status.capabilities,
            "refresh_hz": refresh_hz,
            "display": display,
            "dgpu_status": status.dgpu_status,
        })
    }

    pub async fn set_display_refresh_hz(
        &self,
        app: &AppHandle,
        hz: u32,
    ) -> Result<serde_json::Value, String> {
        let updated = self.run_display_op_queued(app, DisplayOp::Refresh(hz)).await?;
        serde_json::to_value(updated)
            .map_err(|err| format!("failed to serialize DisplaySettings: {err}"))
    }

    pub async fn set_display_brightness(
        &self,
        app: &AppHandle,
        percent: u8,
    ) -> Result<serde_json::Value, String> {
        let updated = self
            .run_display_op_queued(app, DisplayOp::Brightness(percent))
            .await?;
        serde_json::to_value(updated)
            .map_err(|err| format!("failed to serialize DisplaySettings: {err}"))
    }

    pub async fn set_display_resolution(
        &self,
        app: &AppHandle,
        width: u32,
        height: u32,
    ) -> Result<serde_json::Value, String> {
        let updated = self
            .run_display_op_queued(app, DisplayOp::Resolution { width, height })
            .await?;
        serde_json::to_value(updated)
            .map_err(|err| format!("failed to serialize DisplaySettings: {err}"))
    }

    pub async fn set_display_scale(
        &self,
        app: &AppHandle,
        percent: u16,
    ) -> Result<serde_json::Value, String> {
        let updated = self
            .run_display_op_queued(app, DisplayOp::Scale(percent))
            .await?;
        serde_json::to_value(updated)
            .map_err(|err| format!("failed to serialize DisplaySettings: {err}"))
    }

    pub async fn call(
        self: &Arc<Self>,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let tx = {
            let guard = self
                .outgoing_tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.clone()
        }
        .ok_or_else(|| "Daemon is not connected".to_string())?;

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = IpcRequest {
            id,
            method: method.to_string(),
            params,
        };
        let line = serde_json::to_string(&req)
            .map_err(|err| format!("failed to serialize request: {err}"))?;

        let (resp_tx, resp_rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            pending.insert(id, resp_tx);
        }

        if tx.send(line).await.is_err() {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            pending.remove(&id);
            return Err("Daemon connection closed before sending request".to_string());
        }

        match tokio::time::timeout(REQUEST_TIMEOUT, resp_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Daemon disconnected while waiting for response".to_string()),
            Err(_) => {
                let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
                pending.remove(&id);
                Err(format!("Daemon request '{method}' timed out"))
            }
        }
    }

    async fn reconnect_loop(self: Arc<Self>, app: AppHandle, tray: Arc<TrayController>) {
        loop {
            match connect_stream(&self.socket_endpoint).await {
                Ok((reader, writer)) => {
                    self.run_connection(&app, &tray, reader, writer).await;
                }
                Err(_) => {
                    self.mark_disconnected(&app, &tray);
                }
            }
            tokio::time::sleep(RECONNECT_DELAY).await;
        }
    }

    async fn run_connection<R, W>(
        self: &Arc<Self>,
        app: &AppHandle,
        tray: &Arc<TrayController>,
        reader: R,
        mut writer: W,
    ) where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (tx, mut rx) = mpsc::channel::<String>(64);
        {
            let mut guard = self
                .outgoing_tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *guard = Some(tx.clone());
        }

        let writer_handle = tokio::spawn(async move {
            while let Some(mut line) = rx.recv().await {
                line.push('\n');
                if writer.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if writer.flush().await.is_err() {
                    break;
                }
            }
        });

        let boot_client = Arc::clone(self);
        let boot_app = app.clone();
        let boot_tray = Arc::clone(tray);
        let bootstrap_handle = tokio::spawn(async move {
            boot_client.bootstrap_session(&boot_app, &boot_tray).await;
        });

        let sub_client = Arc::clone(self);
        let sub_tx = tx.clone();
        let sub_handle = tokio::spawn(async move {
            loop {
                sub_client.sub_notify.notified().await;
                let interval_ms = sub_client.current_subscribe_interval_ms();
                let id = sub_client.next_id.fetch_add(1, Ordering::Relaxed);
                let req = IpcRequest {
                    id,
                    method: "subscribe".to_string(),
                    params: serde_json::json!({ "interval_ms": interval_ms }),
                };
                if let Ok(line) = serde_json::to_string(&req) {
                    if sub_tx.send(line).await.is_err() {
                        break;
                    }
                }
            }
        });

        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            self.handle_incoming_line(app, tray, trimmed);
        }

        bootstrap_handle.abort();
        sub_handle.abort();
        writer_handle.abort();
        self.mark_disconnected(app, tray);
    }

    async fn bootstrap_session(self: &Arc<Self>, app: &AppHandle, tray: &Arc<TrayController>) {
        if let Ok(hello_val) = self.call("hello", serde_json::json!({})).await {
            if let Ok(info) = serde_json::from_value::<HelloInfo>(hello_val) {
                {
                    let mut status = self.status.write().unwrap_or_else(PoisonError::into_inner);
                    status.connected = true;
                    status.backend = Some(info.backend);
                    status.capabilities = Some(info.capabilities);
                }
                emit_if_main_open(app, "daemon_status", self.gui_status_json());
            }
        }

        let interval_ms = self.current_subscribe_interval_ms();
        let _ = self
            .call("subscribe", serde_json::json!({ "interval_ms": interval_ms }))
            .await;

        let mut loaded_config: Option<AppConfig> = None;
        if let Ok(config_val) = self.call("get_config", serde_json::json!({})).await {
            if let Ok(config) = serde_json::from_value::<AppConfig>(config_val) {
                tray.update_quick_actions(app, &config.quick_actions);
                loaded_config = Some(config);
            }
        }

        if let Ok(state_val) = self.call("get_state", serde_json::json!({})).await {
            if let Ok(state) = serde_json::from_value::<DeviceState>(state_val) {
                {
                    let mut status = self.status.write().unwrap_or_else(PoisonError::into_inner);
                    status.dgpu_status = Some(state.dgpu_status.clone());
                }
                tray.update_from_state(&state);

                let mut refresh_handled = false;
                if let Some(ref config) = loaded_config {
                    if !self.startup_display_replayed.swap(true, Ordering::SeqCst) {
                        let ops =
                            collect_startup_display_ops(config, state.telemetry.power_source);
                        if !ops.is_empty() {
                            refresh_handled =
                                ops.iter().any(|op| matches!(op, DisplayOp::Refresh(_)));
                            for op in ops {
                                self.enqueue_display_op(op);
                            }
                        }
                    }
                    if !refresh_handled && config.auto_switch_refresh_rate {
                        self.enqueue_display_op(DisplayOp::Refresh(state.target_refresh_hz));
                    }
                }
                emit_if_main_open(app, "state_changed", state);
            }
        }
    }

    fn handle_incoming_line(
        self: &Arc<Self>,
        app: &AppHandle,
        tray: &Arc<TrayController>,
        line: &str,
    ) {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            eprintln!("legion-gui: invalid JSON line from daemon: {line}");
            return;
        };

        if value.get("id").is_some() {
            if let Ok(resp) = serde_json::from_value::<IpcResponse>(value) {
                self.resolve_response(resp);
            }
            return;
        }

        if value.get("event").is_some() {
            if let Ok(event) = serde_json::from_value::<IpcEvent>(value) {
                self.dispatch_event(app, tray, event);
            }
        }
    }

    fn resolve_response(&self, resp: IpcResponse) {
        let waiter = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            pending.remove(&resp.id)
        };
        if let Some(tx) = waiter {
            let outcome = match resp.error {
                Some(err) => Err(format!("{}: {}", err.code, err.message)),
                None => Ok(resp.result.unwrap_or(serde_json::Value::Null)),
            };
            let _ = tx.send(outcome);
        }
    }

    fn dispatch_event(
        self: &Arc<Self>,
        app: &AppHandle,
        tray: &Arc<TrayController>,
        event: IpcEvent,
    ) {
        match event {
            IpcEvent::Telemetry(telemetry) => {
                emit_if_main_open(app, "telemetry", telemetry);
            }
            IpcEvent::StateChanged(state) => {
                {
                    let mut status = self.status.write().unwrap_or_else(PoisonError::into_inner);
                    status.dgpu_status = Some(state.dgpu_status.clone());
                }
                tray.update_from_state(&state);
                emit_if_main_open(app, "state_changed", state);
            }
            IpcEvent::DisplayRefreshRequested { hz } => {
                self.enqueue_display_op(DisplayOp::Refresh(hz));
            }
            IpcEvent::DisplayBrightnessRequested { percent } => {
                self.enqueue_display_op(DisplayOp::Brightness(percent));
            }
            IpcEvent::DisplayResolutionRequested { width, height } => {
                self.enqueue_display_op(DisplayOp::Resolution { width, height });
            }
            IpcEvent::DisplayScaleRequested { percent } => {
                self.enqueue_display_op(DisplayOp::Scale(percent));
            }
            IpcEvent::DgpuStatusChanged { status } => {
                {
                    let mut guard = self.status.write().unwrap_or_else(PoisonError::into_inner);
                    guard.dgpu_status = Some(status.clone());
                }
                emit_if_main_open(app, "dgpu_status", status);
            }
            IpcEvent::RuntimeGpuModeChanged {
                mode,
                vfs_locked,
                active_leases,
            } => {
                emit_if_main_open(
                    app,
                    "runtime_gpu_mode_changed",
                    serde_json::json!({
                        "mode": mode,
                        "vfs_locked": vfs_locked,
                        "active_leases": active_leases,
                    }),
                );
            }
            IpcEvent::BuildBoostChanged {
                active,
                expires_at_ms,
            } => {
                emit_if_main_open(
                    app,
                    "build_boost_changed",
                    serde_json::json!({
                        "active": active,
                        "expires_at_ms": expires_at_ms,
                    }),
                );
            }
            IpcEvent::NotifyRequested { title, body } => {
                send_desktop_notification(title, body);
            }
            IpcEvent::RunCommandRequested { command, args } => {
                spawn_unprivileged_user_command(command, args);
            }
            IpcEvent::TurnOffDisplayRequested => {
                let display = Arc::clone(&self.display);
                tauri::async_runtime::spawn(async move {
                    match tokio::task::spawn_blocking(move || display.turn_off_display()).await {
                        Ok(Ok(())) => {}
                        Ok(Err(err)) => {
                            eprintln!("legion-gui: failed to turn off display: {err}");
                        }
                        Err(err) => {
                            eprintln!("legion-gui: turn off display task failed: {err}");
                        }
                    }
                });
            }
            IpcEvent::AudioMuteRequested { muted } => {
                let display = Arc::clone(&self.display);
                tauri::async_runtime::spawn(async move {
                    match tokio::task::spawn_blocking(move || display.set_audio_mute(muted)).await {
                        Ok(Ok(())) => {}
                        Ok(Err(err)) => {
                            eprintln!("legion-gui: failed to set audio mute ({muted}): {err}");
                        }
                        Err(err) => {
                            eprintln!("legion-gui: audio mute task failed: {err}");
                        }
                    }
                });
            }
            IpcEvent::AutomationRuleExecuted {
                rule_id,
                trigger,
                applied_steps,
                skipped_steps,
            } => {
                emit_if_main_open(
                    app,
                    "automation_executed",
                    serde_json::json!({
                        "rule_id": rule_id,
                        "trigger": trigger,
                        "applied_steps": applied_steps,
                        "skipped_steps": skipped_steps,
                    }),
                );
            }
            IpcEvent::PresetApplied { preset_id, reason } => {
                emit_if_main_open(
                    app,
                    "preset_applied",
                    serde_json::json!({ "preset_id": preset_id, "reason": reason }),
                );
            }
            IpcEvent::ThermalGuardTriggered {
                step,
                active,
                cpu_temp_c,
                gpu_temp_c,
            } => {
                emit_if_main_open(
                    app,
                    "thermal_guard",
                    serde_json::json!({
                        "step": step,
                        "active": active,
                        "cpu_temp_c": cpu_temp_c,
                        "gpu_temp_c": gpu_temp_c,
                    }),
                );
            }
            IpcEvent::Warning { code, message } => {
                emit_if_main_open(
                    app,
                    "warning",
                    serde_json::json!({ "code": code, "message": message }),
                );
            }
        }
    }

    fn mark_disconnected(&self, app: &AppHandle, tray: &Arc<TrayController>) {
        {
            let mut guard = self
                .outgoing_tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *guard = None;
        }
        {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            for (_, tx) in pending.drain() {
                let _ = tx.send(Err("Disconnected from daemon".to_string()));
            }
        }
        let was_connected = {
            let mut status = self.status.write().unwrap_or_else(PoisonError::into_inner);
            let prev = status.connected;
            status.connected = false;
            status.backend = None;
            status.capabilities = None;
            status.dgpu_status = None;
            prev
        };

        tray.set_disconnected();
        if was_connected {
            emit_if_main_open(app, "daemon_status", self.gui_status_json());
        }
    }
}

fn send_desktop_notification(title: String, body: String) {
    #[cfg(target_os = "linux")]
    {
        let _ = std::thread::Builder::new()
            .name("legion-notify".to_string())
            .spawn(move || {
                match Command::new("notify-send")
                    .arg("--app-name=LegionLinuxToolkit")
                    .arg("--")
                    .arg(&title)
                    .arg(&body)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .output()
                {
                    Ok(out) if out.status.success() => {}
                    Ok(out) => {
                        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        eprintln!("legion-gui: notify-send failed: {stderr}");
                    }
                    Err(err) => {
                        eprintln!("legion-gui: failed to launch notify-send: {err}");
                    }
                }
            });
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("[Notification] {title}: {body}");
    }
}

fn spawn_unprivileged_user_command(command: String, args: Vec<String>) {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        eprintln!("legion-gui: ignoring empty RunCommandRequested");
        return;
    }
    if env_flag_truthy(
        std::env::var("LEGION_DISABLE_RUN_COMMAND")
            .ok()
            .as_deref(),
    ) {
        eprintln!("legion-gui: RunCommandRequested blocked by LEGION_DISABLE_RUN_COMMAND");
        return;
    }
    if is_running_as_root() {
        eprintln!(
            "legion-gui: refusing to execute user command '{trimmed}' while running as root"
        );
        return;
    }

    let program = trimmed.to_string();
    let _ = std::thread::Builder::new()
        .name("legion-user-cmd".to_string())
        .spawn(move || {
            eprintln!("legion-gui: executing user command '{program}' ({} args)", args.len());
            match Command::new(&program)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
            {
                Ok(status) if status.success() => {}
                Ok(status) => {
                    eprintln!("legion-gui: user command '{program}' exited with {status}");
                }
                Err(err) => {
                    eprintln!("legion-gui: failed to spawn user command '{program}': {err}");
                }
            }
        });
}

pub(crate) fn is_running_as_root() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/status")
            .map(|content| parse_proc_status_is_root(&content))
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_proc_status_is_root(content: &str) -> bool {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let mut uids = rest.split_whitespace();
            let real_uid = uids.next();
            let effective_uid = uids.next();
            return real_uid == Some("0") || effective_uid == Some("0");
        }
    }
    false
}

fn emit_if_main_open<S: serde::Serialize + Clone>(app: &AppHandle, event: &str, payload: S) {
    if app.get_webview_window(window::MAIN_WINDOW_LABEL).is_some() {
        let _ = app.emit(event, payload);
    }
}

#[cfg(not(unix))]
async fn connect_stream(
    endpoint: &str,
) -> std::io::Result<(
    tokio::net::tcp::OwnedReadHalf,
    tokio::net::tcp::OwnedWriteHalf,
)> {
    let stream = TcpStream::connect(endpoint).await?;
    Ok(stream.into_split())
}

#[cfg(unix)]
async fn connect_stream(
    endpoint: &str,
) -> std::io::Result<(
    tokio::net::unix::OwnedReadHalf,
    tokio::net::unix::OwnedWriteHalf,
)> {
    let stream = UnixStream::connect(endpoint).await?;
    Ok(stream.into_split())
}

#[cfg(test)]
mod tests {
    use super::{
        parse_proc_status_is_root, resolve_socket_endpoint, resolve_socket_endpoint_with_env,
        IpcClient,
    };
    use crate::display::MockDisplay;
    use std::sync::Arc;

    #[test]
    fn subscription_interval_tracks_window_state() {
        let client = IpcClient::new_with_socket(
            Arc::new(MockDisplay::new()),
            resolve_socket_endpoint(None),
        );
        assert_eq!(client.current_subscribe_interval_ms(), 5000);
        client.notify_window_state(true);
        assert_eq!(client.current_subscribe_interval_ms(), 1000);
        client.notify_window_state(false);
        assert_eq!(client.current_subscribe_interval_ms(), 5000);
    }

    #[test]
    fn gui_status_reflects_disconnected_defaults() {
        let client = IpcClient::new_with_socket(
            Arc::new(MockDisplay::new()),
            resolve_socket_endpoint(None),
        );
        let status = client.gui_status_json();
        assert_eq!(status["connected"], serde_json::json!(false));
        assert!(status["backend"].is_null());
        assert!(status["dgpu_status"].is_null());
        assert_eq!(status["refresh_hz"], serde_json::json!(165));
        assert_eq!(
            status["display"]["brightness_percent"],
            serde_json::json!(80)
        );
        assert_eq!(status["display"]["width"], serde_json::json!(2560));
        assert_eq!(status["display"]["height"], serde_json::json!(1600));
        assert_eq!(status["display"]["scale_percent"], serde_json::json!(150));
        assert_eq!(status["display"]["refresh_hz"], serde_json::json!(165));
    }

    #[test]
    fn socket_endpoint_precedence_cli_then_toolkit_env_then_legacy_env_then_default() {
        assert_eq!(
            resolve_socket_endpoint_with_env(
                Some("/tmp/cli.sock"),
                Some("/tmp/toolkit.sock"),
                Some("/tmp/legacy.sock"),
                true
            ),
            "/tmp/cli.sock"
        );
        assert_eq!(
            resolve_socket_endpoint_with_env(
                Some("  "),
                Some("/tmp/toolkit.sock"),
                Some("/tmp/legacy.sock"),
                true
            ),
            "/tmp/toolkit.sock"
        );
        assert_eq!(
            resolve_socket_endpoint_with_env(None, Some(" "), Some("/tmp/legacy.sock"), true),
            "/tmp/legacy.sock"
        );
        let fallback = resolve_socket_endpoint_with_env(None, None, None, true);
        #[cfg(unix)]
        assert_eq!(fallback, legion_core::DEFAULT_UNIX_SOCKET);
        #[cfg(not(unix))]
        assert_eq!(fallback, legion_core::DEFAULT_TCP_ADDR);
    }

    #[test]
    fn proc_status_root_detection_works() {
        assert!(parse_proc_status_is_root("Name:\tlegion-gui\nUid:\t0\t0\t0\t0\n"));
        assert!(parse_proc_status_is_root("Name:\tlegion-gui\nUid:\t1000\t0\t0\t0\n"));
        assert!(!parse_proc_status_is_root(
            "Name:\tlegion-gui\nUid:\t1000\t1000\t1000\t1000\n"
        ));
        assert!(!parse_proc_status_is_root("Name:\tlegion-gui\n"));
    }

    #[tokio::test]
    async fn display_queue_executes_operations_strictly_in_fifo_order() {
        use super::{spawn_display_worker, DisplayJob, DisplayOp};
        use crate::display::{DisplayBackend, DisplaySettings};
        use std::sync::Mutex;
        use std::time::Duration;
        use tokio::sync::{mpsc, oneshot};

        struct RecordingDisplay {
            log: Mutex<Vec<String>>,
            settings: Mutex<DisplaySettings>,
        }

        impl DisplayBackend for RecordingDisplay {
            fn current_refresh_hz(&self) -> Result<u32, String> {
                Ok(self.settings.lock().unwrap().refresh_hz)
            }
            fn set_refresh_hz(&self, hz: u32) -> Result<(), String> {
                let cur = self.settings.lock().unwrap().clone();
                self.log
                    .lock()
                    .unwrap()
                    .push(format!("hz:{hz}@{}x{}", cur.width, cur.height));
                self.settings.lock().unwrap().refresh_hz = hz;
                Ok(())
            }
            fn current_display_settings(&self) -> Result<DisplaySettings, String> {
                Ok(self.settings.lock().unwrap().clone())
            }
            fn set_brightness(&self, percent: u8) -> Result<(), String> {
                self.log.lock().unwrap().push(format!("bright:{percent}"));
                self.settings.lock().unwrap().brightness_percent = percent;
                Ok(())
            }
            fn set_resolution(&self, width: u32, height: u32) -> Result<(), String> {
                // Intentionally slower than set_refresh_hz to catch any parallel race.
                std::thread::sleep(Duration::from_millis(80));
                self.log
                    .lock()
                    .unwrap()
                    .push(format!("res:{width}x{height}"));
                let mut s = self.settings.lock().unwrap();
                s.width = width;
                s.height = height;
                Ok(())
            }
            fn set_scale(&self, percent: u16) -> Result<(), String> {
                let cur = self.settings.lock().unwrap().clone();
                self.log
                    .lock()
                    .unwrap()
                    .push(format!("scale:{percent}@{}x{}", cur.width, cur.height));
                self.settings.lock().unwrap().scale_percent = percent;
                Ok(())
            }
            fn turn_off_display(&self) -> Result<(), String> {
                Ok(())
            }
            fn set_audio_mute(&self, _muted: bool) -> Result<(), String> {
                Ok(())
            }
        }

        let rec = Arc::new(RecordingDisplay {
            log: Mutex::new(Vec::new()),
            settings: Mutex::new(DisplaySettings::default()),
        });
        let (tx, rx) = mpsc::unbounded_channel::<DisplayJob>();
        let emitted = Arc::new(Mutex::new(Vec::new()));
        let emitted_cb = Arc::clone(&emitted);
        spawn_display_worker(Arc::clone(&rec) as Arc<dyn DisplayBackend>, rx, move |s| {
            emitted_cb.lock().unwrap().push(s);
        });

        let (done_tx, done_rx) = oneshot::channel();
        tx.send(DisplayJob {
            op: DisplayOp::Resolution {
                width: 1680,
                height: 1050,
            },
            reply: None,
        })
        .unwrap();
        tx.send(DisplayJob {
            op: DisplayOp::Refresh(60),
            reply: None,
        })
        .unwrap();
        tx.send(DisplayJob {
            op: DisplayOp::Scale(100),
            reply: None,
        })
        .unwrap();
        tx.send(DisplayJob {
            op: DisplayOp::Brightness(15),
            reply: Some(done_tx),
        })
        .unwrap();

        let final_settings = done_rx.await.unwrap().unwrap();
        assert_eq!(
            *rec.log.lock().unwrap(),
            vec![
                "res:1680x1050",
                "hz:60@1680x1050",
                "scale:100@1680x1050",
                "bright:15",
            ]
        );
        assert_eq!(final_settings.width, 1680);
        assert_eq!(final_settings.height, 1050);
        assert_eq!(final_settings.refresh_hz, 60);
        assert_eq!(final_settings.scale_percent, 100);
        assert_eq!(final_settings.brightness_percent, 15);
        assert_eq!(emitted.lock().unwrap().len(), 4);
    }

    #[test]
    fn collect_startup_display_ops_replays_matching_rule_in_order() {
        use super::{collect_startup_display_ops, DisplayOp};
        use legion_core::{AppConfig, PowerSource};

        let mut cfg = AppConfig::default();
        // Disabled automation produces no ops.
        assert!(collect_startup_display_ops(&cfg, PowerSource::Battery).is_empty());

        cfg.automation.enabled = true;
        let bat_ops = collect_startup_display_ops(&cfg, PowerSource::Battery);
        assert_eq!(
            bat_ops,
            vec![
                DisplayOp::Resolution {
                    width: 1680,
                    height: 1050,
                },
                DisplayOp::Refresh(60),
                DisplayOp::Scale(100),
                DisplayOp::Brightness(50),
            ]
        );

        let ac_ops = collect_startup_display_ops(&cfg, PowerSource::AcFull);
        assert_eq!(
            ac_ops,
            vec![
                DisplayOp::Resolution {
                    width: 2560,
                    height: 1600,
                },
                DisplayOp::Refresh(165),
                DisplayOp::Scale(100),
                DisplayOp::Brightness(80),
            ]
        );
    }
}
