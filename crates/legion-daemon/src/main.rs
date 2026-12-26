use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::Parser;
use tokio::sync::watch;

use legion_core::{BackendError, HardwareBackend};
#[cfg(target_os = "windows")]
use legion_core::DEFAULT_TCP_ADDR;
#[cfg(unix)]
use legion_core::DEFAULT_UNIX_SOCKET;

use legion_daemon::config_store::{default_config_path, ConfigStore};
use legion_daemon::ipc_server;
#[cfg(not(target_os = "windows"))]
use legion_daemon::linux_backend::LinuxBackend;
#[cfg(target_os = "linux")]
use legion_daemon::linux_events::{spawn_linux_event_watchers, LinuxOsEvent};
#[cfg(any(feature = "mock", target_os = "windows"))]
use legion_daemon::mock_backend::MockBackend;
use legion_daemon::runtime::DaemonRuntime;

#[derive(Debug, Parser)]
#[command(name = "legion-daemon", version, about = "Hardware control daemon for legion-ctl")]
struct Cli {
    /// Use the mock hardware backend (always active on Windows).
    #[arg(long)]
    mock: bool,

    /// Read one telemetry snapshot, print it, and exit.
    #[arg(long)]
    once: bool,

    /// IPC listen endpoint (TCP addr on Windows; Unix socket path on Unix, overrides LEGION_CTL_SOCKET).
    #[arg(long)]
    listen: Option<String>,

    /// Path to TOML configuration file.
    #[arg(long)]
    config: Option<PathBuf>,

    /// Override reported laptop model name (or set LEGION_MODEL env var).
    #[arg(long)]
    model: Option<String>,
}

enum SelectedBackend {
    #[cfg(any(feature = "mock", target_os = "windows"))]
    Mock(Arc<MockBackend>),
    #[cfg(not(target_os = "windows"))]
    Linux(Arc<LinuxBackend>),
}

impl SelectedBackend {
    fn as_hardware(&self) -> &dyn HardwareBackend {
        match self {
            #[cfg(any(feature = "mock", target_os = "windows"))]
            Self::Mock(b) => b.as_ref(),
            #[cfg(not(target_os = "windows"))]
            Self::Linux(b) => b.as_ref(),
        }
    }

    #[cfg(target_os = "linux")]
    fn is_linux_real(&self) -> bool {
        matches!(self, Self::Linux(_))
    }
}

fn resolve_model_name_with_env(cli_model: Option<&str>, env_model: Option<&str>) -> String {
    if let Some(name) = cli_model.map(str::trim).filter(|s| !s.is_empty()) {
        return name.to_string();
    }
    if let Some(name) = env_model.map(str::trim).filter(|s| !s.is_empty()) {
        return name.to_string();
    }
    "Legion 5 Pro 16IAH7H".to_string()
}

fn resolve_model_name(cli_model: Option<&str>) -> String {
    let env_val = std::env::var("LEGION_MODEL").ok();
    resolve_model_name_with_env(cli_model, env_val.as_deref())
}

#[cfg(unix)]
fn resolve_unix_socket_path_with_env(cli_listen: Option<&str>, env_socket: Option<&str>) -> PathBuf {
    if let Some(path) = cli_listen.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(path);
    }
    if let Some(path) = env_socket.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(path);
    }
    PathBuf::from(DEFAULT_UNIX_SOCKET)
}

#[cfg(unix)]
fn resolve_unix_socket_path(cli_listen: Option<&str>) -> PathBuf {
    let env_val = std::env::var("LEGION_CTL_SOCKET").ok();
    resolve_unix_socket_path_with_env(cli_listen, env_val.as_deref())
}

