use std::{
    collections::{BTreeMap, VecDeque},
    error::Error,
    fmt,
    path::PathBuf,
    time::Duration,
};

use prismlab_application::*;
use prismlab_domain::{NativeSessionId, SessionId, TaskControl, TaskStatus};
use prismlab_runtime::{
    BindingError, NativeRunScope, RunBinding, ScopedNativeEvent,
    claude::{ClaudeCodec, ClaudeError, ClaudeEvent, ControlOperation, InitializationState},
    codex::{
        ClientInfo, ClientRequestKind, CodexError, CodexEvent, CodexProtocol, NotificationKind,
        RequestId,
    },
    process::{
        ManagedProcess, ProcessExit, ProcessSpec, ShutdownReport, Stream, TransportError,
        TransportEvent, WriteOutcome,
    },
};
use serde_json::Value;

use crate::{
    HostCredentials, HostLimits, LaunchPlan, LaunchPolicy, Runtime, WorkspaceError, WorkspaceLease,
};

/// Stable categories, never executable paths, wire payloads or credential text.
#[derive(Debug)]
pub enum HostError {
    InvalidPlan,
    Limit,
    LaunchDenied,
    LaunchReplayed,
    AlreadyActive,
    UnknownSession,
    NotReady,
    NeedsReconciliation,
    Binding,
    /// Feedback and adoption remain queued until a safe continuation/injection
    /// contract is implemented; they are not silently sent as a new task turn.
    UnsupportedDelivery,
    Application(ApplicationError),
    Workspace(WorkspaceError),
    Transport(TransportError),
    Claude(ClaudeError),
    Codex(CodexError),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPlan => "invalid explicit runtime launch plan",
            Self::Limit => "host resource limit reached",
            Self::LaunchDenied => "launch policy did not approve this program",
            Self::LaunchReplayed => {
                "persisted launch was already consumed; reconcile instead of spawning again"
            }
            Self::AlreadyActive => "this Lab session already has an owned writer",
            Self::UnknownSession => "host does not own this active session",
            Self::NotReady => "native session handshake is not complete",
            Self::NeedsReconciliation => "native channel needs reconciliation before another write",
            Self::Binding => "runtime channel does not match the fixed task/run/session binding",
            Self::UnsupportedDelivery => {
                "this message needs a continuation or injection contract not supported by this host"
            }
            Self::Application(_) => "durable application operation failed; inspect recorded state",
            Self::Workspace(_) => "workspace ownership could not be established",
            Self::Transport(_) => "managed process transport failed",
            Self::Claude(_) | Self::Codex(_) => "native protocol validation failed",
        })
    }
}
impl Error for HostError {}
impl From<ApplicationError> for HostError {
    fn from(e: ApplicationError) -> Self {
        Self::Application(e)
    }
}
impl From<WorkspaceError> for HostError {
    fn from(e: WorkspaceError) -> Self {
        Self::Workspace(e)
    }
}
impl From<TransportError> for HostError {
    fn from(e: TransportError) -> Self {
        Self::Transport(e)
    }
}
impl From<ClaudeError> for HostError {
    fn from(e: ClaudeError) -> Self {
        Self::Claude(e)
    }
}
impl From<CodexError> for HostError {
    fn from(e: CodexError) -> Self {
        Self::Codex(e)
    }
}
impl From<BindingError> for HostError {
    fn from(_: BindingError) -> Self {
        Self::Binding
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PumpReport {
    pub consumed: usize,
    pub native_ready: bool,
    pub needs_reconciliation: bool,
    pub leader_exit: Option<ProcessExit>,
}

/// A local, single-threaded owner. The lease outlives every child and DB handle.
/// Opening only loads the store: there is no auto-resume, PID attach or replay.
pub struct Host<P: Policy, L: LaunchPolicy> {
    sessions: BTreeMap<SessionId, Active>,
    application: Application<P>,
    launch_policy: L,
    limits: HostLimits,
    lease: WorkspaceLease,
}

impl<P: Policy, L: LaunchPolicy> fmt::Debug for Host<P, L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Host")
            .field("active_sessions", &self.sessions.len())
            .finish_non_exhaustive()
    }
}

impl<P: Policy, L: LaunchPolicy> Host<P, L> {
    pub fn open(
        lease: WorkspaceLease,
        policy: P,
        launch_policy: L,
        limits: HostLimits,
    ) -> Result<Self, HostError> {
        if limits.processes == 0 || limits.pending_native_events == 0 {
            return Err(HostError::Limit);
        }
        let database = Database::open(&lease.database_path(), lease.project().clone())?;
        Ok(Self {
            sessions: BTreeMap::new(),
            application: Application::new(database, policy),
            launch_policy,
            limits,
            lease,
        })
    }

