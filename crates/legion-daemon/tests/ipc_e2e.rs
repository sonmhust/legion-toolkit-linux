#![cfg(any(feature = "mock", target_os = "windows"))]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use legion_core::{
    AppConfig, AutomationAction, AutomationRule, AutomationRunOutcome, AutomationTrigger,
    CommandOutcome, DebugSimAction, DeviceState, GpuWorkingMode, HelloInfo, IpcEvent, IpcRequest,
    IpcResponse, KeyboardBacklight, PowerMode, PowerSource, PresetId, SoftLimits, Toggle,
};
use legion_daemon::config_store::ConfigStore;
use legion_daemon::ipc_server;
use legion_daemon::mock_backend::MockBackend;
use legion_daemon::runtime::DaemonRuntime;

struct TempConfigGuard {
    dir: PathBuf,
    config_path: PathBuf,
}

impl TempConfigGuard {
    fn new(test_name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "legion_daemon_e2e_{test_name}_{}_{}",
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let config_path = dir.join("config.toml");
        Self { dir, config_path }
    }
}

impl Drop for TempConfigGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct TestClient {
    reader: BufReader<OwnedReadHalf>,
    writer: OwnedWriteHalf,
    next_id: u64,
    events: VecDeque<IpcEvent>,
}

impl TestClient {
    async fn connect(addr: std::net::SocketAddr) -> Self {
        let stream = TcpStream::connect(addr).await.expect("connect to daemon");
        let (read_half, write_half) = stream.into_split();
        Self {
            reader: BufReader::new(read_half),
            writer: write_half,
            next_id: 1,
            events: VecDeque::new(),
        }
    }

    async fn call_raw(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> IpcResponse {
        let id = self.next_id;
        self.next_id += 1;

        let req = IpcRequest {
            id,
            method: method.to_string(),
            params,
        };
        let mut line = serde_json::to_string(&req).expect("serialize request");
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .expect("write request");
        self.writer.flush().await.expect("flush request");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let mut raw = String::new();
            let read_fut = self.reader.read_line(&mut raw);
            let n = tokio::time::timeout_at(deadline, read_fut)
                .await
                .expect("timeout waiting for IPC response")
                .expect("read line");
            assert!(n > 0, "daemon closed connection unexpectedly");

            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }

            let val: serde_json::Value = serde_json::from_str(trimmed).expect("valid json line");
            if val.get("event").is_some() {
                let ev: IpcEvent = serde_json::from_value(val).expect("valid IpcEvent");
                self.events.push_back(ev);
                continue;
            }

            let resp: IpcResponse = serde_json::from_value(val).expect("valid IpcResponse");
            if resp.id == id {
                return resp;
            }
        }
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> T {
        let resp = self.call_raw(method, params).await;
        assert!(
            resp.error.is_none(),
            "unexpected IPC error for {method}: {:?}",
            resp.error
        );
        let result = resp.result.expect("missing result");
        serde_json::from_value(result).expect("deserialize result")
    }

    async fn wait_for_event<F>(&mut self, timeout: Duration, mut predicate: F) -> IpcEvent
    where
        F: FnMut(&IpcEvent) -> bool,
    {
        for idx in 0..self.events.len() {
            if predicate(&self.events[idx]) {
                return self.events.remove(idx).expect("index valid");
            }
        }

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let mut raw = String::new();
            let read_fut = self.reader.read_line(&mut raw);
            let n = tokio::time::timeout_at(deadline, read_fut)
                .await
                .expect("timeout waiting for expected IpcEvent")
                .expect("read line");
            assert!(n > 0, "daemon closed connection while waiting for event");

            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let ev: IpcEvent = serde_json::from_str(trimmed).expect("expected IpcEvent");
            if predicate(&ev) {
                return ev;
            }
            self.events.push_back(ev);
        }
    }
}

struct TestServer {
    addr: std::net::SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    poll_handle: tokio::task::JoinHandle<()>,
    ipc_handle: tokio::task::JoinHandle<()>,
    _temp: TempConfigGuard,
}

impl TestServer {
    async fn start(test_name: &str) -> Self {
        let temp = TempConfigGuard::new(test_name);
        let store = ConfigStore::new(temp.config_path.clone());
        let mock = Arc::new(MockBackend::new());
        let runtime = Arc::new(
            DaemonRuntime::new_mock(mock, store)
                .await
                .expect("init mock runtime"),
        );

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");

        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let poll_rt = Arc::clone(&runtime);
        let poll_rx = shutdown_rx.clone();
        let poll_handle = tokio::spawn(async move {
            poll_rt.run_poll_loop(poll_rx).await;
        });

        let ipc_rt = Arc::clone(&runtime);
        let ipc_rx = shutdown_rx.clone();
        let ipc_handle = tokio::spawn(async move {
            ipc_server::serve_tcp_listener(listener, ipc_rt, ipc_rx)
                .await
                .expect("serve tcp");
        });

        Self {
            addr,
            shutdown_tx,
            poll_handle,
            ipc_handle,
            _temp: temp,
        }
    }

