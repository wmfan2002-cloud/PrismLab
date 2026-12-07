use std::fmt;

use prismlab_domain::{InstanceId, Task, TaskId};
use serde::{Deserialize, Serialize};

use crate::{
    ApplicationError, Command, Database, Fact, FactKind, OutboundMessage, Principal, Role,
    SessionCommand, SessionRecord, TaskView, outbox, records,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyDenied;

/// Mandatory trusted host integration. The host authenticates the opaque handle
/// and establishes Project membership and Runtime bindings; caller-supplied roles
/// are not credentials. `authorize` must check control mode, approved scope,
/// budgets, retry side effects and runtime/tool capabilities. No policy is built in.
pub trait Policy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied>;
    fn authorize(
        &self,
        principal: &Principal,
        operation: PolicyOperation<'_>,
    ) -> Result<(), PolicyDenied>;
}

pub enum PolicyOperation<'a> {
    Command {
        task: &'a Task,
        command: &'a Command,
    },
    Delivery {
        task: &'a Task,
        message: &'a OutboundMessage,
    },
    /// Creating/starting native sessions requires host policy independently of
    /// approving a task. Facts from an already-started attempt do not reauthorize it.
    Session {
        session: Option<&'a SessionRecord>,
        session_id: &'a str,
        command: &'a SessionCommand,
    },
}

impl fmt::Debug for PolicyOperation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Command { .. } => "PolicyOperation::Command(<redacted>)",
            Self::Delivery { .. } => "PolicyOperation::Delivery(<redacted>)",
            Self::Session { .. } => "PolicyOperation::Session(<redacted>)",
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct CommandRequest {
    pub id: String,
    pub task_id: TaskId,
    /// `Some(0)` for creation; exact persistence version for other decisions.
    /// Incoming facts use `None`: receipt is never discarded for stale UI state.
    pub expected_version: Option<u64>,
    pub command: Command,
}

impl fmt::Debug for CommandRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandRequest")
            .field("expected_version", &self.expected_version)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FactDisposition {
    Applied,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    pub version: u64,
    pub fact: Option<FactDisposition>,
    pub outbox_ids: Vec<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct InboxRecord {
    pub id: String,
    pub task_id: TaskId,
    pub fact: Fact,
    pub principal: Principal,
    pub disposition: FactDisposition,
    /// Stable diagnostic category; never a native payload or SQL message.
    pub problem: Option<String>,
}

impl fmt::Debug for InboxRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InboxRecord")
            .field("disposition", &self.disposition)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    pub sequence: u64,
    pub command_id: String,
    pub operation: String,
    pub version: u64,
}

/// One in-process state owner. External writes happen only through an explicit
/// delivery callback, after committing the potentially-side-effecting boundary.
pub struct Application<P: Policy> {
    pub(crate) database: Database,
    pub(crate) policy: P,
}

impl<P: Policy> fmt::Debug for Application<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Application").finish_non_exhaustive()
    }
}

impl<P: Policy> Application<P> {
    pub fn new(database: Database, policy: P) -> Self {
        Self { database, policy }
    }

    /// Cheap revision stamp for trusted host read projections. The external
    /// component changes when another connection commits to this database.
    pub fn read_generation(&self) -> Result<(u64, u64), ApplicationError> {
        self.database.read_generation()
    }

    /// In-memory count of rows changed by this connection, including writes
    /// made through extension methods. No-op reconciliation leaves it stable.
    pub fn local_write_count(&self) -> u64 {
        self.database.local_write_count()
    }

    /// Releases the file-backed SQLite handle after an evicted owner has been
    /// shut down so private database files can be removed cleanly on Windows.
    pub fn detach_storage(&mut self) -> Result<(), ApplicationError> {
        self.database.detach_storage()
    }

    /// Local host inspection. Callers exposing a remote API must authenticate
    /// reads separately; this method is not an HTTP authorization boundary.
    pub fn task(&self, id: &TaskId) -> Result<TaskView, ApplicationError> {
        self.database.load_task(id)
    }

