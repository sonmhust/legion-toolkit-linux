use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::time::Duration;

use legion_core::{IpcRequest, IpcResponse};
use serde::de::DeserializeOwned;

pub const ENV_SOCKET_VAR: &str = "LEGION_CTL_SOCKET";
pub const IPC_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum CliError {
    Connection { target: String, source: io::Error },
    Io(io::Error),
    Protocol(String),
    Daemon { code: String, message: String },
    Unsupported(String),
    ConfigFile(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connection { target, source } => match source.kind() {
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => write!(
                    f,
                    "cannot connect to legion-daemon at '{target}': {source} (is legion-daemon running?)"
                ),
                io::ErrorKind::PermissionDenied => write!(
                    f,
                    "permission denied connecting to '{target}': {source} (check user group / permissions)"
                ),
                _ => write!(f, "failed to connect to legion-daemon at '{target}': {source}"),
            },
            Self::Io(err) => match err.kind() {
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                    write!(f, "IPC request timed out after {}s", IPC_TIMEOUT.as_secs())
                }
                _ => write!(f, "IPC I/O error: {err}"),
            },
            Self::Protocol(msg) => write!(f, "IPC protocol error: {msg}"),
            Self::Daemon { code, message } => write!(f, "daemon error [{code}]: {message}"),
            Self::Unsupported(msg) => write!(f, "{msg}"),
            Self::ConfigFile(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for CliError {}

pub fn default_socket_target() -> &'static str {
    #[cfg(unix)]
    {
        legion_core::DEFAULT_UNIX_SOCKET
    }
    #[cfg(not(unix))]
    {
        legion_core::DEFAULT_TCP_ADDR
    }
}

/// Resolve the IPC endpoint with strict precedence:
/// `--socket` > `LEGION_CTL_SOCKET` > platform default.
pub fn resolve_socket_target_with_env(
    cli_socket: Option<&str>,
    env_socket: Option<&str>,
) -> String {
    if let Some(val) = cli_socket.map(str::trim).filter(|s| !s.is_empty()) {
        return val.to_string();
    }
    if let Some(val) = env_socket.map(str::trim).filter(|s| !s.is_empty()) {
        return val.to_string();
    }
    default_socket_target().to_string()
}

pub fn resolve_socket_target(cli_socket: Option<&str>) -> String {
    let env_val = std::env::var(ENV_SOCKET_VAR).ok();
    resolve_socket_target_with_env(cli_socket, env_val.as_deref())
}

/// Serialize a single JSON-lines IPC request terminated by `\n`.
pub fn format_json_line_request(
    id: u64,
    method: &str,
    params: serde_json::Value,
) -> Result<String, CliError> {
    let req = IpcRequest {
        id,
        method: method.to_string(),
        params,
    };
    let mut line = serde_json::to_string(&req)
        .map_err(|err| CliError::Protocol(format!("failed to serialize IPC request: {err}")))?;
    line.push('\n');
    Ok(line)
}

/// Parse a single JSON-lines IPC response and extract its `result` payload.
pub fn parse_json_line_response(
    line: &str,
    expected_id: u64,
) -> Result<serde_json::Value, CliError> {
    let resp: IpcResponse = serde_json::from_str(line.trim())
        .map_err(|err| CliError::Protocol(format!("invalid JSON response from daemon: {err}")))?;

    if let Some(err) = resp.error {
        return Err(CliError::Daemon {
            code: err.code,
            message: err.message,
        });
    }

    if resp.id != expected_id {
        return Err(CliError::Protocol(format!(
            "mismatched response id: expected {expected_id}, got {}",
            resp.id
        )));
    }

    resp.result
        .ok_or_else(|| CliError::Protocol("daemon response contained neither result nor error".to_string()))
}

/// Perform one synchronous JSON-lines request/response exchange over arbitrary reader/writer.
pub fn exchange_json_line<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    id: u64,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, CliError> {
    let payload = format_json_line_request(id, method, params)?;
    writer.write_all(payload.as_bytes()).map_err(CliError::Io)?;
    writer.flush().map_err(CliError::Io)?;

    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader.read_line(&mut line).map_err(CliError::Io)?;
        if bytes == 0 {
            return Err(CliError::Protocol(
                "daemon closed IPC connection before sending a response".to_string(),
            ));
        }
        if !line.trim().is_empty() {
            return parse_json_line_response(&line, id);
        }
    }
}

#[cfg(unix)]
struct StreamPair {
    reader: BufReader<std::os::unix::net::UnixStream>,
    writer: std::os::unix::net::UnixStream,
}

#[cfg(not(unix))]
struct StreamPair {
    reader: BufReader<std::net::TcpStream>,
    writer: std::net::TcpStream,
}

