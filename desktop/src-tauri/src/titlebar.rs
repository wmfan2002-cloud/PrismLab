//! Native controls and state events for the integrated desktop titlebar.

use std::{
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

use serde::Serialize;
use tauri::{Emitter, WebviewWindow};

const MAIN_WINDOW: &str = "main";
const DEBOUNCE: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowStatePayload {
    pub maximized: bool,
    pub focused: bool,
}

fn require_main(label: &str) -> Result<(), String> {
    if label == MAIN_WINDOW {
        Ok(())
    } else {
        Err("window command is restricted to the main window".to_owned())
    }
}

fn native_error(action: &str, error: tauri::Error) -> String {
    format!("{action}: {error}")
}

pub fn toggle_maximize_window(window: &WebviewWindow) -> Result<bool, String> {
    require_main(window.label())?;
    let maximized = window
        .is_maximized()
        .map_err(|error| native_error("read window state", error))?;
    if maximized {
        window
            .unmaximize()
            .map_err(|error| native_error("restore window", error))?;
    } else {
        window
            .maximize()
            .map_err(|error| native_error("maximize window", error))?;
    }
    let next = window
        .is_maximized()
        .map_err(|error| native_error("read window state", error))?;
    sync_state(window);
    Ok(next)
}

#[tauri::command]
pub fn prismlab_window_minimize(window: WebviewWindow) -> Result<(), String> {
    crate::ipc::verify_local_main_window(&window)?;
    window
        .minimize()
        .map_err(|error| native_error("minimize window", error))
}

#[tauri::command]
pub fn prismlab_window_toggle_maximize(window: WebviewWindow) -> Result<bool, String> {
    crate::ipc::verify_local_main_window(&window)?;
    toggle_maximize_window(&window)
}

#[tauri::command]
pub fn prismlab_window_close(window: WebviewWindow) -> Result<(), String> {
    crate::ipc::verify_local_main_window(&window)?;
    window
        .close()
        .map_err(|error| native_error("close window", error))
}

#[tauri::command]
pub fn prismlab_window_start_dragging(window: WebviewWindow) -> Result<(), String> {
    crate::ipc::verify_local_main_window(&window)?;
    window
        .start_dragging()
        .map_err(|error| native_error("start window drag", error))
}

#[tauri::command]
pub fn prismlab_window_is_maximized(window: WebviewWindow) -> Result<bool, String> {
    crate::ipc::verify_local_main_window(&window)?;
    window
        .is_maximized()
        .map_err(|error| native_error("read window state", error))
}

/// Coalesces Windows Snap, drag, and maximize-related resize bursts.
#[derive(Debug)]
pub struct StateWatcher {
    sender: Sender<()>,
}

impl StateWatcher {
    pub fn start(window: WebviewWindow) -> Self {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            loop {
                if receiver.recv().is_err() {
                    break;
                }
                loop {
                    match receiver.recv_timeout(DEBOUNCE) {
                        Ok(()) => continue,
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                sync_state(&window);
            }
        });
        Self { sender }
    }

    pub fn notify(&self) {
        let _ = self.sender.send(());
    }
}

pub fn emit_state(window: &WebviewWindow, maximized: bool, focused: bool) {
    if window.label() != MAIN_WINDOW {
        return;
    }
    if !window
        .url()
        .is_ok_and(|url| crate::is_local_tauri_url(&url))
    {
        return;
    }
    let _ = window.emit(
        "desktop:window-state",
        WindowStatePayload { maximized, focused },
    );
}

pub fn sync_state(window: &WebviewWindow) {
    if window.label() != MAIN_WINDOW {
        return;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let focused = window.is_focused().unwrap_or(false);
    emit_state(window, maximized, focused);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_commands_are_scoped_to_main() {
        assert!(require_main("main").is_ok());
        assert!(require_main("other").is_err());
    }

    #[test]
    fn window_state_payload_uses_camel_case() {
        let value = serde_json::to_value(WindowStatePayload {
            maximized: true,
            focused: false,
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({ "maximized": true, "focused": false })
        );
    }

    #[test]
    fn capability_grants_local_main_window_controls_and_events_only() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        assert_eq!(capability["local"], serde_json::json!(true));
        assert!(capability.get("remote").is_none());
        assert_eq!(capability["windows"], serde_json::json!(["main"]));
        assert_eq!(
            capability["platforms"],
            serde_json::json!(["windows", "macOS", "linux"])
        );
        let permissions = capability["permissions"].as_array().unwrap();
        for permission in [
            "core:event:default",
            "core:window:allow-minimize",
            "core:window:allow-toggle-maximize",
            "core:window:allow-close",
            "core:window:allow-start-dragging",
            "core:window:allow-start-resize-dragging",
            "core:window:allow-is-maximized",
        ] {
            assert!(
                permissions
                    .iter()
                    .any(|entry| entry.as_str() == Some(permission)),
                "missing permission {permission}"
            );
        }
        assert!(!include_str!("../capabilities/main.json").contains("127.0.0.1"));
    }
}
