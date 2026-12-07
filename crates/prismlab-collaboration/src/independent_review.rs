//! Optional advisory reviews use ordinary Tasks and their existing execution,
//! submission and feedback contracts. Source acceptance remains unchanged.
use std::collections::BTreeSet;

use prismlab_application::{Command, CommandRequest, DispatchRuleRef, MaterialRef, Requirements};
use prismlab_domain::{TaskControl, TaskId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    CollaborationError as E, ControlBinding, MessageAuthor, ProjectController, WorkerAssignment,
    app_error, fresh_id,
    store::{decode, encode},
    valid_id, valid_text,
};

const SETTING: &str = "independent_review_setting";
const REQUEST: &str = "independent_review_request";
const COMMAND: &str = "independent_review_command";
const BINDING: &str = "independent_review_task";
const SOURCE: &str = "independent_review_source";
const REPORT: &str = "independent_review_report";
const REPORT_COMMAND: &str = "independent_review_report_command";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum IndependentReviewActor {
    User,
    Coordinator { instance_id: String },
    Executor { instance_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependentReviewSetting {
    pub version: String,
    pub enabled: bool,
    pub reviewer_instance_id: Option<String>,
    pub changed_by: Option<IndependentReviewActor>,
    pub changed_at_ms: Option<String>,
    pub change_note: String,
}
impl Default for IndependentReviewSetting {
    fn default() -> Self {
        Self {
            version: "0".into(),
            enabled: false,
            reviewer_instance_id: None,
            changed_by: None,
            changed_at_ms: None,
            change_note: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndependentReviewSettingWrite {
    pub task_id: String,
    pub expected_task_version: String,
    pub expected_setting_version: String,
    pub enabled: bool,
    pub reviewer_instance_id: Option<String>,
    #[serde(default)]
    pub change_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndependentReviewRequestWrite {
    pub task_id: String,
    pub expected_task_version: String,
    pub expected_setting_version: String,
    pub revision: u32,
    pub submission_id: String,
    #[serde(default)]
    pub rule_ref: Option<DispatchRuleRef>,
    #[serde(default)]
    pub rule_exception: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependentReviewSource {
    pub task_id: String,
    pub task_version: String,
    pub revision: u32,
    pub submission_id: String,
    pub run_id: String,
    pub instance_id: String,
    pub coordinator_id: Option<String>,
    pub requirements: Requirements,
    pub summary: String,
    pub artifacts: Vec<String>,
    pub checks: Vec<String>,
    pub remaining_work: Vec<String>,
    pub outcome: String,
    pub materials: Vec<MaterialRef>,
    pub material_details: Vec<IndependentReviewMaterial>,
    pub implementation_instances: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependentReviewMaterial {
    pub material: MaterialRef,
    pub title: String,
    pub kind: String,
    pub use_as: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependentReviewRequest {
    pub id: String,
    pub command_id: String,
    pub source: IndependentReviewSource,
    pub reviewer_instance_id: String,
    pub setting_version: String,
    pub review_task_id: String,
    pub requested_by: IndependentReviewActor,
    pub requested_at_ms: String,
    pub receiver_coordinator_id: Option<String>,
    pub creation_command: String,
    pub rule_ref: Option<DispatchRuleRef>,
    pub rule_exception: bool,
    pub creation_result: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndependentReviewRecommendation {
    Accept,
    NeedsEvidence,
    Rework,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndependentReviewSeverity {
    Critical,
    Major,
    Minor,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndependentReviewFinding {
    pub severity: IndependentReviewSeverity,
    pub issue: String,
    pub evidence: Vec<String>,
    pub suggestion: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndependentReviewReportWrite {
    pub review_id: String,
    pub recommendation: IndependentReviewRecommendation,
    pub summary: String,
    pub findings: Vec<IndependentReviewFinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndependentReviewReport {
    pub command_id: String,
    pub review_id: String,
    pub reviewer_instance_id: String,
    pub review_run_id: String,
    pub review_revision: u32,
    pub reported_at_ms: String,
    pub source_turn_id: String,
    pub recommendation: IndependentReviewRecommendation,
    pub summary: String,
    pub findings: Vec<IndependentReviewFinding>,
    pub submission_id: Option<String>,
    pub submission_result: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndependentReviewerCandidate {
    pub instance_id: String,
    pub label: String,
    pub runtime: String,
    pub eligible: bool,
    pub available: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndependentReviewItem {
    pub request: IndependentReviewRequest,
    pub target_current: bool,
    pub reviewer_independent: bool,
    pub review_task_version: Option<String>,
    pub review_task_status: Option<String>,
    pub creation_state: String,
    pub hold_reason: Option<String>,
    pub report: Option<IndependentReviewReport>,
    pub report_applied: bool,
    pub reports: Vec<IndependentReviewReport>,
    pub applied_report_commands: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IndependentReviews {
    pub task_id: String,
    pub task_version: String,
    pub control: String,
    pub revision: u32,
    pub current_submission_id: Option<String>,
    pub setting: IndependentReviewSetting,
    pub candidates: Vec<IndependentReviewerCandidate>,
    pub items: Vec<IndependentReviewItem>,
    pub total: usize,
    pub next_after: Option<String>,
    pub is_review_task: bool,
    pub source_review_id: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ReviewCommand {
    Setting {
        canonical: String,
        setting: IndependentReviewSetting,
    },
    Request {
        canonical: String,
        review_id: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewDispatchArguments {
    instance_id: String,
    requirements: Requirements,
    inputs: Vec<MaterialRef>,
    origin_key: String,
}

fn number(value: &str, zero: bool) -> Result<u64, E> {
    let parsed = value.parse::<u64>().map_err(|_| E::InvalidInput)?;
    if (!zero && parsed == 0) || parsed.to_string() != value {
        return Err(E::InvalidInput);
    }
    Ok(parsed)
}
fn status(status: prismlab_domain::TaskStatus) -> String {
    use prismlab_domain::TaskStatus::*;
    match status {
        AwaitingAuthorization => "awaiting_authorization",
        PendingExecution => "pending_execution",
        Running => "running",
        AwaitingReview => "awaiting_review",
        Completed => "completed",
        NeedsAttention => "needs_attention",
        Paused => "paused",
        Cancelled => "cancelled",
    }
    .into()
}

impl ProjectController {
    fn independent_review_task(&self, task: &str) -> Result<prismlab_application::TaskView, E> {
        valid_id(task)?;
        self.application
            .task(&TaskId::new(task).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)
    }
    fn review_setting(&self, task: &str) -> Result<IndependentReviewSetting, E> {
        Ok(self
            .conversation
            .control_record(SETTING, task)?
            .unwrap_or_default())
    }
    fn review_binding(&self, task: &str) -> Result<Option<IndependentReviewRequest>, E> {
        let id: Option<String> = self.conversation.control_record(BINDING, task)?;
        id.map(|id| {
            self.conversation
                .control_record(REQUEST, &id)?
                .ok_or(E::CorruptStore)
        })
        .transpose()
    }
    fn review_actor(
        &self,
        coordinator: Option<&str>,
        source: &prismlab_application::TaskView,
    ) -> Result<IndependentReviewActor, E> {
        self.ensure_handoff_idle()?;
        if let Some(instance) = coordinator {
            if source
                .task
                .coordinator()
                .is_none_or(|owner| owner.as_str() != instance)
            {
                return Err(E::Forbidden);
            }
            Ok(IndependentReviewActor::Coordinator {
                instance_id: instance.into(),
            })
        } else {
            Ok(IndependentReviewActor::User)
        }
    }
    fn implementation_instances(source: &prismlab_domain::Task, revision: u32) -> BTreeSet<String> {
        let source_runs: BTreeSet<_> = source
            .submissions()
            .iter()
            .filter(|value| value.revision.get() == revision)
            .map(|value| value.run_id.as_str())
            .collect();
        source
            .runs()
            .iter()
            .filter(|run| {
                run.dispatched_revision.get() == revision
                    || run
                        .adopted_revisions
                        .iter()
                        .any(|value| value.get() == revision)
                    || source_runs.contains(run.id.as_str())
            })
            .map(|run| run.instance_id.as_str().to_owned())
            .collect()
    }
    fn source_current(&self, source: &IndependentReviewSource) -> Result<bool, E> {
        let task = self.independent_review_task(&source.task_id)?.task;
        Ok(task.control() != TaskControl::Cancelled
            && task.current_revision().number.get() == source.revision
            && task
                .current_review_candidate()
                .is_some_and(|value| value.id.as_str() == source.submission_id))
    }
    fn reviewer_independent(
        &self,
        source: &IndependentReviewSource,
        instance: &str,
    ) -> Result<bool, E> {
        Ok(!Self::implementation_instances(
            &self.independent_review_task(&source.task_id)?.task,
            source.revision,
        )
        .contains(instance))
    }
    fn eligible_reviewer(
        &self,
        task: &prismlab_application::TaskView,
        instance: &str,
    ) -> Result<(), E> {
        let state = self.state()?;
        if !self.in_team(&state, instance) {
            return Err(E::Forbidden);
        }
        if Self::implementation_instances(&task.task, task.task.current_revision().number.get())
            .contains(instance)
        {
            return Err(E::IndependentReviewNotIndependent);
        }
        Ok(())
    }
    fn review_item(&self, request: IndependentReviewRequest) -> Result<IndependentReviewItem, E> {
        let task = match self.independent_review_task(&request.review_task_id) {
            Ok(task) => Some(task),
            Err(E::NotFound) => None,
            Err(error) => return Err(error),
        };
        let report_ids: Vec<String> = self
            .conversation
            .control_record(REPORT, &request.id)?
            .unwrap_or_default();
        let reports = report_ids
            .into_iter()
            .map(|id| {
                self.conversation
                    .control_record::<(String, IndependentReviewReport)>(REPORT_COMMAND, &id)?
                    .map(|saved| saved.1)
                    .ok_or(E::CorruptStore)
            })
            .collect::<Result<Vec<_>, E>>()?;
        let applied_report_commands: Vec<_> = reports
            .iter()
            .filter(|report| {
                report.submission_id.as_ref().is_some_and(|id| {
                    task.as_ref().is_some_and(|task| {
                        task.task.submissions().iter().any(|submission| {
                            submission.id.as_str() == id
                                && submission.run_id.as_str() == report.review_run_id
                                && submission.revision.get() == report.review_revision
                        })
                    })
                })
            })
            .map(|report| report.command_id.clone())
            .collect();
        let report = reports.first().cloned();
        let report_applied = report
            .as_ref()
            .is_some_and(|report| applied_report_commands.contains(&report.command_id));
        let state = self.state()?;
        let creation_state = if task.is_some() {
            "saved".into()
        } else if self.independent_review_creation_source_stopped(&request)? {
            "creation_stopped".into()
        } else {
            request
                .creation_result
                .as_ref()
                .and_then(|result| result["approval_id"].as_str())
                .and_then(|id| state.approvals.get(id))
                .map(|approval| {
                    match approval.decision {
                        None => "awaiting_rule_exception",
                        Some(false) => "rule_exception_denied",
                        Some(true) => "rule_exception_approved",
                    }
                    .into()
                })
                .unwrap_or_else(|| "save_incomplete".into())
        };
        let hold_reason = self
            .independent_review_target_hold(&request, &request.reviewer_instance_id)?
            .map(str::to_owned);
        Ok(IndependentReviewItem {
            target_current: self.source_current(&request.source)?,
            reviewer_independent: self
                .reviewer_independent(&request.source, &request.reviewer_instance_id)?,
            review_task_version: task.as_ref().map(|task| task.version.to_string()),
            review_task_status: task.as_ref().map(|task| status(task.task.status())),
            creation_state,
            hold_reason,
            report,
            report_applied,
            reports,
            applied_report_commands,
            request,
        })
    }
    pub fn independent_reviews(
        &self,
        task: &str,
        after: Option<&str>,
    ) -> Result<IndependentReviews, E> {
        let source = self.independent_review_task(task)?;
        let binding = self.review_binding(task)?;
        let ids: Vec<String> = if let Some(request) = &binding {
            vec![request.id.clone()]
        } else {
            self.conversation
                .control_record(SOURCE, task)?
                .unwrap_or_default()
        };
        let total = ids.len();
        let start = after
            .map(|after| {
                ids.iter()
                    .position(|id| id == after)
                    .map(|value| value + 1)
                    .ok_or(E::InvalidInput)
            })
            .transpose()?
            .unwrap_or(0);
        let selected = ids
            .iter()
            .skip(start)
            .take(50)
            .map(|id| {
                self.conversation
                    .control_record(REQUEST, id)?
                    .ok_or(E::CorruptStore)
                    .and_then(|request| self.review_item(request))
            })
            .collect::<Result<Vec<_>, E>>()?;
        let next_after = (start + selected.len() < total)
            .then(|| selected.last().map(|item| item.request.id.clone()))
            .flatten();
        let contributors = Self::implementation_instances(
            &source.task,
            source.task.current_revision().number.get(),
        );
        let team = self.team()?;
        let candidates = team
            .members
            .into_iter()
            .map(|member| IndependentReviewerCandidate {
                eligible: !contributors.contains(&member.instance_id),
                reason: contributors
                    .contains(&member.instance_id)
                    .then(|| "参与过本修订的实现".into()),
                instance_id: member.instance_id,
                label: member.label,
                runtime: member.runtime,
                available: member.available,
            })
            .collect();
        let control = match source.task.control() {
            TaskControl::Active => "active",
            TaskControl::Paused => "paused",
            TaskControl::Cancelled => "cancelled",
        }
        .into();
        Ok(IndependentReviews {
            task_id: task.into(),
            task_version: source.version.to_string(),
            control,
            revision: source.task.current_revision().number.get(),
            current_submission_id: source
                .task
                .current_review_candidate()
                .map(|value| value.id.as_str().into()),
            setting: self.review_setting(task)?,
            candidates,
            items: selected,
            total,
            next_after,
            is_review_task: binding.is_some(),
            source_review_id: binding.map(|value| value.id),
        })
    }
    pub fn set_independent_review(
        &mut self,
        command: &str,
        request: IndependentReviewSettingWrite,
    ) -> Result<IndependentReviewSetting, E> {
        self.set_independent_review_as(command, request, None)
    }
    fn set_independent_review_as(
        &mut self,
        command: &str,
        request: IndependentReviewSettingWrite,
        coordinator: Option<&str>,
    ) -> Result<IndependentReviewSetting, E> {
        valid_id(command)?;
        let task = self.independent_review_task(&request.task_id)?;
        let actor = self.review_actor(coordinator, &task)?;
        let canonical = encode(&(&request, &actor))?;
        if let Some(saved) = self
            .conversation
            .control_record::<ReviewCommand>(COMMAND, command)?
        {
            return match saved {
                ReviewCommand::Setting {
                    canonical: previous,
                    setting,
                } if previous == canonical => Ok(setting),
                _ => Err(E::IdempotencyConflict),
            };
        }
        if task.version != number(&request.expected_task_version, false)? {
            return Err(E::VersionConflict);
        }
        if self.review_binding(&request.task_id)?.is_some()
            || task.task.control() == TaskControl::Cancelled
        {
            return Err(E::InvalidTransition);
        }
        if request.change_note.len() > 2048 || request.change_note.contains('\0') {
            return Err(E::InvalidInput);
        }
        if request.enabled {
            let instance = request
                .reviewer_instance_id
                .as_deref()
                .ok_or(E::InvalidInput)?;
            valid_id(instance)?;
            self.eligible_reviewer(&task, instance)?;
        } else if request.reviewer_instance_id.is_some() {
            return Err(E::InvalidInput);
        }
        let current = self.review_setting(&request.task_id)?;
        let expected = number(&request.expected_setting_version, true)?;
        if current.version != expected.to_string() {
            return Err(E::VersionConflict);
        }
        let setting = IndependentReviewSetting {
            version: expected.checked_add(1).ok_or(E::InvalidInput)?.to_string(),
            enabled: request.enabled,
            reviewer_instance_id: request.reviewer_instance_id,
            changed_by: Some(actor),
            changed_at_ms: Some(crate::materials::now_ms()?.to_string()),
            change_note: request.change_note,
        };
        let transaction = self
            .conversation
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved: Option<String> = transaction
            .query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![SETTING, request.task_id],
                |row| row.get(0),
            )
            .optional()?;
        let previous = saved
            .map(|saved| decode::<IndependentReviewSetting>(&saved))
            .transpose()?
            .unwrap_or_default();
        if previous.version != expected.to_string() {
            return Err(E::VersionConflict);
        }
        transaction.execute("INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record", params![SETTING, request.task_id, encode(&setting)?])?;
        transaction.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
            params![
                COMMAND,
                command,
                encode(&ReviewCommand::Setting {
                    canonical,
                    setting: setting.clone()
                })?
            ],
        )?;
        transaction.commit()?;
        Ok(setting)
    }
    fn capture_review_source(
        &self,
        request: &IndependentReviewRequestWrite,
    ) -> Result<IndependentReviewSource, E> {
        let task = self.independent_review_task(&request.task_id)?;
        if task.version != number(&request.expected_task_version, false)? {
            return Err(E::VersionConflict);
        }
        let submission = task
            .task
            .current_review_candidate()
            .filter(|submission| {
                submission.id.as_str() == request.submission_id
                    && submission.revision.get() == request.revision
            })
            .ok_or(E::InvalidTransition)?;
        if task.task.control() == TaskControl::Cancelled
            || task.task.current_revision().number.get() != request.revision
        {
            return Err(E::InvalidTransition);
        }
        let run = task
            .task
            .runs()
            .iter()
            .find(|run| run.id == submission.run_id)
            .ok_or(E::CorruptStore)?;
        let requirements = &task.task.current_revision().requirements;
        let fine_rules = self
            .application
            .task_fine_rules(task.task.id(), request.revision)
            .map_err(app_error)?;
        let inputs: BTreeSet<_> = self
            .application
            .material_input_group(task.task.id(), run.id.as_str(), request.revision)
            .map_err(app_error)?
            .map(|group| {
                group
                    .inputs
                    .into_iter()
                    .map(|input| MaterialRef {
                        material_id: input.material_id,
                        version: input.version,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut materials = inputs.clone();
        for produced in self
            .task_materials(&request.task_id)?
            .runs
            .into_iter()
            .filter(|value| value.run_id == run.id.as_str())
            .flat_map(|value| value.outputs)
            .filter(|value| {
                value
                    .origin
                    .as_ref()
                    .is_some_and(|origin| origin.revision == request.revision)
            })
        {
            materials.insert(MaterialRef {
                material_id: produced.material_id,
                version: produced.version,
            });
        }
        let materials: Vec<_> = materials.into_iter().collect();
        prismlab_application::validate_material_refs(&materials).map_err(app_error)?;
        let material_details = materials
            .iter()
            .map(|reference| {
                let view = self.material(&reference.material_id, Some(&reference.version))?;
                Ok(IndependentReviewMaterial {
                    material: reference.clone(),
                    title: view.title,
                    kind: view.kind,
                    use_as: if inputs.contains(reference) {
                        "source_input"
                    } else {
                        "source_output"
                    }
                    .into(),
                })
            })
            .collect::<Result<Vec<_>, E>>()?;
        Ok(IndependentReviewSource {
            task_id: request.task_id.clone(),
            task_version: task.version.to_string(),
            revision: request.revision,
            submission_id: submission.id.as_str().into(),
            run_id: run.id.as_str().into(),
            instance_id: run.instance_id.as_str().into(),
            coordinator_id: run.coordinator.as_ref().map(|value| value.as_str().into()),
            requirements: Requirements {
                goal: requirements.goal().into(),
                work_scope: requirements.work_scope().into(),
                deliverables: requirements.deliverables().to_vec(),
                acceptance_criteria: requirements.acceptance_criteria().to_vec(),
                fine_rules: Some(fine_rules),
            },
            summary: submission.content.summary().into(),
            artifacts: submission.content.artifacts().to_vec(),
            checks: submission.content.checks().to_vec(),
            remaining_work: submission.content.remaining_work().to_vec(),
            outcome: prismlab_application::ReportedOutcome::of(submission.content.outcome())
                .as_str()
                .into(),
            materials,
            material_details,
            implementation_instances: Self::implementation_instances(&task.task, request.revision)
                .into_iter()
                .collect(),
        })
    }
    fn review_requirements(request: &IndependentReviewRequest) -> Requirements {
        Requirements {
            goal: format!("独立审查：{}", request.source.requirements.goal.chars().take(160).collect::<String>()),
            work_scope: format!("只读审查源Task {}／r{}／submission {}／Run {}。用 lab_independent_reviews 读取固定目标、原标准与提交，lab_material_read 读取确切版本；不修改实现、不以当前文件替代快照。用 lab_independent_review_report 提交采用／补证据／返修建议，列明问题、证据、严重性及改法；源任务由绑定主控或用户通过 lab_review 验收。", request.source.task_id, request.source.revision, request.source.submission_id, request.source.run_id),
            deliverables: vec!["独立审查报告：结论建议、问题、证据、严重性与修改建议；准确指向原提交和资料版本。".into()],
            acceptance_criteria: vec!["审查的是指定submission和要求修订，核对原完成标准与证据，不采用后来的工作文件冒充固定版本。".into(), "明确列出发现的问题、证据、严重性和建议；缺证据时说明具体待补项。".into()],
            fine_rules: Some(prismlab_application::FineToolRules::TaskApproved { edit_roots: vec![], test_commands: vec![] }),
        }
    }

    /// Resolve the immutable authenticated source, shared by derived dispatch
    /// and the read-only proof that a pre-creation request was explicitly stopped.
    fn independent_review_dispatch_source(
        &self,
        request: &IndependentReviewRequest,
        coordinator: &str,
    ) -> Result<ControlBinding, E> {
        if !matches!(&request.requested_by, IndependentReviewActor::Coordinator { instance_id } if instance_id == coordinator)
        {
            return Err(E::Forbidden);
        }
        let (session, turn, name, arguments) = self
            .conversation
            .tool_request::<(String, String, String, Value)>(&request.command_id)?
            .ok_or(E::CorruptStore)?;
        if name != "lab_request_independent_review" {
            return Err(E::IdempotencyConflict);
        }
        let source = self.conversation.turn(&turn)?;
        if source.session_id != session
            || source.instance_id != coordinator
            || source.role != MessageAuthor::Coordinator
            || source.summary_only
        {
            return Err(E::Forbidden);
        }
        let source_write: IndependentReviewRequestWrite =
            serde_json::from_value(arguments).map_err(|_| E::CorruptStore)?;
        let original = self
            .conversation
            .control_record::<ReviewCommand>(COMMAND, &request.command_id)?
            .ok_or(E::CorruptStore)?;
        if !matches!(original, ReviewCommand::Request { canonical, review_id }
            if review_id == request.id && canonical == encode(&(&source_write, &request.requested_by))?)
        {
            return Err(E::IdempotencyConflict);
        }
        // Cross-check the fixed request even when its command is only an alias
        // for another request. A later native turn cannot supply a new source.
        if source_write.task_id != request.source.task_id
            || source_write.expected_task_version != request.source.task_version
            || source_write.expected_setting_version != request.setting_version
            || source_write.revision != request.source.revision
            || source_write.submission_id != request.source.submission_id
            || source_write.rule_ref.is_some()
            || source_write.rule_exception
        {
            return Err(E::IdempotencyConflict);
        }
        Ok(ControlBinding {
            session_id: session,
            attempt_id: source.attempt_id,
            turn_id: Some(turn),
        })
    }

    /// Call only after the Application has confirmed that this review Task is
    /// absent. Only the exact durable stop binding also rejected by coordinator
    /// admission retires its creation source; terminal turns and live-channel
    /// interruption flags alone cannot authorize a replacement request.
    fn independent_review_creation_source_stopped(
        &self,
        request: &IndependentReviewRequest,
    ) -> Result<bool, E> {
        let IndependentReviewActor::Coordinator { instance_id } = &request.requested_by else {
            return Ok(false);
        };
        let binding = self.independent_review_dispatch_source(request, instance_id)?;
        Ok(self
            .state()?
            .scoped_controls
            .values()
            .flatten()
            .any(|stopped| stopped == &binding))
    }

    /// A derived dispatch remains attached to the original authenticated bridge
    /// call. This journal records an internal operation, not a native tool event.
    fn begin_independent_review_dispatch_call(
        &mut self,
        request: &IndependentReviewRequest,
        coordinator: &str,
    ) -> Result<(Value, Option<Value>), E> {
        let binding = self.independent_review_dispatch_source(request, coordinator)?;
        let session = binding.session_id;
        let turn = binding.turn_id.ok_or(E::CorruptStore)?;
        let previous_arguments =
            self.saved_independent_review_dispatch_arguments(request, coordinator)?;
        let dispatch_arguments = match self
            .conversation
            .tool_request::<(String, String, String, Value)>(&request.creation_command)?
        {
            Some((saved_session, saved_turn, saved_name, saved_arguments)) => {
                if saved_session != session || saved_turn != turn || saved_name != "lab_dispatch" {
                    return Err(E::IdempotencyConflict);
                }
                if previous_arguments
                    .as_ref()
                    .is_some_and(|previous| previous != &saved_arguments)
                {
                    return Err(E::IdempotencyConflict);
                }
                saved_arguments
            }
            None => match previous_arguments {
                Some(arguments) => arguments,
                None if request.creation_result.is_some() => return Err(E::CorruptStore),
                None => json!({
                    "instance_id": request.reviewer_instance_id,
                    "requirements": Self::review_requirements(request),
                    "inputs": request.source.materials,
                    "origin_key": request.id,
                }),
            },
        };
        let fixed: ReviewDispatchArguments =
            serde_json::from_value(dispatch_arguments.clone()).map_err(|_| E::CorruptStore)?;
        if fixed.instance_id != request.reviewer_instance_id
            || fixed.inputs != request.source.materials
            || fixed.origin_key != request.id
        {
            return Err(E::IdempotencyConflict);
        }
        // Keep the saved requirements and all arguments unchanged across a
        // software upgrade. The ordinary dispatch validates their full rules.
        let _ = fixed.requirements;
        self.conversation
            .inherit_member_call_source(&request.creation_command, &request.command_id)?;
        let saved = self.conversation.begin_tool(
            &request.creation_command,
            &(&session, &turn, "lab_dispatch", &dispatch_arguments),
        )?;
        Ok((dispatch_arguments, saved))
    }

    /// Recover the exact parameters already saved by an older candidate before
    /// it had a derived four-part journal. Never reconstruct them from current
    /// team configuration, the current native session, or a newer submission.
    fn saved_independent_review_dispatch_arguments(
        &self,
        request: &IndependentReviewRequest,
        coordinator: &str,
    ) -> Result<Option<Value>, E> {
        let approval_id = request
            .creation_result
            .as_ref()
            .and_then(|value| value["approval_id"].as_str())
            .map(str::to_owned)
            .or(self
                .conversation
                .control_record::<String>("rule_proposal_id", &request.creation_command)?)
            .unwrap_or_else(|| format!("rule-{}", request.creation_command));
        if let Some(approval) = self.state()?.approvals.get(&approval_id)
            && approval.kind == "new_task_rule"
        {
            if approval.payload["call"].as_str() != Some(request.creation_command.as_str())
                || approval.payload["task"].as_str() != Some(request.review_task_id.as_str())
                || approval.payload["coordinator"].as_str() != Some(coordinator)
            {
                return Err(E::IdempotencyConflict);
            }
            return Ok(Some(approval.payload["arguments"].clone()));
        }
        let intent = format!("{}-dispatch-intent", request.creation_command);
        if let Some((saved_coordinator, arguments)) =
            self.conversation.tool_request::<(String, Value)>(&intent)?
        {
            if saved_coordinator != coordinator {
                return Err(E::IdempotencyConflict);
            }
            return Ok(Some(arguments));
        }
        Ok(None)
    }

    /// The rule-approval consumer calls this for its exact saved `call` before
    /// coordinator admission. It repairs only journal metadata and receipts.
    /// Unrelated calls have no review binding and retain their original path.
    pub(crate) fn repair_independent_review_dispatch_call(&mut self, call: &str) -> Result<(), E> {
        let Some(request) = self.review_binding(&format!("task-{call}"))? else {
            return Ok(());
        };
        if request.creation_command != call {
            return Err(E::IdempotencyConflict);
        }
        let IndependentReviewActor::Coordinator { instance_id } = &request.requested_by else {
            return Err(E::CorruptStore);
        };
        if self.review_item(request.clone())?.creation_state == "creation_stopped" {
            return Err(E::InvalidTransition);
        }
        let (_, saved) = self.begin_independent_review_dispatch_call(&request, instance_id)?;
        if let Some(result) = &request.creation_result {
            if saved.as_ref().is_some_and(|saved| saved != result) {
                return Err(E::IdempotencyConflict);
            }
            self.conversation.finish_tool(call, result)?;
        }
        Ok(())
    }
    pub fn request_independent_review(
        &mut self,
        command: &str,
        request: IndependentReviewRequestWrite,
    ) -> Result<IndependentReviewItem, E> {
        self.request_independent_review_as(command, request, None)
    }
    fn request_independent_review_as(
        &mut self,
        command: &str,
        write: IndependentReviewRequestWrite,
        coordinator: Option<&str>,
    ) -> Result<IndependentReviewItem, E> {
        valid_id(command)?;
        valid_id(&write.submission_id)?;
        let task = self.independent_review_task(&write.task_id)?;
        let actor = self.review_actor(coordinator, &task)?;
        let canonical = encode(&(&write, &actor))?;
        let existing = self
            .conversation
            .control_record::<ReviewCommand>(COMMAND, command)?;
        let mut request = if let Some(saved) = existing {
            let ReviewCommand::Request {
                canonical: previous,
                review_id,
            } = saved
            else {
                return Err(E::IdempotencyConflict);
            };
            if previous != canonical {
                return Err(E::IdempotencyConflict);
            }
            self.conversation
                .control_record(REQUEST, &review_id)?
                .ok_or(E::CorruptStore)?
        } else {
            if self.review_binding(&write.task_id)?.is_some() {
                return Err(E::InvalidTransition);
            }
            if coordinator.is_some() && (write.rule_ref.is_some() || write.rule_exception) {
                return Err(E::InvalidInput);
            }
            if write.rule_ref.is_some() && write.rule_exception {
                return Err(E::InvalidInput);
            }
            let setting = self.review_setting(&write.task_id)?;
            if setting.version != number(&write.expected_setting_version, true)?.to_string() {
                return Err(E::VersionConflict);
            }
            if !setting.enabled {
                return Err(E::InvalidTransition);
            }
            let reviewer = setting.reviewer_instance_id.ok_or(E::CorruptStore)?;
            self.eligible_reviewer(&task, &reviewer)?;
            let source = self.capture_review_source(&write)?;
            let ids: Vec<String> = self
                .conversation
                .control_record(SOURCE, &write.task_id)?
                .unwrap_or_default();
            let mut duplicate = None;
            for id in &ids {
                let saved: IndependentReviewRequest = self
                    .conversation
                    .control_record(REQUEST, id)?
                    .ok_or(E::CorruptStore)?;
                if saved.source.submission_id == source.submission_id
                    && saved.source.revision == source.revision
                    && saved.reviewer_instance_id == reviewer
                {
                    let previous = self.review_item(saved.clone())?;
                    // A denied proposal or an exactly stopped creation source
                    // has no Task to duplicate. Only this new explicit command
                    // can request replacement; the old command keeps its row.
                    if matches!(
                        previous.creation_state.as_str(),
                        "rule_exception_denied" | "creation_stopped"
                    ) && previous.review_task_version.is_none()
                    {
                        continue;
                    }
                    duplicate = Some(saved);
                    break;
                }
            }
            if let Some(request) = duplicate {
                // A second command refers to the same frozen review. It still
                // owns a durable receipt and repairs an interrupted first save.
                self.conversation.save_control_record(
                    COMMAND,
                    command,
                    &ReviewCommand::Request {
                        canonical,
                        review_id: request.id.clone(),
                    },
                )?;
                request
            } else {
                if coordinator.is_none() {
                    if self.state()?.require_dispatch_rule
                        && write.rule_ref.is_none()
                        && !write.rule_exception
                    {
                        return Err(E::TaskRuleRequired);
                    }
                    if let Some(reference) = &write.rule_ref {
                        let rule = self
                            .application
                            .dispatch_rule(reference)
                            .map_err(app_error)?;
                        if rule.definition.primary_instance_id != reviewer
                            && !rule.definition.fallback_instance_ids.contains(&reviewer)
                        {
                            return Err(E::Forbidden);
                        }
                    }
                }
                let id = fresh_id("independent-review-")?;
                let creation_command = fresh_id("review-create-")?;
                let review_task_id = if coordinator.is_some() {
                    format!("task-{creation_command}")
                } else {
                    fresh_id("review-task-")?
                };
                let request = IndependentReviewRequest {
                    id: id.clone(),
                    command_id: command.into(),
                    source,
                    reviewer_instance_id: reviewer,
                    setting_version: setting.version,
                    review_task_id: review_task_id.clone(),
                    requested_by: actor.clone(),
                    requested_at_ms: crate::materials::now_ms()?.to_string(),
                    receiver_coordinator_id: self
                        .state()?
                        .coordinator
                        .map(|value| value.instance_id),
                    creation_command,
                    rule_ref: write.rule_ref,
                    rule_exception: write.rule_exception,
                    creation_result: None,
                };
                let mut ids = ids;
                ids.insert(0, id.clone());
                let transaction = self
                    .conversation
                    .connection
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                transaction.execute(
                    "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
                    params![REQUEST, id, encode(&request)?],
                )?;
                transaction.execute(
                    "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
                    params![
                        COMMAND,
                        command,
                        encode(&ReviewCommand::Request {
                            canonical,
                            review_id: id.clone()
                        })?
                    ],
                )?;
                transaction.execute(
                    "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
                    params![BINDING, review_task_id, encode(&id)?],
                )?;
                transaction.execute("INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record", params![SOURCE, write.task_id, encode(&ids)?])?;
                transaction.commit()?;
                request
            }
        };
        let item = self.review_item(request.clone())?;
        if request.requested_by != actor || item.creation_state == "creation_stopped" {
            return Ok(item);
        }
        let result = if let Some(coordinator) = coordinator {
            let (arguments, saved) =
                self.begin_independent_review_dispatch_call(&request, coordinator)?;
            if let Some(result) = &request.creation_result {
                if saved.as_ref().is_some_and(|saved| saved != result) {
                    return Err(E::IdempotencyConflict);
                }
                self.conversation
                    .finish_tool(&request.creation_command, result)?;
                return Ok(item);
            }
            match saved {
                Some(result) => result,
                None => {
                    self.check_independent_review_dispatch(
                        &request.review_task_id,
                        1,
                        &request.reviewer_instance_id,
                    )?;
                    self.coordinator_tool_admission(&request.creation_command, coordinator)?;
                    let result =
                        self.dispatch_tool(&request.creation_command, arguments, coordinator)?;
                    self.conversation
                        .finish_tool(&request.creation_command, &result)?;
                    result
                }
            }
        } else {
            if request.creation_result.is_some() {
                return Ok(item);
            }
            // An already saved user Task can finish its metadata after a crash
            // even when the source became historical; execution remains gated.
            let requirements = Self::review_requirements(&request);
            let credential = self.task_action_credential(None)?;
            let result = self.create_user_task(
                &credential,
                CommandRequest {
                    id: request.creation_command.clone(),
                    task_id: TaskId::new(&request.review_task_id).map_err(|_| E::InvalidInput)?,
                    expected_version: Some(0),
                    command: Command::Create {
                        coordinator: request.receiver_coordinator_id.clone(),
                        requirements,
                    },
                },
                request.rule_ref.clone(),
                request.rule_exception,
            )?;
            self.set_task_materials(
                &format!("review-inputs-{}", request.id),
                &request.review_task_id,
                result.version,
                0,
                request.source.materials.clone(),
            )?;
            json!({"task_id":request.review_task_id,"state":"saved","version":self.independent_review_task(&request.review_task_id)?.version.to_string(),"execution":"not_started"})
        };
        request.creation_result = Some(result);
        self.conversation
            .save_control_record(REQUEST, &request.id, &request)?;
        self.review_item(request)
    }
    /// All ordinary dispatch/continuation/startup paths call this for linked
    /// review Tasks. It does not change unrelated Tasks' admission contract.
    fn independent_review_target_hold(
        &self,
        request: &IndependentReviewRequest,
        instance: &str,
    ) -> Result<Option<&'static str>, E> {
        if request.reviewer_instance_id != instance
            || !self.reviewer_independent(&request.source, instance)?
        {
            return Ok(Some("independent_review_not_independent"));
        }
        if !self.source_current(&request.source)? {
            return Ok(Some("independent_review_source_changed"));
        }
        if self
            .independent_review_task(&request.source.task_id)?
            .task
            .control()
            != TaskControl::Active
        {
            return Ok(Some("independent_review_source_paused"));
        }
        Ok(None)
    }
    pub(crate) fn check_independent_review_dispatch(
        &self,
        task: &str,
        revision: u32,
        instance: &str,
    ) -> Result<(), E> {
        let Some(request) = self.review_binding(task)? else {
            return Ok(());
        };
        match self.independent_review_target_hold(&request, instance)? {
            None => {}
            Some("independent_review_not_independent") => {
                return Err(E::IndependentReviewNotIndependent);
            }
            Some("independent_review_source_paused") => {
                return Err(E::IndependentReviewSourcePaused);
            }
            Some(_) => return Err(E::IndependentReviewSourceChanged),
        }
        match self.independent_review_task(task) {
            Ok(task) if task.task.current_revision().number.get() != revision => {
                return Err(E::VersionConflict);
            }
            Ok(_) | Err(E::NotFound) => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }
    pub(crate) fn check_independent_review_inputs(
        &self,
        task: &str,
        revision: u32,
        inputs: Option<&[MaterialRef]>,
    ) -> Result<(), E> {
        let Some(request) = self.review_binding(task)? else {
            return Ok(());
        };
        let actual = match inputs {
            Some(inputs) => inputs.to_vec(),
            None => {
                self.application
                    .material_input_selection(
                        &TaskId::new(task).map_err(|_| E::CorruptStore)?,
                        revision,
                    )
                    .map_err(app_error)?
                    .inputs
            }
        };
        let expected: BTreeSet<_> = request.source.materials.iter().collect();
        if actual.iter().collect::<BTreeSet<_>>() != expected || actual.len() != expected.len() {
            return Err(E::IndependentReviewMaterialsChanged);
        }
        Ok(())
    }
    pub(crate) fn independent_review_worker_hold(
        &self,
        worker: &WorkerAssignment,
    ) -> Result<Option<&'static str>, E> {
        let Some(request) = self.review_binding(&worker.task_id)? else {
            return Ok(None);
        };
        if let Some(reason) = self.independent_review_target_hold(&request, &worker.instance_id)? {
            return Ok(Some(reason));
        }
        if self
            .independent_review_task(&worker.task_id)?
            .task
            .current_revision()
            .number
            .get()
            != worker.revision
        {
            return Ok(Some("revision_authorization"));
        }
        let group = self
            .application
            .material_input_group(
                &TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?,
                &worker.run_id,
                worker.revision,
            )
            .map_err(app_error)?;
        let actual: BTreeSet<_> = group
            .map(|group| {
                group
                    .inputs
                    .into_iter()
                    .map(|input| MaterialRef {
                        material_id: input.material_id,
                        version: input.version,
                    })
                    .collect()
            })
            .unwrap_or_default();
        if actual != request.source.materials.iter().cloned().collect() {
            return Ok(Some("independent_review_materials_changed"));
        }
        Ok(None)
    }
    pub(crate) fn independent_review_context(
        &self,
        worker: &WorkerAssignment,
    ) -> Result<String, E> {
        let Some(request) = self.review_binding(&worker.task_id)? else {
            return Ok(String::new());
        };
        Ok(format!(
            "\nIndependent advisory review {}: source Task {}, r{}, submission {}, Run {}. Read frozen target via lab_independent_reviews; follow the review task's work_scope.\n",
            request.id,
            request.source.task_id,
            request.source.revision,
            request.source.submission_id,
            request.source.run_id
        ))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn independent_review_tool(
        &mut self,
        command: &str,
        turn: &str,
        name: &str,
        args: Value,
        role: MessageAuthor,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<Value, E> {
        match name {
            "lab_independent_reviews" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Read {
                    #[serde(default)]
                    task_id: Option<String>,
                    #[serde(default)]
                    after: Option<String>,
                }
                let query: Read = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let task = query
                    .task_id
                    .as_deref()
                    .or_else(|| worker.map(|worker| worker.task_id.as_str()))
                    .ok_or(E::InvalidInput)?;
                if role == MessageAuthor::Executor
                    && worker.is_none_or(|worker| worker.task_id != task)
                {
                    return Err(E::Forbidden);
                }
                if role == MessageAuthor::Coordinator {
                    self.review_actor(Some(instance), &self.independent_review_task(task)?)?;
                }
                Ok(json!(
                    self.independent_reviews(task, query.after.as_deref())?
                ))
            }
            "lab_set_independent_review" if role == MessageAuthor::Coordinator => {
                Ok(json!(self.set_independent_review_as(
                    command,
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?,
                    Some(instance)
                )?))
            }
            "lab_request_independent_review" if role == MessageAuthor::Coordinator => {
                Ok(json!(self.request_independent_review_as(
                    command,
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?,
                    Some(instance)
                )?))
            }
            "lab_independent_review_report" if role == MessageAuthor::Executor => self
                .report_independent_review(
                    command,
                    turn,
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?,
                    worker.ok_or(E::Forbidden)?,
                ),
            _ => Err(E::Forbidden),
        }
    }
    fn report_independent_review(
        &mut self,
        command: &str,
        turn: &str,
        write: IndependentReviewReportWrite,
        worker: &WorkerAssignment,
    ) -> Result<Value, E> {
        valid_id(command)?;
        valid_id(turn)?;
        valid_id(&write.review_id)?;
        valid_text(&write.summary)?;
        if write.findings.len() > 100
            || !matches!(
                write.recommendation,
                IndependentReviewRecommendation::Accept
            ) && write.findings.is_empty()
        {
            return Err(E::InvalidInput);
        }
        for finding in &write.findings {
            valid_text(&finding.issue)?;
            valid_text(&finding.suggestion)?;
            if finding.evidence.is_empty() || finding.evidence.len() > 10 {
                return Err(E::InvalidInput);
            }
            for evidence in &finding.evidence {
                valid_text(evidence)?;
            }
            if encode(finding)?.len() > 16 * 1024 {
                return Err(E::InvalidInput);
            }
        }
        let request: IndependentReviewRequest = self
            .conversation
            .control_record(REQUEST, &write.review_id)?
            .ok_or(E::NotFound)?;
        if request.review_task_id != worker.task_id
            || request.reviewer_instance_id != worker.instance_id
        {
            return Err(E::Forbidden);
        }
        let summary = format!(
            "源Task {} · r{} · 提交 {}\n独立审查建议：{}\n{}",
            request.source.task_id,
            request.source.revision,
            request.source.submission_id,
            match write.recommendation {
                IndependentReviewRecommendation::Accept => "可以接受",
                IndependentReviewRecommendation::NeedsEvidence => "需要补充证据",
                IndependentReviewRecommendation::Rework => "建议返修",
            },
            write.summary
        );
        valid_text(&summary)?;
        let checks = write
            .findings
            .iter()
            .map(encode)
            .collect::<Result<Vec<_>, E>>()?;
        let artifacts = vec![format!("independent_review:{}", request.id)];
        // Validate the exact ordinary submission before saving an intent, so
        // an oversized finding or summary leaves no incomplete report record.
        prismlab_domain::SubmissionContent::new(
            summary.clone(),
            artifacts.clone(),
            checks.clone(),
            vec![],
        )
        .map_err(|_| E::InvalidInput)?;
        let canonical = encode(&(&write, turn, worker))?;
        let mut report = if let Some(saved) = self
            .conversation
            .control_record::<(String, IndependentReviewReport)>(REPORT_COMMAND, command)?
        {
            if saved.0 != canonical {
                return Err(E::IdempotencyConflict);
            }
            saved.1
        } else {
            let report = IndependentReviewReport {
                command_id: command.into(),
                review_id: request.id.clone(),
                reviewer_instance_id: worker.instance_id.clone(),
                review_run_id: worker.run_id.clone(),
                review_revision: worker.revision,
                reported_at_ms: crate::materials::now_ms()?.to_string(),
                source_turn_id: turn.into(),
                recommendation: write.recommendation.clone(),
                summary: write.summary.clone(),
                findings: write.findings.clone(),
                submission_id: None,
                submission_result: None,
            };
            let mut reports: Vec<String> = self
                .conversation
                .control_record(REPORT, &request.id)?
                .unwrap_or_default();
            reports.insert(0, command.into());
            let transaction = self
                .conversation
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            transaction.execute(
                "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
                params![
                    REPORT_COMMAND,
                    command,
                    encode(&(canonical.clone(), &report))?
                ],
            )?;
            transaction.execute("INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record", params![REPORT, request.id, encode(&reports)?])?;
            transaction.commit()?;
            report
        };
        if let Some(result) = &report.submission_result {
            return Ok(result.clone());
        }
        let result = self.submit_tool(command, json!({"adopted_revision":worker.revision,"summary":summary,"artifacts":artifacts,"checks":checks,"remaining_work":[]}), worker.clone())?;
        report.submission_id = result["submission_id"].as_str().map(str::to_owned);
        report.submission_result = Some(result.clone());
        // A report only becomes usable after the ordinary submission fact is
        // applied; the read model checks its exact submission ID each time.
        self.conversation
            .save_control_record(REPORT_COMMAND, command, &(canonical, &report))?;
        Ok(result)
    }
}

pub(crate) fn independent_review_tool_descriptions(role: MessageAuthor) -> Vec<Value> {
    let mut tools = vec![
        json!({"name":"lab_independent_reviews","description":"Read advisory review settings and requests. Coordinators pass their source task_id; a designated review executor may omit task_id to read its own review Task's full fixed source submission, original criteria and exact material versions. after continues next_after. Source acceptance remains in lab_review.","inputSchema":{"type":"object","properties":{"task_id":{"type":"string"},"after":{"type":"string"}},"additionalProperties":false}}),
    ];
    if role == MessageAuthor::Coordinator {
        tools.push(json!({"name":"lab_set_independent_review","description":"Explicitly enable or disable one Task's optional independent advisory review. Default off. Select a team instance that did not implement this revision. Saving starts no work; existing review Tasks retain their frozen reviewer and target.","inputSchema":{"type":"object","properties":{"task_id":{"type":"string"},"expected_task_version":{"type":"string"},"expected_setting_version":{"type":"string"},"enabled":{"type":"boolean"},"reviewer_instance_id":{"type":["string","null"]},"change_note":{"type":"string"}},"required":["task_id","expected_task_version","expected_setting_version","enabled","reviewer_instance_id"],"additionalProperties":false}}));
        tools.push(json!({"name":"lab_request_independent_review","description":"Request the enabled independent reviewer for one exact current submission. Uses ordinary task dispatch with the original team, mention, rule, budget and Fine approval gates; requesting/approval does not assert work started. Same source submission and reviewer reuses the original review Task. If no Task was created and the original creation source was explicitly stopped or its rule exception denied, a new explicit call may arrange a replacement; replaying the old call keeps its original request. Read settings and the submission first.","inputSchema":{"type":"object","properties":{"task_id":{"type":"string"},"expected_task_version":{"type":"string"},"expected_setting_version":{"type":"string"},"revision":{"type":"integer","minimum":1},"submission_id":{"type":"string"}},"required":["task_id","expected_task_version","expected_setting_version","revision","submission_id"],"additionalProperties":false}}));
    } else if role == MessageAuthor::Executor {
        tools.push(json!({"name":"lab_independent_review_report","description":"The designated reviewer formally submits an advisory recommendation for its frozen source submission. Findings preserve issue, evidence, severity and suggestion. This uses the ordinary review Task submission/feedback contract and never accepts or reworks the source Task. Reports for an older source remain historical.","inputSchema":{"type":"object","properties":{"review_id":{"type":"string"},"recommendation":{"enum":["accept","needs_evidence","rework"]},"summary":{"type":"string"},"findings":{"type":"array","maxItems":100,"items":{"type":"object","properties":{"severity":{"enum":["critical","major","minor","info"]},"issue":{"type":"string"},"evidence":{"type":"array","minItems":1,"maxItems":10,"items":{"type":"string"}},"suggestion":{"type":"string"}},"required":["severity","issue","evidence","suggestion"],"additionalProperties":false}}},"required":["review_id","recommendation","summary","findings"],"additionalProperties":false}}));
    }
    tools
}
