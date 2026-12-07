//! Browser-confirmed, conversation-local execution governance.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{
        Path, State,
        rejection::{JsonRejection, PathRejection},
    },
    routing::{get, post, put},
};
use prismlab_application::{
    DispatchRuleDefinition, DispatchSelection, RunSideEffectCheckInput, RunTerminalState,
    SideEffectConclusion, TaskExecutionPolicyInput,
};
use prismlab_collaboration::GovernedDispatchRequest;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    dto::{self, CommandResponse},
    error::ApiError,
    projects::Projects,
    server::AppState,
};

pub(crate) fn project_routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/dispatch-rules", get(rules))
        .route(
            "/api/v1/projects/{project}/rule-enforcement",
            get(enforcement).put(set_enforcement),
        )
        .route(
            "/api/v1/projects/{project}/dispatch-rules/{rule}",
            put(put_rule),
        )
}

async fn enforcement(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(|owner| {
            let state = owner.state()?;
            Ok(Json(
                json!({"version":state.version.to_string(),"enabled":state.require_dispatch_rule}),
            ))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnforcementInput {
    command_id: String,
    expected_version: String,
    enabled: bool,
}
async fn set_enforcement(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<EnforcementInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let expected = dto::decimal(&body.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.set_rule_enforcement(&body.command_id, expected, body.enabled)?;
            let state = owner.state()?;
            Ok(Json(
                json!({"version":state.version.to_string(),"enabled":state.require_dispatch_rule}),
            ))
        })
        .await
}

/// Project task-records forwarding supplies the selected conversation's state.
/// The original /api/v1/tasks entry point remains the default conversation.
pub(crate) fn task_routes() -> Router<AppState> {
    Router::new()
        .route("/tasks/{id}/execution-policy", get(policy).post(set_policy))
        .route("/tasks/{id}/dispatch-preview", post(preview))
        .route("/tasks/{id}/dispatch-by-rule", post(dispatch))
        .route(
            "/tasks/{id}/runs/{run}/side-effect-checks",
            get(side_effect_checks).post(record_side_effect_check),
        )
        .route(
            "/tasks/{id}/authorizations/{authorization}/revoke",
            post(revoke),
        )
}

async fn rules(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&project)?;
    manager
        .project(&project)?
        .inspect(|owner| Ok(Json(json!({"items":owner.application.dispatch_rules()?}))))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleInput {
    command_id: String,
    expected_version: String,
    definition: DispatchRuleDefinition,
}

async fn put_rule(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<RuleInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, rule) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&project)?;
    dto::identity(&rule)?;
    dto::identity(&body.command_id)?;
    let expected = dto::decimal(&body.expected_version)?;
    body.definition.validate()?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.put_dispatch_rule(
                &body.command_id,
                &rule,
                expected,
                body.definition,
            )?)))
        })
        .await
}