    /// Trusted in-process access, not an authenticated external service boundary.
    pub fn application(&self) -> &Application<P> {
        &self.application
    }
    pub fn application_mut(&mut self) -> &mut Application<P> {
        &mut self.application
    }
    pub fn workspace(&self) -> &WorkspaceLease {
        &self.lease
    }
    pub fn active_count(&self) -> usize {
        self.sessions.len()
    }

    /// Count of consumed events held for reconciliation after a processing error.
    /// Raw native payloads are not exposed through Debug or persisted as logs.
    pub fn retained_event_count(&self, session: &SessionId) -> Result<usize, HostError> {
        let active = self
            .sessions
            .get(session)
            .ok_or(HostError::UnknownSession)?;
        Ok(active.retained_events.len()
            + active.deferred.len()
            + usize::from(active.failed_enqueue.is_some()))
    }

    /// Retries only persistence of already-observed pipe receipts. This never
    /// writes to stdin or retries protocol parsing; other retained events still
    /// require explicit reconciliation. The failed channel remains write-blocked.
    pub fn retry_write_receipts(&mut self, session: &SessionId) -> Result<usize, HostError> {
        self.with_active(session, |app, active, limit| {
            let mut count = 0;
            if let Some(ticket) = &active.failed_enqueue {
                app.finish_write(ticket, WriteReceipt::NotWritten)?;
                active.failed_enqueue = None;
                count += 1;
            }
            while let Some(event @ TransportEvent::WriteCompleted { .. }) =
                active.retained_events.front().cloned()
            {
                active.consume(app, event, limit)?;
                active.retained_events.pop_front();
                count += 1;
            }
            Ok(count)
        })
    }

