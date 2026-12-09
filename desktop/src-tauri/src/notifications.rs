//! Direct OS notifications delivered via local Tauri IPC and activated via
//! `desktop:notification-activated` events.

use std::{
    collections::VecDeque,
    sync::{Arc, atomic::AtomicU64},
};
#[cfg(target_os = "macos")]
use std::{
    sync::{OnceLock, atomic::AtomicU32},
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(any(windows, target_os = "macos"))]
use std::sync::atomic::Ordering;

use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
use tauri::Manager;

#[cfg(target_os = "macos")]
static NEXT_MAC_NOTIFICATION_ID: AtomicU32 = AtomicU32::new(1);

#[cfg(target_os = "macos")]
fn mac_session_nonce() -> &'static str {
    static NONCE: OnceLock<String> = OnceLock::new();
    NONCE.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        format!("{}-{nanos}", std::process::id())
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: String,
    pub body: String,
    pub project_id: String,
    pub conversation_id: String,
    pub category: String,
    pub task_id: Option<String>,
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationActivatedPayload {
    pub project_id: String,
    pub conversation_id: String,
    pub category: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

pub const AVAILABLE: bool = cfg!(any(windows, target_os = "macos"));

impl Notice {
    fn valid_id(&self) -> bool {
        (self.id.len() == 36 && self.id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
            || crate::config::valid_id(&self.id, 128)
    }

    pub fn valid(&self) -> bool {
        self.valid_id()
            && !self.body.is_empty()
            && self.body.len() <= 2048
            && crate::config::valid_id(&self.project_id, 128)
            && crate::config::valid_id(&self.conversation_id, 128)
            && self
                .task_id
                .as_deref()
                .is_none_or(|id| crate::config::valid_id(id, 128))
            && matches!(
                self.category.as_str(),
                "attention" | "failures" | "completion"
            )
    }
}

#[derive(Debug, Default)]
pub struct DeliveryMemory {
    decisions: VecDeque<(String, bool)>,
    #[cfg(windows)]
    active: VecDeque<windows::UI::Notifications::ToastNotification>,
}

pub fn deliver(
    window: &tauri::WebviewWindow,
    notice: &Notice,
    generation: Arc<AtomicU64>,
    captured: u64,
    memory: &mut DeliveryMemory,
) -> bool {
    if !notice.valid() {
        return false;
    }
    if let Some((_, accepted)) = memory.decisions.iter().find(|(id, _)| id == &notice.id) {
        return *accepted;
    }
    let accepted = show(window, notice, generation, captured, memory).is_ok();
    memory.decisions.push_back((notice.id.clone(), accepted));
    if memory.decisions.len() > 128 {
        memory.decisions.pop_front();
    }
    accepted
}

#[cfg(windows)]
fn show(
    window: &tauri::WebviewWindow,
    notice: &Notice,
    generation: Arc<AtomicU64>,
    captured: u64,
    memory: &mut DeliveryMemory,
) -> Result<(), ()> {
    use tauri::Emitter;
    use windows::{
        Data::Xml::Dom::XmlDocument,
        Foundation::TypedEventHandler,
        UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
        core::HSTRING,
    };
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("org.prismlab.desktop"))
            .map_err(|_| ())?;
    if notifier.Setting().map_err(|_| ())? != NotificationSetting::Enabled {
        return Err(());
    }
    let xml = XmlDocument::new().map_err(|_| ())?;
    let body = notice
        .body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;");
    xml.LoadXml(&HSTRING::from(format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>PrismLab</text><text>{body}</text></binding></visual><audio silent=\"true\"/></toast>"
    )))
    .map_err(|_| ())?;
    let toast = ToastNotification::CreateToastNotification(&xml).map_err(|_| ())?;
    // Windows limits notification tags to 16 characters. The event nonce is already unique.
    toast
        .SetTag(&HSTRING::from(
            notice
                .id
                .replace('-', "")
                .chars()
                .take(16)
                .collect::<String>(),
        ))
        .map_err(|_| ())?;
    let payload = NotificationActivatedPayload {
        project_id: notice.project_id.clone(),
        conversation_id: notice.conversation_id.clone(),
        category: notice.category.clone(),
        task_id: notice.task_id.clone(),
    };
    let click_window = window.clone();
    toast
        .Activated(&TypedEventHandler::new(move |_, _| {
            if generation.load(Ordering::SeqCst) == captured
                && click_window.label() == "main"
                && click_window
                    .url()
                    .is_ok_and(|url| crate::is_local_tauri_url(&url))
            {
                crate::tray::show_main_window(&click_window);
                let _ = click_window.emit("desktop:notification-activated", payload.clone());
            }
            Ok(())
        }))
        .map_err(|_| ())?;
    notifier.Show(&toast).map_err(|_| ())?;
    memory.active.push_back(toast);
    if memory.active.len() > 16 {
        memory.active.pop_front();
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn show(
    window: &tauri::WebviewWindow,
    notice: &Notice,
    generation: Arc<AtomicU64>,
    captured: u64,
    _memory: &mut DeliveryMemory,
) -> Result<(), ()> {
    use tauri_plugin_notification::NotificationExt;

    if generation.load(Ordering::SeqCst) != captured
        || window.label() != "main"
        || !window
            .url()
            .is_ok_and(|url| crate::is_local_tauri_url(&url))
    {
        return Err(());
    }

    let payload = serde_json::json!({
        "kind": "workbench",
        "sessionNonce": mac_session_nonce(),
        "generation": captured,
        "projectId": notice.project_id,
        "conversationId": notice.conversation_id,
        "category": notice.category,
        "taskId": notice.task_id,
    });
    let id = (NEXT_MAC_NOTIFICATION_ID.fetch_add(1, Ordering::Relaxed) & i32::MAX as u32) as i32;
    window
        .app_handle()
        .notification()
        .builder()
        .id(id)
        .title("PrismLab")
        .body(notice.body.clone())
        .extra("prismlab", payload)
        .show()
        .map_err(|_| ())
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn show(
    _window: &tauri::WebviewWindow,
    _notice: &Notice,
    _generation: Arc<AtomicU64>,
    _captured: u64,
    _memory: &mut DeliveryMemory,
) -> Result<(), ()> {
    Err(())
}

#[cfg(target_os = "macos")]
pub(crate) fn install_mac_action_handler(
    app: &tauri::AppHandle,
    generation: Arc<AtomicU64>,
) -> Result<(), String> {
    use tauri::Emitter;
    use tauri_plugin_notification::NotificationExt;

    let handle = app.clone();
    app.notification()
        .on_action(move |action| {
            if action.action_id() != "tap" {
                return;
            }
            let Some(extra) = action
                .notification()
                .and_then(|notification| notification.extra().get("prismlab"))
            else {
                return;
            };
            let kind = extra.get("kind").and_then(serde_json::Value::as_str);
            let Some(window) = handle.get_webview_window("main") else {
                return;
            };
            if window.label() != "main"
                || !window
                    .url()
                    .is_ok_and(|url| crate::is_local_tauri_url(&url))
            {
                return;
            }

            if kind == Some("tray_hint") {
                crate::tray::show_main_window(&window);
                return;
            }
            if kind != Some("workbench")
                || extra
                    .get("sessionNonce")
                    .and_then(serde_json::Value::as_str)
                    != Some(mac_session_nonce())
                || extra.get("generation").and_then(serde_json::Value::as_u64)
                    != Some(generation.load(Ordering::SeqCst))
            {
                return;
            }
            let Ok(payload) = serde_json::from_value::<NotificationActivatedPayload>(
                serde_json::json!({
                    "projectId": extra.get("projectId").and_then(serde_json::Value::as_str),
                    "conversationId": extra.get("conversationId").and_then(serde_json::Value::as_str),
                    "category": extra.get("category").and_then(serde_json::Value::as_str),
                    "taskId": extra.get("taskId").and_then(serde_json::Value::as_str),
                }),
            ) else {
                return;
            };
            if !crate::config::valid_id(&payload.project_id, 128)
                || !crate::config::valid_id(&payload.conversation_id, 128)
                || !matches!(payload.category.as_str(), "attention" | "failures" | "completion")
                || payload
                    .task_id
                    .as_deref()
                    .is_some_and(|id| !crate::config::valid_id(id, 128))
            {
                return;
            }
            crate::tray::show_main_window(&window);
            let _ = window.emit("desktop:notification-activated", payload);
        })
        .map_err(|_| "无法注册 macOS 通知点击处理器。".to_owned())
}