    /// Checks the trusted host's exact observation credential before it starts
    /// an owned channel. This records no fact and grants no execution permission.
    pub fn validate_runtime_channel(
        &self,
        credential: &str,
        task_id: &TaskId,
        run_id: &prismlab_domain::RunId,
        instance_id: &InstanceId,
    ) -> Result<(), ApplicationError> {
        let principal = self.authenticate(credential)?;
        match &principal.role {
            Role::Runtime {
                task,
                run,
                instance,
            } if task == task_id.as_str()
                && run == run_id.as_str()
                && instance == instance_id.as_str() => {}
            _ => return Err(ApplicationError::Forbidden),
        }
        let view = self.task(task_id)?;
        if !view
            .task
            .runs()
            .iter()
            .any(|run| run.id == *run_id && run.instance_id == *instance_id)
        {
            return Err(ApplicationError::BindingMismatch);
        }
        Ok(())
    }

    pub(crate) fn authenticate(&self, credential: &str) -> Result<Principal, ApplicationError> {
        let principal = self
            .policy
            .authenticate(credential)
            .map_err(|_| ApplicationError::Forbidden)?;
        if principal.project != self.database.project.as_str() {
            return Err(ApplicationError::ProjectMismatch);
        }
        TaskId::new(principal.subject.clone())?;
        match &principal.role {
            Role::Instance { instance } | Role::Coordinator { instance } => {
                InstanceId::new(instance.clone())?;
            }
            Role::SessionRuntime {
                session,
                attempt,
                instance,
            } => {
                prismlab_domain::SessionId::new(session.clone())?;
                prismlab_domain::SessionId::new(attempt.clone())?;
                InstanceId::new(instance.clone())?;
            }
            Role::Runtime {
                task,
                run,
                instance,
            } => {
                TaskId::new(task.clone())?;
                prismlab_domain::RunId::new(run.clone())?;
                InstanceId::new(instance.clone())?;
            }
            _ => {}
        }
        Ok(principal)
    }

    pub fn execute(
        &mut self,
        credential: &str,
        request: CommandRequest,
    ) -> Result<CommandResult, ApplicationError> {
        self.execute_configured(credential, request, None)
    }

    /// Trusted host entry point: the host resolves actual adapter configuration.
    /// Task provenance and dependency acceptances are filled here atomically.
    pub fn execute_configured(
        &mut self,
        credential: &str,
        request: CommandRequest,
        snapshot: Option<crate::ExecutionSnapshot>,
    ) -> Result<CommandResult, ApplicationError> {
        self.execute_inner(credential, request, snapshot, None, None, None, None, None)
    }

    /// Freeze the selected material versions atomically with a same-Run revision grant.
    pub fn execute_with_material_inputs(
        &mut self,
        credential: &str,
        request: CommandRequest,
        expected: crate::MaterialSelectionExpectation,
    ) -> Result<CommandResult, ApplicationError> {
        crate::validate_material_refs(&expected.inputs)?;
        crate::material_selection_version(&expected.version)?;
        if !matches!(&request.command, Command::Authorize { revision, target: crate::Target::ExistingRun(_), .. } if *revision == expected.revision)
        {
            return Err(ApplicationError::InvalidInput);
        }
        self.execute_inner(
            credential,
            request,
            None,
            None,
            Some(expected),
            None,
            None,
            None,
        )
    }

    /// Host-confirmed Fine rules are frozen with the same task CAS, command
    /// receipt and outbox as execution authorization. Ordinary callers keep
    /// their old entry points and acquire no implicit tool preapproval.
    pub fn execute_approved(
        &mut self,
        credential: &str,
        request: CommandRequest,
        snapshot: Option<crate::ExecutionSnapshot>,
        material_inputs: Option<crate::MaterialSelectionExpectation>,
        fine_grant: Option<crate::FineRuleGrant>,
    ) -> Result<CommandResult, ApplicationError> {
        if let Some(expected) = &material_inputs {
            crate::validate_material_refs(&expected.inputs)?;
            crate::material_selection_version(&expected.version)?;
            if !matches!(&request.command, Command::Authorize { revision, target: crate::Target::ExistingRun(_), .. } if *revision == expected.revision)
            {
                return Err(ApplicationError::InvalidInput);
            }
        }
        self.execute_inner(
            credential,
            request,
            snapshot,
            None,
            material_inputs,
            fine_grant,
            None,
            None,
        )
    }

