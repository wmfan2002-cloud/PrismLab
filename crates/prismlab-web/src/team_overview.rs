//! User-only team metadata. No team is opened and no chat or log is projected.
use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, State, rejection::PathRejection},
    routing::get,
};
use prismlab_application::{SnapshotInstance, TaskView};
use prismlab_collaboration::{
    AgentInstance, AgentRuntime, LabControl, LabState, ProjectController,
};
use prismlab_domain::{Task, TaskStatus};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    agents::AgentDirectory,
    conversations::summary,
    dto,
    error::ApiError,
    projects::{Projects, pending_approval, project_value, read_project},
};

const WORK_LIMIT: usize = 6;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route("/api/v1/projects/{project}/team-overview", get(overview))
}

#[derive(Serialize)]
struct TeamOverview {
    project_id: String,
    items: Vec<TeamSummary>,
}

#[derive(Serialize)]
struct TeamSummary {
    #[serde(flatten)]
    summary: Value,
    detail: Option<TeamDetail>,
}

#[derive(Serialize)]
struct TeamDetail {
    coordinator: Option<TeamMember>,
    collaborators: Vec<TeamMember>,
    execution_active: bool,
    total_tasks: usize,
    task_counts: BTreeMap<WorkStatus, usize>,
    attention: Attention,
    work: Vec<Work>,
    work_total: usize,
}

#[derive(Serialize)]
struct TeamMember {
    instance_id: String,
    version: String,
    label: String,
    runtime: String,
    runtime_label: String,
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    configured_model: Option<String>,
    /// Captured under the owner lock; used only for the unlocked model lookup.
    #[serde(skip)]
    model_instance: AgentInstance,
    #[serde(skip)]
    retain: bool,
    #[serde(skip)]
    supports_mode: bool,
    #[serde(skip)]
    available: Option<bool>,
}

#[derive(Serialize)]
struct Attention {
    questions: usize,
    approvals: usize,
    recoveries: usize,
    question_ids: Vec<String>,
    approval_ids: Vec<String>,
}

#[derive(Serialize)]
struct Work {
    task_id: String,
    title: String,
    status: WorkStatus,
    assignment: Option<Assignment>,
}

#[derive(Serialize)]
struct Assignment {
    instance_id: String,
    label: String,
    runtime: String,
    runtime_label: String,
}

/// Declaration order is the promised work priority, not the Task state machine.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum WorkStatus {
    AwaitingReview,
    NeedsAttention,
    Running,
    AwaitingAuthorization,
    PendingExecution,
    Paused,
    Completed,
    Cancelled,
}

impl WorkStatus {
    const ALL: [Self; 8] = [
        Self::AwaitingReview,
        Self::NeedsAttention,
        Self::Running,
        Self::AwaitingAuthorization,
        Self::PendingExecution,
        Self::Paused,
        Self::Completed,
        Self::Cancelled,
    ];

    fn unfinished(self) -> bool {
        !matches!(self, Self::Completed | Self::Cancelled)
    }
}

impl From<TaskStatus> for WorkStatus {
    fn from(value: TaskStatus) -> Self {
        match value {
            TaskStatus::AwaitingReview => Self::AwaitingReview,
            TaskStatus::NeedsAttention => Self::NeedsAttention,
            TaskStatus::Running => Self::Running,
            TaskStatus::AwaitingAuthorization => Self::AwaitingAuthorization,
            TaskStatus::PendingExecution => Self::PendingExecution,
            TaskStatus::Paused => Self::Paused,
            TaskStatus::Completed => Self::Completed,
            TaskStatus::Cancelled => Self::Cancelled,
        }
    }
}

