//! Tauri desktop frontend host for Legion Ctl.
//!
//! Bridges the web UI and system tray to `legion-daemon` over IPC and drives
//! local desktop display, backlight, and audio controls.

mod display;
mod ipc_client;
mod tray;
mod window;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use legion_core::{AppConfig, ImportConfigResult, IPC_METHOD_IMPORT_CONFIG};
use tauri::Manager;

pub struct AppState {
    pub ipc_client: Arc<ipc_client::IpcClient>,
    pub quitting: AtomicBool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CliArgs {
    minimized: bool,
    mock_display: bool,
    socket: Option<String>,
}

fn parse_cli_args<I, S>(args: I) -> CliArgs
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut parsed = CliArgs::default();
    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        let token = arg.as_ref();
        match token {
            "--minimized" => parsed.minimized = true,
            "--mock-display" => parsed.mock_display = true,
            "--socket" => {
                if let Some(val) = iter.next() {
                    let trimmed = val.as_ref().trim();
                    if !trimmed.is_empty() {
                        parsed.socket = Some(trimmed.to_string());
                    }
                }
            }
            _ => {
                if let Some(val) = token.strip_prefix("--socket=") {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        parsed.socket = Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    parsed
}

fn extract_u64_param(params: &serde_json::Value, key: &str) -> Result<u64, String> {
    let val = params
        .get(key)
        .ok_or_else(|| format!("missing parameter '{key}'"))?;
    if let Some(n) = val.as_u64() {
        return Ok(n);
    }
    if let Some(f) = val.as_f64() {
        if f.is_finite() && f >= 0.0 && f <= (u64::MAX as f64) {
            return Ok(f.round() as u64);
        }
    }
    Err(format!("invalid integer parameter '{key}'"))
}

#[tauri::command]
async fn daemon_call(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    method: String,
    params: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let params = params.unwrap_or(serde_json::Value::Null);
    match method.as_str() {
        "gui_status" => Ok(state.ipc_client.gui_status_json()),
        "set_display_refresh_hz" => {
            let hz = extract_u64_param(&params, "hz")?
                .try_into()
                .map_err(|_| "hz value out of u32 range".to_string())?;
            state.ipc_client.set_display_refresh_hz(&app, hz).await
        }
        "set_display_brightness" => {
            let percent = extract_u64_param(&params, "percent")?
                .try_into()
                .map_err(|_| "percent value out of u8 range".to_string())?;
            state.ipc_client.set_display_brightness(&app, percent).await
        }
        "set_display_resolution" => {
            let width = extract_u64_param(&params, "width")?
                .try_into()
                .map_err(|_| "width value out of u32 range".to_string())?;
            let height = extract_u64_param(&params, "height")?
                .try_into()
                .map_err(|_| "height value out of u32 range".to_string())?;
            state
                .ipc_client
                .set_display_resolution(&app, width, height)
                .await
        }
        "set_display_scale" => {
            let percent = extract_u64_param(&params, "percent")?
                .try_into()
                .map_err(|_| "percent value out of u16 range".to_string())?;
            state.ipc_client.set_display_scale(&app, percent).await
        }
        _ => {
            let result = state.ipc_client.call(&method, params).await?;
            if method == "update_config" {
                if let Ok(cfg) = serde_json::from_value::<AppConfig>(result.clone()) {
                    state
                        .ipc_client
                        .sync_tray_quick_actions(&app, &cfg.quick_actions);
                }
            } else if method == IPC_METHOD_IMPORT_CONFIG {
                if let Ok(imported) = serde_json::from_value::<ImportConfigResult>(result.clone()) {
                    state
                        .ipc_client
                        .sync_tray_quick_actions(&app, &imported.config.quick_actions);
                }
            }
            Ok(result)
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let cli = parse_cli_args(std::env::args());
    let display = display::default_display_backend(cli.mock_display);
    let socket_endpoint = ipc_client::resolve_socket_endpoint(cli.socket.as_deref());
    let ipc_client = ipc_client::IpcClient::new_with_socket(display, socket_endpoint);
    let minimized = cli.minimized;

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            window::open_or_focus_main(app);
        }))
        .manage(AppState {
            ipc_client: Arc::clone(&ipc_client),
            quitting: AtomicBool::new(false),
        })
        .invoke_handler(tauri::generate_handler![daemon_call])
        .setup(move |app| {
            let tray_ctrl = tray::setup_tray(app.handle())?;
            ipc_client.start(app.handle().clone(), tray_ctrl);
            if !minimized {
                window::open_or_focus_main(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Legion Ctl Tauri application");

    app.run(|app, event| match event {
        tauri::RunEvent::ExitRequested { api, .. } => {
            if !app.state::<AppState>().quitting.load(Ordering::SeqCst) {
                api.prevent_exit();
            }
        }
        tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } if label == window::MAIN_WINDOW_LABEL => {
            app.state::<AppState>()
                .ipc_client
                .notify_window_state(false);
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::{extract_u64_param, parse_cli_args, CliArgs};

    #[test]
    fn default_build_embeds_frontend_assets_without_dev_url() {
        assert!(
            !tauri::is_dev(),
            "legion-gui must enable tauri/custom-protocol by default so release binaries do not point at devUrl"
        );

        let context: tauri::Context<tauri::Wry> = tauri::generate_context!();
        let index_asset = context
            .assets()
            .get(&tauri::utils::assets::AssetKey::from("index.html"))
            .expect("generate_context!() must embed ../dist/index.html");
        let index_html = std::str::from_utf8(&index_asset)
            .expect("embedded index.html must be valid UTF-8");
        assert!(
            index_html.contains("LEGION CTL"),
            "embedded index.html should contain Legion Ctl UI markup"
        );
    }

    #[test]
    fn cli_arg_parsing_supports_minimized_mock_display_and_socket() {
        assert_eq!(
            parse_cli_args(["legion-gui"]),
            CliArgs {
                minimized: false,
                mock_display: false,
                socket: None,
            }
        );
        assert_eq!(
            parse_cli_args([
                "legion-gui",
                "--minimized",
                "--mock-display",
                "--socket",
                "/tmp/legion.sock"
            ]),
            CliArgs {
                minimized: true,
                mock_display: true,
                socket: Some("/tmp/legion.sock".to_string()),
            }
        );
        assert_eq!(
            parse_cli_args(["legion-gui", "--socket=/tmp/alt.sock"]),
            CliArgs {
                minimized: false,
                mock_display: false,
                socket: Some("/tmp/alt.sock".to_string()),
            }
        );
    }

    #[test]
    fn extract_u64_param_handles_integers_and_rejects_invalid() {
        let params = serde_json::json!({ "hz": 165, "percent": 75.0, "bad": -5, "str": "60" });
        assert_eq!(extract_u64_param(&params, "hz").unwrap(), 165);
        assert_eq!(extract_u64_param(&params, "percent").unwrap(), 75);
        assert!(extract_u64_param(&params, "bad").is_err());
        assert!(extract_u64_param(&params, "str").is_err());
        assert!(extract_u64_param(&params, "missing").is_err());
    }
}
