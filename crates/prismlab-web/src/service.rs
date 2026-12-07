//! One service-wide admission fence and two-phase, observable shutdown.
//! Project mutexes still own their state machines; this layer only orders entry,
//! durable pauses, process closure and the final listener handoff.
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{Path as RoutePath, Request, State, rejection::JsonRejection},
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use prismlab_collaboration::{LabControl, ProjectController, fresh_id};
use prismlab_domain::TaskStatus;
use prismlab_runtime::process::{DescendantBindingStatus, descendant_binding_status};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, RwLock, watch};

use crate::{error::ApiError, projects::Projects, server::WORK_SLOTS};

#[derive(Clone)]
pub(crate) struct Context {
    pub service: Arc<Service>,
    pub projects: Arc<Projects>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Running,
    Stopping,
    ReadyToExit,
    NeedsAttention,
    Exiting,
}

#[derive(Clone, Serialize)]
struct ProjectImpact {
    project_id: String,
    conversation_id: String,
    conversation_name: String,
    name: String,
    workspace: PathBuf,
    control: LabControl,
    active_turns: usize,
    pending_inputs: u64,
    retired_inputs: u64,
    pending_tasks: usize,
    pending_questions: usize,
    pending_approvals: usize,
    readiness_active: usize,
    readiness_closing: usize,
    recovery_required: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct ProjectClosure {
    project_id: String,
    #[serde(default = "default_conversation")]
    conversation_id: String,
    #[serde(default)]
    conversation_name: String,
    paused: bool,
    closure: String,
    error_code: Option<String>,
    #[serde(default)]
    result_reconciliation_required: bool,
    #[serde(default = "default_readiness_closed")]
    readiness_closed: bool,
}

fn default_conversation() -> String {
    prismlab_collaboration::DEFAULT_CONVERSATION.into()
}

fn default_readiness_closed() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct ShutdownRecord {
    service_id: String,
    command_id: String,
    requested_at_ms: u64,
    completed_at_ms: Option<u64>,
    attempts: u32,
    acknowledge_unconfirmed: bool,
    projects: Vec<ProjectClosure>,
    #[serde(default = "default_readiness_closed")]
    native_helpers_closed: bool,
}

/// Whether processes started by this service end with it (see the runtime's
/// `bind_descendants_to_this_process`). Fixed for the life of the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct DescendantBinding {
    status: &'static str,
    code: Option<&'static str>,
}