    /// Verifies the complete plan, commits a unique session attempt, then spawns.
    /// A failed launch stays recorded and is never automatically tried again.
    pub fn launch(
        &mut self,
        plan: LaunchPlan,
        credentials: HostCredentials,
    ) -> Result<(), HostError> {
        validate_plan(&plan)?;
        if self.sessions.contains_key(&plan.session) {
            return Err(HostError::AlreadyActive);
        }
        if self
            .sessions
            .values()
            .any(|active| active.plan.task == plan.task && active.plan.run == plan.run)
        {
            return Err(HostError::AlreadyActive);
        }
        if self.sessions.len() >= self.limits.processes {
            return Err(HostError::Limit);
        }
        self.application.validate_runtime_channel(
            &credentials.runtime,
            &plan.task,
            &plan.run,
            &plan.instance,
        )?;
        let cwd = self
            .lease
            .workspace()
            .to_str()
            .ok_or(HostError::InvalidPlan)?
            .to_owned();
        let task = self.application.task(&plan.task)?.task;
        let run = task
            .runs()
            .iter()
            .find(|r| r.id == plan.run)
            .ok_or(HostError::Binding)?;
        if run.instance_id != plan.instance || task.project_id() != self.lease.project() {
            return Err(HostError::Binding);
        }
        if task.control() != TaskControl::Active
            || task.status() == TaskStatus::Completed
            || run.dispatched_revision != task.current_revision().number
            || !run.is_live()
            || run.review_closed
        {
            return Err(HostError::Application(ApplicationError::DeliveryBlocked));
        }
        let private = self.lease.session_directory(&plan.session)?;
        self.launch_policy
            .authorize_launch(&plan, self.lease.workspace(), &private)
            .map_err(|_| HostError::LaunchDenied)?;
        let previous = if plan.resume_verification.is_some() {
            let record = self.application.session(plan.session.as_str())?;
            if record.intent.instance != plan.instance.as_str()
                || record.intent.runtime != plan.runtime.name()
                || record.intent.private_state_dir != private
            {
                return Err(HostError::Binding);
            }
            if let Runtime::Claude { native_session, .. } = &plan.runtime
                && record.native_session_id.as_deref() != Some(native_session.as_str())
            {
                return Err(HostError::Binding);
            }
            record
        } else {
            self.application
                .execute_session(
                    &credentials.dispatcher,
                    SessionCommandRequest {
                        id: command_id(&plan, "prepare"),
                        session_id: plan.session.as_str().into(),
                        expected_version: Some(0),
                        command: SessionCommand::Prepare(SessionIntent {
                            project: self.lease.project().as_str().into(),
                            instance: plan.instance.as_str().into(),
                            runtime: plan.runtime.name().into(),
                            runtime_version: plan.runtime_version.clone(),
                            private_state_dir: private.clone(),
                            creation_attempt: plan.attempt.clone(),
                            run_binding: Some(SessionRunBinding {
                                task: plan.task.as_str().into(),
                                run: plan.run.as_str().into(),
                                revision: run.dispatched_revision.get(),
                            }),
                        }),
                    },
                )?
                .record
        };
        let begin = plan.resume_verification.as_ref().map_or(
            SessionCommand::BeginCreation,
            |verification_id| SessionCommand::BeginResume {
                attempt: plan.attempt.clone(),
                verification_id: verification_id.clone(),
                runtime_version: plan.runtime_version.clone(),
                run_binding: Some(SessionRunBinding {
                    task: plan.task.as_str().into(),
                    run: plan.run.as_str().into(),
                    revision: run.dispatched_revision.get(),
                }),
            },
        );
        let begun = self.application.execute_session(
            &credentials.dispatcher,
            SessionCommandRequest {
                id: command_id(&plan, "begin"),
                session_id: plan.session.as_str().into(),
                expected_version: Some(previous.version),
                command: begin,
            },
        )?;
        if begun.replayed {
            return Err(HostError::LaunchReplayed);
        }
        let mut spec = ProcessSpec::new(&plan.executable, self.lease.workspace());
        for arg in &plan.arguments {
            spec = spec.arg(arg);
        }
        if let Runtime::Claude { native_session, .. } = &plan.runtime {
            let selectors = if plan.resume_verification.is_some() {
                prismlab_runtime::claude::resume_arguments(native_session)?
            } else {
                prismlab_runtime::claude::new_session_arguments(native_session)?
            };
            for selector in selectors {
                spec = spec.arg(selector);
            }
        }
        for (key, value) in &plan.environment {
            spec = spec.env(key, value);
        }
        spec = spec.env(
            &plan.private_state.environment_variable,
            private.as_os_str(),
        );
        let process = match ManagedProcess::spawn(spec, self.limits.process) {
            Ok(process) => process,
            Err(error) => {
                self.application.execute_session(
                    &credentials.dispatcher,
                    SessionCommandRequest {
                        id: command_id(&plan, "spawn-failed"),
                        session_id: plan.session.as_str().into(),
                        expected_version: None,
                        command: SessionCommand::MarkInterrupted {
                            attempt: plan.attempt.clone(),
                            reason: "managed process launch failed; reconcile before retry".into(),
                        },
                    },
                )?;
                return Err(error.into());
            }
        };
        let codec = match &plan.runtime {
            Runtime::Codex => Codec::Codex(CodexProtocol::new()),
            Runtime::Claude { native_session, .. } => {
                Codec::Claude(ClaudeCodec::new(native_session.clone())?)
            }
        };
        let mut active = Active {
            plan,
            credentials,
            private,
            cwd,
            process,
            codec,
            ready: false,
            failed: false,
            shutting_down: false,
            sequence: 0,
            revision: run.dispatched_revision.get(),
            binding: None,
            input: None,
            stop: None,
            writes: BTreeMap::new(),
            failed_enqueue: None,
            deferred: VecDeque::new(),
            retained_events: VecDeque::new(),
            leader_exit: None,
            closed: false,
            resume_native: previous.native_session_id,
            claude_native: None,
        };
        let initialize = match &mut active.codec {
            Codec::Codex(codec) => codec
                .initialize(
                    RequestId::Integer(1),
                    ClientInfo {
                        name: "prismlab".into(),
                        title: None,
                        version: env!("CARGO_PKG_VERSION").into(),
                    },
                )?
                .into_value(),
            Codec::Claude(codec) => codec.initialize("initialize")?.into_value(),
        };
        let sent = active.send_control(initialize);
        let id = active.plan.session.clone();
        if sent.is_err() {
            active.failed = true;
        }
        self.sessions.insert(id, active);
        sent
    }

    /// Sends only Execute/Stop for the fixed run. Policy/control are rechecked
    /// before the durable Writing fence, then this owner immediately enqueues.
    pub fn deliver(
        &mut self,
        session: &SessionId,
        claim: &DeliveryClaim,
        now: u64,
    ) -> Result<(), HostError> {
        self.with_active(session, |app, active, _| {
            if active.failed || active.shutting_down {
                return Err(HostError::NeedsReconciliation);
            }
            if !active.ready {
                return Err(HostError::NotReady);
            }
            let message = app.outbox(claim.message_id)?.message;
            active.check_message(&message)?;
            let before = active.codec.clone();
            let frame = active.encode(&message)?;
            let ticket = match app.begin_delivery(&active.credentials.dispatcher, claim, now) {
                Ok(ticket) => ticket,
                Err(error) => {
                    active.codec = before;
                    return Err(error.into());
                }
            };
            let pending = claim.clone();
            match active.process.send_json(&frame) {
                Ok(id) => {
                    active.writes.insert(id.get(), Some(ticket));
                    if message.kind == MessageKind::Execute {
                        active.input = Some(pending);
                    } else {
                        active.stop = Some(pending);
                    }
                    Ok(())
                }
                Err(error) => {
                    active.codec = before;
                    if let Err(storage) = app.finish_write(&ticket, WriteReceipt::NotWritten) {
                        active.failed = true;
                        active.failed_enqueue = Some(ticket);
                        return Err(storage.into());
                    }
                    Err(error.into())
                }
            }
        })
    }

