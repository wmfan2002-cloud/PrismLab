//! Authenticated Axum REST + SSE router for the shared PrismLab browser.
//!
//! Exposes both legacy default-conversation paths
//! (`/api/v1/projects/{project}/browser/...`) and explicit conversation paths
//! (`/api/v1/projects/{project}/conversations/{conversation}/browser/...`).

use std::{
    collections::HashMap,
    convert::Infallible,
    fmt,
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes, HttpBody},
    extract::{
        DefaultBodyLimit, Path, Query, RawQuery, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use hyper::body::Frame;
use prismlab_collaboration::DEFAULT_CONVERSATION;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, broadcast, watch},
    time::{Instant, sleep_until},
};

use crate::{error::ApiError, projects::Projects};

use super::action_ledger::BrowserActionLedgerEntry;
use super::hub::{
    Actor, BrowserError, BrowserHub, BrowserUiEvent, ClickRequest, ControlMode, DiagnosticsKind,
    DialogRequest, EvalRequest, HistoryAction, InputEventRequest, OpenRequest, PickElementRequest,
    PressKeyRequest, ScreenshotRequest, ScrollRequest, SessionContext, SnapshotRequest,
    TypeRequest, ViewerSession, ViewportRequest, WaitRequest, save_png_attachment,
};

const MAX_BROWSER_STREAMS: usize = 16;
const MAX_JSON_BODY_BYTES: usize = 256 * 1024;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
const KEEPALIVE: &[u8] = b": keepalive\n\n";

#[derive(Clone)]
pub(crate) struct BrowserContext {
    pub hub: Arc<BrowserHub>,
    pub projects: Arc<Projects>,
    pub closed: watch::Receiver<bool>,
    pub streams: Arc<Semaphore>,
}

impl fmt::Debug for BrowserContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserContext").finish_non_exhaustive()
    }
}

impl BrowserContext {
    #[allow(dead_code)]
    pub(crate) fn new(
        hub: Arc<BrowserHub>,
        projects: Arc<Projects>,
        closed: watch::Receiver<bool>,
    ) -> Self {
        Self {
            hub,
            projects,
            closed,
            streams: Arc::new(Semaphore::new(MAX_BROWSER_STREAMS)),
        }
    }
}

#[allow(dead_code)]
pub(crate) fn routes(context: BrowserContext) -> Router {
    let sub = Router::new()
        .route("/actions", get(agent_actions).delete(clear_agent_actions))
        .route("/status", get(status))
        .route("/stream", get(stream))
        .route("/navigate", post(navigate))
        .route("/tabs", post(create_tab))
        .route("/tabs/{tab_id}/select", post(select_tab))
        .route("/tabs/{tab_id}", delete(close_tab))
        .route("/history", post(history))
        .route("/viewport", post(set_viewport))
        .route("/input", post(dispatch_input))
        .route("/snapshot", post(snapshot))
        .route("/click", post(click))
        .route("/type", post(type_text))
        .route("/press", post(press_key))
        .route("/scroll", post(scroll))
        .route("/wait", post(wait_for))
        .route("/eval", post(eval_js))
        .route("/screenshot", post(screenshot))
        .route("/screenshot.png", get(screenshot_png))
        .route("/pick", post(pick_element))
        .route("/diagnostics", get(diagnostics))
        .route("/dialog", post(handle_dialog))
        .route("/control", post(set_control_mode))
        .route("/shutdown", post(shutdown_session))
        .layer(DefaultBodyLimit::max(MAX_JSON_BODY_BYTES));

    Router::new()
        .route("/api/v1/browser/environment", get(browser_environment))
        .nest("/api/v1/projects/{project}/browser", sub.clone())
        .nest(
            "/api/v1/projects/{project}/conversations/{conversation}/browser",
            sub,
        )
        .with_state(context)
}

const BROWSER_TOOL_COUNT: usize = 12;

#[derive(Serialize)]
struct BrowserEnvironmentResponse {
    detected: bool,
    executable_name: Option<String>,
    executable_path: Option<String>,
    custom_path_override: bool,
    allowed_origins_configured: bool,
    tool_count: usize,
}

