//! Versioned, reusable definitions and Project-local task configuration.
//! Templates contain intent, never credentials, native sessions or authorization.
use std::collections::{BTreeMap, BTreeSet};

use prismlab_domain::{InstanceId, Task, TaskId};
use serde::{Deserialize, Serialize};

use crate::{
    Application, ApplicationError as E, Command, CommandResult, Policy, PolicyOperation,
    Requirements, Role,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModelSelection {
    Inherit {},
    Explicit { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToolSelection {
    Inherit {},
    /// Add exact user-library versions while retaining the runtime's other sources.
    InheritPlusPinned {
        resources: Vec<crate::ToolResourceRef>,
    },
    Selected {
        builtin_tools: Vec<String>,
        mcp_servers: Vec<String>,
        skills: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionIntent {
    pub model: ModelSelection,
    pub tools: ToolSelection,
    pub per_run_max_turns: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewPolicy {
    CoordinatorOrUser,
    UserRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleDefinition {
    pub role_id: String,
    pub label: String,
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepDefinition {
    pub step_id: String,
    pub title: String,
    pub role_id: String,
    pub requirements: Requirements,
    pub depends_on: Vec<String>,
    pub review_policy: ReviewPolicy,
    pub execution: ExecutionIntent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanDefinition {
    pub name: String,
    pub description: String,
    pub roles: Vec<RoleDefinition>,
    pub steps: Vec<StepDefinition>,
}

pub(crate) fn text(value: &str, blank: bool) -> Result<(), E> {
    if (!blank && value.trim().is_empty()) || value.len() > 16 * 1024 {
        Err(E::InvalidPlan)
    } else {
        Ok(())
    }
}
pub(crate) fn identifier(value: &str) -> Result<(), E> {
    if value.len() > 512 {
        return Err(E::InvalidPlan);
    }
    TaskId::new(value).map(|_| ()).map_err(|_| E::InvalidPlan)
}
pub fn customization_version(value: &str) -> Result<u64, E> {
    if value.is_empty() || !value.bytes().all(|c| c.is_ascii_digit()) {
        return Err(E::InvalidInput);
    }
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && *n < i64::MAX as u64)
        .ok_or(E::InvalidInput)
}

impl PlanDefinition {
    pub fn validate(&self) -> Result<(), E> {
        text(&self.name, false)?;
        text(&self.description, true)?;
        if self.roles.is_empty()
            || self.roles.len() > 100
            || self.steps.is_empty()
            || self.steps.len() > 100
        {
            return Err(E::InvalidPlan);
        }
        let mut roles = BTreeSet::new();
        for role in &self.roles {
            identifier(&role.role_id)?;
            text(&role.label, false)?;
            text(&role.instructions, true)?;
            if !roles.insert(&role.role_id) {
                return Err(E::InvalidPlan);
            }
        }
        let mut steps = BTreeSet::new();
        for step in &self.steps {
            identifier(&step.step_id)?;
            text(&step.title, false)?;
            if !steps.insert(&step.step_id) || !roles.contains(&step.role_id) {
                return Err(E::InvalidPlan);
            }
            step.requirements.domain().map_err(|_| E::InvalidPlan)?;
            for value in [&step.requirements.goal, &step.requirements.work_scope]
                .into_iter()
                .chain(step.requirements.deliverables.iter())
                .chain(step.requirements.acceptance_criteria.iter())
            {
                text(value, false)?;
            }
            if step.requirements.deliverables.len() > 100
                || step.requirements.acceptance_criteria.len() > 100
            {
                return Err(E::InvalidPlan);
            }
            if step
                .execution
                .per_run_max_turns
                .is_some_and(|n| n == 0 || n > 10000)
            {
                return Err(E::InvalidPlan);
            }
            if let ModelSelection::Explicit { id } = &step.execution.model {
                text(id, false)?;
            }
            if let ToolSelection::Selected {
                builtin_tools,
                mcp_servers,
                skills,
            } = &step.execution.tools
            {
                let mut unique = BTreeSet::new();
                for tool in builtin_tools {
                    if !["Read", "Edit", "Bash", "PowerShell"].contains(&tool.as_str())
                        || !unique.insert(tool)
                    {
                        return Err(E::InvalidPlan);
                    }
                }
                for list in [mcp_servers, skills] {
                    let mut unique = BTreeSet::new();
                    if list.len() > 100 {
                        return Err(E::InvalidPlan);
                    }
                    for item in list {
                        identifier(item)?;
                        if !unique.insert(item) {
                            return Err(E::InvalidPlan);
                        }
                    }
                }
            }
            if let ToolSelection::InheritPlusPinned { resources } = &step.execution.tools {
                crate::tool_resources::validate_refs(resources)?;
            }
        }
        for step in &self.steps {
            let mut unique = BTreeSet::new();
            for dep in &step.depends_on {
                if dep == &step.step_id || !steps.contains(dep) || !unique.insert(dep) {
                    return Err(E::InvalidPlan);
                }
            }
        }
        // Kahn's algorithm also accepts definitions in any user-selected order.
        let mut done = BTreeSet::new();
        loop {
            let before = done.len();
            for step in &self.steps {
                if step.depends_on.iter().all(|id| done.contains(id)) {
                    done.insert(step.step_id.clone());
                }
            }
            if done.len() == self.steps.len() {
                return Ok(());
            }
            if done.len() == before {
                return Err(E::InvalidPlan);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TemplateRef {
    pub template_id: String,
    pub version: String,
}

impl TemplateRef {
    pub fn validate(&self) -> Result<(), E> {
        identifier(&self.template_id)?;
        customization_version(&self.version).map(|_| ())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateView {
    pub template_id: String,
    pub version: String,
    pub builtin: bool,
    pub copied_from: Option<TemplateRef>,
    pub definition: PlanDefinition,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanState {
    Draft,
    Materialized,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanTask {
    pub step_id: String,
    pub task_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanView {
    pub plan_id: String,
    pub version: String,
    pub state: PlanState,
    pub template_ref: Option<TemplateRef>,
    pub definition: PlanDefinition,
    pub role_bindings: BTreeMap<String, String>,
    pub tasks: Vec<PlanTask>,
    /// Who first recorded this plan; absent on existing/manual plans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyView {
    pub task_id: String,
    pub step_id: String,
    #[serde(default)]
    pub title: String,
    pub current_revision: u32,
    pub satisfied: bool,
    pub acceptance_id: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCustomization {
    pub plan_id: String,
    pub plan_version: String,
    pub step_id: String,
    pub template_ref: Option<TemplateRef>,
    pub role: RoleDefinition,
    pub default_instance_id: String,
    pub review_policy: ReviewPolicy,
    pub execution: ExecutionIntent,
    pub dependencies: Vec<DependencyView>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedModel {
    pub kind: String,
    pub id: Option<String>,
    pub source: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedTools {
    pub strategy: String,
    pub builtin_tools: Option<Vec<String>>,
    pub external_mcp: String,
    pub skills: String,
    pub selection_supported: bool,
    /// Safe metadata the user confirms. Saving a draft is not authorization.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requested_resources: Vec<crate::FrozenToolResource>,
    /// Set only by the trusted authorization path, after private publication.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_set: Option<crate::FrozenToolSet>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotInstance {
    pub instance_id: String,
    pub version: String,
    pub label: String,
    pub runtime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ultracode: Option<bool>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyAcceptance {
    pub task_id: String,
    pub revision: u32,
    pub acceptance_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionSnapshot {
    pub template_ref: Option<TemplateRef>,
    pub plan_id: String,
    pub plan_version: String,
    pub step_id: String,
    pub instance: SnapshotInstance,
    pub role: RoleDefinition,
    pub mode: String,
    pub model: ResolvedModel,
    pub tools: ResolvedTools,
    pub per_run_max_turns: Option<u32>,
    /// Zero records that the conversation had no user-selected turn limit.
    pub project_max_turns_at_dispatch: u32,
    pub dependencies: Vec<DependencyAcceptance>,
    pub native_configuration_source: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunBudgetGrant {
    pub command_id: String,
    pub previous_limit: u32,
    pub new_limit: u32,
    pub reason: String,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCustomization {
    pub execution_snapshot: Option<ExecutionSnapshot>,
    pub dependency_premise_changed: bool,
    pub admitted_turns: u32,
    pub authorized_turn_limit: Option<u32>,
    pub turn_budget_exhausted: bool,
    pub budget_grants: Vec<RunBudgetGrant>,
}

/// One Run input awaiting the owned Conversation store's durable turn record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTurnAdmission {
    pub task_id: String,
    pub run_id: String,
    pub turn_id: String,
    pub conversation_store_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunTurnAdmissionResolution {
    /// The exact turn, Task and Run binding is durably recorded. Keep the count.
    ConversationRecorded,
    /// A healthy query of the original Conversation store found no such turn.
    /// Only valid before native sending, under the same sole project writer.
    ConversationAbsent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanCommand {
    Create {
        template_ref: Option<TemplateRef>,
        definition: PlanDefinition,
        role_bindings: BTreeMap<String, String>,
    },
    Update {
        definition: PlanDefinition,
        role_bindings: BTreeMap<String, String>,
    },
    Materialize {
        coordinator: Option<String>,
        tasks: Vec<PlanTask>,
    },
    MaterializeWithRules {
        coordinator: Option<String>,
        tasks: Vec<PlanTask>,
        rule_refs: BTreeMap<String, crate::DispatchRuleRef>,
    },
}

impl<P: Policy> Application<P> {
    pub fn plans(&self) -> Result<Vec<PlanView>, E> {
        self.database.plans()
    }
    pub fn plan(&self, id: &str) -> Result<PlanView, E> {
        self.database.plan(id)
    }
    pub fn task_customization(&self, task: &TaskId) -> Result<Option<TaskCustomization>, E> {
        self.database.task_customization(task.as_str())
    }
    pub fn run_customization(&self, task: &TaskId, run: &str) -> Result<RunCustomization, E> {
        self.database.run_customization(task.as_str(), run)
    }
    pub fn execution_grant(
        &self,
        task: &TaskId,
        authorization: &str,
    ) -> Result<Option<ExecutionSnapshot>, E> {
        self.database.execution_grant(task.as_str(), authorization)
    }
    /// Also used before opening an owned native channel and admitting each input.
    pub fn check_work_dependencies(&self, task: &TaskId) -> Result<(), E> {
        self.database.check_work_dependencies(task.as_str())
    }

    /// Recover only the result of this exact plan command and authenticated actor.
    pub fn plan_command_result(
        &self,
        credential: &str,
        command_id: &str,
        plan_id: &str,
        expected_version: u64,
        command: &PlanCommand,
    ) -> Result<Option<PlanView>, E> {
        identifier(command_id)?;
        identifier(plan_id)?;
        let actor = self.authenticate(credential)?;
        if !matches!(actor.role, Role::User | Role::Coordinator { .. }) {
            return Err(E::Forbidden);
        }
        let canonical = crate::sqlite::encode(&(plan_id, expected_version, command, &actor))?;
        self.database.plan_command_result(command_id, &canonical)
    }

    pub fn change_plan(
        &mut self,
        credential: &str,
        command_id: &str,
        plan_id: &str,
        expected_version: u64,
        command: PlanCommand,
    ) -> Result<PlanView, E> {
        identifier(command_id)?;
        identifier(plan_id)?;
        let actor = self.authenticate(credential)?;
        if !matches!(actor.role, Role::User | Role::Coordinator { .. }) {
            return Err(E::Forbidden);
        }
        if let Role::Coordinator { instance } = &actor.role
            && (matches!(&command, PlanCommand::Materialize { coordinator, .. } | PlanCommand::MaterializeWithRules { coordinator, .. } if coordinator.as_ref() != Some(instance))
                || matches!(
                    &command,
                    PlanCommand::Create {
                        template_ref: Some(_),
                        ..
                    }
                ))
        {
            return Err(E::Forbidden);
        }
        let project = self.database.project.clone();
        let transaction = self.database.write()?;
        let canonical = crate::sqlite::encode(&(plan_id, expected_version, &command, &actor))?;
        if let Some(result) = transaction.customization_replay(command_id, &canonical)? {
            return Ok(result);
        }
        let mut plan = match &command {
            PlanCommand::Create {
                template_ref,
                definition,
                role_bindings,
            } => {
                if expected_version != 0 || transaction.has_plan(plan_id)? {
                    return Err(E::VersionConflict);
                }
                if let Some(reference) = template_ref {
                    reference.validate()?;
                }
                PlanView {
                    plan_id: plan_id.into(),
                    version: "1".into(),
                    state: PlanState::Draft,
                    template_ref: template_ref.clone(),
                    definition: definition.clone(),
                    role_bindings: role_bindings.clone(),
                    tasks: vec![],
                    created_by: match &actor.role {
                        Role::Coordinator { instance } => Some(instance.clone()),
                        _ => None,
                    },
                }
            }
            _ => {
                let mut plan = transaction.plan(plan_id)?;
                if matches!(
                    command,
                    PlanCommand::Materialize { .. } | PlanCommand::MaterializeWithRules { .. }
                ) && plan.state == PlanState::Materialized
                {
                    if actor.role != Role::User {
                        return Err(E::InvalidTransition);
                    }
                    transaction.customization_finish(command_id, &canonical, &plan)?;
                    transaction.commit()?;
                    return Ok(plan);
                }
                if customization_version(&plan.version)? != expected_version {
                    return Err(E::VersionConflict);
                }
                if plan.state != PlanState::Draft {
                    return Err(E::InvalidTransition);
                }
                plan.version = expected_version
                    .checked_add(1)
                    .filter(|v| *v < i64::MAX as u64)
                    .ok_or(E::InvalidInput)?
                    .to_string();
                if let PlanCommand::Update {
                    definition,
                    role_bindings,
                } = &command
                {
                    plan.definition = definition.clone();
                    plan.role_bindings = role_bindings.clone();
                }
                plan
            }
        };
        plan.definition.validate()?;
        for (role, instance) in &plan.role_bindings {
            if !plan.definition.roles.iter().any(|r| &r.role_id == role) {
                return Err(E::InvalidPlan);
            }
            identifier(instance)?;
        }
        if let PlanCommand::Materialize { coordinator, tasks }
        | PlanCommand::MaterializeWithRules {
            coordinator, tasks, ..
        } = &command
        {
            let rule_refs = match &command {
                PlanCommand::MaterializeWithRules { rule_refs, .. } => Some(rule_refs),
                _ => None,
            };
            if let Some(refs) = rule_refs {
                for (step, reference) in refs {
                    if !plan
                        .definition
                        .steps
                        .iter()
                        .any(|record| &record.step_id == step)
                    {
                        return Err(E::InvalidPlan);
                    }
                    reference.validate()?;
                    transaction.dispatch_rule(reference)?;
                }
            }
            if plan
                .definition
                .roles
                .iter()
                .any(|r| !plan.role_bindings.contains_key(&r.role_id))
                || tasks.len() != plan.definition.steps.len()
            {
                return Err(E::InvalidPlan);
            }
            let mut mappings = BTreeMap::new();
            let mut ids = BTreeSet::new();
            for mapping in tasks {
                identifier(&mapping.task_id)?;
                if mappings
                    .insert(&mapping.step_id, &mapping.task_id)
                    .is_some()
                    || !ids.insert(&mapping.task_id)
                    || transaction.contains_task(&TaskId::new(&mapping.task_id)?)?
                {
                    return Err(E::InvalidPlan);
                }
            }
            for step in &plan.definition.steps {
                let task_id = mappings.get(&step.step_id).ok_or(E::InvalidPlan)?;
                let task = Task::new(
                    project.clone(),
                    TaskId::new(*task_id)?,
                    coordinator.clone().map(InstanceId::new).transpose()?,
                    step.requirements.domain()?,
                );
                let create = Command::Create {
                    coordinator: coordinator.clone(),
                    requirements: step.requirements.clone(),
                };
                self.policy
                    .authorize(
                        &actor,
                        PolicyOperation::Command {
                            task: &task,
                            command: &create,
                        },
                    )
                    .map_err(|_| E::PolicyDenied)?;
                transaction.save_task(&task, 0, Some((&create, &actor)))?;
                if let Some(reference) = rule_refs.and_then(|refs| refs.get(&step.step_id)) {
                    transaction.save_task_execution_policy(
                        task.id().as_str(),
                        &crate::TaskExecutionPolicy {
                            version: "1".into(),
                            rule_ref: Some(reference.clone()),
                            authorized_retry_limit: 0,
                            per_run_max_turns: step.execution.per_run_max_turns,
                            tools: None,
                        },
                    )?;
                }
                let creation = crate::CommandRequest {
                    id: format!("plan-create-{}", task.id().as_str()),
                    task_id: task.id().clone(),
                    expected_version: Some(0),
                    command: create,
                };
                transaction.reserve_command(&creation, &actor)?;
                transaction.finish_command(
                    &creation,
                    &actor,
                    &CommandResult {
                        version: 1,
                        fact: None,
                        outbox_ids: vec![],
                    },
                )?;
                transaction.save_customization(
                    task.id().as_str(),
                    &TaskCustomization {
                        plan_id: plan_id.into(),
                        plan_version: plan.version.clone(),
                        step_id: step.step_id.clone(),
                        template_ref: plan.template_ref.clone(),
                        role: plan
                            .definition
                            .roles
                            .iter()
                            .find(|r| r.role_id == step.role_id)
                            .ok_or(E::InvalidPlan)?
                            .clone(),
                        default_instance_id: plan.role_bindings[&step.role_id].clone(),
                        review_policy: step.review_policy,
                        execution: step.execution.clone(),
                        dependencies: step
                            .depends_on
                            .iter()
                            .map(|id| {
                                Ok(DependencyView {
                                    task_id: (*mappings.get(id).ok_or(E::InvalidPlan)?).clone(),
                                    step_id: id.clone(),
                                    title: plan
                                        .definition
                                        .steps
                                        .iter()
                                        .find(|step| &step.step_id == id)
                                        .ok_or(E::InvalidPlan)?
                                        .title
                                        .clone(),
                                    current_revision: 1,
                                    satisfied: false,
                                    acceptance_id: None,
                                })
                            })
                            .collect::<Result<_, E>>()?,
                    },
                )?;
            }
            plan.tasks = tasks.clone();
            plan.state = PlanState::Materialized;
        }
        transaction.save_plan(&plan)?;
        transaction.customization_finish(command_id, &canonical, &plan)?;
        transaction.commit()?;
        Ok(plan)
    }

    /// Admission is durable and idempotent; failed/ambiguous native writes are
    /// not refunded. Existing unconstrained Runs retain their original contract.
    pub fn admit_run_turn(&mut self, task: &TaskId, run: &str, turn: &str) -> Result<(), E> {
        identifier(turn)?;
        let tx = self.database.write()?;
        tx.admit_run_turn(task.as_str(), run, turn, None)?;
        tx.commit()
    }

    /// Reserves a Run input before committing its Conversation turn. Pending
    /// inputs count toward the same limit. The sole project writer must resolve
    /// them against that store on failure and after restart, never from a native
    /// send error. The source must be that Conversation store's persistent ID,
    /// not the Project ID. Finalized admissions are not made pending again.
    pub fn admit_pending_run_turn(
        &mut self,
        task: &TaskId,
        run: &str,
        turn: &str,
        conversation_store_id: &str,
    ) -> Result<(), E> {
        identifier(turn)?;
        identifier(conversation_store_id)?;
        let tx = self.database.write()?;
        tx.admit_run_turn(task.as_str(), run, turn, Some(conversation_store_id))?;
        tx.commit()
    }

    pub fn pending_run_turn_admissions(&self) -> Result<Vec<RunTurnAdmission>, E> {
        self.database.pending_run_turn_admissions()
    }

    /// Resolves only a pending input, idempotently and without changing Task
    /// state, authorization or Project counters. Old/finalized admissions are
    /// never refunded. A failed or mismatched Conversation query is not absence.
    pub fn resolve_run_turn_admission(
        &mut self,
        admission: &RunTurnAdmission,
        resolution: RunTurnAdmissionResolution,
    ) -> Result<(), E> {
        identifier(&admission.task_id)?;
        identifier(&admission.run_id)?;
        identifier(&admission.turn_id)?;
        identifier(&admission.conversation_store_id)?;
        let tx = self.database.write()?;
        tx.resolve_run_turn_admission(admission, resolution)?;
        tx.commit()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn grant_run_budget(
        &mut self,
        credential: &str,
        command_id: &str,
        task_id: &TaskId,
        run: &str,
        expected_version: u64,
        expected_limit: u32,
        new_limit: u32,
        reason: &str,
    ) -> Result<CommandResult, E> {
        identifier(command_id)?;
        text(reason, false)?;
        let actor = self.authenticate(credential)?;
        if actor.role != Role::User {
            return Err(E::Forbidden);
        }
        if new_limit <= expected_limit || new_limit > 10000 {
            return Err(E::InvalidInput);
        }
        let tx = self.database.write()?;
        let canonical = crate::sqlite::encode(&(
            task_id.as_str(),
            run,
            expected_version,
            expected_limit,
            new_limit,
            reason,
            actor,
        ))?;
        if let Some(result) = tx.customization_replay(command_id, &canonical)? {
            return Ok(result);
        }
        let view = tx.task(task_id.as_str())?;
        if view.version != expected_version {
            return Err(E::VersionConflict);
        }
        let record = view
            .task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == run)
            .ok_or(E::NotFound)?;
        if !record.is_live()
            || record.review_closed
            || view.task.control() == prismlab_domain::TaskControl::Cancelled
        {
            return Err(E::InvalidTransition);
        }
        let current = tx.run_customization(task_id.as_str(), run)?;
        if current.authorized_turn_limit != Some(expected_limit) {
            return Err(E::VersionConflict);
        }
        tx.save_budget_grant(
            task_id.as_str(),
            run,
            &RunBudgetGrant {
                command_id: command_id.into(),
                previous_limit: expected_limit,
                new_limit,
                reason: reason.into(),
            },
        )?;
        let result = CommandResult {
            version: tx.save_task(&view.task, view.version, None)?,
            fact: None,
            outbox_ids: vec![],
        };
        tx.customization_finish(command_id, &canonical, &result)?;
        tx.commit()?;
        Ok(result)
    }
}