impl StreamPair {
    fn connect(target: &str, timeout: Duration) -> Result<Self, CliError> {
        #[cfg(unix)]
        {
            let stream = std::os::unix::net::UnixStream::connect(target).map_err(|source| {
                CliError::Connection {
                    target: target.to_string(),
                    source,
                }
            })?;
            stream.set_read_timeout(Some(timeout)).map_err(CliError::Io)?;
            stream
                .set_write_timeout(Some(timeout))
                .map_err(CliError::Io)?;
            let reader_stream = stream.try_clone().map_err(CliError::Io)?;
            Ok(Self {
                reader: BufReader::new(reader_stream),
                writer: stream,
            })
        }

        #[cfg(not(unix))]
        {
            let stream = match target.parse::<std::net::SocketAddr>() {
                Ok(addr) => std::net::TcpStream::connect_timeout(&addr, timeout),
                Err(_) => std::net::TcpStream::connect(target),
            }
            .map_err(|source| CliError::Connection {
                target: target.to_string(),
                source,
            })?;
            stream.set_read_timeout(Some(timeout)).map_err(CliError::Io)?;
            stream
                .set_write_timeout(Some(timeout))
                .map_err(CliError::Io)?;
            let reader_stream = stream.try_clone().map_err(CliError::Io)?;
            Ok(Self {
                reader: BufReader::new(reader_stream),
                writer: stream,
            })
        }
    }
}

pub trait RpcCaller {
    fn call(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, CliError>;

    fn call_typed<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<T, CliError> {
        let value = self.call(method, params)?;
        serde_json::from_value(value).map_err(|err| {
            CliError::Protocol(format!(
                "failed to deserialize response for '{method}': {err}"
            ))
        })
    }
}

pub struct IpcClient {
    target: String,
    next_id: u64,
    conn: Option<StreamPair>,
}

impl IpcClient {
    pub fn new(target: String) -> Self {
        Self {
            target,
            next_id: 1,
            conn: None,
        }
    }
}

impl RpcCaller for IpcClient {
    fn call(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, CliError> {
        if self.conn.is_none() {
            self.conn = Some(StreamPair::connect(&self.target, IPC_TIMEOUT)?);
        }
        let id = self.next_id;
        self.next_id += 1;

        let pair = self.conn.as_mut().expect("connection initialized above");
        exchange_json_line(&mut pair.reader, &mut pair.writer, id, method, params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn socket_path_resolution_precedence() {
        assert_eq!(
            resolve_socket_target_with_env(Some("/custom/cli.sock"), Some("/custom/env.sock")),
            "/custom/cli.sock"
        );
        assert_eq!(
            resolve_socket_target_with_env(Some("   "), Some("  /custom/env.sock  ")),
            "/custom/env.sock"
        );
        assert_eq!(
            resolve_socket_target_with_env(None, Some("/custom/env.sock")),
            "/custom/env.sock"
        );
        assert_eq!(
            resolve_socket_target_with_env(None, Some("")),
            default_socket_target()
        );
        assert_eq!(
            resolve_socket_target_with_env(None, None),
            default_socket_target()
        );
    }

    #[test]
    fn json_line_request_formatting() {
        let line = format_json_line_request(
            7,
            "set_toggle",
            serde_json::json!({ "toggle": "OverDrive", "on": true }),
        )
        .expect("format request");
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);

        let decoded: IpcRequest = serde_json::from_str(line.trim()).expect("valid IpcRequest JSON");
        assert_eq!(decoded.id, 7);
        assert_eq!(decoded.method, "set_toggle");
        assert_eq!(decoded.params["toggle"], "OverDrive");
        assert_eq!(decoded.params["on"], true);
    }

    #[test]
    fn json_line_exchange_handles_ok_daemon_error_and_mismatch() {
        let resp_ok = format!(
            "{}\n",
            serde_json::to_string(&IpcResponse::ok(1, serde_json::json!({"ok": true}))).unwrap()
        );
        let mut reader = Cursor::new(resp_ok.as_bytes());
        let mut writer = Vec::new();
        let val = exchange_json_line(&mut reader, &mut writer, 1, "hello", serde_json::json!({}))
            .expect("ok response");
        assert_eq!(val["ok"], true);
        let written = String::from_utf8(writer).unwrap();
        assert!(written.ends_with('\n'));
        assert!(written.contains("\"method\":\"hello\""));

        let resp_err = format!(
            "{}\n",
            serde_json::to_string(&IpcResponse::err(
                2,
                "BlockedOnBattery",
                "Custom mode is hardware-blocked on battery"
            ))
            .unwrap()
        );
        let mut reader = Cursor::new(resp_err.as_bytes());
        let mut writer = Vec::new();
        let err = exchange_json_line(
            &mut reader,
            &mut writer,
            2,
            "set_power_mode",
            serde_json::json!({"mode": "Custom"}),
        )
        .unwrap_err();
        match err {
            CliError::Daemon { code, message } => {
                assert_eq!(code, "BlockedOnBattery");
                assert!(message.contains("battery"));
            }
            other => panic!("expected Daemon error, got {other:?}"),
        }

        let resp_wrong_id = format!(
            "{}\n",
            serde_json::to_string(&IpcResponse::ok(99, serde_json::json!({}))).unwrap()
        );
        let mut reader = Cursor::new(resp_wrong_id.as_bytes());
        let mut writer = Vec::new();
        let err = exchange_json_line(&mut reader, &mut writer, 3, "get_state", serde_json::json!({}))
            .unwrap_err();
        assert!(matches!(err, CliError::Protocol(_)));
    }
}