    /// At most max_events are consumed; only the first event may wait. A protocol
    /// or persistence error retains the offending event and blocks further writes.
    pub fn pump(
        &mut self,
        session: &SessionId,
        max_events: usize,
        wait: Duration,
    ) -> Result<PumpReport, HostError> {
        if max_events == 0 || max_events > self.limits.pending_native_events {
            return Err(HostError::Limit);
        }
        self.with_active(session, |app, active, limit| {
            if !active.retained_events.is_empty() {
                return Err(HostError::NeedsReconciliation);
            }
            let mut consumed = 0;
            for index in 0..max_events {
                let timeout = if index == 0 { wait } else { Duration::ZERO };
                let Ok(event) = active.process.recv_timeout(timeout) else {
                    break;
                };
                if let Err(error) = active.consume(app, event.clone(), limit) {
                    active.failed = true;
                    active.retained_events.push_back(event);
                    if !matches!(
                        error,
                        HostError::Application(ApplicationError::Busy | ApplicationError::Storage)
                    ) {
                        active.mark_interrupted(app, "native event processing failed")?;
                        active.observation(app, "native_processing_failed", &error.to_string())?;
                    }
                    return Err(error);
                }
                consumed += 1;
            }
            active.observe_exit(app)?;
            Ok(PumpReport {
                consumed,
                native_ready: active.ready,
                needs_reconciliation: active.failed,
                leader_exit: active.leader_exit,
            })
        })
    }

    /// One bounded shutdown batch. Call again while batch_limit_reached is true.
    /// Missing leader/stream/writer evidence remains explicit in the saved report.
    pub fn shutdown(
        &mut self,
        session: &SessionId,
        timeout: Duration,
    ) -> Result<ShutdownReport, HostError> {
        self.with_active(session,|app,active,limit| {
            active.shutting_down=true;
            if !active.retained_events.is_empty() {
                active.process.terminate()?;
                active.observe_exit(app)?;
                active.mark_interrupted(app,"retained events require explicit reconciliation")?;
                return Err(HostError::NeedsReconciliation);
            }
            let mut report=active.process.shutdown(timeout);
            let mut events:VecDeque<_>=std::mem::take(&mut report.events).into();
            while let Some(event)=events.pop_front() {
                if let Err(error)=active.consume(app,event.clone(),limit) {
                    active.failed=true;events.push_front(event);active.retained_events=events;
                    active.mark_interrupted(app,"shutdown event could not be durably consumed")?;
                    return Err(error);
                }
            }
            active.observe_exit(app)?;
            active.observation(app,"process_shutdown",&format!("leader={};stdout={};stderr={};writer={};timeout={};batch_limit={};termination_error={};wait_error={}",
                report.leader_exit.is_some(),report.stdout_closed,report.stderr_closed,report.writer_closed,report.timed_out,report.batch_limit_reached,report.termination_error.is_some(),report.wait_error.is_some()))?;
            if !active.closed && report.leader_exit.is_some() && report.stdout_closed && report.stderr_closed && report.writer_closed
                && report.termination_error.is_none() && report.wait_error.is_none() && active.retained_events.is_empty()
                && active.failed_enqueue.is_none() && active.writes.is_empty() && active.deferred.is_empty() {
                active.session_fact(app,"closed",SessionCommand::CloseAttempt {attempt:active.plan.attempt.clone(),
                    evidence:"owned leader exit and stdout/stderr/writer closure observed after group termination request; detached descendants are not attested".into()})?;
                active.closed=true;
            } else if !active.closed {active.mark_interrupted(app,"shutdown has incomplete closure evidence")?;}
            Ok(report)
        })
    }

    /// Releases only an explicitly closed channel. The durable session remains.
    pub fn release(&mut self, session: &SessionId) -> Result<(), HostError> {
        let active = self
            .sessions
            .get(session)
            .ok_or(HostError::UnknownSession)?;
        if !active.closed {
            return Err(HostError::NeedsReconciliation);
        }
        self.sessions.remove(session);
        Ok(())
    }

    fn with_active<T>(
        &mut self,
        id: &SessionId,
        operation: impl FnOnce(&mut Application<P>, &mut Active, usize) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let active = self.sessions.get_mut(id).ok_or(HostError::UnknownSession)?;
        operation(
            &mut self.application,
            active,
            self.limits.pending_native_events,
        )
    }
}

