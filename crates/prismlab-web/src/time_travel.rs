//! HTTP API for a Project's private, non-Git workspace timeline.

use std::{collections::BTreeSet, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use prismlab_collaboration::{
    ProjectRegistration, RestorePreview, RestoreReceipt, RestoreRequest, SnapshotMeta,
    TimeTravelEntry, TimeTravelError, TimeTravelStore,
    time_travel::{RestoreHold, SnapshotTrigger, snapshot_root},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{error::ApiError, projects::Projects};

const MAX_LABEL_CHARS: usize = 200;

pub(crate) fn routes(projects: Arc<Projects>) -> Router {
    Router::new()
        .route(
            "/api/v1/projects/{project_id}/time-travel",
            get(list_entries),
        )
        .route(
            "/api/v1/projects/{project_id}/time-travel/snapshot",
            post(capture_snapshot),
        )
        .route(
            "/api/v1/projects/{project_id}/time-travel/preview",
            post(preview_restore),
        )
        .route(
            "/api/v1/projects/{project_id}/time-travel/restore",
            post(apply_restore),
        )
        .with_state(projects)
}

#[derive(Serialize)]
struct TimelineResponse {
    current_revision: u64,
    entries: Vec<TimeTravelEntryPayload>,
}

/// The file-digest map can be large and is not part of the timeline view.
#[derive(Serialize)]
struct TimeTravelEntryPayload {
    id: String,
    revision: u64,
    conversation_id: String,
    turn_id: String,
    label: String,
    created_at_ms: u64,
    file_count: usize,
    total_bytes: u64,
    skipped_count: usize,
    skipped_paths: Vec<String>,
    is_pre_restore_backup: bool,
    trigger: SnapshotTrigger,
}

impl From<TimeTravelEntry> for TimeTravelEntryPayload {
    fn from(entry: TimeTravelEntry) -> Self {
        let trigger = entry.effective_trigger();
        Self {
            id: entry.id,
            revision: entry.revision,
            conversation_id: entry.conversation_id,
            turn_id: entry.turn_id,
            label: entry.label,
            created_at_ms: entry.created_at_ms,
            file_count: entry.file_count,
            total_bytes: entry.total_bytes,
            skipped_count: entry.skipped_count,
            skipped_paths: entry.skipped_paths,
            is_pre_restore_backup: entry.is_pre_restore_backup,
            trigger,
        }
    }
}

#[derive(Serialize)]
struct SnapshotResponse {
    current_revision: u64,
    entry: TimeTravelEntryPayload,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotRequest {
    conversation_id: Option<String>,
    turn_id: Option<String>,
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewRequest {
    #[serde(alias = "target_snapshot_id")]
    snapshot_id: String,
    #[serde(rename = "conversation_id")]
    _conversation_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreBody {
    #[serde(alias = "target_snapshot_id")]
    snapshot_id: String,
    expected_revision: u64,
    delete_extra_files: bool,
    allow_with_active_conversations: bool,
    #[serde(rename = "conversation_id")]
    _conversation_id: Option<String>,
    active_other_conversations: Option<Vec<String>>,
    #[serde(default)]
    expected_workspace_fingerprint: Option<String>,
}

async fn list_entries(
    State(projects): State<Arc<Projects>>,
    Path(project_id): Path<String>,
) -> Result<Json<TimelineResponse>, RouteError> {
    let response = with_store(projects, project_id, |store| {
        let entries: Vec<TimeTravelEntryPayload> = store
            .list_entries()?
            .into_iter()
            .map(TimeTravelEntryPayload::from)
            .collect();
        Ok(TimelineResponse {
            // Every revision belongs to an immutable entry; derive it from
            // this same manifest read so the list and revision stay aligned.
            current_revision: entries.last().map_or(0, |entry| entry.revision),
            entries,
        })
    })
    .await?;
    Ok(Json(response))
}

async fn capture_snapshot(
    State(projects): State<Arc<Projects>>,
    Path(project_id): Path<String>,
    Json(body): Json<SnapshotRequest>,
) -> Result<(StatusCode, Json<SnapshotResponse>), RouteError> {
    if body.label.trim().is_empty() || body.label.chars().count() > MAX_LABEL_CHARS {
        return Err(RouteError::InvalidLabel);
    }

    let meta = SnapshotMeta {
        conversation_id: body.conversation_id.unwrap_or_else(|| "local".into()),
        turn_id: body.turn_id.unwrap_or_default(),
        label: body.label,
    };
    let response = with_store(projects, project_id, move |store| {
        let entry = store.capture_snapshot(meta)?;
        Ok(SnapshotResponse {
            current_revision: entry.revision,
            entry: entry.into(),
        })
    })
    .await?;
    Ok((StatusCode::CREATED, Json(response)))
}

async fn preview_restore(
    State(projects): State<Arc<Projects>>,
    Path(project_id): Path<String>,
    Json(body): Json<PreviewRequest>,
) -> Result<Json<RestorePreview>, RouteError> {
    let active = active_conversations(&projects, &project_id)
        .await
        .map_err(RouteError::Project)?;
    let preview = with_store(projects, project_id, move |store| {
        store.preview_restore(&body.snapshot_id, &active)
    })
    .await?;
    Ok(Json(preview))
}

async fn apply_restore(
    State(projects): State<Arc<Projects>>,
    Path(project_id): Path<String>,
    Json(body): Json<RestoreBody>,
) -> Result<Json<RestoreReceipt>, RouteError> {
    // Take the Project's restore gate before reading which conversations are
    // active: from here no new turn starts until the restore ends, so the
    // check below sees every turn that could still touch the files.
    let root = snapshot_root(
        &registered_project(&projects, &project_id)
            .map_err(RouteError::Project)?
            .private_state,
    );
    let hold = tokio::task::spawn_blocking(move || RestoreHold::acquire(&root))
        .await
        .map_err(|_| RouteError::Storage)?
        .map_err(RouteError::TimeTravel)?;
    let live_active = active_conversations(&projects, &project_id)
        .await
        .map_err(RouteError::Project)?;
    let active_other_conversations: Vec<String> = body
        .active_other_conversations
        .unwrap_or_default()
        .into_iter()
        .chain(live_active)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let request = RestoreRequest {
        target_snapshot_id: body.snapshot_id,
        expected_revision: body.expected_revision,
        active_other_conversations,
        allow_with_active_conversations: body.allow_with_active_conversations,
        delete_extra_files: body.delete_extra_files,
        expected_workspace_fingerprint: body.expected_workspace_fingerprint,
    };
    let receipt = with_store(projects, project_id, move |store| {
        let receipt = store.apply_restore(request);
        drop(hold);
        receipt
    })
    .await?;
    Ok(Json(receipt))
}

async fn active_conversations(
    projects: &Projects,
    project_id: &str,
) -> Result<Vec<String>, ApiError> {
    let mut active = BTreeSet::new();
    for context in projects.project_contexts(project_id)? {
        let conversation_id = context
            .inspect(|owner| {
                Ok(owner
                    .active()
                    .then(|| owner.conversation_registration.conversation_id.clone()))
            })
            .await?;
        if let Some(conversation_id) = conversation_id {
            active.insert(conversation_id);
        }
    }
    Ok(active.into_iter().collect())
}

async fn with_store<T>(
    projects: Arc<Projects>,
    project_id: String,
    operation: impl FnOnce(TimeTravelStore) -> Result<T, TimeTravelError> + Send + 'static,
) -> Result<T, RouteError>
where
    T: Send + 'static,
{
    let registration = registered_project(&projects, &project_id).map_err(RouteError::Project)?;
    tokio::task::spawn_blocking(move || {
        let store = open_store(&registration)?;
        operation(store)
    })
    .await
    .map_err(|_| RouteError::Storage)?
    .map_err(RouteError::TimeTravel)
}

fn registered_project(
    projects: &Projects,
    project_id: &str,
) -> Result<ProjectRegistration, ApiError> {
    projects
        .registry
        .lock()
        .map_err(|_| ApiError::storage())?
        .project(project_id)
        .map_err(ApiError::from)
}

fn open_store(registration: &ProjectRegistration) -> Result<TimeTravelStore, TimeTravelError> {
    TimeTravelStore::open(
        &registration.workspace,
        snapshot_root(&registration.private_state),
    )
}

enum RouteError {
    Project(ApiError),
    TimeTravel(TimeTravelError),
    InvalidLabel,
    Storage,
}

impl IntoResponse for RouteError {
    fn into_response(self) -> Response {
        match self {
            Self::Project(error) => error.into_response(),
            Self::TimeTravel(error) => time_travel_error(error),
            Self::InvalidLabel => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error":{"code":"invalid_label","message":"快照名称需为 1 到 200 个字符。"}})),
            )
                .into_response(),
            Self::Storage => ApiError::storage().into_response(),
        }
    }
}

fn time_travel_error(error: TimeTravelError) -> Response {
    let (status, code) = match &error {
        TimeTravelError::SnapshotNotFound(_) => (StatusCode::NOT_FOUND, "snapshot_not_found"),
        TimeTravelError::RevisionConflict { .. } => (StatusCode::CONFLICT, "revision_conflict"),
        TimeTravelError::ActiveConversationsBlocked => (
            StatusCode::CONFLICT,
            "active_conversations_require_confirmation",
        ),
        TimeTravelError::WorkspaceChangedSincePreview => {
            (StatusCode::CONFLICT, "workspace_changed_since_preview")
        }
        TimeTravelError::WorkspaceChanged(_) => (StatusCode::CONFLICT, "workspace_changed"),
        TimeTravelError::InvalidRelativePath(_) | TimeTravelError::UnsafePath(_) => {
            (StatusCode::UNPROCESSABLE_ENTITY, "unsafe_path")
        }
        TimeTravelError::SnapshotLimitExceeded => {
            (StatusCode::UNPROCESSABLE_ENTITY, "snapshot_limit_exceeded")
        }
        TimeTravelError::InvalidWorkspaceRoot
        | TimeTravelError::InvalidSnapshotRoot
        | TimeTravelError::SnapshotRootOverlapsWorkspace => {
            (StatusCode::CONFLICT, "invalid_snapshot_location")
        }
        TimeTravelError::RevisionOverflow => (StatusCode::CONFLICT, "revision_limit_reached"),
        TimeTravelError::RestoreBusy => (StatusCode::CONFLICT, "restore_busy"),
        TimeTravelError::BlobIntegrity(_) | TimeTravelError::CorruptManifest => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "snapshot_storage_corrupt",
        ),
        TimeTravelError::Storage(_) => (StatusCode::INTERNAL_SERVER_ERROR, "storage_error"),
    };
    (
        status,
        Json(json!({"error":{"code":code,"message":error.to_string()}})),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::Duration,
    };

    use axum::http::StatusCode;
    use http_body_util::{BodyExt, Full};
    use hyper::{Request, body::Bytes, client::conn::http1};
    use hyper_util::rt::TokioIo;
    use prismlab_collaboration::{
        AgentInstance, AgentRuntime, Availability, ChannelContext, ChannelFactory,
        CollaborationError, ControlMode, NativeChannel,
    };
    use prismlab_domain::{NativeSessionId, ProjectId};
    use prismlab_host::{ChannelEvent, ChannelPermissionDecision, ChannelShutdown};
    use prismlab_runtime::process::WriteOutcome;
    use serde_json::{Value, json};
    use tokio::{net::TcpStream, sync::oneshot, task::JoinHandle};

    use crate::{Config, LocalServer};

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(1);
    const PROJECT_ID: &str = "time-travel-test";

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "prismlab-time-travel-{}-{}",
                std::process::id(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
            ));
            for directory in ["workspace", "private", "web"] {
                fs::create_dir_all(root.join(directory)).unwrap();
            }
            fs::write(root.join("workspace/note.md"), "before").unwrap();
            fs::write(
                root.join("web/index.html"),
                "<!doctype html><title>test</title>",
            )
            .unwrap();
            Self { root }
        }

        fn config(&self) -> Config {
            Config {
                workspace: self.root.join("workspace"),
                private_state: self.root.join("private"),
                project: ProjectId::new(PROJECT_ID).unwrap(),
                web_dir: self.root.join("web"),
                port: 0,
                ready_file: None,
                parent_stdin: false,
                agent_config_root: None,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    struct RunningServer {
        address: std::net::SocketAddr,
        token: String,
        stop: oneshot::Sender<()>,
        task: JoinHandle<Result<(), crate::StartupError>>,
    }

    async fn start(fixture: &Fixture) -> RunningServer {
        start_server(LocalServer::bind(fixture.config()).await.unwrap()).await
    }

    async fn start_server(server: LocalServer) -> RunningServer {
        let launch_url = server.launch_url();
        let token = launch_url
            .split_once("#token=")
            .expect("launch URL has its local bearer token")
            .1
            .to_owned();
        let address = server.address();
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(server.run_until(async move {
            let _ = stopped.await;
        }));
        RunningServer {
            address,
            token,
            stop,
            task,
        }
    }

    struct ActiveWriterFactory;

    impl ChannelFactory for ActiveWriterFactory {
        fn availability(&self, _: &AgentInstance) -> Availability {
            Availability {
                availability: "available",
                detail: Some("test channel".into()),
            }
        }

        fn start(
            &mut self,
            context: &ChannelContext,
        ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
            let native_session = NativeSessionId::new(format!("native-{}", context.session_id))
                .map_err(|_| CollaborationError::InvalidInput)?;
            Ok(Box::new(ActiveWriterChannel {
                events: VecDeque::from([
                    ChannelEvent::InputReady,
                    ChannelEvent::Ready {
                        native_session,
                        resumed: false,
                    },
                ]),
                write_id: 0,
            }))
        }
    }

    struct ActiveWriterChannel {
        events: VecDeque<ChannelEvent>,
        write_id: u64,
    }

    impl NativeChannel for ActiveWriterChannel {
        fn ready(&self) -> bool {
            true
        }

        fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, CollaborationError> {
            self.write_id += 1;
            self.events.extend([
                ChannelEvent::WriteCompleted {
                    write_id: self.write_id,
                    turn_key: Some(id.into()),
                    outcome: WriteOutcome::Written { bytes: text.len() },
                },
                ChannelEvent::InputAccepted {
                    turn_key: id.into(),
                    native_turn: Some(format!("native-{id}")),
                },
                ChannelEvent::TurnStarted {
                    turn_key: id.into(),
                    native_turn: Some(format!("native-{id}")),
                },
            ]);
            Ok(self.write_id)
        }

        fn interrupt(&mut self, _: &str) -> Result<u64, CollaborationError> {
            Ok(self.write_id + 1)
        }

        fn permission(
            &mut self,
            _: &str,
            _: ChannelPermissionDecision,
        ) -> Result<u64, CollaborationError> {
            Ok(self.write_id + 1)
        }

        fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, CollaborationError> {
            let count = limit.min(self.events.len());
            Ok(self.events.drain(..count).collect())
        }

        fn shutdown(&mut self) -> Result<ChannelShutdown, CollaborationError> {
            Ok(ChannelShutdown {
                events: Vec::new(),
                leader_exit: None,
                termination_error: None,
                wait_error: None,
                complete: true,
                timed_out: false,
                batch_limit_reached: false,
            })
        }
    }

    async fn stop(server: RunningServer) {
        let _ = server.stop.send(());
        tokio::time::timeout(Duration::from_secs(5), server.task)
            .await
            .expect("local server shut down")
            .unwrap()
            .unwrap();
    }

    async fn request(
        address: std::net::SocketAddr,
        token: Option<&str>,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let stream = TcpStream::connect(address).await.unwrap();
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream)).await.unwrap();
        tokio::spawn(async move {
            let _ = connection.await;
        });

        let body = body.map_or_else(String::new, |value| value.to_string());
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header("host", address.to_string())
            .header("connection", "close");
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        if !body.is_empty() {
            builder = builder.header("content-type", "application/json");
        }
        let response = sender
            .send_request(builder.body(Full::new(Bytes::from(body))).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, value)
    }

    fn time_travel_path(suffix: &str) -> String {
        format!("/api/v1/projects/{PROJECT_ID}/time-travel{suffix}")
    }

    #[tokio::test]
    async fn all_time_travel_routes_require_the_local_bearer_token() {
        let fixture = Fixture::new();
        let server = start(&fixture).await;
        for (method, suffix, body) in [
            ("GET", "", None),
            ("POST", "/snapshot", Some(json!({"label":"checkpoint"}))),
            (
                "POST",
                "/preview",
                Some(json!({"snapshot_id":"snapshot-missing"})),
            ),
            (
                "POST",
                "/restore",
                Some(json!({
                    "snapshot_id":"snapshot-missing",
                    "expected_revision":0,
                    "delete_extra_files":false,
                    "allow_with_active_conversations":false
                })),
            ),
        ] {
            let (status, _) = request(
                server.address,
                None,
                method,
                &time_travel_path(suffix),
                body,
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {suffix}");
        }
        stop(server).await;
    }

    #[tokio::test]
    async fn timeline_snapshot_preview_and_guarded_restore_match_the_wire_contract() {
        let fixture = Fixture::new();
        let server = start(&fixture).await;
        let token = Some(server.token.as_str());

        let (status, timeline) =
            request(server.address, token, "GET", &time_travel_path(""), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(timeline["current_revision"], 0);
        assert_eq!(timeline["entries"], json!([]));

        let (status, captured) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/snapshot"),
            Some(json!({
                "conversation_id":null,
                "turn_id":null,
                "label":"Before edits"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(captured["current_revision"], 1);
        let entry = &captured["entry"];
        let snapshot_id = entry["id"].as_str().unwrap().to_owned();
        assert_eq!(entry["conversation_id"], "local");
        assert_eq!(entry["turn_id"], "");
        assert_eq!(entry["label"], "Before edits");
        assert_eq!(entry["trigger"], "manual");
        assert!(entry.get("files").is_none());
        let expected_entry_fields = [
            "conversation_id",
            "created_at_ms",
            "file_count",
            "id",
            "is_pre_restore_backup",
            "label",
            "revision",
            "skipped_count",
            "skipped_paths",
            "total_bytes",
            "trigger",
            "turn_id",
        ];
        let mut actual_entry_fields: Vec<_> = entry
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        actual_entry_fields.sort_unstable();
        assert_eq!(actual_entry_fields, expected_entry_fields);

        fs::write(fixture.root.join("workspace/note.md"), "after").unwrap();
        fs::write(fixture.root.join("workspace/extra.md"), "extra").unwrap();

        let (status, preview) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/preview"),
            Some(json!({
                "snapshot_id":snapshot_id,
                "conversation_id":null
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(preview["target_snapshot_id"], snapshot_id);
        assert_eq!(preview["target_revision"], 1);
        assert_eq!(preview["current_revision"], 1);
        assert_eq!(preview["to_restore"], json!(["note.md"]));
        assert_eq!(preview["to_delete"], json!(["extra.md"]));
        let expected_preview_fields = [
            "active_conversations",
            "concurrent_activity_warning",
            "current_revision",
            "skipped_paths",
            "target_revision",
            "target_snapshot_id",
            "to_create",
            "to_delete",
            "to_restore",
            "unchanged_count",
            "workspace_fingerprint",
        ];
        let mut actual_preview_fields: Vec<_> = preview
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        actual_preview_fields.sort_unstable();
        assert_eq!(actual_preview_fields, expected_preview_fields);

        let stale = json!({
            "snapshot_id":snapshot_id,
            "expected_revision":0,
            "delete_extra_files":true,
            "allow_with_active_conversations":false,
            "conversation_id":null,
            "active_other_conversations":null
        });
        let (status, _) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/restore"),
            Some(stale),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            fs::read_to_string(fixture.root.join("workspace/note.md")).unwrap(),
            "after"
        );
        assert!(fixture.root.join("workspace/extra.md").exists());

        let (status, preserved) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/restore"),
            Some(json!({
                "snapshot_id":snapshot_id,
                "expected_revision":1,
                "delete_extra_files":false,
                "allow_with_active_conversations":false,
                "conversation_id":null,
                "expected_workspace_fingerprint":preview["workspace_fingerprint"]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(preserved["deleted_files"], json!([]));
        assert!(fixture.root.join("workspace/extra.md").exists());
        assert_eq!(
            fs::read_to_string(fixture.root.join("workspace/note.md")).unwrap(),
            "before"
        );
        let first_backup_id = preserved["backup_snapshot_id"].as_str().unwrap();

        let (status, restored) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/restore"),
            Some(json!({
                "snapshot_id":snapshot_id,
                "expected_revision":2,
                "delete_extra_files":true,
                "allow_with_active_conversations":false,
                "conversation_id":null
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(restored["deleted_files"], json!(["extra.md"]));
        assert_eq!(restored["restored_files"], json!([]));
        assert_eq!(restored["created_files"], json!([]));
        assert_eq!(restored["new_revision"], 3);
        let expected_receipt_fields = [
            "backup_snapshot_id",
            "created_files",
            "deleted_files",
            "new_revision",
            "restored_files",
        ];
        let mut actual_receipt_fields: Vec<_> = restored
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        actual_receipt_fields.sort_unstable();
        assert_eq!(actual_receipt_fields, expected_receipt_fields);
        assert!(!fixture.root.join("workspace/extra.md").exists());
        let receipt_backup_id = restored["backup_snapshot_id"].as_str().unwrap();

        let (status, timeline) =
            request(server.address, token, "GET", &time_travel_path(""), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(timeline["current_revision"], 3);
        let entries = timeline["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3);
        assert!(entries.iter().any(|entry| {
            entry["id"] == first_backup_id
                && entry["is_pre_restore_backup"] == true
                && entry["trigger"] == "pre_restore_backup"
        }));
        assert!(entries.iter().any(|entry| {
            entry["id"] == receipt_backup_id
                && entry["is_pre_restore_backup"] == true
                && entry["trigger"] == "pre_restore_backup"
        }));
        assert!(fixture.root.join("private/time-travel").is_dir());
        assert!(!fixture.root.join("workspace/time-travel").exists());

        stop(server).await;
    }

    #[tokio::test]
    async fn restore_requires_acknowledgement_for_the_current_active_conversation() {
        let fixture = Fixture::new();
        let local =
            LocalServer::bind_with_channels(fixture.config(), Box::new(ActiveWriterFactory))
                .await
                .unwrap();
        let state = local.default_project();
        state
            .inspect(|owner| {
                owner
                    .put_instance(
                        "add-test-coordinator",
                        owner.state().unwrap().version,
                        AgentInstance {
                            reasoning_effort: None,
                            service_tier: None,
                            fast_mode: None,
                            ultracode: None,
                            reasoning_native_reset: false,
                            instance_id: "coordinator".into(),
                            version: 0,
                            label: "Coordinator".into(),
                            runtime: AgentRuntime::Codex,
                            model: None,
                            role_description: None,
                            profile: None,
                        },
                    )
                    .unwrap();
                owner
                    .select_coordinator(
                        "select-test-coordinator",
                        owner.state().unwrap().version,
                        "coordinator",
                        Vec::new(),
                        ControlMode::Automatic,
                    )
                    .unwrap();
                owner
                    .authorize(
                        "authorize-test-coordinator",
                        owner.state().unwrap().version,
                        true,
                        true,
                        10,
                    )
                    .unwrap();
                owner
                    .send(
                        "start-test-turn",
                        owner.state().unwrap().version,
                        "Keep this synthetic coordinator turn active for the restore check.",
                    )
                    .unwrap();
                for _ in 0..3 {
                    owner.tick().unwrap();
                }
                assert!(
                    owner.active(),
                    "synthetic coordinator turn is still running"
                );
                Ok(())
            })
            .await
            .unwrap();
        let conversation_id = state
            .inspect(|owner| Ok(owner.conversation_registration.conversation_id.clone()))
            .await
            .unwrap();
        let server = start_server(local).await;
        let token = Some(server.token.as_str());

        // Starting the synthetic coordinator turn on this non-Git workspace
        // captures an automatic pre-turn snapshot at revision 1.
        let (status, initial_timeline) =
            request(server.address, token, "GET", &time_travel_path(""), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(initial_timeline["current_revision"], 1);
        let initial_entries = initial_timeline["entries"].as_array().unwrap();
        assert_eq!(initial_entries.len(), 1);
        assert_eq!(initial_entries[0]["revision"], 1);
        assert_eq!(initial_entries[0]["trigger"], "auto_pre_turn");
        assert_eq!(initial_entries[0]["conversation_id"], conversation_id);

        let (status, captured) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/snapshot"),
            Some(json!({"label":"Before restore"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(captured["current_revision"], 2);
        let snapshot_id = captured["entry"]["id"].as_str().unwrap();
        let (status, preview) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/preview"),
            Some(json!({"snapshot_id":snapshot_id,"conversation_id":conversation_id})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let preview_revision = preview["current_revision"].as_u64().unwrap();
        assert_eq!(preview_revision, 2);
        assert_eq!(preview["active_conversations"], json!([conversation_id]));
        assert!(preview["concurrent_activity_warning"].is_string());

        let restore = json!({
            "snapshot_id":snapshot_id,
            "expected_revision":preview["current_revision"],
            "delete_extra_files":false,
            "allow_with_active_conversations":false,
            "conversation_id":conversation_id,
            "expected_workspace_fingerprint":preview["workspace_fingerprint"]
        });
        let (status, blocked) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/restore"),
            Some(restore.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            blocked["error"]["code"],
            "active_conversations_require_confirmation"
        );

        let mut acknowledged = restore;
        acknowledged["allow_with_active_conversations"] = json!(true);
        let (status, receipt) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/restore"),
            Some(acknowledged),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(receipt["new_revision"], preview_revision + 1);

        stop(server).await;
    }

    #[tokio::test]
    async fn restore_rejects_workspace_changed_after_http_preview_without_advancing_timeline() {
        let fixture = Fixture::new();
        let server = start(&fixture).await;
        let token = Some(server.token.as_str());
        let (status, captured) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/snapshot"),
            Some(json!({"label":"Before edits"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let snapshot_id = captured["entry"]["id"].as_str().unwrap();
        let (status, preview) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/preview"),
            Some(json!({"snapshot_id":snapshot_id})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let preview_revision = preview["current_revision"].as_u64().unwrap();
        fs::write(
            fixture.root.join("workspace/note.md"),
            "changed after preview",
        )
        .unwrap();
        fs::write(fixture.root.join("workspace/new.md"), "added after preview").unwrap();

        let (status, error) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/restore"),
            Some(json!({
                "snapshot_id":snapshot_id,
                "expected_revision":preview_revision,
                "delete_extra_files":true,
                "allow_with_active_conversations":false,
                "expected_workspace_fingerprint":preview["workspace_fingerprint"]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["error"]["code"], "workspace_changed_since_preview");
        assert_eq!(
            error["error"]["message"],
            "预览后工作区文件已发生变化，请重新预览差异后再确认恢复。"
        );
        assert_eq!(
            fs::read_to_string(fixture.root.join("workspace/note.md")).unwrap(),
            "changed after preview"
        );
        assert_eq!(
            fs::read_to_string(fixture.root.join("workspace/new.md")).unwrap(),
            "added after preview"
        );
        let (status, timeline) =
            request(server.address, token, "GET", &time_travel_path(""), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(timeline["current_revision"], preview_revision);
        assert_eq!(timeline["entries"].as_array().unwrap().len(), 1);

        stop(server).await;
    }

    #[tokio::test]
    async fn timeline_exposes_auto_pre_turn_trigger_and_supports_preview_and_restore() {
        let fixture = Fixture::new();
        let workspace = fixture.root.join("workspace");
        let snap_dir =
            prismlab_collaboration::time_travel::snapshot_root(&fixture.root.join("private"));
        let auto = prismlab_collaboration::time_travel::capture_auto_pre_turn_snapshot(
            &workspace,
            &snap_dir,
            "default",
            "turn-http-1",
        )
        .expect("capture auto pre-turn snapshot")
        .expect("non-git workspace captures auto snapshot");
        fs::write(workspace.join("note.md"), "edited during turn").unwrap();

        let server = start(&fixture).await;
        let token = Some(server.token.as_str());

        let (status, timeline) =
            request(server.address, token, "GET", &time_travel_path(""), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(timeline["current_revision"], 1);
        let entries = timeline["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["id"], auto.id);
        assert_eq!(entries[0]["trigger"], "auto_pre_turn");
        assert_eq!(entries[0]["is_pre_restore_backup"], false);
        assert_eq!(entries[0]["turn_id"], "turn-http-1");
        assert_eq!(entries[0]["label"], "轮次前自动快照");

        let (status, preview) = request(
            server.address,
            token,
            "POST",
            &time_travel_path("/preview"),
            Some(json!({"snapshot_id": auto.id})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(preview["to_restore"], json!(["note.md"]));

        stop(server).await;
    }
}