async fn policy(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let task = dto::identity(&path.map_err(|_| ApiError::invalid())?.0)?;
    state
        .inspect(move |owner| Ok(Json(json!(owner.application.task_execution_policy(&task)?))))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyInput {
    command_id: String,
    expected_version: String,
    expected_policy_version: String,
    policy: TaskExecutionPolicyInput,
}

async fn set_policy(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<PolicyInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let task = dto::identity(&path.map_err(|_| ApiError::invalid())?.0)?;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&body.command_id)?;
    let expected = dto::decimal(&body.expected_version)?;
    let policy_version = dto::decimal(&body.expected_policy_version)?;
    body.policy.validate()?;
    if let Some(reference) = &body.policy.rule_ref {
        dto::decimal(&reference.version)?;
    }
    state
        .inspect(move |owner| {
            let receipt = owner.set_execution_policy(
                &body.command_id,
                &task,
                expected,
                policy_version,
                body.policy,
            )?;
            Ok(Json(json!({
                "command_id":body.command_id,
                "committed_version":receipt.version.to_string(),
                "policy":receipt.policy,
                "task":dto::task_detail(owner, &task)?,
            })))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewInput {
    revision: u32,
    instance_id: Option<String>,
}

async fn preview(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<PreviewInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let task = dto::identity(&path.map_err(|_| ApiError::invalid())?.0)?;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    if body.revision == 0 {
        return Err(ApiError::invalid());
    }
    if let Some(instance) = &body.instance_id {
        dto::identity(instance)?;
    }
    state
        .inspect(move |owner| {
            Ok(Json(json!(owner.dispatch_rule_preview(
                task.as_str(),
                body.revision,
                body.instance_id.as_deref(),
            )?)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DispatchInput {
    command_id: String,
    expected_version: String,
    revision: u32,
    reason: String,
    expected_selection: DispatchSelection,
    side_effect_check_id: Option<String>,
    #[serde(default)]
    resource_selection: Option<String>,
    #[serde(default)]
    resources: Vec<String>,
    #[serde(default)]
    resource_reasons: std::collections::BTreeMap<String, String>,
}

pub(crate) fn validate_selection(selection: &DispatchSelection) -> Result<(), ApiError> {
    selection.validate()?;
    dto::decimal(&selection.policy_version)?;
    dto::decimal(&selection.instance.version)?;
    if let Some(reference) = &selection.rule_ref {
        dto::decimal(&reference.version)?;
    }
    Ok(())
}

async fn dispatch(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<DispatchInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let task = dto::identity(&path.map_err(|_| ApiError::invalid())?.0)?;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&body.command_id)?;
    if body.revision == 0 || !dto::text_valid(&body.reason) {
        return Err(ApiError::invalid());
    }
    validate_selection(&body.expected_selection)?;
    if let Some(check) = &body.side_effect_check_id {
        dto::identity(check)?;
    }
    let request = GovernedDispatchRequest {
        task_id: task.as_str().into(),
        expected_version: dto::decimal(&body.expected_version)?,
        revision: body.revision,
        reason: body.reason,
        expected_selection: body.expected_selection,
        side_effect_check_id: body.side_effect_check_id,
    };
    state
        .inspect(move |owner| {
            let receipt = owner.dispatch_task_by_rule_with_resources(
                &body.command_id,
                request,
                prismlab_collaboration::DispatchResources {
                    resource_selection: body.resource_selection,
                    resources: body.resources,
                    resource_reasons: body.resource_reasons,
                },
            )?;
            Ok(Json(json!({
                "command_id":body.command_id,
                "committed_version":receipt.version.to_string(),
                "run_id":receipt.run_id,
                "task":dto::task_detail(owner, &task)?,
            })))
        })
        .await
}

async fn side_effect_checks(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (task, run) = path.map_err(|_| ApiError::invalid())?.0;
    let task = dto::identity(&task)?;
    dto::identity(&run)?;
    state
        .inspect(move |owner| {
            Ok(Json(
                json!({"items":owner.application.run_side_effect_checks(&task, &run)?}),
            ))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SideEffectInput {
    command_id: String,
    expected_version: String,
    check_id: String,
    observed_terminal_state: RunTerminalState,
    conclusion: SideEffectConclusion,
    evidence: Vec<String>,
}

async fn record_side_effect_check(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<SideEffectInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (task, run) = path.map_err(|_| ApiError::invalid())?.0;
    let task = dto::identity(&task)?;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&body.command_id)?;
    let expected = dto::decimal(&body.expected_version)?;
    let check = RunSideEffectCheckInput {
        check_id: body.check_id,
        run_id: run,
        observed_terminal_state: body.observed_terminal_state,
        conclusion: body.conclusion,
        evidence: body.evidence,
    };
    check.validate()?;
    state
        .inspect(move |owner| {
            let receipt =
                owner.record_side_effect_check(&body.command_id, &task, expected, check)?;
            Ok(Json(json!({
                "command_id":body.command_id,
                "committed_version":receipt.version.to_string(),
                "check":receipt.check,
                "task":dto::task_detail(owner, &task)?,
            })))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeInput {
    command_id: String,
    expected_version: String,
    reason: String,
}

async fn revoke(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<RevokeInput>, JsonRejection>,
) -> Result<Json<CommandResponse>, ApiError> {
    let (task, authorization) = path.map_err(|_| ApiError::invalid())?.0;
    let task = dto::identity(&task)?;
    dto::identity(&authorization)?;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&body.command_id)?;
    let expected = dto::decimal(&body.expected_version)?;
    if !dto::text_valid(&body.reason) {
        return Err(ApiError::invalid());
    }
    state
        .inspect(move |owner| {
            let version = owner.revoke_execution_authorization(
                &body.command_id,
                &task,
                expected,
                &authorization,
                &body.reason,
            )?;
            Ok(Json(CommandResponse {
                command_id: body.command_id,
                committed_version: version.to_string(),
                task: dto::task_detail(owner, &task)?,
            }))
        })
        .await
}