#[derive(Clone)]
enum Codec {
    Codex(CodexProtocol),
    Claude(ClaudeCodec),
}
struct Active {
    plan: LaunchPlan,
    credentials: HostCredentials,
    private: PathBuf,
    cwd: String,
    process: ManagedProcess,
    codec: Codec,
    ready: bool,
    failed: bool,
    shutting_down: bool,
    sequence: u64,
    revision: u32,
    binding: Option<RunBinding>,
    input: Option<DeliveryClaim>,
    stop: Option<DeliveryClaim>,
    writes: BTreeMap<u64, Option<DeliveryTicket>>,
    failed_enqueue: Option<DeliveryTicket>,
    deferred: VecDeque<CodexEvent>,
    retained_events: VecDeque<TransportEvent>,
    leader_exit: Option<ProcessExit>,
    closed: bool,
    resume_native: Option<String>,
    claude_native: Option<NativeSessionId>,
}

impl Active {
    fn check_message(&self, message: &OutboundMessage) -> Result<(), HostError> {
        if !matches!(message.kind, MessageKind::Execute | MessageKind::Stop) {
            return Err(HostError::UnsupportedDelivery);
        }
        if message.task != self.plan.task.as_str()
            || message.run != self.plan.run.as_str()
            || message.executor != self.plan.instance.as_str()
            || message.revision != self.revision
            || message.recipient != Recipient::Instance(self.plan.instance.as_str().into())
        {
            return Err(HostError::Binding);
        }
        if (message.kind == MessageKind::Execute && self.input.is_some())
            || (message.kind == MessageKind::Stop && self.stop.is_some())
        {
            return Err(HostError::NeedsReconciliation);
        }
        Ok(())
    }

    fn encode(&mut self, message: &OutboundMessage) -> Result<Value, HostError> {
        let text = if message.kind == MessageKind::Execute {
            Some(serde_json::to_string(message).map_err(|_| HostError::InvalidPlan)?)
        } else {
            None
        };
        match (&mut self.codec, text) {
            (Codec::Codex(codec), Some(text)) => {
                Ok(codec.start_turn(RequestId::Integer(3), &text)?.into_value())
            }
            (Codec::Codex(codec), None) => Ok(codec.interrupt(RequestId::Integer(4))?.into_value()),
            (Codec::Claude(codec), Some(text)) => {
                let Runtime::Claude { input_uuid, .. } = &self.plan.runtime else {
                    return Err(HostError::Binding);
                };
                Ok(codec.user_input(input_uuid, &text)?.into_value())
            }
            (Codec::Claude(codec), None) => Ok(codec.interrupt("interrupt")?.into_value()),
        }
    }

    fn send_control(&mut self, frame: Value) -> Result<(), HostError> {
        let id = self.process.send_json(&frame)?;
        self.writes.insert(id.get(), None);
        Ok(())
    }

