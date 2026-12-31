use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use legion_core::{
    DeviceState, PowerMode, PowerSource, PresetId, QuickAction, RuntimeGpuMode,
    IPC_METHOD_RUN_QUICK_ACTION, IPC_METHOD_SET_RUNTIME_GPU_MODE,
};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::{window, AppState};

const ID_OPEN: &str = "tray_open";
const ID_STATUS: &str = "tray_status";
const ID_MODE_QUIET: &str = "mode_quiet";
const ID_MODE_BALANCED: &str = "mode_balanced";
const ID_MODE_PERFORMANCE: &str = "mode_performance";
const ID_MODE_CUSTOM: &str = "mode_custom";
const ID_GPU_IGPU: &str = "gpu_mode_integrated_only";
const ID_GPU_HYBRID: &str = "gpu_mode_hybrid";
const ID_GPU_DEDICATED: &str = "gpu_mode_dedicated_offload";
const ID_PRESET_FULL: &str = "preset_full_300w";
const ID_PRESET_245W: &str = "preset_c245w";
const ID_PRESET_170W: &str = "preset_soft_170w";
const ID_PRESET_140W: &str = "preset_c140w";
const ID_PRESET_BATTERY: &str = "preset_battery_saver";
const ID_QUICK_ACTION_PREFIX: &str = "quick_action:";
const ID_QUICK_ACTION_EMPTY: &str = "quick_action_empty";
const ID_QUIT: &str = "tray_quit";

pub struct TrayController {
    status_item: MenuItem<Wry>,
    custom_mode_item: MenuItem<Wry>,
    quick_actions_submenu: Submenu<Wry>,
    quick_action_items: Mutex<Vec<MenuItem<Wry>>>,
}

impl TrayController {
    pub fn set_disconnected(&self) {
        let _ = self.status_item.set_text("Daemon: Disconnected");
        let _ = self.custom_mode_item.set_enabled(true);
    }

    pub fn update_from_state(&self, state: &DeviceState) {
        let _ = self
            .status_item
            .set_text(format_status_label(
                state.telemetry.power_source,
                state.telemetry.power_mode,
            ));
        let custom_allowed = state.telemetry.power_source != PowerSource::Battery;
        let _ = self.custom_mode_item.set_enabled(custom_allowed);
    }

    pub fn update_quick_actions(&self, app: &AppHandle, actions: &[QuickAction]) {
        let Ok(mut current_items) = self.quick_action_items.lock() else {
            return;
        };

        for old_item in current_items.drain(..) {
            let _ = self.quick_actions_submenu.remove(&old_item);
        }

        if actions.is_empty() {
            if let Ok(empty_item) = MenuItem::with_id(
                app,
                ID_QUICK_ACTION_EMPTY,
                "No Quick Actions",
                false,
                None::<&str>,
            ) {
                let _ = self.quick_actions_submenu.append(&empty_item);
                current_items.push(empty_item);
            }
            return;
        }

        for action in actions {
            let menu_id = format!("{ID_QUICK_ACTION_PREFIX}{}", action.id);
            if let Ok(item) = MenuItem::with_id(app, menu_id, &action.name, true, None::<&str>) {
                let _ = self.quick_actions_submenu.append(&item);
                current_items.push(item);
            }
        }
    }
}

pub(crate) fn format_status_label(source: PowerSource, mode: PowerMode) -> String {
    let source_label = match source {
        PowerSource::AcFull => "300W AC",
        PowerSource::AcLowWattage => "170W AC",
        PowerSource::AcUnknown => "AC",
        PowerSource::Battery => "Battery",
    };
    let mode_label = match mode {
        PowerMode::Quiet => "Quiet",
        PowerMode::Balanced => "Balanced",
        PowerMode::Performance => "Performance",
        PowerMode::Custom => "Custom",
    };
    format!("Power: {source_label} | Mode: {mode_label}")
}