impl DescendantBinding {
    pub(crate) fn report(status: DescendantBindingStatus) -> Self {
        let (status, code) = match status {
            DescendantBindingStatus::Bound => ("bound", None),
            DescendantBindingStatus::Unavailable(error) => ("unavailable", Some(error.code())),
            DescendantBindingStatus::NotRequested => ("not_requested", None),
        };
        Self { status, code }
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct Snapshot {
    #[serde(skip)]
    events: Option<Arc<crate::events::EventBus>>,
    service_id: String,
    project_id: String,
    workspace: PathBuf,
    version: String,
    phase: Phase,
    descendant_binding: DescendantBinding,
    projects: Vec<ProjectImpact>,
    shutdown: Option<ShutdownRecord>,
    last_shutdown: Option<ShutdownRecord>,
    native_capture_active: usize,
    native_closure_pending: usize,
    service_checks_active: usize,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShutdownRequest {
    command_id: String,
    service_id: String,
    expected_version: String,
    project_ids: Vec<String>,
}

struct StateRecord {
    snapshot: Snapshot,
    scope: Value,
    request: Option<ShutdownRequest>,
}

pub(crate) struct Service {
    pub gate: Arc<RwLock<()>>,
    state: Mutex<StateRecord>,
    private: PathBuf,
    exit: watch::Sender<bool>,
    /// Becomes true once and stays true when normal work stops (Stopping or
    /// the listener closing). Feed push streams end on it.
    streams_closed: watch::Sender<bool>,
    has_web_dir: AtomicBool,
    events: OnceLock<Arc<crate::events::EventBus>>,
}

impl Service {
    pub fn new(owner: &ProjectController, service_id: String) -> Result<Arc<Self>, ApiError> {
        let private = owner.registration.private_state.clone();
        let last_path = private.join("web-last-shutdown.json");
        check_owned_file(&last_path)?;
        let last_shutdown = match fs::read(&last_path) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).map_err(|_| ApiError::storage())?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(ApiError::storage()),
        };
        let (exit, _) = watch::channel(false);
        let service = Arc::new(Self {
            gate: Arc::new(RwLock::new(())),
            state: Mutex::new(StateRecord {
                snapshot: Snapshot {
                    events: None,
                    service_id,
                    project_id: owner.registration.project_id.clone(),
                    workspace: owner.registration.workspace.clone(),
                    version: "0".into(),
                    phase: Phase::Running,
                    descendant_binding: DescendantBinding::report(descendant_binding_status()),
                    projects: vec![],
                    shutdown: None,
                    last_shutdown,
                    native_capture_active: 0,
                    native_closure_pending: 0,
                    service_checks_active: 0,
                },
                scope: Value::Null,
                request: None,
            }),
            private,
            exit,
            streams_closed: watch::Sender::new(false),
            has_web_dir: AtomicBool::new(true),
            events: OnceLock::new(),
        });
        service.event("started", None)?;
        Ok(service)
    }

    /// Feed push streams end when this becomes true.
    pub fn streams(&self) -> watch::Receiver<bool> {
        self.streams_closed.subscribe()
    }

    pub(crate) fn attach_events(&self, events: Arc<crate::events::EventBus>) {
        if self.events.set(events.clone()).is_ok()
            && let Ok(mut state) = self.state.lock()
        {
            state.snapshot.events = Some(events.clone());
            events.publish(
                "service",
                String::new(),
                json!({
                    "version": state.snapshot.version.parse::<u64>().unwrap_or(0),
                    "phase": state.snapshot.phase,
                }),
            );
        }
    }

    /// Ends every feed push stream and refuses new ones; it never reopens.
    pub fn close_streams(&self) {
        self.streams_closed.send_replace(true);
        if let Some(events) = self.events.get() {
            events.close();
        }
    }

    pub fn phase(&self) -> Result<Phase, ApiError> {
        Ok(self
            .state
            .lock()
            .map_err(|_| ApiError::storage())?
            .snapshot
            .phase)
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.exit.subscribe()
    }

    pub fn unconfirmed(&self) -> Result<bool, ApiError> {
        Ok(self.snapshot()?.shutdown.is_none_or(|record| {
            !record.native_helpers_closed
                || record.projects.iter().any(|p| {
                    !p.paused
                        || p.closure != "confirmed"
                        || !p.readiness_closed
                        || p.error_code.is_some()
                })
        }))
    }

    pub fn record_candidate(&self, executable: &Path, web_dir: &Path) -> Result<(), ApiError> {
        self.has_web_dir
            .store(!web_dir.as_os_str().is_empty(), Ordering::Release);
        let service_id = self.snapshot()?.service_id;
        let path = self.private.join("web-lifecycle.jsonl");
        check_owned_file(&path)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|_| ApiError::storage())?;
        serde_json::to_writer(&mut file,&json!({"service_id":service_id,"event":"candidate","executable":executable,"web_dir":web_dir,"at_ms":now()?})).map_err(|_|ApiError::storage())?;
        file.write_all(b"\n")
            .and_then(|()| file.sync_all())
            .map_err(|_| ApiError::storage())
    }

    fn snapshot(&self) -> Result<Snapshot, ApiError> {
        let mut snapshot = self
            .state
            .lock()
            .map_err(|_| ApiError::storage())?
            .snapshot
            .clone();
        let inventory = prismlab_host::startup_closure_inventory();
        snapshot.native_capture_active = inventory.active_captures;
        snapshot.native_closure_pending = inventory.pending_closures;
        Ok(snapshot)
    }