    async fn stop(self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.poll_handle.await;
        let _ = self.ipc_handle.await;
    }
}

#[tokio::test]
async fn e2e_power_transitions_debounce_battery_lock_and_parked_custom_quirk() {
    let server = TestServer::start("transitions").await;
    let mut client = TestClient::connect(server.addr).await;

    // 1. Handshake and initial state
    let hello: HelloInfo = client.call("hello", serde_json::Value::Null).await;
    assert_eq!(hello.protocol_version, legion_core::PROTOCOL_VERSION);
    assert_eq!(hello.backend, "mock");
    assert!(hello.capabilities.custom_mode);

    let initial: DeviceState = client.call("get_state", serde_json::json!({})).await;
    assert_eq!(initial.telemetry.power_source, PowerSource::AcFull);
    assert_eq!(initial.telemetry.power_mode, PowerMode::Balanced);
    assert_eq!(initial.active_preset, Some(PresetId::Full300W));
    assert_eq!(initial.target_refresh_hz, 165);
    assert_eq!(initial.soft_limits, None);

    // Subscribe at 100ms for responsive tests.
    let _: serde_json::Value = client
        .call("subscribe", serde_json::json!({ "interval_ms": 100 }))
        .await;

    // 2. Verify default 3000ms debounce ignores transient < 3s power flip.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetPowerSource(PowerSource::AcLowWattage) }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let mid_bounce: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(mid_bounce.active_preset, Some(PresetId::Full300W));

    // Bounce back to AcFull before 3s completes.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetPowerSource(PowerSource::AcFull) }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(2400)).await;
    let after_bounce: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(after_bounce.active_preset, Some(PresetId::Full300W));
    assert_eq!(after_bounce.telemetry.power_mode, PowerMode::Balanced);

    // 3. Sustained 300W (AcFull) -> 170W (AcLowWattage) transition after >= 3000ms.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetPowerSource(PowerSource::AcLowWattage) }),
        )
        .await;
    client
        .wait_for_event(Duration::from_secs(5), |ev| {
            matches!(
                ev,
                IpcEvent::PresetApplied {
                    preset_id: PresetId::Soft170W,
                    ..
                }
            )
        })
        .await;

    let state_170w: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(state_170w.active_preset, Some(PresetId::Soft170W));
    assert_eq!(state_170w.telemetry.power_mode, PowerMode::Balanced);
    assert_eq!(state_170w.target_refresh_hz, 165);
    assert_eq!(
        state_170w.soft_limits,
        Some(SoftLimits {
            cpu_pl1_w: 40,
            cpu_pl2_w: 55,
            gpu_w: Some(80),
        })
    );

    // Shorten debounce via update_config for fast remaining transitions.
    let mut cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
    cfg.power_source_debounce_ms = 150;
    let updated_cfg: AppConfig = client
        .call("update_config", serde_json::json!({ "config": cfg }))
        .await;
    assert_eq!(updated_cfg.power_source_debounce_ms, 150);

    // 4. 170W (AcLowWattage) -> Battery transition.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetPowerSource(PowerSource::Battery) }),
        )
        .await;
    client
        .wait_for_event(Duration::from_secs(3), |ev| {
            matches!(
                ev,
                IpcEvent::PresetApplied {
                    preset_id: PresetId::BatterySaver,
                    ..
                }
            )
        })
        .await;
    client
        .wait_for_event(Duration::from_secs(2), |ev| {
            matches!(ev, IpcEvent::DisplayRefreshRequested { hz: 60 })
        })
        .await;

    let state_bat: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(state_bat.active_preset, Some(PresetId::BatterySaver));
    assert_eq!(state_bat.telemetry.power_mode, PowerMode::Quiet);
    assert_eq!(state_bat.target_refresh_hz, 60);

    // 5. Custom mode must be hard-blocked on Battery.
    let custom_resp = client
        .call_raw("set_power_mode", serde_json::json!({ "mode": PowerMode::Custom }))
        .await;
    let err = custom_resp.error.expect("Custom on battery must fail");
    assert_eq!(err.code, "BlockedOnBattery");

    // 6. TriggerParkedCustomQuirk on Battery -> AC reconnect -> readback mismatch + retry + Warning.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::TriggerParkedCustomQuirk }),
        )
        .await;
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetPowerSource(PowerSource::AcFull) }),
        )
        .await;

    client
        .wait_for_event(Duration::from_secs(3), |ev| {
            matches!(ev, IpcEvent::Warning { code, .. } if code == "ParkedCustomRecovered")
        })
        .await;
    client
        .wait_for_event(Duration::from_secs(3), |ev| {
            matches!(
                ev,
                IpcEvent::PresetApplied {
                    preset_id: PresetId::Full300W,
                    ..
                }
            )
        })
        .await;

    let recovered: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(recovered.active_preset, Some(PresetId::Full300W));
    assert_eq!(recovered.telemetry.power_mode, PowerMode::Balanced);
    assert_eq!(recovered.soft_limits, None);

    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn e2e_config_validation_toggles_and_debug_sim_error_injection() {
    let server = TestServer::start("validation_and_sim").await;
    let mut client = TestClient::connect(server.addr).await;

    let _: serde_json::Value = client
        .call("subscribe", serde_json::json!({ "interval_ms": 100 }))
        .await;

    // 1. update_config rejects PL2 < PL1 without mutating stored config or state.
    let orig_cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
    let mut bad_cfg = orig_cfg.clone();
    bad_cfg.presets[1].soft_limits = Some(SoftLimits {
        cpu_pl1_w: 70,
        cpu_pl2_w: 50,
        gpu_w: Some(80),
    });
    bad_cfg.keyboard_backlight = KeyboardBacklight::High;

    let bad_resp = client
        .call_raw("update_config", serde_json::json!({ "config": bad_cfg }))
        .await;
    let err = bad_resp.error.expect("invalid PL2 < PL1 must be rejected");
    assert_eq!(err.code, "OutOfRange");

    let after_bad_cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
    assert_eq!(after_bad_cfg, orig_cfg);

    // 2. Conservation vs RapidCharge mutual exclusion.
    let out1: CommandOutcome = client
        .call(
            "set_toggle",
            serde_json::json!({ "toggle": Toggle::Conservation, "on": true }),
        )
        .await;
    assert!(out1.state.toggles.conservation);
    assert!(!out1.state.toggles.rapid_charge);

    let out2: CommandOutcome = client
        .call(
            "set_toggle",
            serde_json::json!({ "toggle": Toggle::RapidCharge, "on": true }),
        )
        .await;
    assert!(!out2.state.toggles.conservation);
    assert!(out2.state.toggles.rapid_charge);

    // 3. CPU temp override reflected in Telemetry stream.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetCpuTempOverride(Some(97.5)) }),
        )
        .await;
    let ev = client
        .wait_for_event(Duration::from_secs(2), |ev| match ev {
            IpcEvent::Telemetry(t) => (t.cpu_temp_c - 97.5).abs() < 0.01,
            _ => false,
        })
        .await;
    assert!(matches!(ev, IpcEvent::Telemetry(_)));

    // 4. InjectBackendError causes the next hardware call to fail with BackendIo, then recovers.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({
                "action": DebugSimAction::InjectBackendError(Some("simulated ec busy".to_string()))
            }),
        )
        .await;
    let err_resp = client
        .call_raw("set_power_mode", serde_json::json!({ "mode": PowerMode::Balanced }))
        .await;
    let err = err_resp.error.expect("injected error should fail next hardware call");
    assert_eq!(err.code, "BackendIo");
    assert!(err.message.contains("simulated ec busy"));

    // Clear any lingering state and verify subsequent call succeeds.
    let ok_out: CommandOutcome = client
        .call("set_power_mode", serde_json::json!({ "mode": PowerMode::Balanced }))
        .await;
    assert_eq!(ok_out.state.telemetry.power_mode, PowerMode::Balanced);

    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn e2e_thermal_guard_soft_limits_budget_and_startup_restore() {
    let temp = TempConfigGuard::new("thermal_and_restore");
    let config_path = temp.config_path.clone();

    // Server instance #1: test thermal guard step-down & clear_soft_limits recovery + backlight save.
    {
        let store = ConfigStore::new(config_path.clone());
        let mock = Arc::new(MockBackend::new());
        let runtime = Arc::new(
            DaemonRuntime::new_mock(mock, store)
                .await
                .expect("init runtime 1"),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let poll_rt = Arc::clone(&runtime);
        let poll_rx = shutdown_rx.clone();
        let poll_h = tokio::spawn(async move { poll_rt.run_poll_loop(poll_rx).await });
        let ipc_rt = Arc::clone(&runtime);
        let ipc_rx = shutdown_rx.clone();
        let ipc_h = tokio::spawn(async move {
            ipc_server::serve_tcp_listener(listener, ipc_rt, ipc_rx)
                .await
                .expect("serve");
        });

        let mut client = TestClient::connect(addr).await;
        let _: serde_json::Value = client
            .call("subscribe", serde_json::json!({ "interval_ms": 80 }))
            .await;

        let mut cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
        cfg.thermal_guard.trigger_duration_ms = 200;
        cfg.thermal_guard.recovery_duration_ms = 200;
        let _: AppConfig = client
            .call("update_config", serde_json::json!({ "config": cfg }))
            .await;

        // Trigger Thermal Guard step-down from Full300W (baseline = None).
        let _: serde_json::Value = client
            .call(
                "debug_simulate",
                serde_json::json!({ "action": DebugSimAction::SetCpuTempOverride(Some(96.0)) }),
            )
            .await;
        client
            .wait_for_event(Duration::from_secs(3), |ev| {
                matches!(
                    ev,
                    IpcEvent::ThermalGuardTriggered {
                        step: 1,
                        active: true,
                        ..
                    }
                )
            })
            .await;

        let hot_state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
        assert_eq!(hot_state.thermal_guard_step, 1);
        assert_eq!(
            hot_state.soft_limits,
            Some(SoftLimits {
                cpu_pl1_w: 105,
                cpu_pl2_w: 105,
                gpu_w: Some(130),
            })
        );

        // Cool down below hysteresis -> recovers to step 0 and clears soft limits back to None.
        let _: serde_json::Value = client
            .call(
                "debug_simulate",
                serde_json::json!({ "action": DebugSimAction::SetCpuTempOverride(Some(80.0)) }),
            )
            .await;
        client
            .wait_for_event(Duration::from_secs(3), |ev| {
                matches!(
                    ev,
                    IpcEvent::ThermalGuardTriggered {
                        step: 0,
                        active: false,
                        ..
                    }
                )
            })
            .await;

        let cool_state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
        assert_eq!(cool_state.thermal_guard_step, 0);
        assert_eq!(cool_state.soft_limits, None);

        // Verify 170W budget warning on Soft170W.
        let _: CommandOutcome = client
            .call(
                "apply_preset",
                serde_json::json!({ "preset_id": PresetId::Soft170W }),
            )
            .await;
        let warn_out: CommandOutcome = client
            .call(
                "set_soft_limits",
                serde_json::json!({
                    "limits": SoftLimits { cpu_pl1_w: 40, cpu_pl2_w: 70, gpu_w: Some(80) }
                }),
            )
            .await;
        assert!(!warn_out.warnings.is_empty());

        // Persist keyboard backlight High to config.toml.
        let kbd_out: CommandOutcome = client
            .call(
                "set_keyboard_backlight",
                serde_json::json!({ "level": KeyboardBacklight::High }),
            )
            .await;
        assert_eq!(kbd_out.state.keyboard_backlight, KeyboardBacklight::High);

        drop(client);
        let _ = shutdown_tx.send(true);
        let _ = poll_h.await;
        let _ = ipc_h.await;
    }

    // Server instance #2 using the same config.toml: verify startup restores KeyboardBacklight::High.
    {
        let store = ConfigStore::new(config_path);
        let mock = Arc::new(MockBackend::new());
        let runtime = Arc::new(
            DaemonRuntime::new_mock(mock, store)
                .await
                .expect("init runtime 2"),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind 2");
        let addr = listener.local_addr().expect("addr 2");
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ipc_rt = Arc::clone(&runtime);
        let ipc_h = tokio::spawn(async move {
            ipc_server::serve_tcp_listener(listener, ipc_rt, shutdown_rx)
                .await
                .expect("serve 2");
        });

        let mut client = TestClient::connect(addr).await;
        let restored: DeviceState = client.call("get_state", serde_json::Value::Null).await;
        assert_eq!(restored.keyboard_backlight, KeyboardBacklight::High);

        drop(client);
        let _ = shutdown_tx.send(true);
        let _ = ipc_h.await;
    }
}

#[tokio::test]
async fn e2e_keyboard_backlight_roundtrip_and_config_restart() {
    use legion_core::HardwareBackend;

    let temp = TempConfigGuard::new("kbd_backlight_roundtrip");
    let config_path = temp.config_path.clone();

    // Instance #1: verify Off -> Low -> High -> Off IPC roundtrip and leave at Low before restart.
    {
        let store = ConfigStore::new(config_path.clone());
        let mock = Arc::new(MockBackend::new());
        let runtime = Arc::new(
            DaemonRuntime::new_mock(Arc::clone(&mock), store)
                .await
                .expect("init runtime 1"),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind 1");
        let addr = listener.local_addr().expect("addr 1");
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ipc_rt = Arc::clone(&runtime);
        let ipc_h = tokio::spawn(async move {
            ipc_server::serve_tcp_listener(listener, ipc_rt, shutdown_rx)
                .await
                .expect("serve 1");
        });

        let mut client = TestClient::connect(addr).await;
        let _: serde_json::Value = client
            .call("subscribe", serde_json::json!({ "interval_ms": 200 }))
            .await;

        let init_state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
        assert_eq!(init_state.keyboard_backlight, KeyboardBacklight::Off);
        assert_eq!(
            mock.keyboard_backlight().expect("mock kbd"),
            KeyboardBacklight::Off
        );

        for level in [
            KeyboardBacklight::Low,
            KeyboardBacklight::High,
            KeyboardBacklight::Off,
            KeyboardBacklight::Low,
        ] {
            let out: CommandOutcome = client
                .call(
                    "set_keyboard_backlight",
                    serde_json::json!({ "level": level }),
                )
                .await;
            assert_eq!(out.state.keyboard_backlight, level);

            let state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
            assert_eq!(state.keyboard_backlight, level);

            let cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
            assert_eq!(cfg.keyboard_backlight, level);
            assert_eq!(mock.keyboard_backlight().expect("mock kbd"), level);

            client
                .wait_for_event(Duration::from_secs(2), |ev| {
                    matches!(ev, IpcEvent::StateChanged(s) if s.keyboard_backlight == level)
                })
                .await;
        }

        drop(client);
        let _ = shutdown_tx.send(true);
        let _ = ipc_h.await;
    }

    // Instance #2: verify startup restores Low from config.toml, then set High before next restart.
    {
        let store = ConfigStore::new(config_path.clone());
        let mock = Arc::new(MockBackend::new());
        let runtime = Arc::new(
            DaemonRuntime::new_mock(Arc::clone(&mock), store)
                .await
                .expect("init runtime 2"),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind 2");
        let addr = listener.local_addr().expect("addr 2");
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ipc_rt = Arc::clone(&runtime);
        let ipc_h = tokio::spawn(async move {
            ipc_server::serve_tcp_listener(listener, ipc_rt, shutdown_rx)
                .await
                .expect("serve 2");
        });

        let mut client = TestClient::connect(addr).await;
        let restored: DeviceState = client.call("get_state", serde_json::Value::Null).await;
        assert_eq!(restored.keyboard_backlight, KeyboardBacklight::Low);
        assert_eq!(
            mock.keyboard_backlight().expect("mock kbd"),
            KeyboardBacklight::Low
        );

        let out: CommandOutcome = client
            .call(
                "set_keyboard_backlight",
                serde_json::json!({ "level": KeyboardBacklight::High }),
            )
            .await;
        assert_eq!(out.state.keyboard_backlight, KeyboardBacklight::High);

        drop(client);
        let _ = shutdown_tx.send(true);
        let _ = ipc_h.await;
    }

    // Instance #3: verify startup restores High from config.toml.
    {
        let store = ConfigStore::new(config_path);
        let mock = Arc::new(MockBackend::new());
        let runtime = Arc::new(
            DaemonRuntime::new_mock(Arc::clone(&mock), store)
                .await
                .expect("init runtime 3"),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind 3");
        let addr = listener.local_addr().expect("addr 3");
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let ipc_rt = Arc::clone(&runtime);
        let ipc_h = tokio::spawn(async move {
            ipc_server::serve_tcp_listener(listener, ipc_rt, shutdown_rx)
                .await
                .expect("serve 3");
        });

        let mut client = TestClient::connect(addr).await;
        let restored: DeviceState = client.call("get_state", serde_json::Value::Null).await;
        assert_eq!(restored.keyboard_backlight, KeyboardBacklight::High);
        assert_eq!(
            mock.keyboard_backlight().expect("mock kbd"),
            KeyboardBacklight::High
        );

        drop(client);
        let _ = shutdown_tx.send(true);
        let _ = ipc_h.await;
    }
}

#[tokio::test]
async fn e2e_model_name_gpu_mode_unified_ac_automation_and_battery_custom_skip() {
    let temp = TempConfigGuard::new("automation_unified_ac");
    let config_path = temp.config_path.clone();

    // Seed config with automation enabled + run_on_startup, plus a Battery rule containing Custom (blocked on battery).
    let initial_cfg = AppConfig {
        power_source_debounce_ms: 50,
        automation: legion_core::AutomationConfig {
            enabled: true,
            rules: vec![
                AutomationRule {
                    id: "ac_connected".to_string(),
                    trigger: AutomationTrigger::AcConnected,
                    enabled: true,
                    run_on_startup: true,
                    actions: vec![
                        AutomationAction::PowerMode {
                            mode: PowerMode::Balanced,
                        },
                        AutomationAction::DisplayRefreshRate { hz: 165 },
                        AutomationAction::DisplayBrightness { percent: 85 },
                        AutomationAction::GpuMode {
                            mode: GpuWorkingMode::Hybrid,
                        },
                    ],
                },
                AutomationRule {
                    id: "battery_disconnected".to_string(),
                    trigger: AutomationTrigger::BatteryDisconnected,
                    enabled: true,
                    run_on_startup: true,
                    actions: vec![
                        AutomationAction::PowerMode {
                            mode: PowerMode::Custom,
                        },
                        AutomationAction::DisplayRefreshRate { hz: 60 },
                        AutomationAction::DisplayBrightness { percent: 45 },
                        AutomationAction::KeyboardLight {
                            level: KeyboardBacklight::Low,
                        },
                    ],
                },
                AutomationRule {
                    id: "manual_only".to_string(),
                    trigger: AutomationTrigger::AcConnected,
                    enabled: false,
                    run_on_startup: false,
                    actions: vec![
                        AutomationAction::DisplayResolution {
                            width: 1920,
                            height: 1200,
                        },
                        AutomationAction::DisplayScale { percent: 125 },
                        AutomationAction::GpuMode {
                            mode: GpuWorkingMode::DedicatedGpu,
                        },
                    ],
                },
            ],
        },
        ..Default::default()
    };

    let store = ConfigStore::new(config_path);
    store.save(&initial_cfg).expect("save seeded config");

    let mock = Arc::new(MockBackend::with_model_name("Legion 5 Pro TestModel"));
    let runtime = Arc::new(
        DaemonRuntime::new_mock(mock, store)
            .await
            .expect("init automation runtime"),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let poll_rt = Arc::clone(&runtime);
    let poll_rx = shutdown_rx.clone();
    let poll_h = tokio::spawn(async move { poll_rt.run_poll_loop(poll_rx).await });
    let ipc_rt = Arc::clone(&runtime);
    let ipc_rx = shutdown_rx.clone();
    let ipc_h = tokio::spawn(async move {
        ipc_server::serve_tcp_listener(listener, ipc_rt, ipc_rx)
            .await
            .expect("serve");
    });

    let mut client = TestClient::connect(addr).await;

    // 1. Capabilities report custom model_name and gpu_mode = true.
    let hello: HelloInfo = client.call("hello", serde_json::Value::Null).await;
    assert_eq!(hello.capabilities.model_name, "Legion 5 Pro TestModel");
    assert!(hello.capabilities.gpu_mode);

    // 2. Startup ran ac_connected rule instead of auto_switch_preset.
    let startup_state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(startup_state.telemetry.power_mode, PowerMode::Balanced);
    assert_eq!(startup_state.active_preset, None);
    assert_eq!(startup_state.target_refresh_hz, 165);
    assert_eq!(startup_state.gpu_mode, GpuWorkingMode::Hybrid);

    let _: serde_json::Value = client
        .call("subscribe", serde_json::json!({ "interval_ms": 50 }))
        .await;
    client.events.clear();

    // 3. set_gpu_mode IPC updates DeviceState and emits StateChanged.
    let gpu_out: CommandOutcome = client
        .call(
            "set_gpu_mode",
            serde_json::json!({ "mode": GpuWorkingMode::HybridIgpuOnly }),
        )
        .await;
    assert_eq!(gpu_out.state.gpu_mode, GpuWorkingMode::HybridIgpuOnly);
    client
        .wait_for_event(Duration::from_secs(2), |ev| {
            matches!(ev, IpcEvent::StateChanged(s) if s.gpu_mode == GpuWorkingMode::HybridIgpuOnly)
        })
        .await;

    // 4. Unified AC: AcFull -> AcLowWattage keeps AutomationTrigger::AcConnected, so no rule fires.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetPowerSource(PowerSource::AcLowWattage) }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let _: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert!(
        !client
            .events
            .iter()
            .any(|ev| matches!(ev, IpcEvent::AutomationRuleExecuted { .. })),
        "AcFull -> AcLowWattage must NOT re-trigger AcConnected automation"
    );
    client.events.clear();

    // 5. AcLowWattage -> Battery triggers battery_disconnected, skipping Custom with warning & running remaining 3 steps.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetPowerSource(PowerSource::Battery) }),
        )
        .await;

    client
        .wait_for_event(Duration::from_secs(3), |ev| {
            matches!(
                ev,
                IpcEvent::AutomationRuleExecuted {
                    rule_id,
                    trigger: AutomationTrigger::BatteryDisconnected,
                    applied_steps: 3,
                    skipped_steps: 1,
                } if rule_id == "battery_disconnected"
            )
        })
        .await;

    let mut saw_blocked_warning = false;
    let mut saw_refresh = false;
    let mut saw_brightness = false;
    for ev in &client.events {
        match ev {
            IpcEvent::Warning { code, .. } if code == "BlockedOnBattery" => {
                saw_blocked_warning = true;
            }
            IpcEvent::DisplayRefreshRequested { hz: 60 } => {
                saw_refresh = true;
            }
            IpcEvent::DisplayBrightnessRequested { percent: 45 } => {
                saw_brightness = true;
            }
            _ => {}
        }
    }
    assert!(saw_blocked_warning, "expected BlockedOnBattery warning");
    assert!(saw_refresh, "expected 60Hz refresh event");
    assert!(saw_brightness, "expected 45% brightness event");

    let bat_state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(bat_state.keyboard_backlight, KeyboardBacklight::Low);
    assert_eq!(bat_state.target_refresh_hz, 60);
    client.events.clear();

    // 6. Battery -> AcLowWattage triggers unified AcConnected rule.
    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetPowerSource(PowerSource::AcLowWattage) }),
        )
        .await;
    client
        .wait_for_event(Duration::from_secs(3), |ev| {
            matches!(
                ev,
                IpcEvent::AutomationRuleExecuted {
                    rule_id,
                    trigger: AutomationTrigger::AcConnected,
                    applied_steps: 4,
                    skipped_steps: 0,
                } if rule_id == "ac_connected"
            )
        })
        .await;

    // 7. run_automation_rule runs disabled rule on demand and rejects missing rule_id.
    let run_out: AutomationRunOutcome = client
        .call(
            "run_automation_rule",
            serde_json::json!({ "rule_id": "manual_only" }),
        )
        .await;
    assert_eq!(run_out.rule_id, "manual_only");
    assert_eq!(run_out.applied_steps, 3);
    assert_eq!(run_out.skipped_steps, 0);
    assert_eq!(run_out.state.gpu_mode, GpuWorkingMode::DedicatedGpu);

    client
        .wait_for_event(Duration::from_secs(2), |ev| {
            matches!(
                ev,
                IpcEvent::DisplayResolutionRequested {
                    width: 1920,
                    height: 1200
                }
            )
        })
        .await;
    client
        .wait_for_event(Duration::from_secs(2), |ev| {
            matches!(ev, IpcEvent::DisplayScaleRequested { percent: 125 })
        })
        .await;

    let missing_resp = client
        .call_raw(
            "run_automation_rule",
            serde_json::json!({ "rule_id": "does_not_exist" }),
        )
        .await;
    assert_eq!(
        missing_resp.error.as_ref().map(|e| e.code.as_str()),
        Some("InvalidParams")
    );

    drop(client);
    let _ = shutdown_tx.send(true);
    let _ = poll_h.await;
    let _ = ipc_h.await;
}

#[tokio::test]
async fn e2e_v1_1_runtime_gpu_leases_build_boost_hardware_profile_and_optimizer() {
    use legion_core::{
        AcquireGpuLeaseResult, BuildBoostResult, GpuAppProfile, HardwareProfileResult,
        RuntimeGpuMode, RuntimeGpuModeResult, IPC_METHOD_ACQUIRE_GPU_LEASE,
        IPC_METHOD_APPLY_POWER_OPTIMIZER, IPC_METHOD_GET_HARDWARE_PROFILE,
        IPC_METHOD_LIST_GPU_APPS, IPC_METHOD_RELEASE_GPU_LEASE, IPC_METHOD_REPROBE_HARDWARE,
        IPC_METHOD_SET_BUILD_BOOST, IPC_METHOD_SET_GPU_APPS, IPC_METHOD_SET_RUNTIME_GPU_MODE,
    };

    let daemon = TestServer::start("v1_1_ipc").await;
    let mut client = TestClient::connect(daemon.addr).await;
    let _: serde_json::Value = client
        .call("subscribe", serde_json::json!({ "interval_ms": 100 }))
        .await;

    // 1. Hardware profile get & reprobe
    let hw: HardwareProfileResult = client
        .call(IPC_METHOD_GET_HARDWARE_PROFILE, serde_json::Value::Null)
        .await;
    assert_eq!(hw.profile.features.len(), 30);
    let reprobed: HardwareProfileResult = client
        .call(IPC_METHOD_REPROBE_HARDWARE, serde_json::Value::Null)
        .await;
    assert_eq!(reprobed.profile.features.len(), 30);
    assert_eq!(reprobed.profile.probe_source, "mock_reprobe");

    // 2. GPU apps list/set roundtrip
    let apps_empty: Vec<GpuAppProfile> = client
        .call(IPC_METHOD_LIST_GPU_APPS, serde_json::Value::Null)
        .await;
    assert!(apps_empty.is_empty());

    let apps = vec![GpuAppProfile {
        app_id: "blender".to_string(),
        name: "Blender".to_string(),
        exec_preview: "legion-gpu-run --app blender blender".to_string(),
        desktop_file: None,
        custom_binary: None,
        enabled: true,
    }];
    let saved: Vec<GpuAppProfile> = client
        .call(IPC_METHOD_SET_GPU_APPS, serde_json::json!({ "apps": apps }))
        .await;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].app_id, "blender");

    // 3. Default Hybrid stays VFS-locked when idle; rejects unknown app, grants configured app
    let init_state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(init_state.runtime_gpu_mode, RuntimeGpuMode::Hybrid);
    assert!(init_state.gpu_vfs_locked);

    let denied: AcquireGpuLeaseResult = client
        .call(
            IPC_METHOD_ACQUIRE_GPU_LEASE,
            serde_json::json!({ "app_id": "firefox", "pid": std::process::id() }),
        )
        .await;
    assert!(!denied.granted);

    let granted: AcquireGpuLeaseResult = client
        .call(
            IPC_METHOD_ACQUIRE_GPU_LEASE,
            serde_json::json!({ "app_id": "blender", "pid": std::process::id() }),
        )
        .await;
    assert!(granted.granted);
    let lease_id = granted.lease.unwrap().lease_id;
    client
        .wait_for_event(Duration::from_secs(2), |ev| {
            matches!(
                ev,
                IpcEvent::RuntimeGpuModeChanged {
                    mode: RuntimeGpuMode::Hybrid,
                    vfs_locked: false,
                    ..
                }
            )
        })
        .await;

    let rel_resp: serde_json::Value = client
        .call(
            IPC_METHOD_RELEASE_GPU_LEASE,
            serde_json::json!({ "lease_id": lease_id }),
        )
        .await;
    assert_eq!(rel_resp["released"], true);
    assert_eq!(rel_resp["vfs_locked"], true);

    // 4. IntegratedOnly locks and rejects cli: leases
    let igpu_res: RuntimeGpuModeResult = client
        .call(
            IPC_METHOD_SET_RUNTIME_GPU_MODE,
            serde_json::json!({ "mode": RuntimeGpuMode::IntegratedOnly }),
        )
        .await;
    assert_eq!(igpu_res.mode, RuntimeGpuMode::IntegratedOnly);
    assert!(igpu_res.vfs_locked);
    let igpu_denied: AcquireGpuLeaseResult = client
        .call(
            IPC_METHOD_ACQUIRE_GPU_LEASE,
            serde_json::json!({ "app_id": "cli:vkcube", "pid": std::process::id() }),
        )
        .await;
    assert!(!igpu_denied.granted);

    // 5. Build boost enable/disable & apply_power_optimizer
    let boost_on: BuildBoostResult = client
        .call(
            IPC_METHOD_SET_BUILD_BOOST,
            serde_json::json!({ "active": true, "duration_secs": 300 }),
        )
        .await;
    assert!(boost_on.active);
    assert!(boost_on.expires_at_ms.is_some());
    client
        .wait_for_event(Duration::from_secs(2), |ev| {
            matches!(ev, IpcEvent::BuildBoostChanged { active: true, .. })
        })
        .await;

    let boost_off: BuildBoostResult = client
        .call(
            IPC_METHOD_SET_BUILD_BOOST,
            serde_json::json!({ "active": false }),
        )
        .await;
    assert!(!boost_off.active);

    let opt_out: CommandOutcome = client
        .call(IPC_METHOD_APPLY_POWER_OPTIMIZER, serde_json::Value::Null)
        .await;
    assert!(!opt_out.state.build_boost_active);

    drop(client);
    daemon.stop().await;
}
