//! Native folder selection, independent of Project registration and execution.
//! The modal OS dialog owns a detached standard thread: HTTP admission and
//! Tokio runtime shutdown never wait for a user to dismiss it.

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, State,
        rejection::{JsonRejection, PathRejection},
    },
    http::StatusCode,
    routing::get,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::error::ApiError;

const RETAINED_OPERATIONS: usize = 64;

#[derive(Debug, Clone, Copy)]
pub(crate) enum PickerFailure {
    Unavailable,
    InvalidDirectory,
}

pub(crate) trait PickerBackend: Send + Sync {
    fn supported(&self) -> bool;
    fn pick(&self) -> Result<Option<PathBuf>, PickerFailure>;
}

struct SystemPicker;

impl PickerBackend for SystemPicker {
    fn supported(&self) -> bool {
        cfg!(any(windows, target_os = "macos"))
    }

    fn pick(&self) -> Result<Option<PathBuf>, PickerFailure> {
        #[cfg(windows)]
        {
            // rfd exposes cancellation as None. It also folds native dialog
            // errors into None; our observable failures cover worker startup,
            // panic and an unusable returned directory.
            Ok(rfd::FileDialog::new()
                .set_title("选择目录 — PrismLab")
                .pick_folder())
        }
        #[cfg(target_os = "macos")]
        {
            pick_macos_folder()
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        Err(PickerFailure::Unavailable)
    }
}

#[cfg(target_os = "macos")]
fn pick_macos_folder() -> Result<Option<PathBuf>, PickerFailure> {
    use std::process::{Command, Stdio};

    const SCRIPT: &str = r#"on run argv
    POSIX path of (choose folder with prompt (item 1 of argv))
end run"#;

    let output = Command::new("/usr/bin/osascript")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("LC_ALL", "C")
        .arg("-e")
        .arg(SCRIPT)
        .arg("--")
        .arg("选择目录 — PrismLab")
        .output()
        .map_err(|_| PickerFailure::Unavailable)?;

    parse_macos_folder_output(output.status.success(), &output.stdout, &output.stderr)
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_folder_output(
    success: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<Option<PathBuf>, PickerFailure> {
    if !success {
        if String::from_utf8_lossy(stderr).contains("-128") {
            return Ok(None);
        }
        return Err(PickerFailure::Unavailable);
    }
    let text = std::str::from_utf8(stdout).map_err(|_| PickerFailure::InvalidDirectory)?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.contains('\0') || !trimmed.starts_with('/') {
        return Err(PickerFailure::InvalidDirectory);
    }
    let normalized = trimmed.trim_end_matches('/');
    let normalized = if normalized.is_empty() {
        "/"
    } else {
        normalized
    };
    Ok(Some(PathBuf::from(normalized)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationState {
    Pending,
    Selected,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Operation {
    request_id: String,
    state: OperationState,
    directory: Option<String>,
    message: Option<&'static str>,
}

impl Operation {
    fn pending(request_id: String) -> Self {
        Self {
            request_id,
            state: OperationState::Pending,
            directory: None,
            message: None,
        }
    }

    fn fail(&mut self, error: PickerFailure) {
        self.state = OperationState::Failed;
        self.directory = None;
        self.message = Some(match error {
            PickerFailure::Unavailable => "无法打开目录选择。请重试，或输入目录路径。",
            PickerFailure::InvalidDirectory => "所选目录已不可用。请重新选择，或输入目录路径。",
        });
    }
}

#[derive(Default)]
struct Operations {
    active: Option<String>,
    entries: VecDeque<Operation>,
    closed: bool,
}

impl Operations {
    fn close(&mut self) {
        self.closed = true;
        if let Some(id) = self.active.take()
            && let Some(operation) = self.entries.iter_mut().find(|entry| entry.request_id == id)
        {
            operation.state = OperationState::Cancelled;
            operation.directory = None;
            operation.message = Some("服务正在退出，本次目录选择已取消。");
        }
    }
}

pub(crate) struct DirectoryPicker {
    backend: Arc<dyn PickerBackend>,
    operations: Mutex<Operations>,
    stopped: watch::Receiver<bool>,
    events: OnceLock<Arc<crate::events::EventBus>>,
}

impl DirectoryPicker {
    pub(crate) fn new(
        backend: Option<Arc<dyn PickerBackend>>,
        stopped: watch::Receiver<bool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend: backend.unwrap_or_else(|| Arc::new(SystemPicker)),
            operations: Mutex::new(Operations::default()),
            stopped,
            events: OnceLock::new(),
        })
    }

    pub(crate) fn attach_events(&self, events: Arc<crate::events::EventBus>) {
        let _ = self.events.set(events);
    }

    fn publish_operation(&self, operation: &Operation) {
        if let Some(events) = self.events.get() {
            let state = match operation.state {
                OperationState::Pending => "pending",
                OperationState::Selected => "selected",
                OperationState::Cancelled => "cancelled",
                OperationState::Failed => "failed",
            };
            events.operation("directory_picker", &operation.request_id, state);
        }
    }

    fn state(&self) -> Result<std::sync::MutexGuard<'_, Operations>, ApiError> {
        let mut state = self.operations.lock().map_err(|_| ApiError::storage())?;
        if *self.stopped.borrow() {
            let active = state.active.clone();
            state.close();
            if let Some(operation) = state
                .entries
                .iter()
                .find(|operation| Some(&operation.request_id) == active.as_ref())
            {
                self.publish_operation(operation);
            }
        }
        Ok(state)
    }

    pub(crate) fn close(&self) {
        if let Ok(mut state) = self.operations.lock() {
            let active = state.active.clone();
            state.close();
            if let Some(operation) = state
                .entries
                .iter()
                .find(|operation| Some(&operation.request_id) == active.as_ref())
            {
                self.publish_operation(operation);
            }
        }
    }

    fn read(&self, id: &str) -> Result<Operation, ApiError> {
        validate_id(id)?;
        self.state()?
            .entries
            .iter()
            .find(|entry| entry.request_id == id)
            .cloned()
            .ok_or_else(ApiError::not_found)
    }

    fn start(self: &Arc<Self>, id: String) -> Result<Operation, ApiError> {
        validate_id(&id)?;
        let operation = {
            let mut state = self.state()?;
            if let Some(operation) = state.entries.iter().find(|entry| entry.request_id == id) {
                return Ok(operation.clone());
            }
            if state.closed {
                return Err(ApiError {
                    status: StatusCode::CONFLICT,
                    code: "service_stopping",
                    message: "服务正在退出，不能开始新的目录选择。",
                });
            }
            if !self.backend.supported() {
                return Err(ApiError {
                    status: StatusCode::CONFLICT,
                    code: "directory_picker_unsupported",
                    message: "此平台暂不支持系统目录选择，请输入目录路径。",
                });
            }
            if state.active.is_some() {
                return Err(ApiError {
                    status: StatusCode::CONFLICT,
                    code: "directory_picker_busy",
                    message: "已有一个目录选择窗口，请先完成或取消该选择。",
                });
            }
            let operation = Operation::pending(id.clone());
            state.active = Some(id.clone());
            state.entries.push_back(operation.clone());
            while state.entries.len() > RETAINED_OPERATIONS {
                state.entries.pop_front();
            }
            operation
        };
        self.publish_operation(&operation);
        let weak = Arc::downgrade(self);
        let backend = self.backend.clone();
        let worker_id = id.clone();
        let worker = std::thread::Builder::new()
            .name("prismlab-directory-picker".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| backend.pick()))
                        .unwrap_or(Err(PickerFailure::Unavailable))
                        .and_then(selected_directory);
                if let Some(picker) = weak.upgrade() {
                    picker.finish(&worker_id, result);
                }
            });
        if worker.is_err() {
            self.finish(&id, Err(PickerFailure::Unavailable));
            return self.read(&id);
        }
        // Dropping the JoinHandle is intentional: system dialogs must not keep
        // the HTTP handler, admission fence or async runtime alive.
        drop(worker);
        Ok(operation)
    }

    fn finish(&self, id: &str, result: Result<Option<String>, PickerFailure>) {
        let Ok(mut state) = self.state() else {
            return;
        };
        if state.closed || state.active.as_deref() != Some(id) {
            return;
        }
        state.active = None;
        if let Some(operation) = state
            .entries
            .iter_mut()
            .find(|entry| entry.request_id == id)
        {
            match result {
                Ok(Some(directory)) => {
                    operation.state = OperationState::Selected;
                    operation.directory = Some(directory);
                }
                Ok(None) => operation.state = OperationState::Cancelled,
                Err(error) => operation.fail(error),
            }
            self.publish_operation(operation);
        }
    }
}

fn selected_directory(path: Option<PathBuf>) -> Result<Option<String>, PickerFailure> {
    let Some(path) = path else {
        return Ok(None);
    };
    if !path.is_absolute() || !path.is_dir() {
        return Err(PickerFailure::InvalidDirectory);
    }
    path.into_os_string()
        .into_string()
        .map(Some)
        .map_err(|_| PickerFailure::InvalidDirectory)
}

fn validate_id(id: &str) -> Result<(), ApiError> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(ApiError::invalid());
    }
    Ok(())
}

