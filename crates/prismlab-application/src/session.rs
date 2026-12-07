use std::{
    fmt,
    path::{Component, PathBuf},
};

use prismlab_domain::{
    InstanceId, NativeSessionId, ProjectId, RunId, SessionId, SessionRegistration, TaskControl,
    TaskId, TaskStatus,
};
use serde::{Deserialize, Serialize};

use crate::{Application, ApplicationError, Policy, PolicyOperation, Role};

/// Host-selected private state location. The host must verify ownership and path
/// containment; this layer validates syntax and persists the exact path without
/// opening a runtime directory or reading configuration/authentication files.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionIntent {
    pub project: String,
    pub instance: String,
    pub runtime: String,
    pub runtime_version: String,
    pub private_state_dir: PathBuf,
    pub creation_attempt: String,
    /// Initial creation-attempt routing only, not part of the native session's
    /// permanent identity. A resumed connection can bind a different approved Run.
    pub run_binding: Option<SessionRunBinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRunBinding {
    pub task: String,
    pub run: String,
    pub revision: u32,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionIdentity {
    pub project: String,
    pub session: String,
    pub instance: String,
    pub runtime: String,
    pub private_state_dir: PathBuf,
    pub native_session_id: String,
}

/// A selected identity receipt verified by the trusted host on the exact owned
/// startup/connection channel. It is not an import or "latest session" endpoint.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReceipt {
    pub identity: SessionIdentity,
    pub attempt: String,
    pub runtime_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionAttemptState {
    Planned,
    Starting,
    Active,
    Reconcile,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionAttemptKind {
    Creation,
    Resume { verification_id: String },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAttempt {
    pub id: String,
    pub kind: SessionAttemptKind,
    pub runtime_version: String,
    pub state: SessionAttemptState,
    pub closure_evidence: Option<String>,
    pub run_binding: Option<SessionRunBinding>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeVerification {
    pub id: String,
    pub after_attempt: String,
    pub identity: SessionIdentity,
    pub evidence: String,
    pub used_by: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub session_id: String,
    pub version: u64,
    pub intent: SessionIntent,
    pub native_session_id: Option<String>,
    pub attempts: Vec<SessionAttempt>,
    pub verifications: Vec<ResumeVerification>,
}

impl SessionRecord {
    pub fn current_attempt(&self) -> &SessionAttempt {
        self.attempts
            .last()
            .expect("a validated session has a creation attempt")
    }

    pub fn identity(&self) -> Option<SessionIdentity> {
        self.native_session_id
            .as_ref()
            .map(|native| SessionIdentity {
                project: self.intent.project.clone(),
                session: self.session_id.clone(),
                instance: self.intent.instance.clone(),
                runtime: self.intent.runtime.clone(),
                private_state_dir: self.intent.private_state_dir.clone(),
                native_session_id: native.clone(),
            })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionCommand {
    Prepare(SessionIntent),
    BeginCreation,
    /// Starts another creation attempt in the same Lab session after its
    /// previous attempts closed without ever confirming a native identity.
    /// Only for sessions without a Run binding; the caller must have verified
    /// that no input was ever delivered, so no native history can be lost.
    RetryCreation {
        attempt: String,
        runtime_version: String,
    },
    ConfirmCreated(SessionReceipt),
    /// Retains an observed exact identity and recovery evidence. This neither
    /// closes the previous process attempt nor approves another connection.
    VerifyResume {
        verification_id: String,
        identity: SessionIdentity,
        evidence: String,
    },
    BeginResume {
        attempt: String,
        verification_id: String,
        runtime_version: String,
        run_binding: Option<SessionRunBinding>,
    },
    ConfirmResumed(SessionReceipt),
    /// Host-observed closure or explicit reconciliation proving the previous
    /// process attempt no longer owns execution. Evidence must describe that check.
    CloseAttempt {
        attempt: String,
        evidence: String,
    },
    /// Startup owner explicitly marks an unclosed attempt for reconciliation.
    MarkInterrupted {
        attempt: String,
        reason: String,
    },
    /// Selected session-scoped transport/protocol observation. The command/audit
    /// history retains it without inventing a Task/Run binding or copying secrets.
    Observe {
        attempt: String,
        category: String,
        detail: String,
    },
}

impl SessionCommand {
    pub(crate) fn is_decision(&self) -> bool {
        matches!(
            self,
            Self::Prepare(_)
                | Self::BeginCreation
                | Self::RetryCreation { .. }
                | Self::BeginResume { .. }
        )
    }
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Prepare(_) => "prepare",
            Self::BeginCreation => "begin_creation",
            Self::RetryCreation { .. } => "retry_creation",
            Self::ConfirmCreated(_) => "confirm_created",
            Self::VerifyResume { .. } => "verify_resume",
            Self::BeginResume { .. } => "begin_resume",
            Self::ConfirmResumed(_) => "confirm_resumed",
            Self::CloseAttempt { .. } => "close_attempt",
            Self::MarkInterrupted { .. } => "mark_interrupted",
            Self::Observe { .. } => "observation",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct SessionCommandRequest {
    pub id: String,
    pub session_id: String,
    /// Decisions: Some(0) for Prepare, exact record version for Begin*. Facts: None.
    pub expected_version: Option<u64>,
    pub command: SessionCommand,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SessionCommandResult {
    /// Original saved result for an idempotent replay, not a fresh current view.
    pub record: SessionRecord,
    /// A replay of Begin* never grants another launch. The host must not spawn
    /// from a replayed response; inspect the persisted attempt instead.
    pub replayed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAuditRecord {
    pub sequence: u64,
    pub command_id: String,
    pub operation: String,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPage {
    pub items: Vec<SessionRecord>,
    pub next_after: Option<String>,
}

macro_rules! redacted_debug {
    ($($ty:ty),+ $(,)?) => {$ (
        impl fmt::Debug for $ty {
            fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {
                f.write_str(concat!(stringify!($ty),"(<redacted>)"))
            }
        }
    )+};
}
redacted_debug!(
    SessionIntent,
    SessionIdentity,
    SessionReceipt,
    SessionAttempt,
    ResumeVerification,
    SessionRecord,
    SessionCommand,
    SessionCommandRequest,
    SessionCommandResult
);

impl<P: Policy> Application<P> {
    pub fn session(&self, id: &str) -> Result<SessionRecord, ApplicationError> {
        self.database.session(id)
    }

    /// Constructs the domain binding only from a durable confirmed Lab record.
    pub fn session_registration(&self, id: &str) -> Result<SessionRegistration, ApplicationError> {
        let record = self.session(id)?;
        let native = record
            .native_session_id
            .ok_or(ApplicationError::SessionNotConfirmed)?;
        Ok(SessionRegistration::record_created(
            ProjectId::new(record.intent.project)?,
            InstanceId::new(record.intent.instance)?,
            SessionId::new(record.session_id)?,
            NativeSessionId::new(native)?,
        ))
    }

    pub fn session_page(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<SessionPage, ApplicationError> {
        if !(1..=256).contains(&limit) {
            return Err(ApplicationError::InvalidInput);
        }
        if let Some(id) = after {
            SessionId::new(id)?;
        }
        self.database.session_page(after, limit)
    }

    /// Indexed binding lookup instead of replaying all session attempts.
    pub fn run_started(&self, task: &str, run: &str) -> Result<bool, ApplicationError> {
        TaskId::new(task)?;
        prismlab_domain::RunId::new(run)?;
        self.database.run_started(task, run)
    }

    pub fn session_audit(&self, id: &str) -> Result<Vec<SessionAuditRecord>, ApplicationError> {
        self.database.session_audit(id)
    }

    /// Original result of this exact CloseAttempt command, not the session's
    /// current attempt. Used to finish an already-saved recovery decision.
    pub fn session_close_record(
        &self,
        command: &str,
        session: &str,
        attempt: &str,
    ) -> Result<Option<SessionRecord>, ApplicationError> {
        SessionId::new(command)?;
        SessionId::new(session)?;
        SessionId::new(attempt)?;
        self.database
            .session_close_record(command, session, attempt)
    }

    pub fn execute_session(
        &mut self,
        credential: &str,
        request: SessionCommandRequest,
    ) -> Result<SessionCommandResult, ApplicationError> {
        SessionId::new(request.id.clone())?;
        SessionId::new(request.session_id.clone())?;
        if request.command.is_decision() != request.expected_version.is_some() {
            return Err(ApplicationError::InvalidInput);
        }
        let principal = self.authenticate(credential)?;
        if principal.role != Role::Dispatcher {
            return Err(ApplicationError::Forbidden);
        }
        let project = self.database.project.clone();
        let transaction = self.database.write()?;
        if let Some(record) = transaction.existing_session_command(&request, &principal)? {
            return Ok(SessionCommandResult {
                record,
                replayed: true,
            });
        }
        let previous = transaction.find_session(&request.session_id)?;
        if request.command.is_decision() {
            let version = previous.as_ref().map_or(0, |r| r.version);
            if request.expected_version != Some(version) {
                return Err(ApplicationError::VersionConflict);
            }
            self.policy
                .authorize(
                    &principal,
                    PolicyOperation::Session {
                        session: previous.as_ref(),
                        session_id: &request.session_id,
                        command: &request.command,
                    },
                )
                .map_err(|_| ApplicationError::PolicyDenied)?;
        }
        let record = transition(
            previous.as_ref(),
            &request.session_id,
            &project,
            &request.command,
        )?;
        if request.command.is_decision() {
            validate_run_binding(
                &transaction,
                &record,
                !matches!(request.command, SessionCommand::Prepare(_)),
            )?;
        }
        transaction.save_session(
            &request,
            &principal,
            &record,
            previous.as_ref().map_or(0, |r| r.version),
        )?;
        transaction.commit()?;
        Ok(SessionCommandResult {
            record,
            replayed: false,
        })
    }
}

fn valid_text(text: &str) -> Result<(), ApplicationError> {
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err(ApplicationError::InvalidInput);
    }
    Ok(())
}

fn validate_binding_syntax(binding: &SessionRunBinding) -> Result<(), ApplicationError> {
    TaskId::new(binding.task.clone())?;
    RunId::new(binding.run.clone())?;
    if binding.revision == 0 {
        return Err(ApplicationError::InvalidInput);
    }
    Ok(())
}

fn validate_run_binding(
    transaction: &crate::sqlite::StoreTransaction<'_>,
    record: &SessionRecord,
    starting: bool,
) -> Result<(), ApplicationError> {
    let Some(binding) = &record.current_attempt().run_binding else {
        return Ok(());
    };
    validate_binding_syntax(binding)?;
    let view = transaction.task(&binding.task)?;
    let run = view
        .task
        .runs()
        .iter()
        .find(|run| run.id.as_str() == binding.run)
        .ok_or(ApplicationError::BindingMismatch)?;
    if !run.started {
        transaction.dependency_acceptances(&binding.task)?;
    }
    if run.instance_id.as_str() != record.intent.instance
        || run.dispatched_revision.get() != binding.revision
    {
        return Err(ApplicationError::BindingMismatch);
    }
    let same_run_resume =
        if let Some((session, attempt)) = transaction.started_run_owner(binding)? {
            // The first startup remains the permanent owner. A verified reconnect
            // can only continue that same registered session after its former
            // process ownership has been explicitly closed; another session cannot
            // turn a recovery into a duplicate run.
            let same_owner = starting
                && session == record.session_id
                && matches!(
                    record.current_attempt().kind,
                    SessionAttemptKind::Resume { .. }
                )
                && record.attempts.iter().any(|prior| {
                    prior.id == attempt
                        && prior.state == SessionAttemptState::Closed
                        && prior.run_binding.as_ref() == Some(binding)
                });
            if !same_owner {
                return Err(ApplicationError::RunAlreadyBound);
            }
            true
        } else {
            false
        };
    if same_run_resume && record.native_session_id.is_none() {
        return Err(ApplicationError::SessionNotConfirmed);
    }
    let revision_authorized = view.task.current_revision().number == run.revision_for_progress()
        || (same_run_resume || !run.started) && view.task.authorizations().iter().any(|grant|
            grant.revision == view.task.current_revision().number
                && matches!(&grant.target, prismlab_domain::ExecutionTarget::ExistingRun(id) if id == &run.id));
    if starting
        && (view.task.control() != TaskControl::Active
            || view.task.status() == TaskStatus::Completed
            || !revision_authorized
            || !run.is_live()
            || run.review_closed)
    {
        return Err(ApplicationError::DeliveryBlocked);
    }
    Ok(())
}

fn validate_intent(intent: &SessionIntent) -> Result<(), ApplicationError> {
    ProjectId::new(intent.project.clone())?;
    InstanceId::new(intent.instance.clone())?;
    SessionId::new(intent.runtime.clone())?;
    SessionId::new(intent.creation_attempt.clone())?;
    valid_text(&intent.runtime_version)?;
    if let Some(binding) = &intent.run_binding {
        validate_binding_syntax(binding)?;
    }
    if !intent.private_state_dir.is_absolute()
        || intent.private_state_dir.to_str().is_none()
        || intent
            .private_state_dir
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(ApplicationError::InvalidInput);
    }
    Ok(())
}

fn validate_identity(
    record: &SessionRecord,
    identity: &SessionIdentity,
) -> Result<(), ApplicationError> {
    NativeSessionId::new(identity.native_session_id.clone())?;
    if identity.project != record.intent.project {
        return Err(ApplicationError::ProjectMismatch);
    }
    if identity.session != record.session_id
        || identity.instance != record.intent.instance
        || identity.runtime != record.intent.runtime
        || identity.private_state_dir != record.intent.private_state_dir
    {
        return Err(ApplicationError::BindingMismatch);
    }
    if record
        .native_session_id
        .as_ref()
        .is_some_and(|native| native != &identity.native_session_id)
    {
        return Err(ApplicationError::BindingMismatch);
    }
    Ok(())
}

fn transition(
    previous: Option<&SessionRecord>,
    id: &str,
    project: &ProjectId,
    command: &SessionCommand,
) -> Result<SessionRecord, ApplicationError> {
    if let SessionCommand::Prepare(intent) = command {
        if previous.is_some() {
            return Err(ApplicationError::VersionConflict);
        }
        validate_intent(intent)?;
        if intent.project != project.as_str() {
            return Err(ApplicationError::ProjectMismatch);
        }
        return Ok(SessionRecord {
            session_id: id.into(),
            version: 1,
            intent: intent.clone(),
            native_session_id: None,
            attempts: vec![SessionAttempt {
                id: intent.creation_attempt.clone(),
                kind: SessionAttemptKind::Creation,
                runtime_version: intent.runtime_version.clone(),
                state: SessionAttemptState::Planned,
                closure_evidence: None,
                run_binding: intent.run_binding.clone(),
            }],
            verifications: vec![],
        });
    }
    let mut record = previous.cloned().ok_or(ApplicationError::NotFound)?;
    match command {
        SessionCommand::BeginCreation => {
            let attempt = record
                .attempts
                .last_mut()
                .ok_or(ApplicationError::CorruptStore)?;
            if attempt.kind != SessionAttemptKind::Creation
                || attempt.state != SessionAttemptState::Planned
            {
                return Err(ApplicationError::InvalidTransition);
            }
            attempt.state = SessionAttemptState::Starting;
        }
        SessionCommand::RetryCreation {
            attempt,
            runtime_version,
        } => {
            SessionId::new(attempt.clone())?;
            valid_text(runtime_version)?;
            if record.native_session_id.is_some() || record.intent.run_binding.is_some() {
                return Err(ApplicationError::InvalidTransition);
            }
            if record.current_attempt().state != SessionAttemptState::Closed {
                return Err(ApplicationError::SessionNeedsReconciliation);
            }
            if record.attempts.iter().any(|a| a.id == *attempt) {
                return Err(ApplicationError::IdempotencyConflict);
            }
            record.attempts.push(SessionAttempt {
                id: attempt.clone(),
                kind: SessionAttemptKind::Creation,
                runtime_version: runtime_version.clone(),
                state: SessionAttemptState::Starting,
                closure_evidence: None,
                run_binding: None,
            });
        }
        SessionCommand::ConfirmCreated(receipt) | SessionCommand::ConfirmResumed(receipt) => {
            validate_identity(&record, &receipt.identity)?;
            let attempt = record
                .attempts
                .iter_mut()
                .find(|a| a.id == receipt.attempt)
                .ok_or(ApplicationError::BindingMismatch)?;
            let creating = matches!(command, SessionCommand::ConfirmCreated(_));
            if creating != (attempt.kind == SessionAttemptKind::Creation)
                || receipt.runtime_version != attempt.runtime_version
                || attempt.state == SessionAttemptState::Planned
            {
                return Err(ApplicationError::BindingMismatch);
            }
            if !creating && record.native_session_id.is_none() {
                return Err(ApplicationError::SessionNotConfirmed);
            }
            record.native_session_id = Some(receipt.identity.native_session_id.clone());
            if attempt.state == SessionAttemptState::Starting {
                attempt.state = SessionAttemptState::Active;
            }
        }
        SessionCommand::VerifyResume {
            verification_id,
            identity,
            evidence,
        } => {
            SessionId::new(verification_id.clone())?;
            valid_text(evidence)?;
            if record.native_session_id.is_none() {
                return Err(ApplicationError::SessionNotConfirmed);
            }
            validate_identity(&record, identity)?;
            if record
                .verifications
                .iter()
                .any(|v| v.id == *verification_id)
            {
                return Err(ApplicationError::IdempotencyConflict);
            }
            record.verifications.push(ResumeVerification {
                id: verification_id.clone(),
                after_attempt: record.current_attempt().id.clone(),
                identity: identity.clone(),
                evidence: evidence.clone(),
                used_by: None,
            });
        }
        SessionCommand::BeginResume {
            attempt,
            verification_id,
            runtime_version,
            run_binding,
        } => {
            SessionId::new(attempt.clone())?;
            valid_text(runtime_version)?;
            if record.native_session_id.is_none() {
                return Err(ApplicationError::SessionNotConfirmed);
            }
            if record.current_attempt().state != SessionAttemptState::Closed {
                return Err(ApplicationError::SessionNeedsReconciliation);
            }
            if record.attempts.iter().any(|a| a.id == *attempt) {
                return Err(ApplicationError::IdempotencyConflict);
            }
            let previous_id = record.current_attempt().id.clone();
            let verification = record
                .verifications
                .iter_mut()
                .find(|v| v.id == *verification_id)
                .ok_or(ApplicationError::NotFound)?;
            if verification.after_attempt != previous_id || verification.used_by.is_some() {
                return Err(ApplicationError::InvalidTransition);
            }
            verification.used_by = Some(attempt.clone());
            record.attempts.push(SessionAttempt {
                id: attempt.clone(),
                kind: SessionAttemptKind::Resume {
                    verification_id: verification_id.clone(),
                },
                runtime_version: runtime_version.clone(),
                state: SessionAttemptState::Starting,
                closure_evidence: None,
                run_binding: run_binding.clone(),
            });
        }
        SessionCommand::CloseAttempt { attempt, evidence } => {
            valid_text(evidence)?;
            let attempt = record
                .attempts
                .iter_mut()
                .find(|a| a.id == *attempt)
                .ok_or(ApplicationError::BindingMismatch)?;
            if attempt.state == SessionAttemptState::Planned {
                return Err(ApplicationError::InvalidTransition);
            }
            if attempt.state != SessionAttemptState::Closed {
                attempt.state = SessionAttemptState::Closed;
                attempt.closure_evidence = Some(evidence.clone());
            }
        }
        SessionCommand::MarkInterrupted { attempt, reason } => {
            valid_text(reason)?;
            let attempt = record
                .attempts
                .iter_mut()
                .find(|a| a.id == *attempt)
                .ok_or(ApplicationError::BindingMismatch)?;
            if matches!(
                attempt.state,
                SessionAttemptState::Starting | SessionAttemptState::Active
            ) {
                attempt.state = SessionAttemptState::Reconcile;
            }
        }
        SessionCommand::Observe {
            attempt,
            category,
            detail,
        } => {
            valid_text(category)?;
            valid_text(detail)?;
            if !record.attempts.iter().any(|a| a.id == *attempt) {
                return Err(ApplicationError::BindingMismatch);
            }
        }
        SessionCommand::Prepare(_) => unreachable!("handled above"),
    }
    record.version = record
        .version
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or(ApplicationError::InvalidInput)?;
    Ok(record)
}

/// Validates persisted session snapshots; only application commands can write them.
pub(crate) fn validate_record(
    record: &SessionRecord,
    project: &ProjectId,
    id: &str,
    version: u64,
) -> Result<(), ApplicationError> {
    let validate = || -> Result<(), ApplicationError> {
        validate_intent(&record.intent)?;
        SessionId::new(record.session_id.clone())?;
        if record.intent.project != project.as_str()
            || record.session_id != id
            || record.version != version
            || version == 0
            || record.attempts.is_empty()
        {
            return Err(ApplicationError::CorruptStore);
        }
        if let Some(native) = &record.native_session_id {
            NativeSessionId::new(native.clone())?;
        }
        let first = &record.attempts[0];
        if first.id != record.intent.creation_attempt
            || first.kind != SessionAttemptKind::Creation
            || first.runtime_version != record.intent.runtime_version
            || first.run_binding != record.intent.run_binding
            || (matches!(
                first.state,
                SessionAttemptState::Planned | SessionAttemptState::Starting
            ) && record.native_session_id.is_some())
        {
            return Err(ApplicationError::CorruptStore);
        }
        let mut ids = std::collections::HashSet::new();
        for (i, attempt) in record.attempts.iter().enumerate() {
            SessionId::new(attempt.id.clone())?;
            valid_text(&attempt.runtime_version)?;
            if let Some(binding) = &attempt.run_binding {
                validate_binding_syntax(binding)?;
            }
            if !ids.insert(&attempt.id)
                || (i + 1 < record.attempts.len() && attempt.state != SessionAttemptState::Closed)
                || (attempt.state == SessionAttemptState::Active
                    && record.native_session_id.is_none())
                || (attempt.state == SessionAttemptState::Closed)
                    != attempt.closure_evidence.is_some()
            {
                return Err(ApplicationError::CorruptStore);
            }
            if let Some(evidence) = &attempt.closure_evidence {
                valid_text(evidence)?;
            }
            if i > 0 {
                let SessionAttemptKind::Resume { verification_id } = &attempt.kind else {
                    // A retried creation follows only closed creation attempts
                    // of a session that never confirmed a native identity.
                    if record.attempts[..i]
                        .iter()
                        .any(|prior| prior.kind != SessionAttemptKind::Creation)
                        || record.intent.run_binding.is_some()
                        || attempt.run_binding.is_some()
                        || attempt.state == SessionAttemptState::Planned
                        || (attempt.state == SessionAttemptState::Starting
                            && record.native_session_id.is_some())
                    {
                        return Err(ApplicationError::CorruptStore);
                    }
                    continue;
                };
                let verification = record
                    .verifications
                    .iter()
                    .find(|v| v.id == *verification_id)
                    .ok_or(ApplicationError::CorruptStore)?;
                if attempt.state == SessionAttemptState::Planned
                    || verification.used_by.as_ref() != Some(&attempt.id)
                    || verification.after_attempt != record.attempts[i - 1].id
                    || record.native_session_id.is_none()
                {
                    return Err(ApplicationError::CorruptStore);
                }
            }
        }
        let mut verifications = std::collections::HashSet::new();
        if !record.verifications.is_empty() && record.native_session_id.is_none() {
            return Err(ApplicationError::CorruptStore);
        }
        for verification in &record.verifications {
            SessionId::new(verification.id.clone())?;
            valid_text(&verification.evidence)?;
            validate_identity(record, &verification.identity)?;
            if !verifications.insert(&verification.id)
                || !ids.contains(&verification.after_attempt)
                || verification
                    .used_by
                    .as_ref()
                    .is_some_and(|id| !ids.contains(id))
            {
                return Err(ApplicationError::CorruptStore);
            }
            if let Some(id) = &verification.used_by {
                let used = record
                    .attempts
                    .iter()
                    .find(|a| &a.id == id)
                    .ok_or(ApplicationError::CorruptStore)?;
                if used.kind
                    != (SessionAttemptKind::Resume {
                        verification_id: verification.id.clone(),
                    })
                {
                    return Err(ApplicationError::CorruptStore);
                }
            }
        }
        Ok(())
    };
    validate().map_err(|_| ApplicationError::CorruptStore)
}
