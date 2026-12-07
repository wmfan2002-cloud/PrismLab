//! User decisions for existing tasks. Runtime facts remain adapter-only.

use axum::{
    Json,
    extract::{
        Path, State,
        rejection::{JsonRejection, PathRejection},
    },
};
use prismlab_application::{Assessment, ReviewResult, Source, Verdict};
use prismlab_collaboration::{TaskDispatchRequest, TaskReviewRequest, TaskRevisionRequest};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    dto::{self, CommandResponse},
    error::ApiError,
    server::AppState,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DispatchInput {
    command_id: String,
    expected_version: String,
    revision: u32,
    instance_id: String,
    reason: String,
    #[serde(default)]
    expected_configuration: Option<prismlab_collaboration::ConfigurationExpectation>,
    #[serde(default)]
    resource_selection: Option<String>,
    #[serde(default)]
    resources: Vec<String>,
    #[serde(default)]
    resource_reasons: std::collections::BTreeMap<String, String>,
}

pub(crate) async fn dispatch(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<DispatchInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let task = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let task_id = dto::identity(&task)?;
    dto::identity(&body.command_id)?;
    dto::identity(&body.instance_id)?;
    if body.revision == 0 || !dto::text_valid(&body.reason) {
        return Err(ApiError::invalid());
    }
    let request = TaskDispatchRequest {
        task_id: task,
        expected_version: dto::decimal(&body.expected_version)?,
        revision: body.revision,
        instance_id: body.instance_id,
        reason: body.reason,
    };
    state
        .inspect(move |owner| {
            let receipt = owner.dispatch_task_configured_with_resources(
                &body.command_id,
                request,
                body.expected_configuration,
                prismlab_collaboration::DispatchResources {
                    resource_selection: body.resource_selection,
                    resources: body.resources,
                    resource_reasons: body.resource_reasons,
                },
            )?;
            let task = dto::task_detail(owner, &task_id)?;
            Ok(Json(json!({
                "command_id":body.command_id,
                "committed_version":receipt.version.to_string(),
                "run_id":receipt.run_id,
                "task":task,
            })))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReviewInput {
    command_id: String,
    expected_version: String,
    revision: u32,
    submission_id: String,
    outcome: Outcome,
    rationale: String,
    assessments: Vec<AssessmentInput>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Accepted,
    NeedsEvidence,
    Rework,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssessmentInput {
    criterion_index: usize,
    verdict: VerdictInput,
    evidence: Vec<EvidenceInput>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum VerdictInput {
    Satisfied,
    NotSatisfied,
    Uncertain,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceInput {
    source: SourceInput,
    detail: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum SourceInput {
    ExecutorReport,
    LabObservation,
    UserConfirmation,
}

impl ReviewInput {
    fn into_request(self, task: String) -> Result<(String, TaskReviewRequest), ApiError> {
        dto::identity(&self.command_id)?;
        dto::identity(&self.submission_id)?;
        if self.revision == 0 || !dto::text_valid(&self.rationale) || self.assessments.len() > 100 {
            return Err(ApiError::invalid());
        }
        let assessments = self
            .assessments
            .into_iter()
            .map(|assessment| {
                if assessment.evidence.len() > 100 {
                    return Err(ApiError::invalid());
                }
                let evidence = assessment
                    .evidence
                    .into_iter()
                    .map(|evidence| {
                        if !dto::text_valid(&evidence.detail) {
                            return Err(ApiError::invalid());
                        }
                        Ok((
                            match evidence.source {
                                SourceInput::ExecutorReport => Source::ExecutorReport,
                                SourceInput::LabObservation => Source::LabObservation,
                                SourceInput::UserConfirmation => Source::UserConfirmation,
                            },
                            evidence.detail,
                        ))
                    })
                    .collect::<Result<Vec<_>, ApiError>>()?;
                Ok(Assessment {
                    criterion_index: assessment.criterion_index,
                    verdict: match assessment.verdict {
                        VerdictInput::Satisfied => Verdict::Satisfied,
                        VerdictInput::NotSatisfied => Verdict::NotSatisfied,
                        VerdictInput::Uncertain => Verdict::Uncertain,
                    },
                    evidence,
                })
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        Ok((
            self.command_id,
            TaskReviewRequest {
                task_id: task,
                expected_version: dto::decimal(&self.expected_version)?,
                revision: self.revision,
                submission_id: self.submission_id,
                outcome: match self.outcome {
                    Outcome::Accepted => ReviewResult::Accepted,
                    Outcome::NeedsEvidence => ReviewResult::NeedsEvidence,
                    Outcome::Rework => ReviewResult::Rework,
                },
                rationale: self.rationale,
                assessments,
            },
        ))
    }
}

pub(crate) async fn review(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<ReviewInput>, JsonRejection>,
) -> Result<Json<CommandResponse>, ApiError> {
    let task = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let task_id = dto::identity(&task)?;
    let (command_id, request) = body.into_request(task)?;
    state
        .inspect(move |owner| {
            let version = owner.review_task(&command_id, &request)?;
            Ok(Json(CommandResponse {
                command_id,
                committed_version: version.to_string(),
                task: dto::task_detail(owner, &task_id)?,
            }))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RevisionInput {
    command_id: String,
    expected_version: String,
    revision: u32,
    run_id: String,
    reason: String,
}

pub(crate) async fn deliver_revision(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<RevisionInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let task = path.map_err(|_| ApiError::invalid())?.0;
    let task_id = dto::identity(&task)?;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&body.command_id)?;
    dto::identity(&body.run_id)?;
    if body.revision == 0 || !dto::text_valid(&body.reason) {
        return Err(ApiError::invalid());
    }
    let request = TaskRevisionRequest {
        task_id: task,
        expected_version: dto::decimal(&body.expected_version)?,
        revision: body.revision,
        run_id: body.run_id,
        reason: body.reason,
    };
    state
        .inspect(move |owner| {
            let receipt = owner.deliver_revision(&body.command_id, request)?;
            Ok(Json(
                json!({"command_id":body.command_id,"committed_version":receipt.version.to_string(),
            "run_id":receipt.run_id,"task":dto::task_detail(owner,&task_id)?}),
            ))
        })
        .await
}

#[cfg(test)]
#[path = "tests/task_workflow_input.rs"]
mod tests;
