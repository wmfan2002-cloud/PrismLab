//! Source intents use the existing private journal and exact Application
//! receipts. A pending intent is a barrier, not a claimed object version.

use super::*;
use prismlab_application::{
    ApplicationError, Command, CommandRequest, CommandResult, PlanCommand, PlanView, Role,
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SourceTarget {
    Task { task: String },
    Revision { task: String, revision: u32 },
    Plan { plan: String, version: u64 },
}

impl SourceTarget {
    fn storage(&self) -> Result<(&'static str, String), E> {
        match self {
            Self::Task { task } => Ok(("task", task.clone())),
            Self::Revision { task, revision } => Ok(("revision", revision_key(task, *revision)?)),
            Self::Plan { plan, version } => Ok(("plan", plan_key(plan, &version.to_string())?)),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SourceBinding {
    target: SourceTarget,
    source: AssignmentSource,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RevisionCommand {
    id: String,
    task: String,
    expected_version: Option<u64>,
    command: Command,
}

impl RevisionCommand {
    fn from_request(request: &CommandRequest) -> Self {
        Self {
            id: request.id.clone(),
            task: request.task_id.as_str().into(),
            expected_version: request.expected_version,
            command: request.command.clone(),
        }
    }

    fn request(&self) -> Result<CommandRequest, E> {
        Ok(CommandRequest {
            id: self.id.clone(),
            task_id: TaskId::new(&self.task).map_err(|_| E::CorruptStore)?,
            expected_version: self.expected_version,
            command: self.command.clone(),
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SourceOperation {
    Plan {
        id: String,
        plan: String,
        expected_version: u64,
        command: PlanCommand,
    },
    Revision {
        request: RevisionCommand,
    },
}

impl SourceOperation {
    fn key(&self) -> Result<String, E> {
        match self {
            Self::Plan { id, .. } => encode(&("plan", id)),
            Self::Revision { request } => encode(&("revision", &request.id)),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SourceIntent {
    /// None is the original authenticated User actor, not a claimed tool flag.
    coordinator: Option<String>,
    operation: SourceOperation,
    bindings: Vec<SourceBinding>,
    completed: bool,
    abandoned: bool,
}

impl ConversationStore {
    fn member_source_intent(&self, key: &str) -> Result<Option<SourceIntent>, E> {
        self.connection
            .query_row(
                "SELECT record FROM member_assignment_sources WHERE kind='intent' AND id=?1",
                [key],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|record| decode(&record))
            .transpose()
    }

    fn begin_member_source_intent(&mut self, intent: SourceIntent) -> Result<SourceIntent, E> {
        let key = intent.operation.key()?;
        if let Some(previous) = self.member_source_intent(&key)? {
            if previous.coordinator != intent.coordinator || previous.operation != intent.operation
            {
                return Err(E::IdempotencyConflict);
            }
            return Ok(previous);
        }
        self.connection.execute(
            "INSERT INTO member_assignment_sources(kind,id,record) VALUES('intent',?1,?2)",
            params![key, encode(&intent)?],
        )?;
        Ok(intent)
    }

    fn pending_member_source_intents(&self) -> Result<Vec<SourceIntent>, E> {
        let mut statement = self.connection.prepare(
            "SELECT record FROM member_assignment_sources WHERE kind='intent' AND json_extract(record,'$.completed')=0 ORDER BY id",
        )?;
        statement
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| decode(&row?))
            .collect()
    }

    fn finish_member_source_intent(
        &mut self,
        intent: &SourceIntent,
        abandoned: bool,
    ) -> Result<(), E> {
        let key = intent.operation.key()?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: SourceIntent = decode(&transaction.query_row(
            "SELECT record FROM member_assignment_sources WHERE kind='intent' AND id=?1",
            [&key],
            |row| row.get::<_, String>(0),
        )?)?;
        if previous != *intent {
            return Err(E::IdempotencyConflict);
        }
        if previous.completed {
            return Ok(());
        }
        if !abandoned {
            for binding in &intent.bindings {
                let (kind, id) = binding.target.storage()?;
                if let Some(source) = super::binding(&transaction, kind, &id)? {
                    if source != binding.source {
                        return Err(E::IdempotencyConflict);
                    }
                } else {
                    transaction.execute(
                        "INSERT INTO member_assignment_sources(kind,id,record) VALUES(?1,?2,?3)",
                        params![kind, id, encode(&binding.source)?],
                    )?;
                }
            }
        }
        let completed = SourceIntent {
            completed: true,
            abandoned,
            ..intent.clone()
        };
        transaction.execute(
            "UPDATE member_assignment_sources SET record=?2 WHERE kind='intent' AND id=?1",
            params![key, encode(&completed)?],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(super) fn ensure_member_task_source_ready(&self, task: &str) -> Result<(), E> {
        if self.pending_member_source_intents()?.iter().flat_map(|intent| &intent.bindings)
            .any(|binding| matches!(&binding.target, SourceTarget::Task { task: owner } if owner == task))
        { return Err(E::MemberAssignmentSourcePending) }
        Ok(())
    }

    pub(super) fn ensure_member_revision_source_ready(
        &self,
        task: &str,
        revision: u32,
    ) -> Result<(), E> {
        self.ensure_member_task_source_ready(task)?;
        if self.pending_member_source_intents()?.iter().flat_map(|intent| &intent.bindings)
            .any(|binding| matches!(&binding.target, SourceTarget::Revision { task: owner, revision: version } if owner == task && *version <= revision))
        { return Err(E::MemberAssignmentSourcePending) }
        Ok(())
    }

    pub(super) fn ensure_member_plan_source_ready(
        &self,
        plan: &str,
        version: u64,
    ) -> Result<(), E> {
        if self.pending_member_source_intents()?.iter().flat_map(|intent| &intent.bindings)
            .any(|binding| matches!(&binding.target, SourceTarget::Plan { plan: owner, version: pending } if owner == plan && *pending <= version))
        { return Err(E::MemberAssignmentSourcePending) }
        Ok(())
    }
}

impl ProjectController {
    fn member_source_credential(&self, coordinator: Option<&str>) -> Result<String, E> {
        let (credential, role) = match coordinator {
            Some(instance) => (
                format!("coordinator-{instance}"),
                Role::Coordinator {
                    instance: instance.into(),
                },
            ),
            None => ("manual-user".into(), Role::User),
        };
        // Receipt recovery is local and remains usable while paused/handoff.
        self.add_principal(credential.clone(), role)?;
        Ok(credential)
    }

    fn member_plan_intent(
        &mut self,
        id: &str,
        plan: &str,
        expected_version: u64,
        command: &PlanCommand,
        coordinator: Option<&str>,
        source_call: Option<&str>,
    ) -> Result<SourceIntent, E> {
        let operation = SourceOperation::Plan {
            id: id.into(),
            plan: plan.into(),
            expected_version,
            command: command.clone(),
        };
        if let Some(previous) = self.conversation.member_source_intent(&operation.key()?)? {
            if previous.operation != operation || previous.coordinator.as_deref() != coordinator {
                return Err(E::IdempotencyConflict);
            }
            return Ok(previous);
        }
        let prior = if expected_version == 0 {
            None
        } else {
            self.conversation
                .assignment_for_plan(plan, &expected_version.to_string())?
        };
        let explicit = source_call
            .map(|call| self.conversation.explicit_member_call_source(call))
            .transpose()?
            .flatten();
        let source = match command {
            PlanCommand::Materialize { .. } | PlanCommand::MaterializeWithRules { .. } => {
                prior.clone().unwrap_or(AssignmentSource::Unrestricted)
            }
            _ => match explicit {
                Some(current) if current != AssignmentSource::Unrestricted => current,
                _ => match prior.clone() {
                    Some(previous) => previous,
                    None => source_call
                        .map(|call| {
                            self.conversation
                                .legacy_call_source(call, &mut BTreeSet::new())
                        })
                        .transpose()?
                        .flatten()
                        .unwrap_or(AssignmentSource::Unrestricted),
                },
            },
        }
        .request_source();
        let version = expected_version.checked_add(1).ok_or(E::InvalidInput)?;
        let mut bindings = vec![SourceBinding {
            target: SourceTarget::Plan {
                plan: plan.into(),
                version,
            },
            source: source.clone(),
        }];
        if let PlanCommand::Materialize { tasks, .. }
        | PlanCommand::MaterializeWithRules { tasks, .. } = command
        {
            // User materialization of an already generated plan is a no-op,
            // not authority to assign its original Tasks to new members.
            let current = self.application.plan(plan).map_err(crate::app_error)?;
            if current.state == prismlab_application::PlanState::Materialized
                && source_call.is_none()
            {
                bindings.clear();
            } else {
                let task_source = match source_call
                    .map(|call| self.conversation.explicit_member_call_source(call))
                    .transpose()?
                    .flatten()
                {
                    Some(current) if current != AssignmentSource::Unrestricted => {
                        if source == AssignmentSource::Unrestricted {
                            current
                        } else {
                            current.merge(source.clone())
                        }
                    }
                    _ => source,
                }
                .request_source();
                bindings.extend(tasks.iter().map(|task| SourceBinding {
                    target: SourceTarget::Task {
                        task: task.task_id.clone(),
                    },
                    source: task_source.clone(),
                }));
            }
        }
        self.conversation.begin_member_source_intent(SourceIntent {
            coordinator: coordinator.map(str::to_owned),
            operation,
            bindings,
            completed: false,
            abandoned: false,
        })
    }

    pub(crate) fn saved_member_plan_command(
        &self,
        id: &str,
        plan: &str,
        expected_version: u64,
    ) -> Result<Option<PlanCommand>, E> {
        let Some(intent) = self
            .conversation
            .member_source_intent(&encode(&("plan", id))?)?
        else {
            return Ok(None);
        };
        match intent.operation {
            SourceOperation::Plan {
                plan: original,
                expected_version: expected,
                command,
                ..
            } if original == plan
                && expected == expected_version
                && intent.coordinator.is_none() =>
            {
                Ok(Some(command))
            }
            _ => Err(E::IdempotencyConflict),
        }
    }

    pub(crate) fn change_plan_with_member_source(
        &mut self,
        id: &str,
        plan: &str,
        expected_version: u64,
        command: PlanCommand,
        coordinator: Option<&str>,
        source_call: Option<&str>,
    ) -> Result<PlanView, E> {
        self.reconcile_member_source_intents()?;
        let intent = self.member_plan_intent(
            id,
            plan,
            expected_version,
            &command,
            coordinator,
            source_call,
        )?;
        let credential = self.member_source_credential(intent.coordinator.as_deref())?;
        if let Some(result) = self
            .application
            .plan_command_result(&credential, id, plan, expected_version, &command)
            .map_err(crate::app_error)?
        {
            self.conversation
                .finish_member_source_intent(&intent, false)?;
            return Ok(result);
        }
        if intent.abandoned
            && !(coordinator.is_none()
                && matches!(
                    &command,
                    PlanCommand::Materialize { .. } | PlanCommand::MaterializeWithRules { .. }
                )
                && self.application.plan(plan).map_err(crate::app_error)?.state
                    == prismlab_application::PlanState::Materialized)
        {
            return Err(E::VersionConflict);
        }
        match self
            .application
            .change_plan(&credential, id, plan, expected_version, command.clone())
        {
            Ok(result) => {
                self.conversation
                    .finish_member_source_intent(&intent, false)?;
                Ok(result)
            }
            Err(error) => {
                if let Some(result) = self
                    .application
                    .plan_command_result(&credential, id, plan, expected_version, &command)
                    .map_err(crate::app_error)?
                {
                    self.conversation
                        .finish_member_source_intent(&intent, false)?;
                    return Ok(result);
                }
                if !matches!(error, ApplicationError::Busy | ApplicationError::Storage)
                    || !self.member_intent_can_commit(&intent)?
                {
                    self.conversation
                        .finish_member_source_intent(&intent, true)?;
                }
                Err(crate::app_error(error))
            }
        }
    }

    pub(crate) fn recover_member_plan_command(
        &mut self,
        id: &str,
        plan: &str,
        expected_version: u64,
        command: PlanCommand,
        coordinator: Option<&str>,
        source_call: Option<&str>,
    ) -> Result<bool, E> {
        let credential = self.member_source_credential(coordinator)?;
        if self
            .application
            .plan_command_result(&credential, id, plan, expected_version, &command)
            .map_err(crate::app_error)?
            .is_none()
        {
            return Ok(false);
        }
        let intent = self.member_plan_intent(
            id,
            plan,
            expected_version,
            &command,
            coordinator,
            source_call,
        )?;
        self.conversation
            .finish_member_source_intent(&intent, false)?;
        Ok(true)
    }

    fn member_revision_intent(
        &mut self,
        call: &str,
        request: &CommandRequest,
        revision: u32,
        coordinator: Option<&str>,
    ) -> Result<SourceIntent, E> {
        let operation = SourceOperation::Revision {
            request: RevisionCommand::from_request(request),
        };
        if let Some(previous) = self.conversation.member_source_intent(&operation.key()?)? {
            if previous.operation != operation || previous.coordinator.as_deref() != coordinator {
                return Err(E::IdempotencyConflict);
            }
            return Ok(previous);
        }
        let Command::Revise {
            revision: previous, ..
        } = &request.command
        else {
            return Err(E::InvalidInput);
        };
        if previous.checked_add(1) != Some(revision) {
            return Err(E::InvalidInput);
        }
        let source = match self.conversation.explicit_member_call_source(call)? {
            Some(current) if current != AssignmentSource::Unrestricted => current,
            _ => self
                .conversation
                .assignment_for_revision(request.task_id.as_str(), *previous)?,
        };
        self.conversation.begin_member_source_intent(SourceIntent {
            coordinator: coordinator.map(str::to_owned),
            operation,
            bindings: vec![SourceBinding {
                target: SourceTarget::Revision {
                    task: request.task_id.as_str().into(),
                    revision,
                },
                source,
            }],
            completed: false,
            abandoned: false,
        })
    }

    pub(crate) fn execute_member_revision_command(
        &mut self,
        call: &str,
        request: CommandRequest,
        revision: u32,
        coordinator: Option<&str>,
    ) -> Result<CommandResult, E> {
        self.reconcile_member_source_intents()?;
        let intent = self.member_revision_intent(call, &request, revision, coordinator)?;
        let credential = self.member_source_credential(intent.coordinator.as_deref())?;
        if let Some(result) = self
            .application
            .command_result(&credential, &request)
            .map_err(crate::app_error)?
        {
            self.conversation
                .finish_member_source_intent(&intent, false)?;
            return Ok(result);
        }
        if intent.abandoned {
            return Err(E::VersionConflict);
        }
        match self.application.execute(&credential, request.clone()) {
            Ok(result) => {
                self.conversation
                    .finish_member_source_intent(&intent, false)?;
                Ok(result)
            }
            Err(error) => {
                if let Some(result) = self
                    .application
                    .command_result(&credential, &request)
                    .map_err(crate::app_error)?
                {
                    self.conversation
                        .finish_member_source_intent(&intent, false)?;
                    return Ok(result);
                }
                if !matches!(error, ApplicationError::Busy | ApplicationError::Storage)
                    || !self.member_intent_can_commit(&intent)?
                {
                    self.conversation
                        .finish_member_source_intent(&intent, true)?;
                }
                Err(crate::app_error(error))
            }
        }
    }

    pub(crate) fn recover_member_revision_command(
        &mut self,
        call: &str,
        request: &CommandRequest,
        revision: u32,
        coordinator: Option<&str>,
    ) -> Result<bool, E> {
        let credential = self.member_source_credential(coordinator)?;
        if self
            .application
            .command_result(&credential, request)
            .map_err(crate::app_error)?
            .is_none()
        {
            return Ok(false);
        }
        let intent = self.member_revision_intent(call, request, revision, coordinator)?;
        self.conversation
            .finish_member_source_intent(&intent, false)?;
        Ok(true)
    }

    fn member_intent_can_commit(&self, intent: &SourceIntent) -> Result<bool, E> {
        match &intent.operation {
            SourceOperation::Revision { request } => {
                let current = self
                    .application
                    .task(&TaskId::new(&request.task).map_err(|_| E::CorruptStore)?)
                    .map_err(crate::app_error)?;
                Ok(request.expected_version == Some(current.version)
                    && current.task.control() == TaskControl::Active)
            }
            SourceOperation::Plan {
                plan,
                expected_version,
                command,
                ..
            } => {
                let current = match self.application.plan(plan) {
                    Ok(current) => current,
                    Err(ApplicationError::NotFound) => {
                        return Ok(
                            matches!(command, PlanCommand::Create { .. }) && *expected_version == 0
                        );
                    }
                    Err(error) => return Err(crate::app_error(error)),
                };
                if matches!(command, PlanCommand::Create { .. })
                    || current.state != prismlab_application::PlanState::Draft
                    || current.version != expected_version.to_string()
                {
                    return Ok(false);
                }
                if let PlanCommand::Materialize { tasks, .. }
                | PlanCommand::MaterializeWithRules { tasks, .. } = command
                {
                    for mapping in tasks {
                        match self
                            .application
                            .task(&TaskId::new(&mapping.task_id).map_err(|_| E::CorruptStore)?)
                        {
                            Ok(_) => return Ok(false),
                            Err(ApplicationError::NotFound) => {}
                            Err(error) => return Err(crate::app_error(error)),
                        }
                    }
                }
                Ok(true)
            }
        }
    }

    pub(crate) fn reconcile_member_source_intents(&mut self) -> Result<(), E> {
        for intent in self.conversation.pending_member_source_intents()? {
            let credential = self.member_source_credential(intent.coordinator.as_deref())?;
            let receipt = match &intent.operation {
                SourceOperation::Plan {
                    id,
                    plan,
                    expected_version,
                    command,
                } => self
                    .application
                    .plan_command_result(&credential, id, plan, *expected_version, command)
                    .map(|result| result.is_some()),
                SourceOperation::Revision { request } => self
                    .application
                    .command_result(&credential, &request.request()?)
                    .map(|result| result.is_some()),
            };
            let committed = match receipt {
                Ok(committed) => committed,
                Err(ApplicationError::IdempotencyConflict) => {
                    // This command ID belongs to a different exact request;
                    // the pending source intent cannot ever publish effects.
                    self.conversation
                        .finish_member_source_intent(&intent, true)?;
                    continue;
                }
                Err(error) => return Err(crate::app_error(error)),
            };
            if committed {
                self.conversation
                    .finish_member_source_intent(&intent, false)?;
            } else if !self.member_intent_can_commit(&intent)? {
                // A healthy absent receipt and failed original CAS prove this
                // intent cannot own a later command's version or random Task ID.
                self.conversation
                    .finish_member_source_intent(&intent, true)?;
            }
        }
        Ok(())
    }

    pub(crate) fn initialize_member_source_bindings(&mut self) -> Result<(), E> {
        self.reconcile_member_source_intents()?;
        let complete = self.conversation.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM member_assignment_sources WHERE kind='bootstrap' AND id='native-v14-sources')",
            [], |row| row.get::<_, bool>(0),
        )?;
        if !complete {
            self.bootstrap_member_plan_sources()?;
            self.bootstrap_member_plan_task_sources()?;
            self.bootstrap_member_revision_sources()?;
            self.conversation.connection.execute(
                "INSERT INTO member_assignment_sources(kind,id,record) VALUES('bootstrap','native-v14-sources','{\"completed\":true}')", [],
            )?;
        }
        self.reconcile_member_source_intents()
    }

    fn bootstrap_member_plan_task_sources(&mut self) -> Result<(), E> {
        let mut after = None;
        loop {
            let page = self
                .application
                .task_page(after.as_deref(), 256)
                .map_err(crate::app_error)?;
            for view in page.items {
                let task = view.task.id().as_str();
                if super::binding(&self.conversation.connection, "task", task)?.is_some() {
                    continue;
                }
                if let Some(configuration) = self
                    .application
                    .task_customization(view.task.id())
                    .map_err(crate::app_error)?
                {
                    let source = self
                        .conversation
                        .assignment_for_plan(&configuration.plan_id, &configuration.plan_version)?
                        .unwrap_or(AssignmentSource::Unrestricted);
                    self.conversation
                        .freeze_assignment_source("task", task, &source)?;
                }
            }
            after = page.next_after;
            if after.is_none() {
                break;
            }
        }
        Ok(())
    }
}