pub fn setup_tray(app: &AppHandle) -> tauri::Result<Arc<TrayController>> {
    let open_item = MenuItem::with_id(app, ID_OPEN, "Open LegionLinuxToolkit", true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let status_item = MenuItem::with_id(
        app,
        ID_STATUS,
        "Daemon: Connecting...",
        false,
        None::<&str>,
    )?;

    let quiet_item = MenuItem::with_id(app, ID_MODE_QUIET, "Quiet", true, None::<&str>)?;
    let balanced_item = MenuItem::with_id(app, ID_MODE_BALANCED, "Balanced", true, None::<&str>)?;
    let performance_item =
        MenuItem::with_id(app, ID_MODE_PERFORMANCE, "Performance", true, None::<&str>)?;
    let custom_mode_item = MenuItem::with_id(app, ID_MODE_CUSTOM, "Custom", true, None::<&str>)?;

    let mode_submenu = SubmenuBuilder::new(app, "Power Mode")
        .item(&quiet_item)
        .item(&balanced_item)
        .item(&performance_item)
        .item(&custom_mode_item)
        .build()?;

    let gpu_igpu_item = MenuItem::with_id(
        app,
        ID_GPU_IGPU,
        "iGPU Only (0W Locked)",
        true,
        None::<&str>,
    )?;
    let gpu_hybrid_item =
        MenuItem::with_id(app, ID_GPU_HYBRID, "Hybrid (Per-App)", true, None::<&str>)?;
    let gpu_dedicated_item = MenuItem::with_id(
        app,
        ID_GPU_DEDICATED,
        "Dedicated Offload",
        true,
        None::<&str>,
    )?;

    let gpu_mode_submenu = SubmenuBuilder::new(app, "GPU Mode (No Restart)")
        .item(&gpu_igpu_item)
        .item(&gpu_hybrid_item)
        .item(&gpu_dedicated_item)
        .build()?;

    let preset_full =
        MenuItem::with_id(app, ID_PRESET_FULL, "C300 / 300W Full", true, None::<&str>)?;
    let preset_245w =
        MenuItem::with_id(app, ID_PRESET_245W, "C245 / 245W", true, None::<&str>)?;
    let preset_170w =
        MenuItem::with_id(app, ID_PRESET_170W, "C170 / 170W Soft", true, None::<&str>)?;
    let preset_140w =
        MenuItem::with_id(app, ID_PRESET_140W, "C140 / 140W USB-C", true, None::<&str>)?;
    let preset_battery =
        MenuItem::with_id(app, ID_PRESET_BATTERY, "Battery Saver", true, None::<&str>)?;

    let preset_submenu = SubmenuBuilder::new(app, "Presets")
        .item(&preset_full)
        .item(&preset_245w)
        .item(&preset_170w)
        .item(&preset_140w)
        .item(&preset_battery)
        .build()?;

    let qa_silent = MenuItem::with_id(
        app,
        format!("{ID_QUICK_ACTION_PREFIX}silent-battery"),
        "Silent Battery",
        true,
        None::<&str>,
    )?;
    let qa_gaming = MenuItem::with_id(
        app,
        format!("{ID_QUICK_ACTION_PREFIX}gaming-prep"),
        "Gaming Prep",
        true,
        None::<&str>,
    )?;

    let quick_actions_submenu = SubmenuBuilder::new(app, "Quick Actions")
        .item(&qa_silent)
        .item(&qa_gaming)
        .build()?;

    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, ID_QUIT, "Quit", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &open_item,
            &sep1,
            &status_item,
            &mode_submenu,
            &gpu_mode_submenu,
            &preset_submenu,
            &quick_actions_submenu,
            &sep2,
            &quit_item,
        ],
    )?;

    let icon = match app.default_window_icon() {
        Some(icon) => icon.clone(),
        None => tauri::include_image!("icons/32x32.png"),
    };

    let builder = TrayIconBuilder::with_id("legion-tray")
        .icon(icon)
        .title("LegionLinuxToolkit")
        .tooltip("LegionLinuxToolkit — Click to open, right-click for menu")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            handle_menu_event(app, event.id().as_ref());
        })
        .on_tray_icon_event(|tray, event| {
            if should_open_on_tray_event(&event) {
                let app_handle = tray.app_handle().clone();
                let _ = tray.app_handle().run_on_main_thread(move || {
                    window::open_or_focus_main(&app_handle);
                });
            }
        });

    builder.build(app)?;

    Ok(Arc::new(TrayController {
        status_item,
        custom_mode_item,
        quick_actions_submenu,
        quick_action_items: Mutex::new(vec![qa_silent, qa_gaming]),
    }))
}

