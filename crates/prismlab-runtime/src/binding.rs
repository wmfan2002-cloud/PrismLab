use std::{error::Error, fmt};

use prismlab_domain::{
    IdentityError, InstanceId, NativeSessionId, ProjectId, RevisionNumber, RunId, SessionId,
    SessionRegistration, Task, TaskId,
};

/// An opaque native turn identifier, distinct from Lab runs and native sessions.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NativeTurnId(NativeSessionId);

impl fmt::Debug for NativeTurnId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NativeTurnId(<redacted>)")
    }
}

impl NativeTurnId {
    pub fn new(value: impl Into<String>) -> Result<Self, IdentityError> {
        NativeSessionId::new(value).map(Self)
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Display for NativeTurnId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Identity observed in a native frame or established by its dedicated channel.
/// This is an observation, not authentication or proof of Lab ownership.
#[derive(Clone, PartialEq, Eq)]
pub struct NativeEventScope {
    native_session_id: NativeSessionId,
    turn_id: Option<NativeTurnId>,
}

impl fmt::Debug for NativeEventScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeEventScope")
            .field("has_turn", &self.turn_id.is_some())
            .finish_non_exhaustive()
    }
}

impl NativeEventScope {
    pub fn new(native_session_id: NativeSessionId, turn_id: Option<NativeTurnId>) -> Self {
        Self {
            native_session_id,
            turn_id,
        }
    }

    pub fn native_session_id(&self) -> &NativeSessionId {
        &self.native_session_id
    }

    pub fn turn_id(&self) -> Option<&NativeTurnId> {
        self.turn_id.as_ref()
    }
}

/// Native protocols retain their own event meanings. Events without reliable
/// session attribution return `None` and cannot be attached to a Lab run.
pub trait ScopedNativeEvent {
    fn scope(&self) -> Option<NativeEventScope>;
}

/// How a transport separates one Lab attempt's native observations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeRunScope {
    /// The native protocol supplies an exact turn ID, e.g. Codex app-server.
    Turn(NativeTurnId),
    /// The transport dedicates its stream to this attempt. Do not reuse the
    /// decoder/stream for another Run or overlap attempts on this channel.
    /// This is required when a protocol has session IDs but no turn IDs.
    DedicatedStream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingError {
    UnknownRun,
    ProjectMismatch,
    InstanceMismatch,
    UnscopedEvent,
    NativeSessionMismatch,
    TurnMismatch,
}

impl fmt::Display for BindingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnknownRun => "run is not registered in the task",
            Self::ProjectMismatch => "session and task belong to different projects",
            Self::InstanceMismatch => "session and run belong to different instances",
            Self::UnscopedEvent => "native event has no reliable session attribution",
            Self::NativeSessionMismatch => "native event belongs to another session",
            Self::TurnMismatch => "native event does not match the bound turn scope",
        })
    }
}

impl Error for BindingError {}

/// Immutable routing snapshot from a registered dispatch, not the latest task
/// view. `dispatched_revision` does not claim the executor adopted that revision.
#[derive(Clone, PartialEq, Eq)]
pub struct RunContext {
    project_id: ProjectId,
    task_id: TaskId,
    run_id: RunId,
    instance_id: InstanceId,
    session_id: SessionId,
    native_session_id: NativeSessionId,
    dispatched_revision: RevisionNumber,
    reply_to: Option<InstanceId>,
}

impl fmt::Debug for RunContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RunContext")
            .field("project_id", &self.project_id)
            .field("task_id", &self.task_id)
            .field("run_id", &self.run_id)
            .field("instance_id", &self.instance_id)
            .field("session_id", &self.session_id)
            .field("native_session_id", &"<redacted>")
            .field("dispatched_revision", &self.dispatched_revision)
            .field("reply_to", &self.reply_to)
            .finish()
    }
}

impl RunContext {
    pub fn project_id(&self) -> &ProjectId {
        &self.project_id
    }
    pub fn task_id(&self) -> &TaskId {
        &self.task_id
    }
    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }
    pub fn instance_id(&self) -> &InstanceId {
        &self.instance_id
    }
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }
    pub fn native_session_id(&self) -> &NativeSessionId {
        &self.native_session_id
    }
    pub fn dispatched_revision(&self) -> RevisionNumber {
        self.dispatched_revision
    }
    /// The dispatch-time coordinator; `None` routes to the user via the application.
    pub fn reply_to(&self) -> Option<&InstanceId> {
        self.reply_to.as_ref()
    }
}

/// Routes observations without changing a task, adopting a revision or authorizing
/// another turn. The application must supply trusted registrations and keep this
/// binding with its transport attempt; no lookup of a mutable "current run" occurs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunBinding {
    context: RunContext,
    native_scope: NativeRunScope,
}

impl RunBinding {
    pub fn for_run(
        task: &Task,
        run_id: &RunId,
        session: &SessionRegistration,
        native_scope: NativeRunScope,
    ) -> Result<Self, BindingError> {
        if task.project_id() != session.project_id() {
            return Err(BindingError::ProjectMismatch);
        }
        let run = task
            .runs()
            .iter()
            .find(|run| &run.id == run_id)
            .ok_or(BindingError::UnknownRun)?;
        if &run.instance_id != session.instance_id() {
            return Err(BindingError::InstanceMismatch);
        }
        Ok(Self {
            context: RunContext {
                project_id: task.project_id().clone(),
                task_id: task.id().clone(),
                run_id: run.id.clone(),
                instance_id: run.instance_id.clone(),
                session_id: session.session_id().clone(),
                native_session_id: session.native_session_id().clone(),
                dispatched_revision: run.dispatched_revision,
                reply_to: task.coordinator().cloned(),
            },
            native_scope,
        })
    }

    pub fn context(&self) -> &RunContext {
        &self.context
    }

    /// Retains late facts even after pause, cancellation or a new revision. The
    /// caller decides persistence and projection under the applicable policy.
    pub fn bind<E: ScopedNativeEvent>(&self, event: E) -> Result<BoundEvent<E>, BindingError> {
        let scope = event.scope().ok_or(BindingError::UnscopedEvent)?;
        if scope.native_session_id() != &self.context.native_session_id {
            return Err(BindingError::NativeSessionMismatch);
        }
        let matches = match (&self.native_scope, scope.turn_id()) {
            (NativeRunScope::Turn(expected), Some(actual)) => expected == actual,
            (NativeRunScope::DedicatedStream, None) => true,
            _ => false,
        };
        if !matches {
            return Err(BindingError::TurnMismatch);
        }
        Ok(BoundEvent {
            context: self.context.clone(),
            event,
        })
    }
}

/// A native observation plus its fixed Lab routing identity. Payloads remain
/// untrusted; access is explicit and debug output excludes native content.
#[derive(Clone, PartialEq, Eq)]
pub struct BoundEvent<E> {
    context: RunContext,
    event: E,
}

impl<E> fmt::Debug for BoundEvent<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BoundEvent")
            .field("context", &self.context)
            .finish_non_exhaustive()
    }
}

impl<E> BoundEvent<E> {
    pub fn context(&self) -> &RunContext {
        &self.context
    }
    pub fn event(&self) -> &E {
        &self.event
    }
    pub fn into_parts(self) -> (RunContext, E) {
        (self.context, self.event)
    }
}