async fn browser_environment() -> Json<BrowserEnvironmentResponse> {
    let browser = tokio::task::spawn_blocking(|| super::discovery::resolve_browser(None))
        .await
        .ok()
        .flatten();
    let custom_path_override = std::env::var("PRISMLAB_BROWSER_PATH")
        .ok()
        .is_some_and(|value| !value.trim().is_empty());
    let allowed_origins_configured = std::env::var("PRISMLAB_BROWSER_ALLOWED_ORIGINS")
        .ok()
        .is_some_and(|value| !value.trim().is_empty());
    let (detected, executable_name, executable_path) = match browser {
        Some(found) => (
            true,
            Some(found.label),
            Some(found.path.to_string_lossy().into_owned()),
        ),
        None => (false, None, None),
    };
    Json(BrowserEnvironmentResponse {
        detected,
        executable_name,
        executable_path,
        custom_path_override,
        allowed_origins_configured,
        tool_count: BROWSER_TOOL_COUNT,
    })
}

#[derive(Deserialize, Default)]
struct ActionLedgerQuery {
    #[serde(default)]
    tab_id: Option<String>,
}

#[derive(Serialize)]
struct ActionLedgerResponse {
    actions: Vec<BrowserActionLedgerEntry>,
}

fn require_project(projects: &Projects, project: &str) -> Result<(), RouteError> {
    let registry = projects.registry.lock().map_err(|_| ApiError::storage())?;
    registry.project(project).map_err(ApiError::from)?;
    Ok(())
}

async fn agent_actions(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    query: Result<Query<ActionLedgerQuery>, QueryRejection>,
) -> Result<Json<ActionLedgerResponse>, RouteError> {
    let project = params
        .get("project")
        .map(String::as_str)
        .filter(|project| !project.is_empty())
        .ok_or_else(ApiError::invalid)?;
    require_project(&context.projects, project)?;
    let Query(query) = query?;
    Ok(Json(ActionLedgerResponse {
        actions: context.hub.agent_actions(project, query.tab_id.as_deref()),
    }))
}

async fn clear_agent_actions(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    query: Result<Query<ActionLedgerQuery>, QueryRejection>,
) -> Result<Json<Value>, RouteError> {
    let project = params
        .get("project")
        .map(String::as_str)
        .filter(|project| !project.is_empty())
        .ok_or_else(ApiError::invalid)?;
    require_project(&context.projects, project)?;
    let Query(query) = query?;
    let cleared = context
        .hub
        .clear_agent_actions(project, query.tab_id.as_deref());
    Ok(Json(json!({ "cleared": cleared })))
}

enum RouteError {
    Api(ApiError),
    Browser(BrowserError),
}

impl From<ApiError> for RouteError {
    fn from(value: ApiError) -> Self {
        Self::Api(value)
    }
}

impl From<BrowserError> for RouteError {
    fn from(value: BrowserError) -> Self {
        Self::Browser(value)
    }
}

impl From<JsonRejection> for RouteError {
    fn from(value: JsonRejection) -> Self {
        Self::Browser(BrowserError::InvalidRequest(value.body_text()))
    }
}

impl From<QueryRejection> for RouteError {
    fn from(value: QueryRejection) -> Self {
        Self::Browser(BrowserError::InvalidRequest(value.body_text()))
    }
}

impl IntoResponse for RouteError {
    fn into_response(self) -> Response {
        match self {
            Self::Api(err) => err.into_response(),
            Self::Browser(err) => {
                #[derive(Serialize)]
                struct Body<'a> {
                    error: Detail<'a>,
                }
                #[derive(Serialize)]
                struct Detail<'a> {
                    code: &'a str,
                    message: String,
                }
                (
                    err.status_code(),
                    Json(Body {
                        error: Detail {
                            code: err.code(),
                            message: err.to_string(),
                        },
                    }),
                )
                    .into_response()
            }
        }
    }
}

struct ResolvedScope {
    ctx: SessionContext,
    workspace_dir: PathBuf,
}

fn resolve_scope(
    projects: &Projects,
    params: &HashMap<String, String>,
) -> Result<ResolvedScope, RouteError> {
    let project = params
        .get("project")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(ApiError::invalid)?;
    let conversation = params
        .get("conversation")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_CONVERSATION);

    let registration = {
        let registry = projects.registry.lock().map_err(|_| ApiError::storage())?;
        let registration = registry.project(project).map_err(ApiError::from)?;
        let _ = registry
            .conversation(project, conversation)
            .map_err(ApiError::from)?;
        registration
    };

    // Ensure the conversation is currently opened (returns 409 Conflict if not yet opened).
    let _ = projects.conversation(project, conversation)?;

    Ok(ResolvedScope {
        ctx: SessionContext {
            project_id: project.to_owned(),
            conversation_id: conversation.to_owned(),
            private_state_dir: registration.private_state,
            actor: Actor::Human,
        },
        workspace_dir: registration.workspace,
    })
}