#[derive(Serialize)]
struct Capability {
    supported: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartRequest {
    request_id: String,
}

pub(crate) fn routes(picker: Arc<DirectoryPicker>) -> Router {
    Router::new()
        .route("/api/v1/directory-picker", get(capability).post(start))
        .route("/api/v1/directory-picker/{request_id}", get(read))
        .layer(DefaultBodyLimit::max(1024))
        .with_state(picker)
}

async fn capability(State(picker): State<Arc<DirectoryPicker>>) -> Json<Capability> {
    Json(Capability {
        supported: picker.backend.supported(),
    })
}

async fn start(
    State(picker): State<Arc<DirectoryPicker>>,
    body: Result<Json<StartRequest>, JsonRejection>,
) -> Result<Json<Operation>, ApiError> {
    picker
        .start(body.map_err(|_| ApiError::invalid())?.0.request_id)
        .map(Json)
}

async fn read(
    State(picker): State<Arc<DirectoryPicker>>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Operation>, ApiError> {
    picker
        .read(&path.map_err(|_| ApiError::invalid())?.0)
        .map(Json)
}

#[cfg(test)]
#[path = "tests/directory_picker.rs"]
mod tests;

#[cfg(test)]
mod macos_picker_tests {
    use super::{PathBuf, PickerFailure, parse_macos_folder_output};

    #[test]
    fn parses_osascript_folder_paths_cancellations_and_errors() {
        assert_eq!(
            parse_macos_folder_output(true, b"/Users/alice/workspace/\n", b"").unwrap(),
            Some(PathBuf::from("/Users/alice/workspace"))
        );
        assert_eq!(
            parse_macos_folder_output(true, b"/\n", b"").unwrap(),
            Some(PathBuf::from("/"))
        );
        assert_eq!(
            parse_macos_folder_output(false, b"", b"execution error: User canceled. (-128)\n")
                .unwrap(),
            None
        );
        assert!(matches!(
            parse_macos_folder_output(false, b"", b"execution error: Not authorized (-1743)\n"),
            Err(PickerFailure::Unavailable)
        ));
        for invalid in [
            b"".as_slice(),
            b"\n".as_slice(),
            b"relative/path\n".as_slice(),
            b"/Users/alice/\0bad\n".as_slice(),
            &[0xff, 0xfe],
        ] {
            assert!(matches!(
                parse_macos_folder_output(true, invalid, b""),
                Err(PickerFailure::InvalidDirectory)
            ));
        }
    }
}
