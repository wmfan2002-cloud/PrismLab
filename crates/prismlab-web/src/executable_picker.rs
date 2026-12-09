//! Native executable file selection for custom Agent paths.
//! Mirrors `directory_picker`: the modal OS dialog owns a detached standard
//! thread so HTTP admission and Tokio runtime shutdown never wait for a user
//! to dismiss it.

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
    InvalidFile,
}

pub(crate) trait ExecutablePickerBackend: Send + Sync {
    fn supported(&self) -> bool;
    fn pick(&self) -> Result<Option<PathBuf>, PickerFailure>;
}

struct SystemExecutablePicker;

impl ExecutablePickerBackend for SystemExecutablePicker {
    fn supported(&self) -> bool {
        cfg!(any(windows, target_os = "macos"))
    }

    fn pick(&self) -> Result<Option<PathBuf>, PickerFailure> {
        #[cfg(windows)]
        {
            Ok(rfd::FileDialog::new()
                .set_title("选择 Agent 可执行文件 — PrismLab")
                .add_filter("可执行文件", &["exe", "cmd", "bat", "ps1"])
                .add_filter("所有文件", &["*"])
                .pick_file())
        }
        #[cfg(target_os = "macos")]
        {
            pick_macos_executable()
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        Err(PickerFailure::Unavailable)
    }
}

#[cfg(target_os = "macos")]
fn pick_macos_executable() -> Result<Option<PathBuf>, PickerFailure> {
    use std::process::{Command, Stdio};

    const SCRIPT: &str = r#"on run argv
    POSIX path of (choose file with prompt (item 1 of argv))
end run"#;

    let output = Command::new("/usr/bin/osascript")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("LC_ALL", "C")
        .arg("-e")
        .arg(SCRIPT)
        .arg("--")
        .arg("选择 Agent 可执行文件 — PrismLab")
        .output()
        .map_err(|_| PickerFailure::Unavailable)?;

    parse_macos_file_output(output.status.success(), &output.stdout, &output.stderr)
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_file_output(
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
    let text = std::str::from_utf8(stdout).map_err(|_| PickerFailure::InvalidFile)?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.contains('\0') || !trimmed.starts_with('/') {
        return Err(PickerFailure::InvalidFile);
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
    path: Option<String>,
    message: Option<&'static str>,
}

impl Operation {
    fn pending(request_id: String) -> Self {
        Self {
            request_id,
            state: OperationState::Pending,
            path: None,
            message: None,
        }
    }

    fn fail(&mut self, error: PickerFailure) {
        self.state = OperationState::Failed;
        self.path = None;
        self.message = Some(match error {
            PickerFailure::Unavailable => "无法打开文件选择。请重试，或输入可执行文件路径。",
            PickerFailure::InvalidFile => "所选文件已不可用。请重新选择，或输入可执行文件路径。",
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
            operation.path = None;
            operation.message = Some("服务正在退出，本次文件选择已取消。");
        }
    }
}

pub(crate) struct ExecutablePicker {
    backend: Arc<dyn ExecutablePickerBackend>,
    operations: Mutex<Operations>,
    stopped: watch::Receiver<bool>,
    events: OnceLock<Arc<crate::events::EventBus>>,
}

impl ExecutablePicker {
    pub(crate) fn new(
        backend: Option<Arc<dyn ExecutablePickerBackend>>,
        stopped: watch::Receiver<bool>,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend: backend.unwrap_or_else(|| Arc::new(SystemExecutablePicker)),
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
            events.operation("executable_picker", &operation.request_id, state);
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
                    message: "服务正在退出，不能开始新的文件选择。",
                });
            }
            if !self.backend.supported() {
                return Err(ApiError {
                    status: StatusCode::CONFLICT,
                    code: "executable_picker_unsupported",
                    message: "此平台暂不支持系统文件选择，请输入可执行文件路径。",
                });
            }
            if state.active.is_some() {
                return Err(ApiError {
                    status: StatusCode::CONFLICT,
                    code: "executable_picker_busy",
                    message: "已有一个文件选择窗口，请先完成或取消该选择。",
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
            .name("prismlab-executable-picker".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| backend.pick()))
                        .unwrap_or(Err(PickerFailure::Unavailable))
                        .and_then(selected_file);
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
                Ok(Some(path)) => {
                    operation.state = OperationState::Selected;
                    operation.path = Some(path);
                }
                Ok(None) => operation.state = OperationState::Cancelled,
                Err(error) => operation.fail(error),
            }
            self.publish_operation(operation);
        }
    }
}

fn selected_file(path: Option<PathBuf>) -> Result<Option<String>, PickerFailure> {
    let Some(path) = path else {
        return Ok(None);
    };
    if !path.is_absolute() || !path.is_file() {
        return Err(PickerFailure::InvalidFile);
    }
    path.into_os_string()
        .into_string()
        .map(Some)
        .map_err(|_| PickerFailure::InvalidFile)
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

pub(crate) fn routes(picker: Arc<ExecutablePicker>) -> Router {
    Router::new()
        .route("/executable-picker", get(capability).post(start))
        .route("/executable-picker/{request_id}", get(read))
        .layer(DefaultBodyLimit::max(1024))
        .with_state(picker)
}

async fn capability(State(picker): State<Arc<ExecutablePicker>>) -> Json<Capability> {
    Json(Capability {
        supported: picker.backend.supported(),
    })
}

async fn start(
    State(picker): State<Arc<ExecutablePicker>>,
    body: Result<Json<StartRequest>, JsonRejection>,
) -> Result<Json<Operation>, ApiError> {
    picker
        .start(body.map_err(|_| ApiError::invalid())?.0.request_id)
        .map(Json)
}

async fn read(
    State(picker): State<Arc<ExecutablePicker>>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Operation>, ApiError> {
    picker
        .read(&path.map_err(|_| ApiError::invalid())?.0)
        .map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        time::Duration,
    };

    struct ControlledPicker {
        calls: AtomicUsize,
        receive: Mutex<mpsc::Receiver<Result<Option<PathBuf>, PickerFailure>>>,
    }

    impl ExecutablePickerBackend for ControlledPicker {
        fn supported(&self) -> bool {
            true
        }

        fn pick(&self) -> Result<Option<PathBuf>, PickerFailure> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.receive.lock().unwrap().recv().unwrap()
        }
    }

    fn controlled() -> (
        Arc<ControlledPicker>,
        mpsc::Sender<Result<Option<PathBuf>, PickerFailure>>,
    ) {
        let (send, receive) = mpsc::channel();
        (
            Arc::new(ControlledPicker {
                calls: AtomicUsize::new(0),
                receive: Mutex::new(receive),
            }),
            send,
        )
    }

    async fn completed(picker: &ExecutablePicker, id: &str) -> Operation {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let operation = picker.read(id).unwrap();
                if operation.state != OperationState::Pending {
                    return operation;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn executable_picker_selects_existing_file_and_rejects_directories() {
        let (backend, complete) = controlled();
        let (_stop, stopped) = watch::channel(false);
        let picker = ExecutablePicker::new(Some(backend.clone()), stopped);
        let events = crate::events::EventBus::new();
        picker.attach_events(events.clone());

        let cargo_toml = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let first = picker.start("pick-file".into()).unwrap();
        assert_eq!(first.state, OperationState::Pending);
        assert_eq!(picker.start("pick-file".into()).unwrap(), first);
        assert_eq!(
            picker.start("pick-busy".into()).unwrap_err().code,
            "executable_picker_busy"
        );
        complete.send(Ok(Some(cargo_toml.clone()))).unwrap();
        let selected = completed(&picker, "pick-file").await;
        assert_eq!(selected.state, OperationState::Selected);
        assert_eq!(
            selected.path,
            cargo_toml.into_os_string().into_string().ok()
        );
        assert_eq!(selected.message, None);
        assert_eq!(
            events.recorded("operation"),
            vec![
                serde_json::json!({"kind":"executable_picker","id":"pick-file","state":"pending"}),
                serde_json::json!({"kind":"executable_picker","id":"pick-file","state":"selected"}),
            ]
        );

        // Directories must be rejected as InvalidFile.
        picker.start("pick-dir".into()).unwrap();
        complete.send(Ok(Some(std::env::temp_dir()))).unwrap();
        let failed = completed(&picker, "pick-dir").await;
        assert_eq!(failed.state, OperationState::Failed);
        assert_eq!(failed.path, None);
        assert!(failed.message.unwrap().contains("文件"));

        // Cancellation leaves no path and allows a new pick.
        picker.start("pick-cancel".into()).unwrap();
        complete.send(Ok(None)).unwrap();
        let cancelled = completed(&picker, "pick-cancel").await;
        assert_eq!(cancelled.state, OperationState::Cancelled);
        assert_eq!(cancelled.path, None);
        assert_eq!(cancelled.message, None);
    }

    #[tokio::test]
    async fn executable_picker_shutdown_cancels_pending_operation() {
        let (backend, complete) = controlled();
        let (stop, stopped) = watch::channel(false);
        let picker = ExecutablePicker::new(Some(backend), stopped);
        picker.start("waiting".into()).unwrap();
        stop.send_replace(true);
        let cancelled = picker.read("waiting").unwrap();
        assert_eq!(cancelled.state, OperationState::Cancelled);
        assert_eq!(
            picker.start("new".into()).unwrap_err().code,
            "service_stopping"
        );
        let cargo_toml = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        complete.send(Ok(Some(cargo_toml))).unwrap();
        assert_eq!(picker.read("waiting").unwrap(), cancelled);
        picker.close();
    }

    #[test]
    fn parses_osascript_file_paths_cancellations_and_errors() {
        assert_eq!(
            parse_macos_file_output(true, b"/opt/homebrew/bin/claude\n", b"").unwrap(),
            Some(PathBuf::from("/opt/homebrew/bin/claude"))
        );
        assert_eq!(
            parse_macos_file_output(true, b"/\n", b"").unwrap(),
            Some(PathBuf::from("/"))
        );
        assert_eq!(
            parse_macos_file_output(false, b"", b"execution error: User canceled. (-128)\n")
                .unwrap(),
            None
        );
        assert!(matches!(
            parse_macos_file_output(false, b"", b"execution error: Not authorized (-1743)\n"),
            Err(PickerFailure::Unavailable)
        ));
        for invalid in [
            b"".as_slice(),
            b"\r\n".as_slice(),
            b"relative/bin\n".as_slice(),
            b"/usr/local/bin/\0bad\n".as_slice(),
            &[0xff, 0xfe],
        ] {
            assert!(matches!(
                parse_macos_file_output(true, invalid, b""),
                Err(PickerFailure::InvalidFile)
            ));
        }
    }
}
