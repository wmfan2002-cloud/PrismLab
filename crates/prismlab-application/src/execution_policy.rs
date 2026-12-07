//! Optional, conversation-local execution governance. Rules select eligible
//! instances; the trusted host resolves availability and native configuration.
//! An authorization freezes that selection independently of plan templates.
use std::collections::BTreeSet;

use prismlab_domain::{ExecutionTarget, RunExit, RunReason, RunRecord, Task, TaskControl, TaskId};
use serde::{Deserialize, Serialize};

use crate::{
    Application, ApplicationError as E, Command, CommandRequest, CommandResult, ExecutionSnapshot,
    FineRuleGrant, Policy, Principal, ResolvedModel, ResolvedTools, Role, SnapshotInstance, Target,
    customization_version, sqlite::StoreTransaction,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchRuleRef {
    pub rule_id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchRuleDefinition {
    pub name: String,
    pub primary_instance_id: String,
    #[serde(default)]
    pub fallback_instance_ids: Vec<String>,
    #[serde(default)]
    pub allow_pre_start_fallback: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchRule {
    pub rule_id: String,
    pub version: String,
    pub definition: DispatchRuleDefinition,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskExecutionPolicyInput {
    pub rule_ref: Option<DispatchRuleRef>,
    /// Additional Runs the coordinator may create without another user approval.
    /// Every persisted Retry counts, including earlier explicitly approved Runs.
    #[serde(default)]
    pub authorized_retry_limit: u32,
    pub per_run_max_turns: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<crate::ToolSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskExecutionPolicy {
    pub version: String,
    pub rule_ref: Option<DispatchRuleRef>,
    pub authorized_retry_limit: u32,
    pub per_run_max_turns: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<crate::ToolSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskExecutionPolicyView {
    pub policy: Option<TaskExecutionPolicy>,
    pub used_retries: u32,
    pub remaining_retries: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskExecutionPolicyReceipt {
    pub version: u64,
    pub policy: TaskExecutionPolicy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DispatchCandidateSkipKind {
    ConfirmedUnavailable,
    Incompatible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchCandidateSkip {
    pub instance_id: String,
    pub kind: DispatchCandidateSkipKind,
    pub reason: String,
}

/// Host-resolved selection. Membership, actual instance versions, mode support
/// and common authorization/budget blockers are checked by the trusted host.
/// Unknown availability is not a confirmed-unavailable candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchSelection {
    pub policy_version: String,
    pub rule_ref: Option<DispatchRuleRef>,
    pub instance: SnapshotInstance,
    pub mode: String,
    pub model: ResolvedModel,
    pub tools: ResolvedTools,
    pub per_run_max_turns: Option<u32>,
    /// Zero records that the conversation had no user-selected turn limit.
    pub project_max_turns_at_dispatch: u32,
    pub native_configuration_source: String,
    #[serde(default)]
    pub skipped_candidates: Vec<DispatchCandidateSkip>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryDispatchCheck {
    pub after: String,
    pub reason: String,
    pub side_effect_check_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchApproval {
    pub selection: DispatchSelection,
    pub retry: Option<RetryDispatchCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchSelectionGrant {
    pub authorization_id: String,
    pub revision: u32,
    pub approval: DispatchApproval,
    /// Authentication supplies the authorizer, never a DTO or runtime claim.
    pub actor: Principal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunTerminalState {
    Succeeded,
    Failed,
    Interrupted,
    Withdrawn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideEffectConclusion {
    SafeToRetry,
    NeedsReconciliation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSideEffectCheckInput {
    pub check_id: String,
    pub run_id: String,
    pub observed_terminal_state: RunTerminalState,
    pub conclusion: SideEffectConclusion,
    pub evidence: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSideEffectState {
    pub terminal: RunTerminalState,
    pub dispatched_revision: u32,
    pub adopted_revisions: Vec<u32>,
    pub delivered: bool,
    pub started: bool,
    /// Exact input attempts whose native acknowledgement is still unknown.
    /// A SafeToRetry check assesses their effects; it does not forge delivery.
    pub unconfirmed_inputs: Vec<RunSideEffectInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSideEffectInput {
    pub message_id: u64,
    pub attempt: u64,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSideEffectCheck {
    pub check_id: String,
    pub task_id: String,
    pub run_id: String,
    pub observed_state: RunSideEffectState,
    pub conclusion: SideEffectConclusion,
    pub evidence: Vec<String>,
    pub checker: Principal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSideEffectCheckReceipt {
    pub version: u64,
    pub check: RunSideEffectCheck,
}

fn id(value: &str) -> Result<(), E> {
    crate::customization::identifier(value).map_err(|_| E::InvalidInput)
}

fn text(value: &str) -> Result<(), E> {
    crate::customization::text(value, false).map_err(|_| E::InvalidInput)
}

impl DispatchRuleRef {
    pub fn validate(&self) -> Result<(), E> {
        id(&self.rule_id)?;
        customization_version(&self.version).map(|_| ())
    }
}

impl DispatchRuleDefinition {
    pub fn validate(&self) -> Result<(), E> {
        text(&self.name)?;
        id(&self.primary_instance_id)?;
        if self.fallback_instance_ids.len() > 100 {
            return Err(E::InvalidInput);
        }
        let mut instances = BTreeSet::from([&self.primary_instance_id]);
        for instance in &self.fallback_instance_ids {
            id(instance)?;
            if !instances.insert(instance) {
                return Err(E::InvalidInput);
            }
        }
        Ok(())
    }
}

impl TaskExecutionPolicyInput {
    pub fn validate(&self) -> Result<(), E> {
        if let Some(crate::ToolSelection::InheritPlusPinned { resources }) = &self.tools {
            crate::tool_resources::validate_refs(resources)?;
        }
        // The old exclusive Selected contract belongs to verified plan execution.
        if matches!(self.tools, Some(crate::ToolSelection::Selected { .. })) {
            return Err(E::InvalidInput);
        }
        if let Some(reference) = &self.rule_ref {
            reference.validate()?;
        }
        if self.authorized_retry_limit > 10000
            || self.per_run_max_turns.is_some_and(|n| n == 0 || n > 10000)
        {
            return Err(E::InvalidInput);
        }
        Ok(())
    }
}

impl DispatchSelection {
    pub fn validate(&self) -> Result<(), E> {
        customization_version(&self.policy_version)?;
        if let Some(reference) = &self.rule_ref {
            reference.validate()?;
        }
        id(&self.instance.instance_id)?;
        customization_version(&self.instance.version)?;
        text(&self.instance.label)?;
        text(&self.instance.runtime)?;
        if !matches!(self.mode.as_str(), "automatic" | "fine")
            || self.per_run_max_turns.is_some_and(|n| n == 0 || n > 10000)
            || self.skipped_candidates.len() > 100
        {
            return Err(E::InvalidInput);
        }
        text(&self.native_configuration_source)?;
        text(&self.model.kind)?;
        text(&self.model.source)?;
        if let Some(model) = &self.model.id {
            text(model)?;
        }
        text(&self.tools.strategy)?;
        text(&self.tools.external_mcp)?;
        text(&self.tools.skills)?;
        if let Some(tools) = &self.tools.builtin_tools {
            if tools.len() > 100 {
                return Err(E::InvalidInput);
            }
            for tool in tools {
                text(tool)?;
            }
        }
        for skipped in &self.skipped_candidates {
            id(&skipped.instance_id)?;
            text(&skipped.reason)?;
        }
        Ok(())
    }
}

impl DispatchApproval {
    pub fn validate(&self) -> Result<(), E> {
        self.selection.validate()?;
        if let Some(retry) = &self.retry {
            id(&retry.after)?;
            id(&retry.side_effect_check_id)?;
            text(&retry.reason)?;
        }
        Ok(())
    }
}

impl RunSideEffectCheckInput {
    pub fn validate(&self) -> Result<(), E> {
        id(&self.check_id)?;
        id(&self.run_id)?;
        if self.evidence.is_empty() || self.evidence.len() > 100 {
            return Err(E::InvalidInput);
        }
        for evidence in &self.evidence {
            text(evidence)?;
        }
        Ok(())
    }
}

pub(crate) fn retry_count(task: &Task) -> Result<u32, E> {
    task.runs()
        .iter()
        .filter(|run| matches!(run.reason, RunReason::Retry { .. }))
        .count()
        .try_into()
        .map_err(|_| E::CorruptStore)
}

fn observed_state(run: &RunRecord) -> Result<RunSideEffectState, E> {
    let terminal = match (run.exit, run.withdrawal.as_ref()) {
        (Some(RunExit::Succeeded), _) => RunTerminalState::Succeeded,
        (Some(RunExit::Failed), _) => RunTerminalState::Failed,
        (Some(RunExit::Interrupted), _) => RunTerminalState::Interrupted,
        (None, Some(_)) => RunTerminalState::Withdrawn,
        (None, None) => return Err(E::SideEffectCheckRequired),
    };
    Ok(RunSideEffectState {
        terminal,
        dispatched_revision: run.dispatched_revision.get(),
        adopted_revisions: run.adopted_revisions.iter().map(|r| r.get()).collect(),
        delivered: run.delivered,
        started: run.started,
        unconfirmed_inputs: vec![],
    })
}

fn ensure_decision_actor(actor: &Principal, task: &Task) -> Result<(), E> {
    match &actor.role {
        Role::User => Ok(()),
        Role::Coordinator { instance } | Role::Instance { instance }
            if task.coordinator().map(|id| id.as_str()) == Some(instance.as_str()) =>
        {
            Ok(())
        }
        _ => Err(E::Forbidden),
    }
}

impl<P: Policy> Application<P> {
    /// Atomically classifies new work under an existing user-approved rule.
    /// No positive retry permission or ungoverned intermediate Task is created.
    pub fn create_task_with_dispatch_rule(
        &mut self,
        credential: &str,
        request: CommandRequest,
        reference: DispatchRuleRef,
    ) -> Result<CommandResult, E> {
        reference.validate()?;
        if !matches!(request.command, Command::Create { .. }) {
            return Err(E::InvalidInput);
        }
        self.execute_inner(
            credential,
            request,
            None,
            None,
            None,
            None,
            None,
            Some(reference),
        )
    }
    pub fn dispatch_rules(&self) -> Result<Vec<DispatchRule>, E> {
        self.database.dispatch_rules()
    }

    pub fn dispatch_rule(&self, reference: &DispatchRuleRef) -> Result<DispatchRule, E> {
        reference.validate()?;
        self.database.dispatch_rule(reference)
    }

    /// Creates v1 at expected_version=0; later changes append immutable versions.
    pub fn change_dispatch_rule(
        &mut self,
        credential: &str,
        command_id: &str,
        rule_id: &str,
        expected_version: u64,
        definition: DispatchRuleDefinition,
    ) -> Result<DispatchRule, E> {
        id(command_id)?;
        id(rule_id)?;
        definition.validate()?;
        let actor = self.authenticate(credential)?;
        if actor.role != Role::User {
            return Err(E::Forbidden);
        }
        let canonical = crate::sqlite::encode(&(
            "change_dispatch_rule",
            rule_id,
            expected_version,
            &definition,
            &actor,
        ))?;
        let tx = self.database.write()?;
        if let Some(result) = tx.execution_policy_replay(command_id, &canonical)? {
            return Ok(result);
        }
        if tx.dispatch_rule_version(rule_id)? != expected_version {
            return Err(E::VersionConflict);
        }
        let rule = DispatchRule {
            rule_id: rule_id.into(),
            version: next_version(expected_version)?,
            definition,
        };
        tx.save_dispatch_rule(&rule)?;
        tx.execution_policy_finish(command_id, &canonical, &rule)?;
        tx.commit()?;
        Ok(rule)
    }

    pub fn task_execution_policy(&self, task: &TaskId) -> Result<TaskExecutionPolicyView, E> {
        self.database.task_execution_policy_view(task.as_str())
    }

    /// Only the user changes execution candidates or autonomous retry limits.
    /// A pending unused authorization must be resolved before replacing its
    /// policy; live Runs keep the configuration frozen at their own Dispatch.
    #[allow(clippy::too_many_arguments)]
    pub fn set_task_execution_policy(
        &mut self,
        credential: &str,
        command_id: &str,
        task: &TaskId,
        expected_task_version: u64,
        expected_policy_version: u64,
        input: TaskExecutionPolicyInput,
    ) -> Result<TaskExecutionPolicyReceipt, E> {
        id(command_id)?;
        input.validate()?;
        let actor = self.authenticate(credential)?;
        if actor.role != Role::User {
            return Err(E::Forbidden);
        }
        let canonical = crate::sqlite::encode(&(
            "set_task_execution_policy",
            task.as_str(),
            expected_task_version,
            expected_policy_version,
            &input,
            &actor,
        ))?;
        let tx = self.database.write()?;
        if let Some(result) = tx.execution_policy_replay(command_id, &canonical)? {
            return Ok(result);
        }
        let view = tx.task(task.as_str())?;
        if view.version != expected_task_version {
            return Err(E::VersionConflict);
        }
        if view.task.control() == TaskControl::Cancelled
            || view.task.authorizations().iter().any(|grant| {
                grant.target == ExecutionTarget::NewRun
                    && grant.used_by.is_none()
                    && grant.revoked.is_none()
                    && grant.revision == view.task.current_revision().number
            })
        {
            return Err(E::InvalidTransition);
        }
        let current = tx.task_execution_policy(task.as_str())?;
        if current
            .as_ref()
            .map(|p| customization_version(&p.version))
            .transpose()?
            .unwrap_or(0)
            != expected_policy_version
        {
            return Err(E::VersionConflict);
        }
        if let Some(reference) = &input.rule_ref {
            tx.dispatch_rule(reference)?;
        }
        let policy = TaskExecutionPolicy {
            version: next_version(expected_policy_version)?,
            rule_ref: input.rule_ref,
            authorized_retry_limit: input.authorized_retry_limit,
            per_run_max_turns: input.per_run_max_turns,
            tools: input.tools,
        };
        tx.save_task_execution_policy(task.as_str(), &policy)?;
        let result = TaskExecutionPolicyReceipt {
            version: tx.save_task(&view.task, view.version, None)?,
            policy,
        };
        tx.execution_policy_finish(command_id, &canonical, &result)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn dispatch_selection_grant(
        &self,
        task: &TaskId,
        authorization: &str,
    ) -> Result<Option<DispatchSelectionGrant>, E> {
        id(authorization)?;
        self.task(task)?;
        self.database
            .dispatch_selection_grant(task.as_str(), authorization)
    }

    pub fn run_dispatch_selection(
        &self,
        task: &TaskId,
        run: &str,
    ) -> Result<Option<DispatchSelectionGrant>, E> {
        id(run)?;
        let view = self.task(task)?;
        if !view
            .task
            .runs()
            .iter()
            .any(|record| record.id.as_str() == run)
        {
            return Err(E::NotFound);
        }
        self.database.run_dispatch_selection(task.as_str(), run)
    }

    pub fn run_side_effect_checks(
        &self,
        task: &TaskId,
        run: &str,
    ) -> Result<Vec<RunSideEffectCheck>, E> {
        id(run)?;
        let view = self.task(task)?;
        if !view
            .task
            .runs()
            .iter()
            .any(|record| record.id.as_str() == run)
        {
            return Err(E::NotFound);
        }
        self.database.run_side_effect_checks(task.as_str(), run)
    }

    /// Read-only preflight for the latest ended Run. Dispatch repeats this
    /// check in its write transaction; a preview is not an execution permit.
    pub fn check_run_side_effect_check(&self, task: &TaskId, check_id: &str) -> Result<(), E> {
        id(check_id)?;
        self.database
            .check_run_side_effect_check(task.as_str(), check_id)
    }

    /// Explicitly withdraw a still-unused governed grant before confirming a
    /// replacement. A persisted/unknown dispatch is never treated as unused.
    #[allow(clippy::too_many_arguments)]
    pub fn revoke_governed_authorization(
        &mut self,
        credential: &str,
        command_id: &str,
        task: &TaskId,
        expected_task_version: u64,
        authorization_id: &str,
        reason: &str,
    ) -> Result<CommandResult, E> {
        id(command_id)?;
        id(authorization_id)?;
        text(reason)?;
        self.execute(
            credential,
            CommandRequest {
                id: command_id.into(),
                task_id: task.clone(),
                expected_version: Some(expected_task_version),
                command: Command::RevokeAuthorization {
                    authorization: authorization_id.into(),
                    command_id: command_id.into(),
                    reason: reason.into(),
                },
            },
        )
    }

    pub fn record_run_side_effect_check(
        &mut self,
        credential: &str,
        command_id: &str,
        task: &TaskId,
        expected_task_version: u64,
        input: RunSideEffectCheckInput,
    ) -> Result<RunSideEffectCheckReceipt, E> {
        id(command_id)?;
        input.validate()?;
        let actor = self.authenticate(credential)?;
        let canonical = crate::sqlite::encode(&(
            "record_run_side_effect_check",
            task.as_str(),
            expected_task_version,
            &input,
            &actor,
        ))?;
        let tx = self.database.write()?;
        if let Some(result) = tx.execution_policy_replay(command_id, &canonical)? {
            return Ok(result);
        }
        let view = tx.task(task.as_str())?;
        ensure_decision_actor(&actor, &view.task)?;
        if view.version != expected_task_version {
            return Err(E::VersionConflict);
        }
        let run = view
            .task
            .runs()
            .iter()
            .find(|record| record.id.as_str() == input.run_id)
            .ok_or(E::NotFound)?;
        let mut state = observed_state(run)?;
        state.unconfirmed_inputs = tx.run_unconfirmed_inputs(task.as_str(), &input.run_id)?;
        if state.terminal != input.observed_terminal_state {
            return Err(E::BindingMismatch);
        }
        if input.conclusion == SideEffectConclusion::SafeToRetry {
            tx.ensure_run_execution_quiescent(task.as_str(), &input.run_id)?;
        }
        let check = RunSideEffectCheck {
            check_id: input.check_id,
            task_id: task.as_str().into(),
            run_id: input.run_id,
            observed_state: state,
            conclusion: input.conclusion,
            evidence: input.evidence,
            checker: actor,
        };
        tx.save_run_side_effect_check(&check)?;
        let result = RunSideEffectCheckReceipt {
            version: tx.save_task(&view.task, view.version, None)?,
            check,
        };
        tx.execution_policy_finish(command_id, &canonical, &result)?;
        tx.commit()?;
        Ok(result)
    }

    /// Trusted-host new-Run authorization, after availability and any Fine user
    /// confirmation. Selection and retry evidence commit with the Task CAS.
    /// Dispatch still uses execute(); it cannot bypass the frozen governance.
    pub fn execute_governed(
        &mut self,
        credential: &str,
        request: CommandRequest,
        snapshot: Option<ExecutionSnapshot>,
        fine_grant: Option<FineRuleGrant>,
        approval: DispatchApproval,
    ) -> Result<CommandResult, E> {
        approval.validate()?;
        if !matches!(
            request.command,
            Command::Authorize {
                target: Target::NewRun,
                ..
            }
        ) {
            return Err(E::InvalidInput);
        }
        self.execute_inner(
            credential,
            request,
            snapshot,
            None,
            None,
            fine_grant,
            Some(approval),
            None,
        )
    }
}

fn next_version(version: u64) -> Result<String, E> {
    version
        .checked_add(1)
        .filter(|version| *version < i64::MAX as u64)
        .map(|version| version.to_string())
        .ok_or(E::InvalidInput)
}

pub(crate) fn validate_selection(
    tx: &StoreTransaction<'_>,
    task: &Task,
    policy: &TaskExecutionPolicy,
    selection: &DispatchSelection,
    actor: &Principal,
    snapshot: Option<&ExecutionSnapshot>,
) -> Result<(), E> {
    selection.validate()?;
    if selection.policy_version != policy.version {
        return Err(E::VersionConflict);
    }
    // An explicitly confirmed user selection is a one-Run exception, not a
    // mutation of the Task rule or a coordinator's permission to expand it.
    if selection.rule_ref != policy.rule_ref
        && !(actor.role == Role::User && selection.rule_ref.is_none())
    {
        return Err(E::Forbidden);
    }
    let customization = tx.task_customization(task.id().as_str())?;
    crate::tool_resources::validate_grant(
        policy
            .tools
            .as_ref()
            .or_else(|| customization.as_ref().map(|config| &config.execution.tools)),
        &selection.tools,
        actor,
    )?;
    let template_limit = customization.and_then(|config| config.execution.per_run_max_turns);
    let limit = match (policy.per_run_max_turns, template_limit) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    if selection.per_run_max_turns != limit {
        return Err(E::BindingMismatch);
    }
    if let Some(snapshot) = snapshot
        && (selection.instance != snapshot.instance
            || selection.mode != snapshot.mode
            || selection.model != snapshot.model
            || selection.tools != snapshot.tools
            || selection.project_max_turns_at_dispatch != snapshot.project_max_turns_at_dispatch
            || selection.native_configuration_source != snapshot.native_configuration_source)
    {
        return Err(E::BindingMismatch);
    }
    if let Some(reference) = &selection.rule_ref {
        let rule = tx.dispatch_rule(reference)?;
        let candidates = std::iter::once(&rule.definition.primary_instance_id)
            .chain(rule.definition.fallback_instance_ids.iter())
            .collect::<Vec<_>>();
        let chosen = candidates
            .iter()
            .position(|candidate| **candidate == selection.instance.instance_id)
            .ok_or(E::Forbidden)?;
        if (chosen != 0 && !rule.definition.allow_pre_start_fallback && actor.role != Role::User)
            || selection.skipped_candidates.len() != chosen
            || selection
                .skipped_candidates
                .iter()
                .zip(candidates.iter())
                .any(|(skip, candidate)| skip.instance_id.as_str() != candidate.as_str())
        {
            return Err(E::Forbidden);
        }
    } else if !selection.skipped_candidates.is_empty() {
        return Err(E::InvalidInput);
    }
    Ok(())
}

pub(crate) fn validate_retry(
    tx: &StoreTransaction<'_>,
    task: &Task,
    policy: &TaskExecutionPolicy,
    retry: Option<&RetryDispatchCheck>,
    authorizer: &Principal,
) -> Result<(), E> {
    let Some(previous) = task.runs().last() else {
        return if retry.is_none() {
            Ok(())
        } else {
            Err(E::BindingMismatch)
        };
    };
    let retry = retry.ok_or(E::SideEffectCheckRequired)?;
    if retry.after != previous.id.as_str() {
        return Err(E::BindingMismatch);
    }
    if authorizer.role != Role::User && retry_count(task)? >= policy.authorized_retry_limit {
        return Err(E::RetryLimitExhausted);
    }
    validate_side_effect_check(tx, task, &retry.side_effect_check_id)
}

pub(crate) fn validate_side_effect_check(
    tx: &StoreTransaction<'_>,
    task: &Task,
    check_id: &str,
) -> Result<(), E> {
    let previous = task.runs().last().ok_or(E::BindingMismatch)?;
    let check = tx
        .latest_run_side_effect_check(task.id().as_str(), previous.id.as_str())?
        .ok_or(E::SideEffectCheckRequired)?;
    let mut current_state = observed_state(previous)?;
    current_state.unconfirmed_inputs =
        tx.run_unconfirmed_inputs(task.id().as_str(), previous.id.as_str())?;
    if check.check_id != check_id
        || check.observed_state != current_state
        || check.conclusion != SideEffectConclusion::SafeToRetry
    {
        return Err(E::SideEffectCheckRequired);
    }
    tx.ensure_run_execution_quiescent(task.id().as_str(), previous.id.as_str())
}