    fn fact<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        kind: FactKind,
    ) -> Result<(), HostError> {
        self.sequence = self.sequence.checked_add(1).ok_or(HostError::Limit)?;
        app.execute(
            &self.credentials.runtime,
            CommandRequest {
                id: command_id(&self.plan, &format!("event-{}", self.sequence)),
                task_id: self.plan.task.clone(),
                expected_version: None,
                command: Command::RecordFact(Fact {
                    run_id: self.plan.run.as_str().into(),
                    revision: self.revision,
                    instance_id: self.plan.instance.as_str().into(),
                    kind,
                }),
            },
        )?;
        Ok(())
    }

    fn observation<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        category: &str,
        detail: &str,
    ) -> Result<(), HostError> {
        self.sequence = self.sequence.checked_add(1).ok_or(HostError::Limit)?;
        self.session_fact(
            app,
            &format!("observation-{}", self.sequence),
            SessionCommand::Observe {
                attempt: self.plan.attempt.clone(),
                category: category.into(),
                detail: detail.into(),
            },
        )
    }

    fn run_observation<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        category: &str,
        detail: &str,
    ) -> Result<(), HostError> {
        self.fact(
            app,
            FactKind::Observation {
                category: category.into(),
                detail: detail.into(),
            },
        )
    }

    fn session_fact<P: Policy>(
        &self,
        app: &mut Application<P>,
        suffix: &str,
        command: SessionCommand,
    ) -> Result<(), HostError> {
        app.execute_session(
            &self.credentials.dispatcher,
            SessionCommandRequest {
                id: command_id(&self.plan, suffix),
                session_id: self.plan.session.as_str().into(),
                expected_version: None,
                command,
            },
        )?;
        Ok(())
    }

    fn mark_interrupted<P: Policy>(
        &self,
        app: &mut Application<P>,
        _reason: &str,
    ) -> Result<(), HostError> {
        self.session_fact(app,"interrupted",SessionCommand::MarkInterrupted {attempt:self.plan.attempt.clone(),reason:"Owned runtime channel requires reconciliation; inspect durable observations and the caller error.".into()})
    }

    fn established<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        native: NativeSessionId,
    ) -> Result<(), HostError> {
        let receipt = SessionReceipt {
            identity: SessionIdentity {
                project: app.task(&self.plan.task)?.task.project_id().as_str().into(),
                session: self.plan.session.as_str().into(),
                instance: self.plan.instance.as_str().into(),
                runtime: self.plan.runtime.name().into(),
                private_state_dir: self.private.clone(),
                native_session_id: native.as_str().into(),
            },
            attempt: self.plan.attempt.clone(),
            runtime_version: self.plan.runtime_version.clone(),
        };
        let command = if self.plan.resume_verification.is_some() {
            SessionCommand::ConfirmResumed(receipt)
        } else {
            SessionCommand::ConfirmCreated(receipt)
        };
        self.session_fact(app, "confirmed", command)?;
        if matches!(self.codec, Codec::Claude(_)) {
            self.bind(app, NativeRunScope::DedicatedStream)?;
        }
        self.ready = true;
        Ok(())
    }

    fn bind<P: Policy>(
        &mut self,
        app: &Application<P>,
        scope: NativeRunScope,
    ) -> Result<(), HostError> {
        let registration = app.session_registration(self.plan.session.as_str())?;
        self.binding = Some(RunBinding::for_run(
            &app.task(&self.plan.task)?.task,
            &self.plan.run,
            &registration,
            scope,
        )?);
        Ok(())
    }

    fn accepted<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        stop: bool,
    ) -> Result<(), HostError> {
        let claim = if stop { &self.stop } else { &self.input }
            .as_ref()
            .ok_or(HostError::Binding)?;
        app.acknowledge_native(&self.credentials.runtime, claim)?;
        if stop {
            self.run_observation(app,"native_interrupt_accepted","Native runtime accepted the interrupt request; exit remains independently observed.")
        } else {
            self.fact(app, FactKind::Delivery)
        }
    }

    fn consume<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        event: TransportEvent,
        limit: usize,
    ) -> Result<(), HostError> {
        match event {
            TransportEvent::Stdout(value) => match &mut self.codec {
                Codec::Codex(codec) => {
                    let event = codec.ingest(value)?;
                    self.codex(app, event, limit)
                }
                Codec::Claude(codec) => {
                    let event = codec.receive(value)?;
                    self.claude(app, event)
                }
            },
            TransportEvent::WriteCompleted { id, outcome } => {
                let ticket = self.writes.get(&id.get()).ok_or(HostError::Binding)?;
                if let Some(ticket) = ticket {
                    app.finish_write(
                        ticket,
                        match outcome {
                            WriteOutcome::Written { bytes } => WriteReceipt::Written {
                                bytes: bytes as u64,
                            },
                            WriteOutcome::NotWritten => WriteReceipt::NotWritten,
                            WriteOutcome::Indeterminate {
                                bytes_confirmed, ..
                            } => WriteReceipt::Indeterminate {
                                bytes_confirmed: bytes_confirmed as u64,
                            },
                        },
                    )?;
                }
                if !matches!(outcome, WriteOutcome::Written { .. }) {
                    self.failed = true;
                    self.mark_interrupted(
                        app,
                        "owned pipe write did not complete; reconcile before replay",
                    )?;
                }
                self.observation(
                    app,
                    "pipe_write",
                    match outcome {
                        WriteOutcome::Written { .. } => {
                            "Frame written to owned stdin; native acceptance is separate."
                        }
                        WriteOutcome::NotWritten => "Frame was not attempted.",
                        WriteOutcome::Indeterminate { .. } => {
                            "Write outcome is indeterminate; do not automatically replay."
                        }
                    },
                )?;
                self.writes.remove(&id.get());
                Ok(())
            }
            TransportEvent::Stderr(bytes) => self.observation(
                app,
                "stderr_chunk",
                &format!(
                    "Observed {} diagnostic bytes; raw contents not persisted.",
                    bytes.len()
                ),
            ),
            TransportEvent::StdoutBytes(_)
            | TransportEvent::FrameError(_)
            | TransportEvent::ReadError { .. } => {
                self.failed = true;
                self.mark_interrupted(app, "native stream framing/read failed")?;
                self.observation(
                    app,
                    "native_stream_error",
                    "Stream failed validation or reading; no task success inferred.",
                )
            }
            TransportEvent::StreamClosed(stream) => self.observation(
                app,
                "stream_closed",
                match stream {
                    Stream::Stdout => "Owned stdout closed.",
                    Stream::Stderr => "Owned stderr closed.",
                },
            ),
            TransportEvent::WriterClosed => {
                self.observation(app, "writer_closed", "Owned stdin writer closed.")
            }
        }
    }

    fn codex<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        event: CodexEvent,
        limit: usize,
    ) -> Result<(), HostError> {
        match &event {
            CodexEvent::InitializationAccepted { .. } => {
                if self.shutting_down {
                    return self.observation(
                        app,
                        "native_initialize",
                        "Initialization accepted during shutdown; no session command sent.",
                    );
                }
                let cwd = self.cwd.clone();
                let Codec::Codex(codec) = &mut self.codec else {
                    return Err(HostError::Binding);
                };
                let initialized = codec.initialized()?.into_value();
                let start = if let Some(native) = &self.resume_native {
                    codec.resume_thread(
                        RequestId::Integer(2),
                        NativeSessionId::new(native.clone()).map_err(|_| HostError::Binding)?,
                    )?
                } else {
                    codec.start_thread(RequestId::Integer(2), &cwd)?
                }
                .into_value();
                self.send_control(initialized)?;
                self.send_control(start)?;
                self.observation(app, "native_initialize", "Codex initialization accepted.")
            }
            CodexEvent::ThreadEstablished {
                session_id,
                active_turn,
                ready_for_new_turn,
                ..
            } => {
                let native = session_id.clone();
                let pending = active_turn.is_some() || !ready_for_new_turn;
                self.established(app, native)?;
                if pending {
                    self.failed = true;
                    self.mark_interrupted(
                        app,
                        "resumed native thread requires reconciliation before a new run",
                    )?;
                }
                self.observation(
                    app,
                    "native_session",
                    "Exact Codex thread identity registered on the owned startup channel.",
                )
            }
            CodexEvent::TurnStartAccepted { scope, .. } => {
                if self.input.is_none() {
                    return Err(HostError::Binding);
                }
                self.bind(
                    app,
                    NativeRunScope::Turn(scope.turn_id().ok_or(HostError::Binding)?.clone()),
                )?;
                self.binding
                    .as_ref()
                    .ok_or(HostError::Binding)?
                    .bind(event)?;
                self.accepted(app, false)?;
                while let Some(event) = self.deferred.front().cloned() {
                    self.codex_scoped(app, event)?;
                    self.deferred.pop_front();
                }
                Ok(())
            }
            CodexEvent::InterruptAccepted { .. } => {
                self.binding
                    .as_ref()
                    .ok_or(HostError::Binding)?
                    .bind(event)?;
                self.accepted(app, true)
            }
            CodexEvent::RequestFailed { operation, .. } => {
                self.failed = true;
                self.mark_interrupted(app, "native request failed; inspect the existing attempt")?;
                if matches!(
                    operation,
                    ClientRequestKind::StartTurn | ClientRequestKind::Interrupt
                ) && self.input.is_some()
                {
                    self.run_observation(app,"native_request_failed","Native runtime rejected the fixed run's correlated request; no automatic retry.")
                } else {
                    self.observation(
                        app,
                        "native_request_failed",
                        "Native runtime rejected a correlated startup request; no automatic retry.",
                    )
                }
            }
            _ if event.scope().is_some_and(|scope| scope.turn_id().is_some()) => {
                if self.binding.is_none() && self.input.is_some() {
                    if self.deferred.len() >= limit {
                        return Err(HostError::Limit);
                    }
                    self.deferred.push_back(event);
                    Ok(())
                } else if self.binding.is_some() {
                    self.codex_scoped(app, event)
                } else {
                    self.observation(app,"unassociated_native_event","Native event has no confirmed current input binding; retained as an observation only.")
                }
            }
            _ => self.observation(
                app,
                "session_protocol_observation",
                "Session-level or unsupported native event; no run state inferred.",
            ),
        }
    }

    fn codex_scoped<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        event: CodexEvent,
    ) -> Result<(), HostError> {
        let bound = self
            .binding
            .as_ref()
            .ok_or(HostError::Binding)?
            .bind(event)?;
        match bound.event() {
            CodexEvent::Notification{kind:NotificationKind::TurnStarted,..}=>self.fact(app,FactKind::Started),
            CodexEvent::Notification{kind:NotificationKind::TurnCompleted(outcome),..}=>self.run_observation(app,"native_turn_completed",&format!("Native turn ended: {outcome:?}; no submission, acceptance or process exit inferred.")),
            CodexEvent::ApprovalRequested{..}=>self.run_observation(app,"native_approval_requested","Native action awaits explicit authorized approval; host does not auto-approve."),
            CodexEvent::Notification{kind:NotificationKind::Error{..},..}=>self.run_observation(app,"native_error","Native runtime reported an error; retain attempt for inspection."),
            _=>self.run_observation(app,"native_run_observation","A scoped native event was observed; no formal submission inferred."),
        }
    }

    fn claude<P: Policy>(
        &mut self,
        app: &mut Application<P>,
        event: ClaudeEvent,
    ) -> Result<(), HostError> {
        match &event {
            ClaudeEvent::SessionInitialized { session_id, .. } => {
                let Codec::Claude(codec) = &self.codec else {
                    return Err(HostError::Binding);
                };
                let ready = codec.initialization_state() == InitializationState::Ready;
                self.claude_native = Some(session_id.clone());
                if ready {
                    self.established(app, session_id.clone())?;
                }
                self.observation(
                    app,
                    "native_session",
                    "Exact Claude session identity registered on the owned startup channel.",
                )
            }
            ClaudeEvent::ControlSucceeded {
                operation: ControlOperation::Initialize,
                ..
            } => {
                if let Some(native) = self.claude_native.clone() {
                    self.established(app, native)?;
                }
                self.observation(
                    app,
                    "native_initialize",
                    "Claude initialization accepted; session identity remains a separate fact.",
                )
            }
            ClaudeEvent::ControlSucceeded {
                operation: ControlOperation::Interrupt,
                ..
            } => self.accepted(app, true),
            ClaudeEvent::ControlFailed { .. } => {
                self.failed = true;
                self.mark_interrupted(app, "native control request failed")?;
                self.observation(
                    app,
                    "native_request_failed",
                    "Native control request failed; do not replay automatically.",
                )
            }
            _ if event.scope().is_some() => {
                let bound = self
                    .binding
                    .as_ref()
                    .ok_or(HostError::Binding)?
                    .bind(event)?;
                match bound.event() {
                    ClaudeEvent::InputAcknowledged{..}=>self.accepted(app,false),
                    ClaudeEvent::NativeResult{outcome,..}=>self.run_observation(app,"native_result",&format!("Native result: {outcome:?}; no start, adoption, submission or process exit inferred.")),
                    ClaudeEvent::PermissionRequested{..}=>self.run_observation(app,"native_approval_requested","Native action awaits explicit authorized approval; host does not auto-approve."),
                    _=>self.run_observation(app,"native_run_observation","A scoped native event was observed; no formal submission inferred."),
                }
            }
            _ => self.observation(
                app,
                "unassociated_native_event",
                "Native event has no current input acknowledgement; no run transition inferred.",
            ),
        }
    }

    fn observe_exit<P: Policy>(&mut self, app: &mut Application<P>) -> Result<(), HostError> {
        if self.leader_exit.is_none()
            && let Some(exit) = self.process.try_wait()?
        {
            self.observation(app,"process_leader_exit",&format!("Owned leader exited: success={};code={:?};termination_requested={}; descendant exit is not inferred.",exit.success,exit.code,self.shutting_down))?;
            self.fact(
                app,
                FactKind::Exited(if exit.success {
                    Exit::Succeeded
                } else {
                    Exit::Failed
                }),
            )?;
            self.leader_exit = Some(exit);
        }
        Ok(())
    }
}