pub(crate) fn should_open_on_tray_event(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

fn handle_menu_event(app: &AppHandle, id: &str) {
    if let Some(action_id) = id.strip_prefix(ID_QUICK_ACTION_PREFIX) {
        spawn_quick_action(app, action_id.to_string());
        return;
    }

    match id {
        ID_OPEN => {
            window::open_or_focus_main(app);
        }
        ID_MODE_QUIET => spawn_power_mode(app, PowerMode::Quiet),
        ID_MODE_BALANCED => spawn_power_mode(app, PowerMode::Balanced),
        ID_MODE_PERFORMANCE => spawn_power_mode(app, PowerMode::Performance),
        ID_MODE_CUSTOM => spawn_power_mode(app, PowerMode::Custom),
        ID_GPU_IGPU => spawn_runtime_gpu_mode(app, RuntimeGpuMode::IntegratedOnly),
        ID_GPU_HYBRID => spawn_runtime_gpu_mode(app, RuntimeGpuMode::Hybrid),
        ID_GPU_DEDICATED => spawn_runtime_gpu_mode(app, RuntimeGpuMode::DedicatedOffload),
        ID_PRESET_FULL => spawn_preset(app, PresetId::Full300W),
        ID_PRESET_245W => spawn_preset(app, PresetId::C245W),
        ID_PRESET_170W => spawn_preset(app, PresetId::Soft170W),
        ID_PRESET_140W => spawn_preset(app, PresetId::C140W),
        ID_PRESET_BATTERY => spawn_preset(app, PresetId::BatterySaver),
        ID_QUIT => {
            let state = app.state::<AppState>();
            state.quitting.store(true, Ordering::SeqCst);
            app.exit(0);
        }
        _ => {}
    }
}

fn spawn_power_mode(app: &AppHandle, mode: PowerMode) {
    let ipc = Arc::clone(&app.state::<AppState>().ipc_client);
    tauri::async_runtime::spawn(async move {
        if let Err(err) = ipc
            .call("set_power_mode", serde_json::json!({ "mode": mode }))
            .await
        {
            eprintln!("legion-gui: tray set_power_mode({mode:?}) failed: {err}");
        }
    });
}

fn spawn_runtime_gpu_mode(app: &AppHandle, mode: RuntimeGpuMode) {
    let ipc = Arc::clone(&app.state::<AppState>().ipc_client);
    tauri::async_runtime::spawn(async move {
        if let Err(err) = ipc
            .call(
                IPC_METHOD_SET_RUNTIME_GPU_MODE,
                serde_json::json!({ "mode": mode }),
            )
            .await
        {
            eprintln!("legion-gui: tray set_runtime_gpu_mode({mode:?}) failed: {err}");
        }
    });
}

fn spawn_preset(app: &AppHandle, preset_id: PresetId) {
    let ipc = Arc::clone(&app.state::<AppState>().ipc_client);
    tauri::async_runtime::spawn(async move {
        if let Err(err) = ipc
            .call(
                "apply_preset",
                serde_json::json!({ "preset_id": preset_id }),
            )
            .await
        {
            eprintln!("legion-gui: tray apply_preset({preset_id:?}) failed: {err}");
        }
    });
}

fn spawn_quick_action(app: &AppHandle, id: String) {
    let ipc = Arc::clone(&app.state::<AppState>().ipc_client);
    tauri::async_runtime::spawn(async move {
        if let Err(err) = ipc
            .call(IPC_METHOD_RUN_QUICK_ACTION, serde_json::json!({ "id": id }))
            .await
        {
            eprintln!("legion-gui: tray run_quick_action({id}) failed: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{format_status_label, should_open_on_tray_event};
    use legion_core::{PowerMode, PowerSource};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
    use tauri::{PhysicalPosition, PhysicalSize, Rect};

    fn click_event(button: MouseButton, button_state: MouseButtonState) -> TrayIconEvent {
        TrayIconEvent::Click {
            id: "legion-tray".into(),
            position: PhysicalPosition::new(0.0, 0.0),
            rect: Rect {
                position: PhysicalPosition::new(0.0, 0.0).into(),
                size: PhysicalSize::new(24.0, 24.0).into(),
            },
            button,
            button_state,
        }
    }

    #[test]
    fn tray_left_click_up_opens_window() {
        assert!(should_open_on_tray_event(&click_event(
            MouseButton::Left,
            MouseButtonState::Up,
        )));
        assert!(!should_open_on_tray_event(&click_event(
            MouseButton::Left,
            MouseButtonState::Down,
        )));
        assert!(!should_open_on_tray_event(&click_event(
            MouseButton::Right,
            MouseButtonState::Up,
        )));
        assert!(!should_open_on_tray_event(&click_event(
            MouseButton::Middle,
            MouseButtonState::Up,
        )));
    }

    #[test]
    fn tray_status_label_is_english() {
        assert_eq!(
            format_status_label(PowerSource::AcFull, PowerMode::Performance),
            "Power: 300W AC | Mode: Performance"
        );
        assert_eq!(
            format_status_label(PowerSource::AcLowWattage, PowerMode::Balanced),
            "Power: 170W AC | Mode: Balanced"
        );
        assert_eq!(
            format_status_label(PowerSource::AcUnknown, PowerMode::Custom),
            "Power: AC | Mode: Custom"
        );
        assert_eq!(
            format_status_label(PowerSource::Battery, PowerMode::Quiet),
            "Power: Battery | Mode: Quiet"
        );
    }
}
