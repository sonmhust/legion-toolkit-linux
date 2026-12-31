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
    AppConfig, CommandOutcome, DebugSimAction, DeviceState, FanCurve, FanCurvePoint, HelloInfo,
    IpcEvent, IpcRequest, IpcResponse, KeyboardBacklight, PowerMode, PowerSource, PresetId,
    SoftLimits,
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
            "legion_adv_{test_name}_{}_{}",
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

    async fn send_raw_line(&mut self, raw_line: &str, expect_id: u64) -> IpcResponse {
        self.writer
            .write_all(raw_line.as_bytes())
            .await
            .expect("write raw line");
        self.writer.flush().await.expect("flush raw line");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let mut raw = String::new();
            let n = tokio::time::timeout_at(deadline, self.reader.read_line(&mut raw))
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
            if resp.id == expect_id {
                return resp;
            }
        }
    }

    async fn call_raw(&mut self, method: &str, params: serde_json::Value) -> IpcResponse {
        let id = self.next_id;
        self.next_id += 1;
        let req = IpcRequest {
            id,
            method: method.to_string(),
            params,
        };
        let mut line = serde_json::to_string(&req).expect("serialize request");
        line.push('\n');
        self.send_raw_line(&line, id).await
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
        serde_json::from_value(resp.result.expect("missing result")).expect("deserialize result")
    }

    async fn wait_for_event<F>(&mut self, timeout: Duration, mut predicate: F) -> IpcEvent
    where
        F: FnMut(&IpcEvent) -> bool,
    {
        for idx in 0..self.events.len() {
            if predicate(&self.events[idx]) {
                return self.events.remove(idx).expect("valid index");
            }
        }

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let mut raw = String::new();
            let n = tokio::time::timeout_at(deadline, self.reader.read_line(&mut raw))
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
    config_path: PathBuf,
    shutdown_tx: watch::Sender<bool>,
    poll_handle: tokio::task::JoinHandle<()>,
    ipc_handle: tokio::task::JoinHandle<()>,
    _temp: TempConfigGuard,
}