fn select_backend(use_mock: bool, model_name: String) -> Result<SelectedBackend, BackendError> {
    #[cfg(target_os = "windows")]
    {
        let _ = use_mock;
        Ok(SelectedBackend::Mock(Arc::new(
            MockBackend::with_model_name(model_name),
        )))
    }

    #[cfg(not(target_os = "windows"))]
    {
        if use_mock {
            #[cfg(feature = "mock")]
            {
                return Ok(SelectedBackend::Mock(Arc::new(
                    MockBackend::with_model_name(model_name),
                )));
            }
            #[cfg(not(feature = "mock"))]
            {
                let _ = model_name;
                return Err(BackendError::Unsupported);
            }
        }

        let _ = model_name;
        let linux = LinuxBackend::new()?;
        Ok(SelectedBackend::Linux(Arc::new(linux)))
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let model_name = resolve_model_name(cli.model.as_deref());

    let selected = match select_backend(cli.mock, model_name) {
        Ok(backend) => backend,
        Err(BackendError::NotImplemented) => {
            eprintln!(
                "legion-daemon: hardware backend is not implemented on this platform. \
                 Run with `--mock` (built with `--features mock`) for mock mode."
            );
            return ExitCode::from(1);
        }
        Err(BackendError::Unsupported) => {
            eprintln!(
                "legion-daemon: `--mock` requested, but this binary was built without the `mock` feature."
            );
            return ExitCode::from(1);
        }
        Err(err) => {
            eprintln!("legion-daemon: failed to initialize hardware backend: {err}");
            return ExitCode::from(1);
        }
    };

    if cli.once {
        return match selected.as_hardware().read_telemetry() {
            Ok(telemetry) => match serde_json::to_string_pretty(&telemetry) {
                Ok(json) => {
                    println!("{json}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("legion-daemon: failed to serialize telemetry: {err}");
                    ExitCode::from(1)
                }
            },
            Err(err) => {
                eprintln!("legion-daemon: failed to read telemetry: {err}");
                ExitCode::from(1)
            }
        };
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("legion-daemon: failed to start tokio runtime: {err}");
            return ExitCode::from(1);
        }
    };

    let config_path = cli.config.unwrap_or_else(|| {
        if cli.mock {
            std::env::temp_dir().join("legion-ctl-mock-config.toml")
        } else {
            default_config_path()
        }
    });
    let config_store = ConfigStore::new(config_path);

    rt.block_on(async move {
        #[cfg(target_os = "linux")]
        let enable_linux_watchers = selected.is_linux_real();
        #[cfg(not(target_os = "windows"))]
        let linux_optimizer_handle: Option<Arc<LinuxBackend>> = match &selected {
            #[cfg(any(feature = "mock", target_os = "windows"))]
            SelectedBackend::Mock(_) => None,
            SelectedBackend::Linux(linux) => Some(Arc::clone(linux)),
        };
        #[cfg(not(target_os = "windows"))]
        let linux_shutdown_handle = linux_optimizer_handle.clone();

        let runtime_res = match selected {
            #[cfg(any(feature = "mock", target_os = "windows"))]
            SelectedBackend::Mock(mock) => DaemonRuntime::new_mock(mock, config_store).await,
            #[cfg(not(target_os = "windows"))]
            SelectedBackend::Linux(linux) => {
                DaemonRuntime::new_linux(linux as Arc<dyn HardwareBackend>, config_store).await
            }
        };

        let runtime = match runtime_res {
            Ok(runtime) => Arc::new(runtime),
            Err(err) => {
                eprintln!("legion-daemon: runtime initialization failed: {err:?}");
                return ExitCode::from(1);
            }
        };

        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let poll_runtime = Arc::clone(&runtime);
        let poll_shutdown = shutdown_rx.clone();
        let poll_handle = tokio::spawn(async move {
            poll_runtime.run_poll_loop(poll_shutdown).await;
        });

        #[cfg(target_os = "linux")]
        let events_handle = if enable_linux_watchers {
            let ev_runtime = Arc::clone(&runtime);
            let mut ev_shutdown = shutdown_rx.clone();
            let mut os_rx = spawn_linux_event_watchers(shutdown_rx.clone());
            Some(tokio::spawn(async move {
                loop {
                    tokio::select! {
                        maybe_ev = os_rx.recv() => {
                            let Some(ev) = maybe_ev else {
                                break;
                            };
                            match ev {
                                LinuxOsEvent::PowerSupplyChanged => {
                                    ev_runtime.handle_power_supply_event().await;
                                }
                                LinuxOsEvent::DrmChanged => {
                                    ev_runtime.handle_drm_event().await;
                                }
                                LinuxOsEvent::SystemResumed => {
                                    if let Some(ref b) = linux_optimizer_handle {
                                        b.reapply_battery_optimizer();
                                    }
                                    ev_runtime.handle_system_resume().await;
                                }
                            }
                        }
                        res = ev_shutdown.changed() => {
                            if res.is_err() || *ev_shutdown.borrow() {
                                break;
                            }
                        }
                    }
                }
            }))
        } else {
            None
        };

        let ipc_runtime = Arc::clone(&runtime);
        let ipc_shutdown = shutdown_rx.clone();
        let listen_opt = cli.listen.clone();
        let ipc_handle = tokio::spawn(async move {
            #[cfg(target_os = "windows")]
            {
                let listen_addr = listen_opt.unwrap_or_else(|| DEFAULT_TCP_ADDR.to_string());
                if let Err(err) =
                    ipc_server::run_tcp_server(&listen_addr, ipc_runtime, ipc_shutdown).await
                {
                    eprintln!("legion-daemon: TCP IPC server error on {listen_addr}: {err}");
                }
            }
            #[cfg(unix)]
            {
                let sock = resolve_unix_socket_path(listen_opt.as_deref());
                if let Err(err) =
                    ipc_server::run_unix_server(&sock, ipc_runtime, ipc_shutdown).await
                {
                    eprintln!(
                        "legion-daemon: Unix IPC server error on {}: {err}",
                        sock.display()
                    );
                }
            }
        });

        wait_for_shutdown_signal().await;

        let _ = shutdown_tx.send(true);
        let _ = poll_handle.await;
        let _ = ipc_handle.await;
        #[cfg(target_os = "linux")]
        if let Some(h) = events_handle {
            let _ = h.await;
        }
        runtime.cancel_pending_background_writes().await;
        #[cfg(not(target_os = "windows"))]
        if let Some(linux) = linux_shutdown_handle {
            let _ = tokio::task::spawn_blocking(move || {
                linux.restore_ec_defaults_for_shutdown();
            })
            .await;
        }
        ExitCode::SUCCESS
    })
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sigterm) => {
                tokio::select! {
                    res = tokio::signal::ctrl_c() => {
                        if let Err(err) = res {
                            eprintln!("legion-daemon: Ctrl+C listener error: {err}");
                        }
                    }
                    _ = sigterm.recv() => {}
                }
            }
            Err(err) => {
                eprintln!("legion-daemon: SIGTERM listener error: {err}");
                if let Err(ctrl_err) = tokio::signal::ctrl_c().await {
                    eprintln!("legion-daemon: Ctrl+C listener error: {ctrl_err}");
                }
            }
        }
    }

    #[cfg(not(unix))]
    {
        if let Err(err) = tokio::signal::ctrl_c().await {
            eprintln!("legion-daemon: Ctrl+C listener error: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_name_resolution_prefers_cli_then_env_then_default() {
        assert_eq!(
            resolve_model_name_with_env(Some("  Legion 7i  "), Some("Env Model")),
            "Legion 7i"
        );
        assert_eq!(
            resolve_model_name_with_env(Some("   "), Some("  Env Model  ")),
            "Env Model"
        );
        assert_eq!(
            resolve_model_name_with_env(None, Some("")),
            "Legion 5 Pro 16IAH7H"
        );
        assert_eq!(
            resolve_model_name_with_env(None, None),
            "Legion 5 Pro 16IAH7H"
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_resolution_prefers_cli_then_env_then_default() {
        assert_eq!(
            resolve_unix_socket_path_with_env(Some("/tmp/cli.sock"), Some("/tmp/env.sock")),
            PathBuf::from("/tmp/cli.sock")
        );
        assert_eq!(
            resolve_unix_socket_path_with_env(Some("   "), Some("/tmp/env.sock")),
            PathBuf::from("/tmp/env.sock")
        );
        assert_eq!(
            resolve_unix_socket_path_with_env(None, Some("")),
            PathBuf::from(DEFAULT_UNIX_SOCKET)
        );
        assert_eq!(
            resolve_unix_socket_path_with_env(None, None),
            PathBuf::from(DEFAULT_UNIX_SOCKET)
        );
    }
}