    fn event(&self, kind: &str, command: Option<&str>) -> Result<(), ApiError> {
        let service_id = self
            .state
            .lock()
            .map_err(|_| ApiError::storage())?
            .snapshot
            .service_id
            .clone();
        let path = self.private.join("web-lifecycle.jsonl");
        check_owned_file(&path)?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|_| ApiError::storage())?;
        serde_json::to_writer(
            &mut file,
            &json!({"service_id":service_id,"event":kind,"command_id":command,"at_ms":now()?}),
        )
        .map_err(|_| ApiError::storage())?;
        file.write_all(b"\n")
            .and_then(|()| file.sync_all())
            .map_err(|_| ApiError::storage())
    }

    fn persist(&self, record: &ShutdownRecord) -> Result<(), ApiError> {
        atomic_json(&self.private.join("web-last-shutdown.json"), record)
    }

    fn refresh(&self, impacts: Vec<ProjectImpact>, scope: Value) -> Result<Snapshot, ApiError> {
        let inventory = prismlab_host::startup_closure_inventory();
        let service_checks_active = scope["service_checks_active"].as_u64().unwrap_or(0) as usize;
        let scope = json!({"work":scope, "native_capture_active":inventory.active_captures, "native_closure_pending":inventory.pending_closures});
        let mut state = self.state.lock().map_err(|_| ApiError::storage())?;
        if state.scope != scope {
            bump(&mut state.snapshot)?;
            state.scope = scope;
        }
        state.snapshot.projects = impacts;
        state.snapshot.native_capture_active = inventory.active_captures;
        state.snapshot.native_closure_pending = inventory.pending_closures;
        state.snapshot.service_checks_active = service_checks_active;
        Ok(state.snapshot.clone())
    }

    pub async fn force_shutdown(context: Context) -> Result<(), ApiError> {
        // External stop signals share the fence and persistent Project pause.
        let _exclusive = context.service.gate.clone().write_owned().await;
        let mut problem = None;
        if context.service.phase()? == Phase::Running {
            let (_slots, impacts, scope) = inspect_all(&context.projects, WORK_SLOTS).await?;
            let snapshot = context.service.refresh(impacts, scope)?;
            let record = ShutdownRecord {
                service_id: snapshot.service_id,
                command_id: fresh_id("external-stop-")?,
                requested_at_ms: now()?,
                completed_at_ms: None,
                attempts: 1,
                acknowledge_unconfirmed: false,
                native_helpers_closed: snapshot.native_capture_active == 0
                    && snapshot.native_closure_pending == 0
                    && snapshot.service_checks_active == 0,
                projects: snapshot
                    .projects
                    .iter()
                    .map(|p| ProjectClosure {
                        project_id: p.project_id.clone(),
                        conversation_id: p.conversation_id.clone(),
                        conversation_name: p.conversation_name.clone(),
                        paused: false,
                        closure: "pending".into(),
                        error_code: None,
                        result_reconciliation_required: false,
                        readiness_closed: p.readiness_active == 0 && p.readiness_closing == 0,
                    })
                    .collect(),
            };
            if let Err(error) = context.service.persist(&record) {
                problem = Some(error);
            }
            let mut state = context
                .service
                .state
                .lock()
                .map_err(|_| ApiError::storage())?;
            state.snapshot.shutdown = Some(record);
            state.snapshot.phase = Phase::Stopping;
            bump(&mut state.snapshot)?;
            context.service.close_streams();
        }
        // Do this while admission is still exclusive. A queued bridge reader
        // must never observe Stopping before every owner has its execution fence.
        if let Err(error) = freeze_projects(&context.projects).await {
            problem.get_or_insert(error);
        }
        drop(_exclusive);
        if context.service.phase()? == Phase::Stopping
            && let Err(error) = close_projects(context.clone(), problem.is_some()).await
        {
            problem.get_or_insert(error);
        }
        // Always terminate managed Chromium browser sessions on exit (idempotent).
        context.projects.browser.shutdown_all().await;
        if context.service.phase()? == Phase::NeedsAttention {
            problem.get_or_insert(ApiError::storage());
        }
        if let Err(error) = context.service.event("listener_closing", None) {
            problem.get_or_insert(error);
        }
        problem.map_or(Ok(()), Err)
    }

    pub fn listener_closed(&self) -> Result<(), ApiError> {
        self.event("listener_closed", None)
    }
}

pub(crate) fn routes(context: Context) -> Router {
    Router::new()
        .route("/api/v1/service", get(preview))
        .route("/api/v1/service/build", get(build_identity))
        .route("/api/v1/service/shutdown", post(begin))
        .route("/api/v1/service/shutdown/{command}/finish", post(finish))
        .route("/api/v1/service/shutdown/{command}/retry", post(retry))
        .layer(axum::extract::DefaultBodyLimit::max(128 * 1024))
        .with_state(context)
}

/// The largest body any gated route accepts. Each router keeps its own limit.
const MAX_GATED_BODY: usize = 128 * 1024;