impl TestServer {
    async fn start(test_name: &str) -> Self {
        let temp = TempConfigGuard::new(test_name);
        let config_path = temp.config_path.clone();
        let store = ConfigStore::new(config_path.clone());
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
            config_path,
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

fn make_valid_curve(len: usize) -> FanCurve {
    let mut points = Vec::with_capacity(len);
    for i in 0..len {
        let is_last = i + 1 == len;
        let min_t = if i == 0 { 0 } else { (40 + i * 5) as u8 };
        let max_t = if is_last { 127 } else { (45 + i * 5) as u8 };
        points.push(FanCurvePoint {
            fan1_rpm: (i * 400) as u16,
            fan2_rpm: (i * 400) as u16,
            cpu_max_c: max_t,
            cpu_min_c: min_t,
            gpu_max_c: max_t,
            gpu_min_c: min_t,
            ic_max_c: max_t,
            ic_min_c: min_t,
            accel: if i < 5 { 3 } else { 2 },
            decel: if i < 5 { 3 } else { 2 },
        });
    }
    FanCurve { points }
}

/// Regression test for Bug 1:
/// `update_config` must validate before persisting or mutating runtime/hardware state.
/// Setting `BatterySaver.power_mode = Custom` on Battery must be rejected with
/// `BlockedOnBattery` without persisting the invalid config or changing `keyboard_backlight`.
#[tokio::test]
async fn regression_update_config_rejects_battery_saver_custom_without_mutating_state_or_disk() {
    let server = TestServer::start("bug1_update_config_atomicity").await;
    let mut client = TestClient::connect(server.addr).await;

    let _: serde_json::Value = client
        .call("subscribe", serde_json::json!({ "interval_ms": 80 }))
        .await;

    let mut cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
    cfg.power_source_debounce_ms = 50;
    let _: AppConfig = client
        .call("update_config", serde_json::json!({ "config": cfg }))
        .await;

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

    let original_cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
    let original_disk = std::fs::read_to_string(&server.config_path).expect("read config.toml");

    let mut invalid_cfg = original_cfg.clone();
    invalid_cfg
        .presets
        .iter_mut()
        .find(|p| p.id == PresetId::BatterySaver)
        .expect("BatterySaver preset exists")
        .power_mode = PowerMode::Custom;
    invalid_cfg.keyboard_backlight = KeyboardBacklight::High;

    let resp = client
        .call_raw("update_config", serde_json::json!({ "config": invalid_cfg }))
        .await;
    assert_eq!(
        resp.error.as_ref().map(|e| e.code.as_str()),
        Some("BlockedOnBattery"),
        "expected BlockedOnBattery, got {resp:?}"
    );

    let after_cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
    assert_eq!(
        after_cfg, original_cfg,
        "failed update_config must not mutate in-memory AppConfig"
    );

    let after_state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(
        after_state.keyboard_backlight, KeyboardBacklight::Off,
        "failed update_config must not mutate hardware keyboard_backlight"
    );

    let after_disk = std::fs::read_to_string(&server.config_path).expect("read config.toml");
    assert_eq!(
        after_disk, original_disk,
        "failed update_config must not overwrite config.toml on disk"
    );

    drop(client);
    server.stop().await;
}

/// Regression test for Bug 2:
/// Calling `debug_simulate` periodically faster than the poll interval must not
/// reset the poll timer and starve `poll_once()` / `ThermalGuard`.
#[tokio::test]
async fn regression_periodic_debug_simulate_does_not_starve_poll_loop_thermal_guard() {
    let server = TestServer::start("bug2_poll_starvation").await;
    let mut client = TestClient::connect(server.addr).await;

    let _: serde_json::Value = client
        .call("subscribe", serde_json::json!({ "interval_ms": 500 }))
        .await;

    let mut cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
    cfg.thermal_guard.trigger_duration_ms = 120;
    cfg.thermal_guard.recovery_duration_ms = 120;
    let _: AppConfig = client
        .call("update_config", serde_json::json!({ "config": cfg }))
        .await;

    let _: serde_json::Value = client
        .call(
            "debug_simulate",
            serde_json::json!({ "action": DebugSimAction::SetCpuTempOverride(Some(98.0)) }),
        )
        .await;

    // Simulate dragging a slider in Debug Simulator every 80ms for 1280ms
    // (faster than the 500ms subscription interval, so starvation would reset the
    // timer every call, while spanning >2 full 500ms poll cycles so ThermalGuard
    // can observe hot_since_ms on poll #1 and trigger step 1 on poll #2).
    for _ in 0..16 {
        tokio::time::sleep(Duration::from_millis(80)).await;
        let _: serde_json::Value = client
            .call(
                "debug_simulate",
                serde_json::json!({ "action": DebugSimAction::SetLoadPercent(50) }),
            )
            .await;
    }

    let state: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert!(
        state.thermal_guard_step >= 1,
        "periodic debug_simulate calls starved poll_once() and prevented ThermalGuard from triggering (step={})",
        state.thermal_guard_step
    );

    drop(client);
    server.stop().await;
}

/// Regression test for Bug 3:
/// A failed `apply_preset` call (e.g. `Full300W` rejected on `Battery`) must not
/// set `manual_override = true`.
#[tokio::test]
async fn regression_failed_apply_preset_does_not_set_manual_override() {
    let server = TestServer::start("bug3_manual_override").await;
    let mut client = TestClient::connect(server.addr).await;

    let _: serde_json::Value = client
        .call("subscribe", serde_json::json!({ "interval_ms": 80 }))
        .await;

    let mut cfg: AppConfig = client.call("get_config", serde_json::Value::Null).await;
    cfg.power_source_debounce_ms = 50;
    let _: AppConfig = client
        .call("update_config", serde_json::json!({ "config": cfg }))
        .await;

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

    let before: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert!(!before.manual_override);

    // Default Full300W is Balanced, so reject Performance on battery directly via set_power_mode.
    let resp = client
        .call_raw(
            "set_power_mode",
            serde_json::json!({ "mode": PowerMode::Performance }),
        )
        .await;
    assert_eq!(
        resp.error.as_ref().map(|e| e.code.as_str()),
        Some("BlockedPerformanceOnBattery")
    );

    let after: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert!(
        !after.manual_override,
        "failed apply_preset should leave manual_override as false"
    );

    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn ipc_malformed_json_omitted_null_params_unknown_method_and_partial_client_isolation() {
    let server = TestServer::start("malformed_ipc").await;
    let mut client = TestClient::connect(server.addr).await;

    let invalid = client.send_raw_line("{not_json\n", 0).await;
    assert_eq!(
        invalid.error.as_ref().map(|e| e.code.as_str()),
        Some("InvalidRequest")
    );

    let hello_omitted = client
        .send_raw_line("{\"id\":42,\"method\":\"hello\"}\n", 42)
        .await;
    let hello: HelloInfo =
        serde_json::from_value(hello_omitted.result.expect("hello result")).expect("HelloInfo");
    assert_eq!(hello.backend, "mock");

    let state_null: DeviceState = client.call("get_state", serde_json::Value::Null).await;
    assert_eq!(state_null.active_preset, Some(PresetId::Full300W));

    let unknown = client.call_raw("unknown_rpc_method", serde_json::json!({})).await;
    assert_eq!(
        unknown.error.as_ref().map(|e| e.code.as_str()),
        Some("UnknownMethod")
    );

    // Connect another client sending an incomplete line without newline; main client must remain responsive.
    let mut partial = TcpStream::connect(server.addr).await.expect("partial connect");
    partial
        .write_all(b"{\"id\":99,\"method\":\"hello\"")
        .await
        .expect("write partial");
    partial.flush().await.expect("flush partial");

    let still_ok: HelloInfo = client.call("hello", serde_json::Value::Null).await;
    assert_eq!(still_ok.protocol_version, legion_core::PROTOCOL_VERSION);

    drop(partial);
    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn ipc_concurrent_subscribers_100ms_and_1000ms_with_state_mutation() {
    let server = TestServer::start("concurrent_subs").await;
    let mut fast = TestClient::connect(server.addr).await;
    let mut slow = TestClient::connect(server.addr).await;
    let mut mutator = TestClient::connect(server.addr).await;

    let _: serde_json::Value = fast
        .call("subscribe", serde_json::json!({ "interval_ms": 100 }))
        .await;
    let _: serde_json::Value = slow
        .call("subscribe", serde_json::json!({ "interval_ms": 1000 }))
        .await;
    fast.events.clear();
    slow.events.clear();

    let _: CommandOutcome = mutator
        .call(
            "set_power_mode",
            serde_json::json!({ "mode": PowerMode::Balanced }),
        )
        .await;

    slow.wait_for_event(Duration::from_secs(2), |ev| {
        matches!(
            ev,
            IpcEvent::StateChanged(s) if s.telemetry.power_mode == PowerMode::Balanced
        )
    })
    .await;

    tokio::time::sleep(Duration::from_millis(750)).await;
    // Drain buffered events by calling get_state on both clients.
    let _: DeviceState = fast.call("get_state", serde_json::Value::Null).await;
    let _: DeviceState = slow.call("get_state", serde_json::Value::Null).await;

    let fast_tele = fast
        .events
        .iter()
        .filter(|e| matches!(e, IpcEvent::Telemetry(_)))
        .count();
    let slow_tele = slow
        .events
        .iter()
        .filter(|e| matches!(e, IpcEvent::Telemetry(_)))
        .count();
    assert!(fast_tele >= 4, "expected >= 4 fast telemetry events, got {fast_tele}");
    assert!(slow_tele <= 2, "expected <= 2 slow telemetry events, got {slow_tele}");

    drop(fast);
    drop(slow);
    drop(mutator);
    server.stop().await;
}

#[tokio::test]
async fn soft_limits_extreme_boundaries_and_170w_budget() {
    let server = TestServer::start("soft_limit_bounds").await;
    let mut client = TestClient::connect(server.addr).await;

    let out_min: CommandOutcome = client
        .call(
            "set_soft_limits",
            serde_json::json!({
                "limits": SoftLimits { cpu_pl1_w: 0, cpu_pl2_w: 55, gpu_w: Some(0) }
            }),
        )
        .await;
    assert_eq!(
        out_min.state.soft_limits,
        Some(SoftLimits {
            cpu_pl1_w: 5,
            cpu_pl2_w: 55,
            gpu_w: Some(40),
        })
    );

    let out_low_clamp: CommandOutcome = client
        .call(
            "set_soft_limits",
            serde_json::json!({
                "limits": SoftLimits { cpu_pl1_w: 4, cpu_pl2_w: 15, gpu_w: Some(40) }
            }),
        )
        .await;
    assert_eq!(
        out_low_clamp.state.soft_limits,
        Some(SoftLimits {
            cpu_pl1_w: 5,
            cpu_pl2_w: 15,
            gpu_w: Some(40),
        })
    );

    let out_quiet_9w: CommandOutcome = client
        .call(
            "set_soft_limits",
            serde_json::json!({
                "limits": SoftLimits { cpu_pl1_w: 9, cpu_pl2_w: 15, gpu_w: Some(40) }
            }),
        )
        .await;
    assert_eq!(
        out_quiet_9w.state.soft_limits,
        Some(SoftLimits {
            cpu_pl1_w: 9,
            cpu_pl2_w: 15,
            gpu_w: Some(40),
        })
    );

    let out_max: CommandOutcome = client
        .call(
            "set_soft_limits",
            serde_json::json!({
                "limits": SoftLimits { cpu_pl1_w: u32::MAX, cpu_pl2_w: u32::MAX, gpu_w: Some(999) }
            }),
        )
        .await;
    assert_eq!(
        out_max.state.soft_limits,
        Some(SoftLimits {
            cpu_pl1_w: 115,
            cpu_pl2_w: 115,
            gpu_w: Some(140),
        })
    );

    let invalid = client
        .call_raw(
            "set_soft_limits",
            serde_json::json!({
                "limits": SoftLimits { cpu_pl1_w: 60, cpu_pl2_w: 59, gpu_w: Some(80) }
            }),
        )
        .await;
    assert_eq!(
        invalid.error.as_ref().map(|e| e.code.as_str()),
        Some("OutOfRange")
    );

    drop(client);
    server.stop().await;
}

#[tokio::test]
async fn fan_curve_adversarial_10_vs_11_points_and_edge_rejections() {
    let server = TestServer::start("fan_curve_adv").await;
    let mut client = TestClient::connect(server.addr).await;

    let valid_10 = make_valid_curve(10);
    let ok: CommandOutcome = client
        .call("set_fan_curve", serde_json::json!({ "curve": valid_10 }))
        .await;
    assert_eq!(ok.state.fan_curve.points.len(), 10);

    let mut bad_cases: Vec<(&str, FanCurve)> = Vec::new();
    bad_cases.push(("11 points", make_valid_curve(11)));

    let mut accel1 = make_valid_curve(10);
    accel1.points[0].accel = 1;
    bad_cases.push(("accel=1", accel1));

    let mut decel6 = make_valid_curve(10);
    decel6.points[0].decel = 6;
    bad_cases.push(("decel=6", decel6));

    let mut min_gt_max = make_valid_curve(10);
    min_gt_max.points[2].cpu_min_c = 60;
    min_gt_max.points[2].cpu_max_c = 55;
    bad_cases.push(("min > max", min_gt_max));

    let mut non_mono = make_valid_curve(10);
    non_mono.points[3].cpu_min_c = 40;
    bad_cases.push(("non-monotonic cpu_min_c", non_mono));

    let mut no_sentinel = make_valid_curve(10);
    no_sentinel.points[9].ic_max_c = 126;
    bad_cases.push(("missing 127 sentinel on ic_max_c", no_sentinel));

    let mut high_rpm = make_valid_curve(10);
    high_rpm.points[9].fan1_rpm = 10_001;
    bad_cases.push(("rpm=10001", high_rpm));

    for (label, curve) in bad_cases {
        let resp = client
            .call_raw("set_fan_curve", serde_json::json!({ "curve": curve }))
            .await;
        assert_eq!(
            resp.error.as_ref().map(|e| e.code.as_str()),
            Some("InvalidFanCurve"),
            "expected InvalidFanCurve for {label}, got {resp:?}"
        );
    }

    drop(client);
    server.stop().await;
}