async fn status(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let snap = context
        .hub
        .status(&scope.ctx.project_id, &scope.ctx.conversation_id)
        .await;
    Ok(Json(serde_json::to_value(snap).unwrap_or(Value::Null)))
}

async fn stream(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    RawQuery(query): RawQuery,
) -> Result<Response, RouteError> {
    if query.is_some() {
        return Err(ApiError::invalid().into());
    }
    if *context.closed.borrow() {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            code: "service_stopping",
            message: "Lab 正在退出，不再建立浏览器实时画面连接。",
        }
        .into());
    }
    let scope = resolve_scope(&context.projects, &params)?;
    let permit = context
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "stream_limit",
            message: "浏览器实时画面连接已达上限，请关闭多余标签页后重试。",
        })?;

    let (snapshot, mut viewer) = context
        .hub
        .attach_viewer(
            &scope.ctx.project_id,
            &scope.ctx.conversation_id,
            &scope.ctx.private_state_dir,
        )
        .await?;

    let mut initial = format_sse_event("status", &snapshot);
    let latest_frame = viewer.frame_rx.borrow_and_update().clone();
    if let Some(frame) = latest_frame {
        initial.push_str(&format_sse_event("frame", frame.as_ref()));
    }

    let state = StreamState {
        viewer,
        closed: context.closed.clone(),
        sent: Instant::now(),
        _permit: permit,
    };

    let mut response = Response::new(Body::new(BrowserEventBody::Start(
        Bytes::from(initial),
        state,
    )));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    response.headers_mut().insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    Ok(response)
}