/// Hold admission until the handler has finished. Detached blocking commits are
/// additionally drained via every Project's operation slots at the fence.
/// The body is received before entering: a client decides how long it takes to
/// send one, and a stalled upload inside the fence would block shutdown and
/// service preview, which take it exclusively, for as long as it stays open.
pub(crate) async fn admission(
    State(context): State<Context>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if matches!(*request.method(), Method::GET | Method::HEAD)
        || path == "/api/v1/service/shutdown"
        || path.starts_with("/api/v1/service/shutdown/")
        // Local backup handlers receive their bounded bodies before acquiring
        // the same fence exclusively; holding this read guard would deadlock.
        || path == "/api/v1/local-backups"
        || path.starts_with("/api/v1/local-backups/")
    {
        return next.run(request).await;
    }
    let bridge = path == "/api/bridge/v1";
    // A route that declares a larger limit of its own gets it here too.
    let limit = if path.starts_with("/api/v1/projects/") && path.ends_with("/attachments") {
        crate::attachments::MAX_ATTACHMENT
    } else if *request.method() == Method::POST
        && path.starts_with("/api/v1/projects/")
        && path.ends_with("/skills/curated")
    {
        crate::context_audit::MAX_SKILL_REQUEST_BYTES
    } else if *request.method() == Method::POST && path == "/api/v1/html-sandbox" {
        crate::html_sandbox::MAX_JSON_BODY_BYTES
    } else if path.starts_with("/api/v1/projects/")
        && (path.ends_with("/diagrams/content") || path.ends_with("/diagrams/ops"))
    {
        crate::diagrams::MAX_DIAGRAM_BYTES
    } else if (*request.method() == Method::PUT
        && path
            .strip_prefix("/api/v1/agent-config/resources/")
            .is_some_and(|id| !id.is_empty() && !id.contains('/') && id != "routing"))
        || (*request.method() == Method::POST
            && path == "/api/v1/agent-config/resources/skills/review")
    {
        4 * 1024 * 1024
    } else {
        MAX_GATED_BODY
    };
    let (parts, body) = request.into_parts();
    let Ok(body) = axum::body::to_bytes(body, limit).await else {
        return ApiError::invalid().into_response();
    };
    let request = Request::from_parts(parts, body.into());
    let wake = context.projects.scheduler_wake.clone();
    struct WakeOnReturn(Arc<crate::projects::SchedulerWake>);
    impl Drop for WakeOnReturn {
        fn drop(&mut self) {
            self.0.notify();
        }
    }
    let _wake = WakeOnReturn(wake);
    let _permit = context.service.gate.clone().read_owned().await;
    match context.service.phase() {
        Ok(Phase::Running) => next.run(request).await,
        Ok(Phase::Stopping) if bridge => next.run(request).await,
        Ok(_) => conflict(
            "service_stopping",
            "服务已停止接收新操作；项目保持暂停，请先完成退出核对。",
        )
        .into_response(),
        Err(error) => error.into_response(),
    }
}

/// Immutable package identity, distinct from the mutable shutdown/admission revision.
/// The ordinary API authentication layer also protects this read-only endpoint.
async fn build_identity(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({
        "service_id": context.service.snapshot()?.service_id,
        "schema_version": 1,
        "backend_version": env!("CARGO_PKG_VERSION"),
        "capabilities": {
            "desktop_cors": true,
            "unified_events": true,
            "has_web_dir": context.service.has_web_dir.load(Ordering::Acquire),
        },
    })))
}

async fn preview(State(context): State<Context>) -> Result<Json<Snapshot>, ApiError> {
    if context.service.phase()? != Phase::Running {
        return Ok(Json(context.service.snapshot()?));
    }
    let _read = context.service.gate.clone().read_owned().await;
    if context.service.phase()? != Phase::Running {
        return Ok(Json(context.service.snapshot()?));
    }
    let (_slots, impacts, scope) = inspect_all(&context.projects, 1).await?;
    Ok(Json(context.service.refresh(impacts, scope)?))
}

