use super::*;
use std::{
    fs,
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

impl PickerBackend for ControlledPicker {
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

async fn completed(picker: &DirectoryPicker, id: &str) -> Operation {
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
async fn directory_picker_is_nonblocking_and_idempotent_for_pending_and_completed_requests() {
    let (backend, complete) = controlled();
    let (_stop, stopped) = watch::channel(false);
    let picker = DirectoryPicker::new(Some(backend.clone()), stopped);
    let events = crate::events::EventBus::new();
    picker.attach_events(events.clone());
    let first = picker.start("pick-one".into()).unwrap();
    assert_eq!(first.state, OperationState::Pending);
    assert_eq!(picker.start("pick-one".into()).unwrap(), first);
    let busy = picker.start("pick-two".into()).unwrap_err();
    assert_eq!(busy.status, StatusCode::CONFLICT);
    assert_eq!(busy.code, "directory_picker_busy");
    complete.send(Ok(Some(std::env::temp_dir()))).unwrap();
    let selected = completed(&picker, "pick-one").await;
    assert_eq!(selected.state, OperationState::Selected);
    assert_eq!(
        selected.directory,
        std::env::temp_dir().into_os_string().into_string().ok()
    );
    assert_eq!(selected.message, None);
    assert_eq!(picker.start("pick-one".into()).unwrap(), selected);
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        events.recorded("operation"),
        vec![
            serde_json::json!({"kind":"directory_picker","id":"pick-one","state":"pending"}),
            serde_json::json!({"kind":"directory_picker","id":"pick-one","state":"selected"}),
        ]
    );
}

#[tokio::test]
async fn directory_picker_cancellation_is_not_failure_and_new_request_can_start() {
    let (backend, complete) = controlled();
    let (_stop, stopped) = watch::channel(false);
    let picker = DirectoryPicker::new(Some(backend.clone()), stopped);
    picker.start("cancel-first".into()).unwrap();
    complete.send(Ok(None)).unwrap();
    let cancelled = completed(&picker, "cancel-first").await;
    assert_eq!(cancelled.state, OperationState::Cancelled);
    assert_eq!(cancelled.directory, None);
    assert_eq!(cancelled.message, None);
    picker.start("select-after-cancel".into()).unwrap();
    complete.send(Ok(Some(std::env::temp_dir()))).unwrap();
    assert_eq!(
        completed(&picker, "select-after-cancel").await.state,
        OperationState::Selected
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn directory_picker_reports_worker_failure_and_invalid_directory_without_os_details() {
    let (backend, complete) = controlled();
    let (_stop, stopped) = watch::channel(false);
    let picker = DirectoryPicker::new(Some(backend), stopped);
    for (id, result) in [
        ("unavailable", Err(PickerFailure::Unavailable)),
        ("relative", Ok(Some(PathBuf::from("relative-path")))),
        (
            "missing",
            Ok(Some(
                std::env::temp_dir().join("prismlab-missing-picker-directory"),
            )),
        ),
        (
            "file",
            Ok(Some(
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
            )),
        ),
    ] {
        picker.start(id.into()).unwrap();
        complete.send(result).unwrap();
        let failed = completed(&picker, id).await;
        assert_eq!(failed.state, OperationState::Failed, "{id}");
        assert_eq!(failed.directory, None);
        assert!(failed.message.unwrap().contains("目录"));
        assert!(
            !serde_json::to_string(&failed)
                .unwrap()
                .contains(env!("CARGO_MANIFEST_DIR"))
        );
    }
}

struct PanickingPicker;

impl PickerBackend for PanickingPicker {
    fn supported(&self) -> bool {
        true
    }

    fn pick(&self) -> Result<Option<PathBuf>, PickerFailure> {
        panic!("synthetic picker panic");
    }
}

#[tokio::test]
async fn directory_picker_worker_panic_has_a_recoverable_failed_result() {
    let (_stop, stopped) = watch::channel(false);
    let picker = DirectoryPicker::new(Some(Arc::new(PanickingPicker)), stopped);
    picker.start("panic".into()).unwrap();
    assert_eq!(
        completed(&picker, "panic").await.state,
        OperationState::Failed
    );
    assert_eq!(
        picker.start("panic".into()).unwrap().state,
        OperationState::Failed
    );
}

struct UnsupportedPicker;

impl PickerBackend for UnsupportedPicker {
    fn supported(&self) -> bool {
        false
    }

    fn pick(&self) -> Result<Option<PathBuf>, PickerFailure> {
        panic!("unsupported backend must not be invoked");
    }
}

#[test]
fn directory_picker_validates_ids_unsupported_platform_and_unknown_operations() {
    let (_stop, stopped) = watch::channel(false);
    let picker = DirectoryPicker::new(Some(Arc::new(UnsupportedPicker)), stopped);
    assert!(!picker.backend.supported());
    for id in [
        "",
        "has space",
        "../outside",
        "x.y",
        "选择",
        &"x".repeat(129),
    ] {
        assert_eq!(picker.start(id.into()).unwrap_err().code, "invalid_request");
        assert_eq!(picker.read(id).unwrap_err().code, "invalid_request");
    }
    assert_eq!(
        picker.start("valid".into()).unwrap_err().code,
        "directory_picker_unsupported"
    );
    assert_eq!(
        picker.read("missing").unwrap_err().status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn directory_picker_retains_only_a_bounded_completed_history() {
    let (backend, complete) = controlled();
    let (_stop, stopped) = watch::channel(false);
    let picker = DirectoryPicker::new(Some(backend), stopped);
    for index in 0..=RETAINED_OPERATIONS {
        let id = format!("request-{index}");
        picker.start(id.clone()).unwrap();
        complete.send(Ok(None)).unwrap();
        completed(&picker, &id).await;
    }
    assert_eq!(picker.state().unwrap().entries.len(), RETAINED_OPERATIONS);
    assert_eq!(
        picker.read("request-0").unwrap_err().status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        picker.read("request-64").unwrap().state,
        OperationState::Cancelled
    );
}

#[tokio::test]
async fn directory_picker_shutdown_cancels_pending_without_waiting_for_the_worker() {
    let (backend, complete) = controlled();
    let (stop, stopped) = watch::channel(false);
    let picker = DirectoryPicker::new(Some(backend), stopped);
    picker.start("waiting".into()).unwrap();
    stop.send_replace(true);
    let cancelled = picker.read("waiting").unwrap();
    assert_eq!(cancelled.state, OperationState::Cancelled);
    assert_eq!(
        picker.start("new".into()).unwrap_err().code,
        "service_stopping"
    );
    complete.send(Ok(Some(std::env::temp_dir()))).unwrap();
    assert_eq!(picker.read("waiting").unwrap(), cancelled);
    picker.close();
}

#[tokio::test]
async fn directory_picker_concurrent_requests_open_exactly_one_dialog() {
    let (backend, complete) = controlled();
    let (_stop, stopped) = watch::channel(false);
    let picker = DirectoryPicker::new(Some(backend.clone()), stopped);
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let workers: Vec<_> = ["concurrent-a", "concurrent-b"]
        .into_iter()
        .map(|id| {
            let picker = picker.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                picker.start(id.into())
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .find_map(|result| result.as_ref().err())
            .unwrap()
            .code,
        "directory_picker_busy"
    );
    let id = &results
        .iter()
        .find_map(|result| result.as_ref().ok())
        .unwrap()
        .request_id;
    complete.send(Ok(None)).unwrap();
    assert_eq!(
        completed(&picker, id).await.state,
        OperationState::Cancelled
    );
    assert_eq!(backend.calls.load(Ordering::SeqCst), 1);
}

#[cfg(windows)]
#[test]
#[ignore = "opens an actual system directory dialog; run only for an explicitly controlled native UI check"]
fn directory_picker_native_dialog_smoke() {
    let result = SystemPicker.pick().and_then(selected_directory);
    assert!(result.is_ok());
    println!(
        "native directory picker: {}",
        if result.unwrap().is_some() {
            "selected existing directory"
        } else {
            "cancelled"
        }
    );
}

#[test]
fn directory_picker_selection_preserves_unicode_paths_without_creating_files() {
    let root = std::env::temp_dir().join(format!("prismlab-选择目录-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    assert_eq!(
        selected_directory(Some(root.clone())).unwrap(),
        root.to_str().map(str::to_owned)
    );
    assert!(fs::read_dir(&root).unwrap().next().is_none());
    fs::remove_dir(&root).unwrap();
}