async fn navigate(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<OpenRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let res = context.hub.open_or_navigate(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

#[derive(Deserialize, Default)]
struct CreateTabBody {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    viewport: Option<ViewportRequest>,
}

async fn create_tab(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<CreateTabBody>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(parsed) = body?;
    let req = OpenRequest {
        url: parsed.url.unwrap_or_else(|| "about:blank".to_owned()),
        tab_id: None,
        new_tab: true,
        viewport: parsed.viewport,
    };
    let res = context.hub.open_or_navigate(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

async fn select_tab(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let tab_id = params
        .get("tab_id")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(ApiError::invalid)?;
    let tab = context.hub.select_tab(&scope.ctx, tab_id).await?;
    Ok(Json(serde_json::to_value(tab).unwrap_or(Value::Null)))
}

async fn close_tab(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let tab_id = params
        .get("tab_id")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(ApiError::invalid)?;
    let snap = context.hub.close_tab(&scope.ctx, tab_id).await?;
    Ok(Json(serde_json::to_value(snap).unwrap_or(Value::Null)))
}

#[derive(Deserialize)]
struct HistoryBody {
    #[serde(default)]
    tab_id: Option<String>,
    action: HistoryAction,
}

async fn history(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<HistoryBody>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let tab = context
        .hub
        .history(&scope.ctx, req.tab_id.as_deref(), req.action)
        .await?;
    Ok(Json(serde_json::to_value(tab).unwrap_or(Value::Null)))
}

#[derive(Deserialize)]
struct SetViewportBody {
    #[serde(default)]
    tab_id: Option<String>,
    #[serde(default)]
    preset: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    dpr: Option<f64>,
}

async fn set_viewport(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<SetViewportBody>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let tab = context
        .hub
        .set_viewport(
            &scope.ctx,
            req.tab_id.as_deref(),
            ViewportRequest {
                preset: req.preset,
                width: req.width,
                height: req.height,
                dpr: req.dpr,
            },
        )
        .await?;
    Ok(Json(serde_json::to_value(tab).unwrap_or(Value::Null)))
}

async fn dispatch_input(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<InputEventRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    context.hub.dispatch_input(&scope.ctx, req).await?;
    Ok(Json(json!({ "ok": true })))
}

async fn snapshot(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<SnapshotRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let res = context.hub.snapshot(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

async fn click(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<ClickRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let res = context.hub.click_target(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

async fn type_text(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<TypeRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let res = context.hub.type_target(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

async fn press_key(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<PressKeyRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let res = context.hub.press_key(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

async fn scroll(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<ScrollRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let res = context.hub.scroll(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

async fn wait_for(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<WaitRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let res = context.hub.wait_for(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

async fn eval_js(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<EvalRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let res = context.hub.eval_js(&scope.ctx, req).await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

#[derive(Deserialize, Default)]
struct ScreenshotBody {
    #[serde(default)]
    tab_id: Option<String>,
    #[serde(default)]
    full_page: bool,
    #[serde(default)]
    r#ref: Option<String>,
    #[serde(default)]
    selector: Option<String>,
    #[serde(default)]
    save_to_attachments: bool,
    #[serde(default)]
    label: Option<String>,
}

async fn screenshot(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<ScreenshotBody>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let shot = context
        .hub
        .screenshot(
            &scope.ctx,
            ScreenshotRequest {
                tab_id: req.tab_id,
                full_page: req.full_page,
                r#ref: req.r#ref,
                selector: req.selector,
            },
        )
        .await?;

    let saved_path = if req.save_to_attachments {
        Some(save_png_attachment(
            &scope.workspace_dir,
            req.label.as_deref(),
            &shot.png_bytes,
        )?)
    } else {
        None
    };

    Ok(Json(json!({
        "width": shot.width,
        "height": shot.height,
        "url": shot.url,
        "title": shot.title,
        "full_page": shot.full_page,
        "bytes": shot.png_bytes.len(),
        "data_base64": BASE64.encode(&shot.png_bytes),
        "saved_path": saved_path,
    })))
}

#[derive(Deserialize, Default)]
struct ScreenshotPngQuery {
    #[serde(default)]
    tab_id: Option<String>,
    #[serde(default)]
    full_page: bool,
}

async fn screenshot_png(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    query: Result<Query<ScreenshotPngQuery>, QueryRejection>,
) -> Result<Response, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Query(q) = query?;
    let shot = context
        .hub
        .screenshot(
            &scope.ctx,
            ScreenshotRequest {
                tab_id: q.tab_id,
                full_page: q.full_page,
                r#ref: None,
                selector: None,
            },
        )
        .await?;
    let mut response = Response::new(Body::from(shot.png_bytes));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    Ok(response)
}

#[derive(Deserialize)]
struct PickBody {
    #[serde(default)]
    tab_id: Option<String>,
    x: f64,
    y: f64,
    #[serde(default)]
    save_to_attachments: bool,
    #[serde(default)]
    label: Option<String>,
}

async fn pick_element(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<PickBody>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let picked = context
        .hub
        .pick_element(
            &scope.ctx,
            PickElementRequest {
                tab_id: req.tab_id,
                x: req.x,
                y: req.y,
            },
        )
        .await?;
    let saved_path = if req.save_to_attachments {
        Some(save_png_attachment(
            &scope.workspace_dir,
            req.label.as_deref().or(Some("pick")),
            &picked.png_bytes,
        )?)
    } else {
        None
    };

    Ok(Json(json!({
        "tab_id": picked.tab_id,
        "selector": picked.selector,
        "tag": picked.tag,
        "id": picked.id,
        "classes": picked.classes,
        "role": picked.role,
        "text": picked.text,
        "outer_html": picked.outer_html,
        "rect": picked.rect,
        "computed_styles": picked.computed_styles,
        "crop_base64": BASE64.encode(&picked.png_bytes),
        "saved_path": saved_path,
    })))
}

#[derive(Deserialize, Default)]
struct DiagnosticsQuery {
    #[serde(default)]
    tab_id: Option<String>,
    #[serde(default)]
    kind: DiagnosticsKind,
    #[serde(default)]
    clear: bool,
    #[serde(default)]
    limit: Option<usize>,
}

async fn diagnostics(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    query: Result<Query<DiagnosticsQuery>, QueryRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Query(q) = query?;
    let res = context
        .hub
        .diagnostics(&scope.ctx, q.tab_id.as_deref(), q.kind, q.clear, q.limit)
        .await?;
    Ok(Json(serde_json::to_value(res).unwrap_or(Value::Null)))
}

async fn handle_dialog(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<DialogRequest>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    context.hub.handle_dialog(&scope.ctx, req).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ControlBody {
    control_mode: ControlMode,
}

async fn set_control_mode(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
    body: Result<Json<ControlBody>, JsonRejection>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    let Json(req) = body?;
    let snap = context
        .hub
        .set_control_mode(&scope.ctx, req.control_mode)
        .await?;
    Ok(Json(serde_json::to_value(snap).unwrap_or(Value::Null)))
}

async fn shutdown_session(
    State(context): State<BrowserContext>,
    Path(params): Path<HashMap<String, String>>,
) -> Result<Json<Value>, RouteError> {
    let scope = resolve_scope(&context.projects, &params)?;
    context
        .hub
        .shutdown_session(&scope.ctx.project_id, &scope.ctx.conversation_id)
        .await;
    Ok(Json(json!({ "ok": true })))
}

// --- Manual SSE HttpBody (latest-value screencast + UI events, zero extra crates) ---

fn format_sse_event<T: Serialize + ?Sized>(event: &str, payload: &T) -> String {
    let data = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_owned());
    format!("event: {event}\ndata: {data}\n\n")
}

fn format_ui_event(ev: &BrowserUiEvent) -> Bytes {
    let text = match ev {
        BrowserUiEvent::Status(snap) => format_sse_event("status", snap),
        BrowserUiEvent::Dialog { tab_id, dialog } => {
            format_sse_event("dialog", &json!({ "tab_id": tab_id, "dialog": dialog }))
        }
        BrowserUiEvent::AgentAction(action) => format_sse_event("agent_action", action),
        BrowserUiEvent::ControlMode { control_mode } => {
            format_sse_event("control_mode", &json!({ "control_mode": control_mode }))
        }
        BrowserUiEvent::Diagnostic { tab_id, kind } => {
            format_sse_event("diagnostic", &json!({ "tab_id": tab_id, "kind": kind }))
        }
        BrowserUiEvent::Closed { reason } => {
            format_sse_event("closing", &json!({ "reason": reason }))
        }
    };
    Bytes::from(text)
}

fn closing_frame(reason: &'static str) -> Bytes {
    Bytes::from(format!(
        "event: closing\ndata: {{\"reason\":\"{reason}\"}}\n\n"
    ))
}

struct StreamState {
    viewer: ViewerSession,
    closed: watch::Receiver<bool>,
    sent: Instant,
    _permit: OwnedSemaphorePermit,
}

impl StreamState {
    async fn next(mut self) -> (Bytes, Option<Self>) {
        loop {
            let heartbeat = self.sent + HEARTBEAT_INTERVAL;
            tokio::select! {
                biased;
                () = wait_closed(&mut self.closed) => {
                    return (closing_frame("service_stopping"), None);
                }
                frame_res = self.viewer.frame_rx.changed() => {
                    if frame_res.is_err() {
                        return (closing_frame("session_closed"), None);
                    }
                    let maybe = self.viewer.frame_rx.borrow_and_update().clone();
                    if let Some(frame) = maybe {
                        self.sent = Instant::now();
                        return (Bytes::from(format_sse_event("frame", frame.as_ref())), Some(self));
                    }
                }
                ev_res = self.viewer.events_rx.recv() => {
                    match ev_res {
                        Ok(ev) => {
                            self.sent = Instant::now();
                            return (format_ui_event(&ev), Some(self));
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => {
                            return (closing_frame("session_closed"), None);
                        }
                    }
                }
                () = sleep_until(heartbeat) => {
                    self.sent = Instant::now();
                    return (Bytes::from_static(KEEPALIVE), Some(self));
                }
            }
        }
    }
}

async fn wait_closed(closed: &mut watch::Receiver<bool>) {
    let _ = closed.wait_for(|v| *v).await;
}

type PendingFrame = Pin<Box<dyn Future<Output = (Bytes, Option<StreamState>)> + Send>>;

enum BrowserEventBody {
    Start(Bytes, StreamState),
    Waiting(PendingFrame),
    Done,
}

impl HttpBody for BrowserEventBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let this = self.get_mut();
        match std::mem::replace(this, BrowserEventBody::Done) {
            BrowserEventBody::Start(first, state) => {
                *this = BrowserEventBody::Waiting(Box::pin(state.next()));
                Poll::Ready(Some(Ok(Frame::data(first))))
            }
            BrowserEventBody::Waiting(mut pending) => match pending.as_mut().poll(cx) {
                Poll::Pending => {
                    *this = BrowserEventBody::Waiting(pending);
                    Poll::Pending
                }
                Poll::Ready((bytes, rest)) => {
                    if let Some(state) = rest {
                        *this = BrowserEventBody::Waiting(Box::pin(state.next()));
                    }
                    Poll::Ready(Some(Ok(Frame::data(bytes))))
                }
            },
            BrowserEventBody::Done => Poll::Ready(None),
        }
    }

    fn is_end_stream(&self) -> bool {
        matches!(self, BrowserEventBody::Done)
    }
}
