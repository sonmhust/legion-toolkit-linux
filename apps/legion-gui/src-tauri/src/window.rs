use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::AppState;

pub const MAIN_WINDOW_LABEL: &str = "main";

pub fn open_or_focus_main(app: &AppHandle) -> bool {
    if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        if let Some(state) = app.try_state::<AppState>() {
            state.ipc_client.notify_window_state(true);
        }
        return true;
    }

    match WebviewWindowBuilder::new(app, MAIN_WINDOW_LABEL, WebviewUrl::App("index.html".into()))
        .title("LegionLinuxToolkit")
        .inner_size(1060.0, 680.0)
        .min_inner_size(940.0, 600.0)
        .max_inner_size(1180.0, 760.0)
        .maximizable(false)
        .build()
    {
        Ok(win) => {
            let _ = win.show();
            let _ = win.set_focus();
            if let Some(state) = app.try_state::<AppState>() {
                state.ipc_client.notify_window_state(true);
            }
            true
        }
        Err(err) => {
            eprintln!("legion-gui: failed to create main window: {err}");
            false
        }
    }
}

pub fn hide_main(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        let _ = win.hide();
    }
    if let Some(state) = app.try_state::<AppState>() {
        state.ipc_client.notify_window_state(false);
    }
}