fn command_id(plan: &LaunchPlan, suffix: &str) -> String {
    compound_id(plan.session.as_str(), &plan.attempt, suffix)
}

fn compound_id(session: &str, attempt: &str, suffix: &str) -> String {
    format!(
        "host/{}:{session}/{}:{attempt}/{suffix}",
        session.len(),
        attempt.len()
    )
}

fn validate_plan(plan: &LaunchPlan) -> Result<(), HostError> {
    if !plan.executable.is_absolute()
        || plan.runtime_version.trim().is_empty()
        || plan.private_state.evidence.trim().is_empty()
        || plan.private_state.environment_variable.is_empty()
        || plan
            .private_state
            .environment_variable
            .to_str()
            .is_none_or(|s| s.contains('=') || s.contains('\0'))
        || plan.environment.iter().any(|(key, _)| {
            key.to_string_lossy()
                .eq_ignore_ascii_case(&plan.private_state.environment_variable.to_string_lossy())
        })
    {
        return Err(HostError::InvalidPlan);
    }
    SessionId::new(plan.attempt.clone()).map_err(|_| HostError::InvalidPlan)?;
    if let Runtime::Claude {
        native_session,
        input_uuid,
    } = &plan.runtime
    {
        if plan.arguments.iter().any(|arg| {
            arg.to_str().is_some_and(|argument| {
                let selector = if argument.starts_with("--") {
                    argument.split_once('=').map_or(argument, |(name, _)| name)
                } else {
                    argument
                };
                matches!(
                    selector,
                    "--resume" | "--session-id" | "--continue" | "-r" | "-c"
                )
            })
        }) {
            return Err(HostError::InvalidPlan);
        }
        ClaudeCodec::new(native_session.clone())?;
        // The codec uses UUID syntax for both native session and input identity.
        ClaudeCodec::new(
            NativeSessionId::new(input_uuid.clone()).map_err(|_| HostError::InvalidPlan)?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/host.rs"]
mod tests;
