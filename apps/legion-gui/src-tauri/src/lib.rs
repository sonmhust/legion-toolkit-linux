//! Tauri desktop frontend host for LegionLinuxToolkit.
//!
//! Bridges the web UI and system tray to `legion-toolkit-daemon` over IPC and drives
//! local desktop display, backlight, audio, and per-app GPU wrapper controls.

mod display;
mod gpu_apps;
mod ipc_client;
mod tray;
mod window;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use legion_core::{AppConfig, CloseAction, ImportConfigResult, IPC_METHOD_IMPORT_CONFIG};
use tauri::{Emitter, Manager};

pub struct AppState {
    pub ipc_client: Arc<ipc_client::IpcClient>,
    pub quitting: AtomicBool,
    pub close_action: Mutex<CloseAction>,
}

fn sync_close_action_from_config(state: &AppState, cfg: &AppConfig) {
    if let Ok(mut guard) = state.close_action.lock() {
        *guard = cfg.close_action;
    }
}

fn autostart_desktop_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(
            PathBuf::from(xdg)
                .join("autostart")
                .join("legion-linux-toolkit-gui.desktop"),
        );
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| {
            PathBuf::from(home)
                .join(".config")
                .join("autostart")
                .join("legion-linux-toolkit-gui.desktop")
        })
}

fn render_autostart_desktop(enabled: bool, start_minimized: bool) -> String {
    let exec_line = if start_minimized {
        "/usr/bin/legion-toolkit-gui --minimized"
    } else {
        "/usr/bin/legion-toolkit-gui"
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=LegionLinuxToolkit\n\
         GenericName=Lenovo Legion Hardware Control\n\
         Exec={exec_line}\n\
         Icon=legion-linux-toolkit\n\
         Terminal=false\n\
         Categories=System;Settings;HardwareSettings;\n\
         StartupNotify=false\n\
         StartupWMClass=legion-toolkit-gui\n\
         OnlyShowIn=X-Cinnamon;GNOME;XFCE;MATE;KDE;\n\
         X-GNOME-Autostart-enabled={enabled}\n\
         Hidden={hidden}\n",
        enabled = if enabled { "true" } else { "false" },
        hidden = if enabled { "false" } else { "true" },
    )
}

#[tauri::command]
fn get_autostart_enabled() -> bool {
    let Some(user_path) = autostart_desktop_path() else {
        return std::path::Path::new("/etc/xdg/autostart/legion-linux-toolkit-gui.desktop")
            .exists();
    };
    let target = if user_path.exists() {
        user_path
    } else {
        PathBuf::from("/etc/xdg/autostart/legion-linux-toolkit-gui.desktop")
    };
    let Ok(raw) = std::fs::read_to_string(target) else {
        return false;
    };
    let mut hidden = false;
    let mut gnome_enabled = true;
    for line in raw.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("Hidden=") {
            hidden = v.eq_ignore_ascii_case("true");
        } else if let Some(v) = line.strip_prefix("X-GNOME-Autostart-enabled=") {
            gnome_enabled = !v.eq_ignore_ascii_case("false");
        }
    }
    !hidden && gnome_enabled
}

#[tauri::command]
fn set_autostart_enabled(enabled: bool, start_minimized: bool) -> Result<bool, String> {
    let path = autostart_desktop_path().ok_or_else(|| "Cannot resolve HOME directory".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create autostart dir: {e}"))?;
    }
    let body = render_autostart_desktop(enabled, start_minimized);
    std::fs::write(&path, body).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(enabled)
}

