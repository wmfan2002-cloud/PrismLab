//! HTTP endpoints for the process-local Antigravity inline OAuth login flow.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use prismlab_host::{
    antigravity_oauth::{
        AntigravityOAuthManager, AntigravityOAuthView, OAuthOpenError, OAuthPhase, OAuthSubmitError,
    },
    find_catalog_executables,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{agents::AgentDirectory, error::ApiError};

const OAUTH_BASE: &str = "/agents/antigravity/oauth";
const OAUTH_START: &str = "/agents/antigravity/oauth/start";
const OAUTH_CODE: &str = "/agents/antigravity/oauth/code";
const OAUTH_CANCEL: &str = "/agents/antigravity/oauth/cancel";
const OAUTH_OPEN_BROWSER: &str = "/agents/antigravity/oauth/open-browser";

#[derive(Clone)]
struct OAuthRouteState {
    agents: Arc<AgentDirectory>,
    manager: Arc<AntigravityOAuthManager>,
}

#[derive(Deserialize)]
struct CodeRequest {
    flow_id: String,
    code: String,
}

#[derive(Deserialize)]
struct FlowRequest {
    flow_id: String,
}

#[derive(Deserialize, Default)]
struct CancelRequest {
    #[serde(default)]
    flow_id: Option<String>,
}

pub(crate) fn routes(agents: Arc<crate::agents::AgentDirectory>) -> Router {
    let state = OAuthRouteState {
        agents,
        manager: Arc::new(AntigravityOAuthManager::new()),
    };
    Router::new()
        .route(OAUTH_BASE, get(status))
        .route(OAUTH_START, post(start))
        .route(OAUTH_CODE, post(submit_code))
        .route(OAUTH_CANCEL, post(cancel))
        .route(OAUTH_OPEN_BROWSER, post(open_browser))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .with_state(state)
}

async fn status(State(state): State<OAuthRouteState>) -> Json<AntigravityOAuthView> {
    Json(state.manager.status())
}

async fn start(
    State(state): State<OAuthRouteState>,
) -> Result<Json<AntigravityOAuthView>, ApiError> {
    let agents = state.agents.clone();
    let manager = state.manager.clone();
    let view = tokio::task::spawn_blocking(move || {
        let Some(executable) = antigravity_executable(&agents) else {
            manager.cancel(None);
            return not_installed_view();
        };
        manager.start(&executable)
    })
    .await
    .map_err(|_| ApiError::storage())?;
    Ok(Json(view))
}

async fn submit_code(
    State(state): State<OAuthRouteState>,
    body: Result<Json<CodeRequest>, JsonRejection>,
) -> Result<Json<AntigravityOAuthView>, ApiError> {
    let Json(body) = body.map_err(|_| ApiError::invalid())?;
    let manager = state.manager.clone();
    let result =
        tokio::task::spawn_blocking(move || manager.submit_code(&body.flow_id, &body.code))
            .await
            .map_err(|_| ApiError::storage())?;
    result.map(Json).map_err(submit_error)
}

async fn cancel(
    State(state): State<OAuthRouteState>,
    body: Result<Option<Json<CancelRequest>>, JsonRejection>,
) -> Result<Json<AntigravityOAuthView>, ApiError> {
    let flow_id = body
        .map_err(|_| ApiError::invalid())?
        .and_then(|Json(request)| request.flow_id);
    let manager = state.manager.clone();
    let view = tokio::task::spawn_blocking(move || manager.cancel(flow_id.as_deref()))
        .await
        .map_err(|_| ApiError::storage())?;
    Ok(Json(view))
}

async fn open_browser(
    State(state): State<OAuthRouteState>,
    body: Result<Json<FlowRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| ApiError::invalid())?;
    let manager = state.manager.clone();
    tokio::task::spawn_blocking(move || manager.open_authorization_url(&body.flow_id))
        .await
        .map_err(|_| ApiError::storage())?
        .map_err(open_error)?;
    Ok(Json(json!({"opened": true})))
}

fn antigravity_executable(agents: &crate::agents::AgentDirectory) -> Option<std::path::PathBuf> {
    let entry = agents.entry("antigravity")?;
    find_catalog_executables(entry, &agents.environment())
        .ok()?
        .into_iter()
        .next()
        .map(|executable| executable.executable)
}

fn not_installed_view() -> AntigravityOAuthView {
    AntigravityOAuthView {
        flow_id: None,
        phase: OAuthPhase::Failed,
        authorization_url: None,
        error_code: Some("not_installed".to_owned()),
        message: Some("未检测到 Antigravity CLI (agy)，请先安装后再登录。".to_owned()),
    }
}

fn submit_error(error: OAuthSubmitError) -> ApiError {
    match error {
        OAuthSubmitError::FlowNotFound => ApiError {
            status: StatusCode::NOT_FOUND,
            code: "antigravity_oauth_flow_not_found",
            message: "Antigravity 登录流程已失效，请重新开始登录。",
        },
        OAuthSubmitError::NotWaitingForCode => ApiError {
            status: StatusCode::CONFLICT,
            code: "antigravity_oauth_not_waiting_for_code",
            message: "当前 Antigravity 登录流程不接受授权代码。",
        },
        OAuthSubmitError::InvalidInput => ApiError {
            status: StatusCode::BAD_REQUEST,
            code: "antigravity_oauth_invalid_code",
            message: "授权代码或回调链接无效，请核对后重试。",
        },
        OAuthSubmitError::ProcessUnavailable => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "antigravity_oauth_process_unavailable",
            message: "Antigravity 登录进程已停止，请重新开始登录。",
        },
    }
}

fn open_error(error: OAuthOpenError) -> ApiError {
    match error {
        OAuthOpenError::FlowNotFound => ApiError {
            status: StatusCode::NOT_FOUND,
            code: "antigravity_oauth_flow_not_found",
            message: "Antigravity 登录流程已失效，请重新开始登录。",
        },
        OAuthOpenError::UrlUnavailable => ApiError {
            status: StatusCode::CONFLICT,
            code: "antigravity_oauth_url_unavailable",
            message: "当前 Antigravity 登录链接尚不可用，请稍后重试。",
        },
        OAuthOpenError::LaunchFailed => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "antigravity_oauth_browser_open_failed",
            message: "无法打开系统浏览器，请复制登录链接后手动打开。",
        },
    }
}