    /// The host supplies the current Project coordinator only for an explicit
    /// user Reopen. Original request identity is retained for exact replay.
    pub fn execute_with_coordinator(
        &mut self,
        credential: &str,
        request: CommandRequest,
        coordinator: Option<String>,
    ) -> Result<CommandResult, ApplicationError> {
        self.execute_inner(
            credential,
            request,
            None,
            Some(coordinator),
            None,
            None,
            None,
            None,
        )
    }

    /// Recover an exact committed decision without attempting a new mutation.
    /// Authentication and the original principal/request binding are retained;
    /// current task control or CAS changes cannot hide an already-saved receipt.
    pub fn command_result(
        &mut self,
        credential: &str,
        request: &CommandRequest,
    ) -> Result<Option<CommandResult>, ApplicationError> {
        TaskId::new(request.id.clone())?;
        let principal = self.authenticate(credential)?;
        self.database.write()?.existing_command(request, &principal)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_inner(
        &mut self,
        credential: &str,
        request: CommandRequest,
        mut snapshot: Option<crate::ExecutionSnapshot>,
        reopen_coordinator: Option<Option<String>>,
        material_inputs: Option<crate::MaterialSelectionExpectation>,
        fine_grant: Option<crate::FineRuleGrant>,
        governance: Option<crate::DispatchApproval>,
        creation_rule: Option<crate::DispatchRuleRef>,
    ) -> Result<CommandResult, ApplicationError> {
        if matches!(
            request.command,
            Command::Handoff { .. }
                | Command::RebindCoordinator { .. }
                | Command::ReopenBound { .. }
                | Command::WithdrawRun { .. }
        ) {
            return Err(ApplicationError::Forbidden);
        }
        if let Some(grant) = &fine_grant {
            grant.rules.validate()?;
            if !grant.workspace.is_absolute()
                || !matches!(&request.command,
                Command::Authorize { authorization, revision, instance, .. }
                if *authorization == grant.authorization_id && *revision == grant.revision && *instance == grant.instance_id)
            {
                return Err(ApplicationError::InvalidInput);
            }
        }
        TaskId::new(request.id.clone())?;
        if let Command::RevokeAuthorization { command_id, .. } = &request.command
            && command_id != &request.id
        {
            return Err(ApplicationError::InvalidInput);
        }
        let principal = self.authenticate(credential)?;
        let incoming = matches!(request.command, Command::RecordFact(_));
        if incoming != request.expected_version.is_none() {
            return Err(ApplicationError::InvalidInput);
        }
        let project = self.database.project.clone();
        let transaction = self.database.write()?;
        if let Some(result) = transaction.existing_command(&request, &principal)? {
            if let Some(reference) = &creation_rule
                && transaction
                    .initial_task_execution_policy(request.task_id.as_str())?
                    .and_then(|policy| policy.rule_ref)
                    .as_ref()
                    != Some(reference)
            {
                return Err(ApplicationError::IdempotencyConflict);
            }
            if let Some(grant) = &fine_grant
                && transaction
                    .fine_rule_grant(request.task_id.as_str(), &grant.authorization_id)?
                    .as_ref()
                    != Some(grant)
            {
                return Err(ApplicationError::IdempotencyConflict);
            }
            if let Some(approval) = &governance {
                let Command::Authorize { authorization, .. } = &request.command else {
                    return Err(ApplicationError::InvalidInput);
                };
                if transaction
                    .dispatch_selection_grant(request.task_id.as_str(), authorization)?
                    .as_ref()
                    .map(|grant| &grant.approval)
                    != Some(approval)
                {
                    return Err(ApplicationError::IdempotencyConflict);
                }
            }
            return Ok(result);
        }
        let creating = matches!(request.command, Command::Create { .. });
        let (mut task, version) = if let Command::Create {
            coordinator,
            requirements,
        } = &request.command
        {
            if request.expected_version != Some(0) {
                return Err(ApplicationError::VersionConflict);
            }
            if transaction.contains_task(&request.task_id)? {
                return Err(ApplicationError::VersionConflict);
            }
            (
                Task::new(
                    project,
                    request.task_id.clone(),
                    coordinator.clone().map(InstanceId::new).transpose()?,
                    requirements.domain()?,
                ),
                0,
            )
        } else {
            let current = transaction.task(request.task_id.as_str())?;
            if !incoming && request.expected_version != Some(current.version) {
                return Err(ApplicationError::VersionConflict);
            }
            (current.task, current.version)
        };
        validate_role(&principal, &task, &request.command)?;
        if let Some(reference) = &creation_rule {
            if !creating {
                return Err(ApplicationError::InvalidInput);
            }
            transaction.dispatch_rule(reference)?;
        }
        if let Some(grant) = &fine_grant {
            if transaction.task_fine_rules(task.id().as_str(), grant.revision)? != grant.rules {
                return Err(ApplicationError::VersionConflict);
            }
            if let Some(domains) = &grant.domains {
                domains.validate_for(&grant.rules)?;
            }
        }
        if let Some(expected) = material_inputs {
            let (version, inputs) =
                transaction.task_material_inputs(task.id().as_str(), expected.revision)?;
            if version.to_string() != expected.version || inputs != expected.inputs {
                return Err(ApplicationError::VersionConflict);
            }
        }
        let customization = transaction.task_customization(task.id().as_str())?;
        if let Some(config) = &customization {
            if matches!(request.command, Command::Review(_))
                && config.review_policy == crate::ReviewPolicy::UserRequired
                && principal.role != Role::User
            {
                return Err(ApplicationError::HumanReviewRequired);
            }
            if matches!(
                request.command,
                Command::Authorize { .. } | Command::Dispatch { .. }
            ) {
                let dependencies = transaction.dependency_acceptances(task.id().as_str())?;
                if let Command::Authorize {
                    instance,
                    target: crate::Target::NewRun,
                    ..
                } = &request.command
                {
                    let frozen = snapshot
                        .as_mut()
                        .ok_or(ApplicationError::ConfigurationConfirmationRequired)?;
                    if frozen.instance.instance_id != *instance {
                        return Err(ApplicationError::BindingMismatch);
                    }
                    let policy = transaction.task_execution_policy(task.id().as_str())?;
                    crate::tool_resources::validate_grant(
                        policy
                            .as_ref()
                            .and_then(|value| value.tools.as_ref())
                            .or(Some(&config.execution.tools)),
                        &frozen.tools,
                        &principal,
                    )?;
                    frozen.plan_id = config.plan_id.clone();
                    frozen.plan_version = config.plan_version.clone();
                    frozen.step_id = config.step_id.clone();
                    frozen.template_ref = config.template_ref.clone();
                    frozen.role = config.role.clone();
                    frozen.per_run_max_turns = config.execution.per_run_max_turns;
                    frozen.dependencies = dependencies;
                }
                if let Command::Dispatch { authorization, .. } = &request.command
                    && transaction
                        .execution_grant(task.id().as_str(), authorization)?
                        .is_none()
                {
                    return Err(ApplicationError::ConfigurationConfirmationRequired);
                }
            }
        } else if snapshot.is_some() {
            return Err(ApplicationError::InvalidInput);
        }
        // Governance is opt-in for a Task, not for an individual endpoint. Once
        // enabled, all NewRun grants and Dispatch commands consume it here.
        let execution_policy = transaction.task_execution_policy(task.id().as_str())?;
        let mut selection_grant = None;
        match &request.command {
            Command::Authorize {
                authorization,
                revision,
                instance,
                target: crate::Target::NewRun,
            } => match (&execution_policy, &governance) {
                (Some(policy), Some(approval)) => {
                    if approval.selection.instance.instance_id != *instance {
                        return Err(ApplicationError::BindingMismatch);
                    }
                    if approval.selection.mode == "fine" && principal.role != Role::User {
                        return Err(ApplicationError::Forbidden);
                    }
                    crate::execution_policy::validate_selection(
                        &transaction,
                        &task,
                        policy,
                        &approval.selection,
                        &principal,
                        snapshot.as_ref(),
                    )?;
                    crate::execution_policy::validate_retry(
                        &transaction,
                        &task,
                        policy,
                        approval.retry.as_ref(),
                        &principal,
                    )?;
                    selection_grant = Some(crate::DispatchSelectionGrant {
                        authorization_id: authorization.clone(),
                        revision: *revision,
                        approval: approval.clone(),
                        actor: principal.clone(),
                    });
                }
                (Some(_), None) | (None, Some(_)) => {
                    return Err(ApplicationError::ExecutionPolicyRequired);
                }
                (None, None) => {}
            },
            Command::Dispatch {
                authorization,
                retry,
                ..
            } => {
                if let Some(policy) = &execution_policy {
                    let grant = transaction
                        .dispatch_selection_grant(task.id().as_str(), authorization)?
                        .ok_or(ApplicationError::ExecutionPolicyRequired)?;
                    let expected_retry = grant
                        .approval
                        .retry
                        .as_ref()
                        .map(|retry| (retry.after.clone(), retry.reason.clone()));
                    if &expected_retry != retry {
                        return Err(ApplicationError::BindingMismatch);
                    }
                    let authorized_snapshot =
                        transaction.execution_grant(task.id().as_str(), authorization)?;
                    crate::execution_policy::validate_selection(
                        &transaction,
                        &task,
                        policy,
                        &grant.approval.selection,
                        &grant.actor,
                        authorized_snapshot.as_ref(),
                    )?;
                    crate::execution_policy::validate_retry(
                        &transaction,
                        &task,
                        policy,
                        grant.approval.retry.as_ref(),
                        &grant.actor,
                    )?;
                    selection_grant = Some(grant);
                }
            }
            Command::RevokeAuthorization { authorization, .. } => {
                if execution_policy.is_none() {
                    return Err(ApplicationError::ExecutionPolicyRequired);
                }
                let grant = transaction
                    .dispatch_selection_grant(task.id().as_str(), authorization)?
                    .ok_or(ApplicationError::ExecutionPolicyRequired)?;
                if principal.role != Role::User && principal != grant.actor {
                    return Err(ApplicationError::Forbidden);
                }
                if transaction.dispatch_selection_has_run(task.id().as_str(), authorization)? {
                    return Err(ApplicationError::InvalidTransition);
                }
            }
            _ if governance.is_some() => return Err(ApplicationError::InvalidInput),
            _ => {}
        }
        if !incoming {
            self.policy
                .authorize(
                    &principal,
                    PolicyOperation::Command {
                        task: &task,
                        command: &request.command,
                    },
                )
                .map_err(|_| ApplicationError::PolicyDenied)?;
        }
        let mut applied_command = request.command.clone();
        if let Command::Reopen {
            destination,
            reason,
        } = &request.command
            && let Some(coordinator) = reopen_coordinator
        {
            if principal.role != Role::User {
                return Err(ApplicationError::Forbidden);
            }
            applied_command = Command::ReopenBound {
                destination: *destination,
                reason: reason.clone(),
                command_id: request.id.clone(),
                coordinator,
            };
        }
        let mut applied_principal = principal.clone();
        let mut inbox_id = None;
        let mut fact_state = None;
        let mut problem = None;
        if let Command::ReconcileFact { inbox_id: id } = &request.command {
            let record = transaction.inbox(id)?;
            if record.task_id != request.task_id {
                return Err(ApplicationError::BindingMismatch);
            }
            inbox_id = Some(id.clone());
            applied_command = Command::RecordFact(record.fact);
            applied_principal = record.principal;
            if record.disposition == FactDisposition::Applied {
                fact_state = Some(FactDisposition::Applied);
            }
        }
        let already_applied = fact_state.is_some();
        if !creating && !already_applied {
            match records::apply(&mut task, &applied_command, &applied_principal) {
                Ok(()) => {
                    if matches!(applied_command, Command::RecordFact(_)) {
                        fact_state = Some(FactDisposition::Applied);
                    }
                }
                Err(error) if matches!(applied_command, Command::RecordFact(_)) => {
                    fact_state = Some(FactDisposition::Pending);
                    problem = Some(format!("{error:?}"));
                }
                Err(error) => return Err(error),
            }
        }
        let step = !already_applied && fact_state != Some(FactDisposition::Pending);
        let next_version = transaction.save_task(
            &task,
            version,
            step.then_some((&applied_command, &applied_principal)),
        )?;
        if let Some(reference) = creation_rule {
            transaction.save_task_execution_policy(
                task.id().as_str(),
                &crate::TaskExecutionPolicy {
                    version: "1".into(),
                    rule_ref: Some(reference),
                    authorized_retry_limit: 0,
                    per_run_max_turns: None,
                    tools: None,
                },
            )?;
        }
        if let Some(grant) = &fine_grant {
            transaction.save_fine_rule_grant(task.id().as_str(), grant)?;
        }
        if let Some(grant) = &selection_grant {
            match &request.command {
                Command::Authorize { .. } => {
                    transaction.save_dispatch_selection_grant(task.id().as_str(), grant)?;
                }
                Command::Dispatch {
                    run, authorization, ..
                } => {
                    transaction.bind_dispatch_selection(task.id().as_str(), run, authorization)?;
                }
                _ => {}
            }
        }
        if let Command::Authorize {
            authorization,
            target: crate::Target::NewRun,
            ..
        } = &request.command
            && let Some(snapshot) = &snapshot
        {
            transaction.save_execution_grant(task.id().as_str(), authorization, snapshot)?;
        }
        if let Command::Dispatch {
            run, authorization, ..
        } = &request.command
            && let Some(mut snapshot) =
                transaction.execution_grant(task.id().as_str(), authorization)?
        {
            // Consumption is recorded at Dispatch, not a possibly earlier approval.
            snapshot.dependencies = transaction.dependency_acceptances(task.id().as_str())?;
            transaction.bind_execution(task.id().as_str(), run, &snapshot)?;
        }
        let mut result = CommandResult {
            version: next_version,
            fact: fact_state,
            outbox_ids: vec![],
        };
        // Reserve the id before dependent facts/messages; all writes share this transaction.
        transaction.reserve_command(&request, &principal)?;
        if let Command::RecordFact(fact) = &applied_command {
            let updating = inbox_id.is_some();
            transaction.save_inbox(
                &InboxRecord {
                    id: inbox_id.unwrap_or_else(|| request.id.clone()),
                    task_id: request.task_id.clone(),
                    fact: fact.clone(),
                    principal: applied_principal.clone(),
                    disposition: fact_state.expect("recorded fact has a disposition"),
                    problem,
                },
                updating,
            )?;
        }
        if step {
            result.outbox_ids =
                outbox::enqueue(&transaction, &request.id, &task, &applied_command)?;
        }
        transaction.finish_command(&request, &principal, &result)?;
        transaction.commit()?;
        Ok(result)
    }

    pub fn inbox(&self, id: &str) -> Result<InboxRecord, ApplicationError> {
        self.database.inbox(id)
    }

    pub fn audit(&self, task_id: &TaskId) -> Result<Vec<AuditRecord>, ApplicationError> {
        self.database.audit(task_id)
    }
}

pub(crate) fn validate_role(
    principal: &Principal,
    task: &Task,
    command: &Command,
) -> Result<(), ApplicationError> {
    if matches!(
        command,
        Command::Handoff { .. } | Command::RebindCoordinator { .. } | Command::ReopenBound { .. }
    ) {
        return if principal.role == Role::User {
            Ok(())
        } else {
            Err(ApplicationError::Forbidden)
        };
    }
    if matches!(command, Command::Create { .. }) {
        return match &principal.role {
            Role::User => Ok(()),
            Role::Coordinator { instance }
                if task.coordinator().map(InstanceId::as_str) == Some(instance.as_str()) =>
            {
                Ok(())
            }
            _ => Err(ApplicationError::Forbidden),
        };
    }
    if let Command::RecordFact(fact) = command {
        return match &principal.role {
            Role::Runtime {
                task: bound_task,
                run,
                instance,
            } if bound_task == task.id().as_str()
                && run == &fact.run_id
                && instance == &fact.instance_id =>
            {
                Ok(())
            }
            Role::Instance { instance } | Role::Coordinator { instance }
                if instance == &fact.instance_id
                    && matches!(
                        fact.kind,
                        FactKind::Adoption { .. } | FactKind::Submitted(_)
                    ) =>
            {
                Ok(())
            }
            _ => Err(ApplicationError::Forbidden),
        };
    }
    match &principal.role {
        Role::User => Ok(()),
        Role::Instance { instance } | Role::Coordinator { instance }
            if task.coordinator().map(InstanceId::as_str) == Some(instance.as_str()) =>
        {
            Ok(())
        }
        _ => Err(ApplicationError::Forbidden),
    }
}