#[tauri::command]
async fn confirm_close_action(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    action: CloseAction,
    remember: bool,
) -> Result<(), String> {
    if remember && matches!(action, CloseAction::Minimize | CloseAction::Quit) {
        if let Ok(mut guard) = state.close_action.lock() {
            *guard = action;
        }
        if let Ok(raw_cfg) = state.ipc_client.call("get_config", serde_json::json!({})).await {
            if let Ok(mut cfg) = serde_json::from_value::<AppConfig>(raw_cfg) {
                cfg.close_action = action;
                let _ = state
                    .ipc_client
                    .call("update_config", serde_json::json!({ "config": cfg }))
                    .await;
            }
        }
    }

    match action {
        CloseAction::Minimize | CloseAction::Ask => {
            window::hide_main(&app);
        }
        CloseAction::Quit => {
            state.quitting.store(true, Ordering::SeqCst);
            app.exit(0);
        }
    }
    Ok(())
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
            if method == "get_config" || method == "update_config" {
                if let Ok(cfg) = serde_json::from_value::<AppConfig>(result.clone()) {
                    sync_close_action_from_config(&state, &cfg);
                    if method == "update_config" {
                        state
                            .ipc_client
                            .sync_tray_quick_actions(&app, &cfg.quick_actions);
                    }
                }
            } else if method == IPC_METHOD_IMPORT_CONFIG {
                if let Ok(imported) = serde_json::from_value::<ImportConfigResult>(result.clone()) {
                    sync_close_action_from_config(&state, &imported.config);
                    state
                        .ipc_client
                        .sync_tray_quick_actions(&app, &imported.config.quick_actions);
                }
            }
            Ok(result)
        }
    }
}

#[cfg(target_os = "linux")]
fn pin_gui_process_to_igpu() {
    const MESA_EGL_VENDOR_JSON: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
    const VULKAN_ICD_DIR: &str = "/usr/share/vulkan/icd.d";

    if std::env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_none()
        && std::path::Path::new(MESA_EGL_VENDOR_JSON).is_file()
    {
        std::env::set_var("__EGL_VENDOR_LIBRARY_FILENAMES", MESA_EGL_VENDOR_JSON);
    }
    if std::env::var_os("__GLX_VENDOR_LIBRARY_NAME").is_none() {
        std::env::set_var("__GLX_VENDOR_LIBRARY_NAME", "mesa");
    }
    if std::env::var_os("__NV_PRIME_RENDER_OFFLOAD").is_none() {
        std::env::set_var("__NV_PRIME_RENDER_OFFLOAD", "0");
    }
    if std::env::var_os("VK_ICD_FILENAMES").is_none() {
        if let Ok(rd) = std::fs::read_dir(VULKAN_ICD_DIR) {
            let mut intel_icds: Vec<String> = rd
                .flatten()
                .filter_map(|e| {
                    let path = e.path();
                    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
                    if name.ends_with(".json")
                        && name.contains("intel")
                        && !name.contains("nvidia")
                    {
                        Some(path.to_string_lossy().into_owned())
                    } else {
                        None
                    }
                })
                .collect();
            intel_icds.sort();
            if !intel_icds.is_empty() {
                std::env::set_var("VK_ICD_FILENAMES", intel_icds.join(":"));
            }
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "linux")]
    pin_gui_process_to_igpu();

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
            close_action: Mutex::new(CloseAction::Ask),
        })
        .invoke_handler(tauri::generate_handler![
            daemon_call,
            confirm_close_action,
            get_autostart_enabled,
            set_autostart_enabled,
            gpu_apps::list_installed_desktop_apps,
            gpu_apps::sync_gpu_app_desktop_overrides,
            gpu_apps::launch_with_gpu_wrapper
        ])
        .setup(move |app| {
            let tray_ctrl = tray::setup_tray(app.handle())?;
            ipc_client.start(app.handle().clone(), tray_ctrl);
            if !minimized {
                window::open_or_focus_main(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building LegionLinuxToolkit Tauri application");

    app.run(|app, event| match event {
        tauri::RunEvent::ExitRequested { api, .. } => {
            if !app.state::<AppState>().quitting.load(Ordering::SeqCst) {
                api.prevent_exit();
            }
        }
        tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::CloseRequested { api, .. },
            ..
        } if label == window::MAIN_WINDOW_LABEL => {
            let state = app.state::<AppState>();
            if state.quitting.load(Ordering::SeqCst) {
                return;
            }
            let action = state
                .close_action
                .lock()
                .map(|g| *g)
                .unwrap_or(CloseAction::Ask);
            match action {
                CloseAction::Minimize => {
                    api.prevent_close();
                    window::hide_main(app);
                }
                CloseAction::Quit => {
                    state.quitting.store(true, Ordering::SeqCst);
                    app.exit(0);
                }
                CloseAction::Ask => {
                    api.prevent_close();
                    let _ = app.emit("close_requested_ask", ());
                }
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
            index_html.contains("LegionLinuxToolkit"),
            "embedded index.html should contain LegionLinuxToolkit UI markup"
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
