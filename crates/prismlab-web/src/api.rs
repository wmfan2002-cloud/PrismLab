use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    routing::get,
};
use serde::{Deserialize, Serialize};

use crate::{
    dto::{
        self, Audit, CommandResponse, CreateRequest, DecisionRequest, Page, SessionSummary,
        TaskDetail, TaskSummary,
    },
    error::ApiError,
    server::AppState,
};

pub(crate) fn routes(state: AppState) -> Router {
    let api = Router::new()
        .merge(crate::execution_policy::task_routes())
        .route("/workspace", get(workspace))
        .route("/tasks", get(tasks).post(create))
        .route("/tasks/{id}", get(task))
        .route(
            "/tasks/{id}/execution-preview",
            get(crate::customization::execution_preview),
        )
        .route(
            "/tasks/{id}/runs/{run}/budget",
            axum::routing::post(crate::customization::grant_budget),
        )
        .route("/tasks/{id}/commands", axum::routing::post(command))
        .route(
            "/tasks/{id}/dispatch",
            axum::routing::post(crate::task_workflow::dispatch),
        )
        .route(
            "/tasks/{id}/review",
            axum::routing::post(crate::task_workflow::review),
        )
        .route(
            "/tasks/{id}/revision-delivery",
            axum::routing::post(crate::task_workflow::deliver_revision),
        )
        .route("/tasks/{id}/audit", get(audit))
        .route("/sessions", get(sessions))
        .fallback(|| async { ApiError::not_found() })
        .method_not_allowed_fallback(|| async { ApiError::invalid() })
        .layer(DefaultBodyLimit::max(128 * 1024))
        .with_state(state);
    Router::new()
        .nest("/api/v1", api)
        .route("/api", get(|| async { ApiError::not_found() }))
        .route(
            "/api/{*path}",
            get(|| async { ApiError::not_found() }).post(|| async { ApiError::not_found() }),
        )
}

#[derive(Serialize)]
struct Workspace {
    project_id: String,
    workspace: String,
    capabilities: Capabilities,
}

#[derive(Serialize)]
struct Capabilities {
    task_editing: bool,
    agent_execution: bool,
    coordinator_chat: bool,
}

async fn workspace(State(state): State<AppState>) -> Result<Json<Workspace>, ApiError> {
    state
        .inspect(|owned| {
            Ok(Json(Workspace {
                project_id: owned.lease.project().as_str().into(),
                workspace: owned.lease.workspace().to_string_lossy().into_owned(),
                capabilities: Capabilities {
                    task_editing: true,
                    agent_execution: false,
                    coordinator_chat: false,
                },
            }))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PageQuery {
    after: Option<String>,
    limit: Option<u16>,
}

impl PageQuery {
    fn validate(self) -> Result<(Option<String>, u16), ApiError> {
        let limit = self.limit.unwrap_or(50);
        if !(1..=256).contains(&limit) || self.after.as_ref().is_some_and(|after| after.len() > 512)
        {
            return Err(ApiError::invalid());
        }
        Ok((self.after, limit))
    }
}

async fn tasks(
    State(state): State<AppState>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Page<TaskSummary>>, ApiError> {
    let (after, limit) = query.map_err(|_| ApiError::invalid())?.0.validate()?;
    state
        .inspect(move |owned| {
            let page = owned.application.task_page(after.as_deref(), limit)?;
            Ok(Json(Page {
                items: page.items.iter().map(Into::into).collect(),
                next_after: page.next_after,
            }))
        })
        .await
}

async fn task(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<TaskDetail>, ApiError> {
    let id = dto::identity(&path.map_err(|_| ApiError::invalid())?.0)?;
    state
        .inspect(move |owned| Ok(Json(dto::task_detail(owned, &id)?)))
        .await
}

async fn create(
    State(state): State<AppState>,
    body: Result<Json<CreateRequest>, JsonRejection>,
) -> Result<Json<CommandResponse>, ApiError> {
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let rule = body.rule_ref.clone();
    let exception = body.rule_exception;
    let request = body.into_command()?;
    let credential = state.token.clone();
    state
        .inspect(move |owned| {
            let command_id = request.id.clone();
            let task_id = request.task_id.clone();
            let result = owned.create_user_task(&credential, request, rule, exception)?;
            Ok(Json(CommandResponse {
                command_id,
                committed_version: result.version.to_string(),
                task: dto::task_detail(owned, &task_id)?,
            }))
        })
        .await
}

async fn command(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<DecisionRequest>, JsonRejection>,
) -> Result<Json<CommandResponse>, ApiError> {
    let id = dto::identity(&path.map_err(|_| ApiError::invalid())?.0)?;
    let request = body.map_err(|_| ApiError::invalid())?.0.into_command(id)?;
    execute(state, request).await
}

async fn execute(
    state: AppState,
    request: prismlab_application::CommandRequest,
) -> Result<Json<CommandResponse>, ApiError> {
    let credential = state.token.clone();
    state
        .inspect(move |owned| {
            let command_id = request.id.clone();
            let task_id = request.task_id.clone();
            if owned.state()?.pending_handoff.is_some() {
                return Err(prismlab_collaboration::CollaborationError::CoordinatorLocked.into());
            }
            let coordinator = owned.state()?.coordinator.map(|c| c.instance_id);
            let result =
                owned
                    .application
                    .execute_with_coordinator(&credential, request, coordinator)?;
            Ok(Json(CommandResponse {
                command_id,
                committed_version: result.version.to_string(),
                task: dto::task_detail(owned, &task_id)?,
            }))
        })
        .await
}

async fn audit(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Page<Audit>>, ApiError> {
    let id = dto::identity(&path.map_err(|_| ApiError::invalid())?.0)?;
    let (after, limit) = query.map_err(|_| ApiError::invalid())?.0.validate()?;
    let after = after.as_deref().map(dto::decimal).transpose()?;
    state
        .inspect(move |owned| {
            let page = owned.application.audit_page(&id, after, limit)?;
            Ok(Json(Page {
                items: page
                    .items
                    .into_iter()
                    .map(|item| Audit {
                        sequence: item.sequence.to_string(),
                        command_id: item.command_id,
                        operation: item.operation,
                        version: item.version.to_string(),
                    })
                    .collect(),
                next_after: page.next_after.map(|value| value.to_string()),
            }))
        })
        .await
}

async fn sessions(
    State(state): State<AppState>,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Page<SessionSummary>>, ApiError> {
    let (after, limit) = query.map_err(|_| ApiError::invalid())?.0.validate()?;
    state
        .inspect(move |owned| {
            let page = owned.application.session_page(after.as_deref(), limit)?;
            let lab = owned.state()?;
            let items = page
                .items
                .iter()
                .map(|record| {
                    let observation = owned
                        .conversation
                        .attempt_observation(&record.current_attempt().id)?;
                    Ok(SessionSummary::new(
                        record,
                        observation,
                        lab.session_startup_failures
                            .get(&record.session_id)
                            .cloned(),
                    ))
                })
                .collect::<Result<_, ApiError>>()?;
            Ok(Json(Page {
                items,
                next_after: page.next_after,
            }))
        })
        .await
}
