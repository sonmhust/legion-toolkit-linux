use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};

use legion_core::{IpcEvent, IpcRequest, IpcResponse};

use crate::runtime::DaemonRuntime;

pub async fn run_tcp_server(
    addr: &str,
    runtime: Arc<DaemonRuntime>,
    shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(addr).await?;
    serve_tcp_listener(listener, runtime, shutdown).await
}

pub async fn serve_tcp_listener(
    listener: TcpListener,
    runtime: Arc<DaemonRuntime>,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    loop {
        if *shutdown.borrow() {
            break;
        }

        tokio::select! {
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, _addr)) => {
                        let rt = Arc::clone(&runtime);
                        let sub_shutdown = shutdown.clone();
                        tokio::spawn(async move {
                            let (reader, writer) = stream.into_split();
                            handle_connection(reader, writer, rt, sub_shutdown).await;
                        });
                    }
                    Err(err) => {
                        eprintln!("legion-daemon: TCP accept error: {err}");
                    }
                }
            }
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }

    Ok(())
}

#[cfg(unix)]
pub async fn run_unix_server(
    socket_path: &std::path::Path,
    runtime: Arc<DaemonRuntime>,
    mut shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::UnixListener;

    if let Some(parent) = socket_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    if socket_path.exists() {
        let _ = std::fs::remove_file(socket_path);
    }

    let listener = UnixListener::bind(socket_path)?;
    std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o660))?;

    loop {
        if *shutdown.borrow() {
            break;
        }

        tokio::select! {
            accept_res = listener.accept() => {
                match accept_res {
                    Ok((stream, _addr)) => {
                        let rt = Arc::clone(&runtime);
                        let sub_shutdown = shutdown.clone();
                        tokio::spawn(async move {
                            let (reader, writer) = stream.into_split();
                            handle_connection(reader, writer, rt, sub_shutdown).await;
                        });
                    }
                    Err(err) => {
                        eprintln!("legion-daemon: UDS accept error: {err}");
                    }
                }
            }
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }

    let _ = std::fs::remove_file(socket_path);
    Ok(())
}

async fn write_json_line<W: AsyncWrite + Unpin, T: serde::Serialize>(
    writer: &mut W,
    value: &T,
) -> std::io::Result<()> {
    let mut line = serde_json::to_string(value)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await
}

async fn handle_connection<R, W>(
    reader: R,
    mut writer: W,
    runtime: Arc<DaemonRuntime>,
    mut shutdown: watch::Receiver<bool>,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let subscriber_id = runtime.allocate_subscriber_id();
    let mut lines = BufReader::new(reader).lines();
    let mut events_rx = runtime.subscribe_events();
    let mut subscribed_interval_ms: Option<u64> = None;
    let mut last_telemetry_sent: Option<Instant> = None;

    loop {
        tokio::select! {
            line_res = lines.next_line() => {
                match line_res {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<IpcRequest>(trimmed) {
                            Ok(req) => {
                                let (resp, new_sub_interval) = runtime.handle_request(subscriber_id, req).await;
                                if let Some(interval) = new_sub_interval {
                                    subscribed_interval_ms = Some(interval);
                                    last_telemetry_sent = None;
                                }
                                if write_json_line(&mut writer, &resp).await.is_err() {
                                    break;
                                }
                            }
                            Err(err) => {
                                let resp = IpcResponse::err(0, "InvalidRequest", format!("invalid JSON request: {err}"));
                                if write_json_line(&mut writer, &resp).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            ev_res = events_rx.recv(), if subscribed_interval_ms.is_some() => {
                match ev_res {
                    Ok(event) => {
                        let should_send = match (&event, subscribed_interval_ms) {
                            (IpcEvent::Telemetry(_), Some(interval_ms)) => {
                                // Allow a small 40ms jitter tolerance so 1000ms ticks are not skipped.
                                let min_elapsed = Duration::from_millis(interval_ms.saturating_sub(40));
                                match last_telemetry_sent {
                                    Some(prev) => prev.elapsed() >= min_elapsed,
                                    None => true,
                                }
                            }
                            _ => true,
                        };
                        if should_send {
                            if matches!(event, IpcEvent::Telemetry(_)) {
                                last_telemetry_sent = Some(Instant::now());
                            }
                            if write_json_line(&mut writer, &event).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }

    runtime.unregister_subscriber(subscriber_id).await;
}