async fn overview(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<TeamOverview>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&project)?;
    let manager_for_read = manager.clone();
    let project_for_read = project.clone();
    let (registration, conversations) = tokio::task::spawn_blocking(move || {
        let (registration, conversations) = {
            let registry = manager_for_read
                .registry
                .lock()
                .map_err(|_| ApiError::storage())?;
            (
                registry.project(&project_for_read)?,
                registry.conversations(&project_for_read)?,
            )
        };
        let mut closed_value: Option<Value> = None;
        let mut reads = Vec::with_capacity(conversations.len());
        for conversation in conversations {
            // Resolving the primary conversation also takes its owner lock.
            let opened = manager_for_read
                .opened_conversation(&project_for_read, &conversation.conversation_id)?;
            let closed = if opened.is_none() {
                let value = match &closed_value {
                    Some(value) => value.clone(),
                    None => {
                        let value = project_value(&registration, None)?;
                        closed_value = Some(value.clone());
                        value
                    }
                };
                Some((
                    value,
                    crate::conversations::closed_updated_at_ms(&registration, &conversation),
                ))
            } else {
                None
            };
            reads.push((conversation, opened, closed));
        }
        Ok::<_, ApiError>((registration, reads))
    })
    .await
    .map_err(|_| ApiError::storage())??;
    let mut items = Vec::with_capacity(conversations.len());
    for (conversation, opened, closed) in conversations {
        let (value, detail, updated_at_ms) = match opened {
            Some(state) => {
                let agents = manager.agents.clone();
                let (value, mut detail, runtime_registration, availability, updated_at_ms) =
                    read_project(state, move |owner| {
                        Ok((
                            open_summary_value(owner)?,
                            team_detail(owner, &agents)?,
                            owner.runtime_registration(),
                            owner.detached_availability(),
                            crate::conversations::conversation_updated_at_ms(owner),
                        ))
                    })
                    .await?;
                let agents = manager.agents.clone();
                // read_project has released the owner before any discovery or
                // native model configuration is read, even on a cold cache.
                let detail = tokio::task::spawn_blocking(move || {
                    detail.collaborators.retain(|member| {
                        member.retain
                            || (member.supports_mode
                                && member.available.unwrap_or_else(|| {
                                    availability.as_ref().is_some_and(|read| {
                                        read(&member.model_instance).availability == "available"
                                    })
                                }))
                    });
                    for member in detail
                        .coordinator
                        .iter_mut()
                        .chain(detail.collaborators.iter_mut())
                    {
                        member.configured_model = crate::models::configured_model_for_snapshot(
                            &agents,
                            &runtime_registration,
                            &member.model_instance,
                            member.configured_model.take(),
                        );
                    }
                    detail
                })
                .await
                .map_err(|_| ApiError::storage())?;
                (value, Some(detail), updated_at_ms)
            }
            None => {
                let (value, updated_at_ms) = closed.ok_or_else(ApiError::storage)?;
                (value, None, updated_at_ms)
            }
        };
        items.push(TeamSummary {
            summary: summary(&registration, &conversation, value, updated_at_ms),
            detail,
        });
    }
    Ok(Json(TeamOverview {
        project_id: project,
        items,
    }))
}

/// Only the fields consumed by conversation summaries. Computing a complete
/// project view here would also read flags and the primary-conversation file.
fn open_summary_value(owner: &ProjectController) -> Result<Value, ApiError> {
    let state = owner.state_shared()?;
    let status = if state.control == LabControl::Paused {
        "paused"
    } else if owner.active() {
        "running"
    } else if !owner.conversation.active_turns()?.is_empty() {
        "needs_attention"
    } else {
        "idle"
    };
    let mut value = json!({"open":true,"status":status});
    if let Some(instance) = state
        .coordinator
        .as_ref()
        .and_then(|coordinator| state.instances.get(&coordinator.instance_id))
    {
        value["coordinator_runtime"] = json!(instance.runtime.as_str());
        value["coordinator_label"] = json!(instance.label);
    }
    Ok(value)
}

fn member(
    owner: &ProjectController,
    instance: &AgentInstance,
    agents: &AgentDirectory,
) -> TeamMember {
    TeamMember {
        instance_id: instance.instance_id.clone(),
        version: instance.version.to_string(),
        label: instance.label.clone(),
        runtime: instance.runtime.as_str().into(),
        runtime_label: agents.display_name(&instance.runtime),
        model: instance.model.clone(),
        configured_model: owner
            .instance_native_model_options(instance)
            .and_then(|menu| menu.current)
            .filter(|model| !model.trim().is_empty()),
        model_instance: instance.clone(),
        retain: false,
        supports_mode: false,
        available: None,
    }
}