async fn begin(
    State(context): State<Context>,
    body: Result<Json<ShutdownRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Snapshot>), ApiError> {
    let mut request = body.map_err(|_| ApiError::invalid())?.0;
    request.project_ids.sort();
    request.project_ids.dedup();
    let mut record_problem;
    crate::dto::identity(&request.command_id)?;
    crate::dto::decimal(&request.expected_version)?;
    let _exclusive = context.service.gate.clone().write_owned().await;
    let saved = context.service.snapshot()?;
    if request.service_id != saved.service_id {
        return Err(conflict(
            "service_mismatch",
            "服务已重新启动，请重新载入退出预览。",
        ));
    }
    let previous = context
        .service
        .state
        .lock()
        .map_err(|_| ApiError::storage())?
        .request
        .clone();
    if let Some(previous) = previous {
        if request.command_id != previous.command_id {
            return Err(conflict("service_stopping", "已有全服务退出操作正在处理。"));
        }
        if request != previous {
            return Err(conflict(
                "idempotency_conflict",
                "此退出命令标识已用于不同请求。",
            ));
        }
        if saved.phase != Phase::NeedsAttention {
            return Ok((StatusCode::ACCEPTED, Json(saved)));
        }
        let mut record = saved.shutdown.ok_or_else(ApiError::storage)?;
        record.attempts = record
            .attempts
            .checked_add(1)
            .ok_or_else(ApiError::storage)?;
        record.completed_at_ms = None;
        record_problem = context.service.persist(&record).err();
        let mut state = context
            .service
            .state
            .lock()
            .map_err(|_| ApiError::storage())?;
        state.snapshot.shutdown = Some(record);
        state.snapshot.phase = Phase::Stopping;
        bump(&mut state.snapshot)?;
    } else {
        if saved.phase != Phase::Running {
            return Err(conflict("service_stopping", "服务正在退出。"));
        }
        let (_slots, impacts, scope) = inspect_all(&context.projects, WORK_SLOTS).await?;
        let current = context.service.refresh(impacts, scope)?;
        let mut actual = current
            .projects
            .iter()
            .map(|p| p.project_id.clone())
            .collect::<Vec<_>>();
        actual.sort();
        actual.dedup();
        if request.expected_version != current.version || request.project_ids != actual {
            return Err(conflict(
                "service_scope_changed",
                "受影响项目或重要执行范围已变化，请重新预览并确认。",
            ));
        }
        let record = ShutdownRecord {
            service_id: current.service_id,
            command_id: request.command_id.clone(),
            requested_at_ms: now()?,
            completed_at_ms: None,
            attempts: 1,
            acknowledge_unconfirmed: false,
            native_helpers_closed: current.native_capture_active == 0
                && current.native_closure_pending == 0
                && current.service_checks_active == 0,
            projects: current
                .projects
                .iter()
                .map(|p| ProjectClosure {
                    project_id: p.project_id.clone(),
                    conversation_id: p.conversation_id.clone(),
                    conversation_name: p.conversation_name.clone(),
                    paused: false,
                    closure: "pending".into(),
                    error_code: None,
                    result_reconciliation_required: false,
                    readiness_closed: p.readiness_active == 0 && p.readiness_closing == 0,
                })
                .collect(),
        };
        record_problem = context.service.persist(&record).err();
        let mut state = context
            .service
            .state
            .lock()
            .map_err(|_| ApiError::storage())?;
        state.request = Some(request.clone());
        state.snapshot.shutdown = Some(record);
        state.snapshot.phase = Phase::Stopping;
        bump(&mut state.snapshot)?;
        context.service.close_streams();
    }
    // First fence every owner under the same exclusive admission guard. Native
    // submissions may still be retained, but no queued bridge call can dispatch.
    let _pause_problem = freeze_projects(&context.projects).await.err();
    if let Err(error) = context
        .service
        .event("shutdown_accepted", Some(&request.command_id))
    {
        record_problem.get_or_insert(error);
    }
    let snapshot = context.service.snapshot()?;
    let work = context.clone();
    tokio::spawn(async move {
        if close_projects(work.clone(), record_problem.is_some())
            .await
            .is_err()
        {
            if let Ok(mut state) = work.service.state.lock() {
                state.snapshot.phase = Phase::NeedsAttention;
                let _ = bump(&mut state.snapshot);
            }
            let _ = work.service.event("shutdown_record_failed", None);
        }
    });
    record_problem.map_or(Ok((StatusCode::ACCEPTED, Json(snapshot))), Err)
}

/// Caller holds service.gate exclusively. This is an execution fence as well as
/// a durable pause: a database failure still sets the owner's in-memory fence.
async fn freeze_projects(projects: &Projects) -> Result<(), ApiError> {
    projects.begin_shutdown();
    projects.drain_restore_tasks().await;
    projects.checks.stop_all();
    let states = projects.opened()?;
    tokio::task::spawn_blocking(move || {
        let mut problem = None;
        for project in states {
            match project.owned.lock() {
                Ok(mut owner) => {
                    if let Err(error) = owner.pause_for_shutdown() {
                        problem.get_or_insert(ApiError::from(error));
                    }
                }
                Err(_) => {
                    problem.get_or_insert(ApiError::storage());
                }
            }
        }
        problem.map_or(Ok(()), Err)
    })
    .await
    .map_err(|_| ApiError::storage())?
}

async fn close_projects(context: Context, mut record_failed: bool) -> Result<(), ApiError> {
    let _exclusive = context.service.gate.clone().write_owned().await;
    if context.service.phase()? != Phase::Stopping {
        return Ok(());
    }
    let states = context.projects.opened()?;
    let mut slots = vec![];
    for project in &states {
        slots.push(
            project
                .work_slots
                .clone()
                .acquire_many_owned(WORK_SLOTS as u32)
                .await
                .map_err(|_| ApiError::storage())?,
        );
    }
    // The exclusive admission fence now excludes writes and bridge calls. Read
    // handlers may keep inspecting while individual owners finish their close.
    drop(slots);
    context.projects.browser.shutdown_all().await;
    let service = context.service.clone();
    let checks = context.projects.checks.clone();
    tokio::task::spawn_blocking(move || {
        let mut record = service.snapshot()?.shutdown.ok_or_else(ApiError::storage)?;
        // Persist every pause before terminating any native process.
        for project in &states {
            let Ok(mut owner) = project.owned.lock() else {
                record_failed = true;
                continue;
            };
            let outcome = record
                .projects
                .iter_mut()
                .find(|p| {
                    p.project_id == owner.registration.project_id
                        && p.conversation_id == owner.conversation_registration.conversation_id
                })
                .ok_or_else(ApiError::storage)?;
            outcome.paused = owner.pause_for_shutdown().is_ok();
            if !outcome.paused {
                outcome.error_code = Some("pause_not_persisted".into());
            }
        }
        record_failed |= service.persist(&record).is_err();
        for project in states {
            let Ok(mut owner) = project.owned.lock() else {
                record_failed = true;
                continue;
            };
            let outcome = record
                .projects
                .iter_mut()
                .find(|p| {
                    p.project_id == owner.registration.project_id
                        && p.conversation_id == owner.conversation_registration.conversation_id
                })
                .ok_or_else(ApiError::storage)?;
            if outcome.closure != "confirmed" {
                match owner.shutdown() {
                    Ok(()) if matches!(owner.shutdown_reconciliation_pending(), Ok(false)) => {
                        outcome.closure = "confirmed".into();
                        if outcome.paused {
                            outcome.error_code = None;
                        }
                    }
                    Ok(()) => {
                        outcome.closure = "unconfirmed".into();
                        outcome.error_code = Some("session_reconciliation_required".into());
                    }
                    Err(_) => {
                        outcome.closure = "unconfirmed".into();
                        outcome.error_code = Some("native_shutdown_unconfirmed".into());
                    }
                }
            }
            outcome.paused = owner
                .state()
                .is_ok_and(|state| state.control == LabControl::Paused);
            outcome.result_reconciliation_required = owner
                .conversation
                .active_turns()
                .map(|turns| !turns.is_empty())
                .unwrap_or(true);
            if outcome.paused && outcome.closure == "confirmed" {
                outcome.error_code = None;
            }
            let project_id = outcome.project_id.clone();
            let conversation_id = outcome.conversation_id.clone();
            let paused = outcome.paused;
            let recovery_required = owner
                .recovery_items()
                .map(|items| !items.is_empty())
                .unwrap_or(true);
            let active_turns = owner.conversation.active_turns().ok().map(|turns| {
                turns
                    .iter()
                    .filter(|turn| turn.state != prismlab_collaboration::TurnState::Reconcile)
                    .count()
            });
            record_failed |= service.persist(&record).is_err();
            let mut state = service.state.lock().map_err(|_| ApiError::storage())?;
            state.snapshot.shutdown = Some(record.clone());
            if let Some(impact) = state
                .snapshot
                .projects
                .iter_mut()
                .find(|p| p.project_id == project_id && p.conversation_id == conversation_id)
            {
                if paused {
                    impact.control = LabControl::Paused;
                }
                impact.recovery_required = recovery_required;
                if let Some(active_turns) = active_turns {
                    impact.active_turns = active_turns;
                }
            }
            bump(&mut state.snapshot)?;
        }
        // Readiness threads are not registered task sessions, but still own
        // native processes. Wait outside every Project lock, then retain the
        // actual unresolved closure in the same retryable shutdown record.
        let readiness_closed = checks.close_until(Duration::from_secs(30));
        record.native_helpers_closed = readiness_closed;
        for outcome in &mut record.projects {
            let (active, closing) = checks.counts(&outcome.project_id, &outcome.conversation_id)?;
            outcome.readiness_closed = active == 0 && closing == 0;
            if !outcome.readiness_closed && outcome.error_code.is_none() {
                outcome.error_code = Some("readiness_shutdown_unconfirmed".into());
            } else if outcome.readiness_closed
                && outcome.error_code.as_deref() == Some("readiness_shutdown_unconfirmed")
            {
                outcome.error_code = None;
            }
            let mut state = service.state.lock().map_err(|_| ApiError::storage())?;
            if let Some(impact) = state.snapshot.projects.iter_mut().find(|impact| {
                impact.project_id == outcome.project_id
                    && impact.conversation_id == outcome.conversation_id
            }) {
                impact.readiness_active = active;
                impact.readiness_closing = closing;
            }
        }
        record.completed_at_ms = Some(now()?);
        {
            let inventory = prismlab_host::startup_closure_inventory();
            let mut state = service.state.lock().map_err(|_| ApiError::storage())?;
            state.snapshot.native_capture_active = inventory.active_captures;
            state.snapshot.native_closure_pending = inventory.pending_closures;
            state.snapshot.service_checks_active = checks.operation_count()?;
        }
        record_failed |= service.persist(&record).is_err();
        if record_failed {
            for outcome in &mut record.projects {
                if outcome.error_code.is_none() {
                    outcome.error_code = Some("lifecycle_record_failed".into());
                }
            }
        }
        let phase = if !record_failed
            && readiness_closed
            && record
                .projects
                .iter()
                .all(|p| p.paused && p.closure == "confirmed" && p.readiness_closed)
        {
            Phase::ReadyToExit
        } else {
            Phase::NeedsAttention
        };
        {
            let mut state = service.state.lock().map_err(|_| ApiError::storage())?;
            state.snapshot.shutdown = Some(record);
            state.snapshot.phase = phase;
            bump(&mut state.snapshot)?;
        }
        let event = service.event(
            if phase == Phase::ReadyToExit {
                "shutdown_confirmed"
            } else {
                "shutdown_unconfirmed"
            },
            None,
        );
        if record_failed {
            Err(ApiError::storage())
        } else {
            event
        }
    })
    .await
    .map_err(|_| ApiError::storage())?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishRequest {
    service_id: String,
    acknowledge_unconfirmed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RetryRequest {
    service_id: String,
}

async fn retry(
    State(context): State<Context>,
    RoutePath(command): RoutePath<String>,
    body: Result<Json<RetryRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Snapshot>), ApiError> {
    let request = body.map_err(|_| ApiError::invalid())?.0;
    let saved = context.service.snapshot()?;
    if saved.service_id != request.service_id {
        return Err(conflict("service_mismatch", "服务已重新启动。"));
    }
    let original = context
        .service
        .state
        .lock()
        .map_err(|_| ApiError::storage())?
        .request
        .clone()
        .filter(|r| r.command_id == command)
        .ok_or_else(ApiError::not_found)?;
    match saved.phase {
        Phase::NeedsAttention => begin(State(context), Ok(Json(original))).await,
        Phase::Stopping | Phase::ReadyToExit => Ok((StatusCode::ACCEPTED, Json(saved))),
        _ => Err(conflict("service_stopping", "当前退出状态不允许重试。")),
    }
}

async fn finish(
    State(context): State<Context>,
    RoutePath(command): RoutePath<String>,
    body: Result<Json<FinishRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Snapshot>), ApiError> {
    let request = body.map_err(|_| ApiError::invalid())?.0;
    if context.service.phase()? == Phase::Stopping {
        return Err(conflict(
            "shutdown_not_ready",
            "后台尚在关闭，请等待逐项目结果。",
        ));
    }
    let _exclusive = context.service.gate.clone().write_owned().await;
    let snapshot = context.service.snapshot()?;
    if request.service_id != snapshot.service_id {
        return Err(conflict("service_mismatch", "服务已重新启动。"));
    }
    let mut record = snapshot
        .shutdown
        .clone()
        .ok_or_else(|| conflict("shutdown_not_ready", "请先提交退出请求。"))?;
    if command != record.command_id {
        return Err(ApiError::not_found());
    }
    if snapshot.phase == Phase::Exiting {
        if record.acknowledge_unconfirmed != request.acknowledge_unconfirmed {
            return Err(conflict("idempotency_conflict", "退出确认与原请求不同。"));
        }
        return Ok((StatusCode::ACCEPTED, Json(snapshot)));
    }
    match snapshot.phase {
        Phase::ReadyToExit if context.projects.checks.all_native_helpers_closed() => {}
        Phase::ReadyToExit => {
            return Err(conflict(
                "readiness_shutdown_unconfirmed",
                "临时检测会话仍有关闭待确认项，请重试退出核对。",
            ));
        }
        Phase::NeedsAttention if request.acknowledge_unconfirmed => {}
        Phase::NeedsAttention => {
            return Err(conflict(
                "unconfirmed_shutdown",
                "部分进程或暂停状态未确认；请重试，或明确接受待核对项后退出。",
            ));
        }
        _ => {
            return Err(conflict(
                "shutdown_not_ready",
                "后台尚在关闭，请等待逐项目结果。",
            ));
        }
    }
    record.acknowledge_unconfirmed = request.acknowledge_unconfirmed;
    context.service.persist(&record)?;
    context.service.event("finish_accepted", Some(&command))?;
    {
        let mut state = context
            .service
            .state
            .lock()
            .map_err(|_| ApiError::storage())?;
        state.snapshot.shutdown = Some(record);
        state.snapshot.phase = Phase::Exiting;
        bump(&mut state.snapshot)?;
    }
    // run_until gracefully drains the accepted response before closing sockets.
    context.service.exit.send_replace(true);
    Ok((StatusCode::ACCEPTED, Json(context.service.snapshot()?)))
}

async fn inspect_all(
    projects: &Projects,
    slots_per_project: usize,
) -> Result<(Vec<OwnedSemaphorePermit>, Vec<ProjectImpact>, Value), ApiError> {
    let states = projects.opened()?;
    let checks = projects.checks.clone();
    let mut slots = vec![];
    for state in &states {
        slots.push(
            state
                .work_slots
                .clone()
                .acquire_many_owned(slots_per_project as u32)
                .await
                .map_err(|_| ApiError::storage())?,
        );
    }
    let (impacts, scope) = tokio::task::spawn_blocking(move || {
        let mut impacts = vec![];
        let mut scopes = vec![];
        for project in states {
            let owner = project.owned.lock().map_err(|_| ApiError::storage())?;
            let state = owner.state()?;
            let (readiness_active, readiness_closing) = checks.counts(
                &owner.registration.project_id,
                &owner.conversation_registration.conversation_id,
            )?;
            let inputs = owner.exit_input_view()?;
            let pending_inputs = inputs.effective_pending_inputs;
            let last_user = inputs.last_user_input;
            let mut tasks = vec![];
            let mut pending_tasks = 0;
            let mut after = None;
            loop {
                let page = owner.application.task_page(after.as_deref(), 256)?;
                after = page.next_after;
                for view in page.items {
                    if !matches!(view.task.status(), TaskStatus::Completed | TaskStatus::Cancelled) {
                        pending_tasks += 1;
                    }
                    tasks.push(json!({
                        "task": view.task.id().as_str(),
                        "revision": view.task.current_revision().number.get(),
                        "authorizations": view.task.authorizations().iter().map(|grant| grant.id.as_str()).collect::<Vec<_>>(),
                        "runs": view.task.runs().iter().map(|run| (run.id.as_str(), run.started)).collect::<Vec<_>>()
                    }));
                }
                if after.is_none() { break; }
            }
            // New work, authority and first execution matter to consent. Text,
            // token usage and ordinary completion receipts do not invalidate it.
            scopes.push(json!({
                "project": owner.registration.project_id, "conversation": owner.conversation_registration.conversation_id, "control": state.control,
                "conversation_count": owner.conversation_count.load(std::sync::atomic::Ordering::SeqCst),
                "coordinator": state.coordinator, "instances": state.instances,
                "executors": state.executor_ids, "mode": state.mode,
                "native_config": state.authorization.native_config,
                "model_calls": state.authorization.model_calls,
                "max_turns": state.authorization.max_turns, "last_user": last_user,
                "approvals": state.approvals.iter().map(|(id, approval)| (id, approval.decision)).collect::<Vec<_>>(),
                "recoveries": state.session_recoveries.keys().collect::<Vec<_>>(),
                "readiness_active": readiness_active,
                "readiness_closing": readiness_closing,
                "recovery_confirmations": state.recovery_confirmations.keys().collect::<Vec<_>>(),
                "tasks": tasks
            }));
            impacts.push(ProjectImpact {
                project_id: owner.registration.project_id.clone(),
                conversation_id: owner.conversation_registration.conversation_id.clone(),
                conversation_name: owner.conversation_registration.name.clone(),
                name: owner.registration.name.clone(), workspace: owner.registration.workspace.clone(),
                control: state.control,
                active_turns: owner.conversation.active_turns()?.iter().filter(|turn| turn.state != prismlab_collaboration::TurnState::Reconcile).count(),
                pending_inputs, retired_inputs: inputs.retired_inputs,
                pending_tasks, pending_questions: owner.pending_questions()?.len(),
                pending_approvals: state.approvals.values().filter(|approval| prismlab_collaboration::approval_requires_user(approval)).count(),
                readiness_active, readiness_closing,
                recovery_required: !owner.recovery_items()?.is_empty(),
            });
        }
        Ok::<_, ApiError>((impacts, json!({"projects": scopes, "service_checks_active": checks.operation_count()?})))
    }).await.map_err(|_| ApiError::storage())??;
    Ok((slots, impacts, scope))
}

fn bump(snapshot: &mut Snapshot) -> Result<(), ApiError> {
    snapshot.version = crate::dto::decimal(&snapshot.version)?
        .checked_add(1)
        .ok_or_else(ApiError::storage)?
        .to_string();
    if let Some(events) = &snapshot.events {
        events.publish(
            "service",
            String::new(),
            json!({
                "version": crate::dto::decimal(&snapshot.version)?, "phase":snapshot.phase,
            }),
        );
    }
    Ok(())
}
fn conflict(code: &'static str, message: &'static str) -> ApiError {
    ApiError {
        status: StatusCode::CONFLICT,
        code,
        message,
    }
}
fn now() -> Result<u64, ApiError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ApiError::storage())?
        .as_millis()
        .try_into()
        .map_err(|_| ApiError::storage())
}

fn check_owned_file(path: &Path) -> Result<(), ApiError> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if meta.is_file()
                && !crate::server::is_reparse_point(&meta)
                && crate::server::single_link(path) =>
        {
            Ok(())
        }
        Ok(_) => Err(ApiError::storage()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(ApiError::storage()),
    }
}

pub(crate) fn atomic_json(path: &Path, value: &impl Serialize) -> Result<(), ApiError> {
    check_owned_file(path)?;
    let temporary = path.with_file_name(fresh_id("web-record-")?);
    let bytes = serde_json::to_vec(value).map_err(|_| ApiError::storage())?;
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(|_| ApiError::storage())?;
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(ApiError::storage());
    }
    if fs::rename(&temporary, path).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(ApiError::storage());
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/service_native.rs"]
mod tests;