fn team_detail(owner: &ProjectController, agents: &AgentDirectory) -> Result<TeamDetail, ApiError> {
    let state = owner.state_shared()?;
    let selected = |id: &str| state.instances.get(id).ok_or_else(ApiError::storage);
    let coordinator = state
        .coordinator
        .as_ref()
        .map(|coordinator| {
            selected(&coordinator.instance_id).map(|instance| member(owner, instance, agents))
        })
        .transpose()?;
    // The roster the coordinator can delegate to: the user's selection, or
    // with none, every assistant of the conversation that can run now.
    let detached = owner.detached_availability().is_some();
    let collaborators = owner
        .team_member_candidates()?
        .into_iter()
        .map(|(instance, supports_mode, retain)| {
            let mut member = member(owner, &instance, agents);
            member.retain = retain;
            member.supports_mode = supports_mode;
            member.available = (!detached && !retain && supports_mode)
                .then(|| owner.availability(&instance).availability == "available");
            member
        })
        .collect();
    let mut task_counts = WorkStatus::ALL
        .into_iter()
        .map(|status| (status, 0))
        .collect::<BTreeMap<_, _>>();
    let mut total_tasks = 0;
    let mut work_total = 0;
    let mut candidates: Vec<TaskView> = vec![];
    let mut after = None;
    loop {
        let page = owner.application.task_page(after.as_deref(), 256)?;
        after = page.next_after;
        for view in page.items {
            let status = WorkStatus::from(view.task.status());
            total_tasks += 1;
            *task_counts.get_mut(&status).ok_or_else(ApiError::storage)? += 1;
            if status.unfinished() {
                work_total += 1;
                candidates.push(view);
                candidates.sort_by(|a, b| {
                    WorkStatus::from(a.task.status())
                        .cmp(&WorkStatus::from(b.task.status()))
                        .then_with(|| a.task.id().as_str().cmp(b.task.id().as_str()))
                });
                candidates.truncate(WORK_LIMIT);
            }
        }
        if after.is_none() {
            break;
        }
    }
    let work = candidates
        .into_iter()
        .map(|view| {
            Ok(Work {
                task_id: view.task.id().as_str().into(),
                title: view.task.current_revision().requirements.goal().into(),
                status: view.task.status().into(),
                assignment: assignment(owner, &state, &view.task, agents)?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    // Identity and count come from the same pending projection. Replacing a
    // request without changing the count must still reach the user's notices.
    let question_ids = owner
        .pending_questions()?
        .into_iter()
        .map(|question| question.id)
        .collect::<Vec<_>>();
    let approval_ids = state
        .approvals
        .values()
        .filter(|approval| pending_approval(approval))
        .map(|approval| approval.id.clone())
        .collect::<Vec<_>>();
    Ok(TeamDetail {
        coordinator,
        collaborators,
        execution_active: owner.active(),
        total_tasks,
        task_counts,
        attention: Attention {
            questions: question_ids.len(),
            approvals: approval_ids.len(),
            recoveries: owner.recovery_items()?.len(),
            question_ids,
            approval_ids,
        },
        work,
        work_total,
    })
}

fn assignment(
    owner: &ProjectController,
    state: &LabState,
    task: &Task,
    agents: &AgentDirectory,
) -> Result<Option<Assignment>, ApiError> {
    let Some(run) = task.runs().last() else {
        return Ok(None);
    };
    let frozen: Option<SnapshotInstance> = if let Some(grant) = owner
        .application
        .run_dispatch_selection(task.id(), run.id.as_str())?
    {
        Some(grant.approval.selection.instance)
    } else {
        owner
            .application
            .execution_grant(task.id(), run.authorization_id.as_str())?
            .map(|snapshot| snapshot.instance)
    };
    let value = match frozen {
        Some(instance) => {
            if instance.instance_id != run.instance_id.as_str() {
                return Err(ApiError::storage());
            }
            let runtime = AgentRuntime::parse(&instance.runtime).ok_or_else(ApiError::storage)?;
            Assignment {
                instance_id: instance.instance_id,
                label: instance.label,
                runtime: instance.runtime,
                runtime_label: agents.display_name(&runtime),
            }
        }
        None => {
            let instance = state
                .instances
                .get(run.instance_id.as_str())
                .ok_or_else(ApiError::storage)?;
            Assignment {
                instance_id: instance.instance_id.clone(),
                label: instance.label.clone(),
                runtime: instance.runtime.as_str().into(),
                runtime_label: agents.display_name(&instance.runtime),
            }
        }
    };
    Ok(Some(value))
}
