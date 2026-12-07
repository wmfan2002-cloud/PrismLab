//! Readiness check of an assistant: one minimal real turn through the same
//! native channel a task would use, in a scratch workspace of the
//! conversation's private state, so that a missing login, an exhausted quota, an unavailable
//! model or a dead upstream is found before work is dispatched to it.
//!
//! Where the Agent's CLI has a login status command (`login_status`), the
//! check first runs it, without a model request; when it reports no login,
//! the turn is skipped and the member is shown as not logged in.
//!
//! The check starts the Agent and makes one small model request. It runs when
//! the user asks, and for members of an automatic team whose condition is
//! unknown when the user writes to the conversation (`begin_unknown`). Its
//! result goes to the Project's member health record, where the roster and
//! the automatic choice of an executor read it. The check session is not a
//! Lab session: it has no task, its bridge token is registered nowhere so no
//! Lab tool answers it, and it is closed when the turn ends.
//!
//! Mechanism reference: the "hello" probe of Paperclip's adapters
//! (`packages/adapters/*/src/server/test.ts`, MIT), which sends one short
//! prompt and classifies login, quota, transient and other failures. This is
//! an independent implementation over PrismLab's own channel.

use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use prismlab_collaboration::{
    AgentInstance, ChannelContext, ChannelFactory, ControlMode, LabControl, NativeChannel,
    ProjectController, ProjectRegistration, RecentFailures, fresh_id, profile_directory,
};
use prismlab_host::{ChannelEvent, ChannelPermissionDecision, ChannelTurnOutcome, LoginState};

use crate::{
    agents::AgentDirectory,
    error::ApiError,
    native::{NativeFactory, profile_choice},
};

/// The whole check, from launch to the end of the turn. An assistant with a
/// heavy start-up, a high thinking level or a slow upstream needs well over a
/// minute for one word and still works.
const LIMIT: Duration = Duration::from_secs(240);
/// How long the prompt may stay without the assistant taking it or saying
/// anything before the check gives up on it.
const UNANSWERED: Duration = Duration::from_secs(120);
/// How long an assistant that announced a retry of its model request may go
/// on retrying. Its upstream is failing now; the full limit would only keep
/// the roster waiting for the same answer.
const RETRYING: Duration = Duration::from_secs(60);
const PROMPT: &str = "This is an automated readiness check. Reply with exactly the word OK and nothing else. Do not use any tool.";

pub(crate) enum Verdict {
    /// The assistant completed the turn, this many seconds after launch.
    Works(u32),
    /// It did not, for the short reason the roster shows.
    Fails(String),
    /// The check itself could not be made; nothing is known about the member.
    Unknown,
    ConfigurationDiffers,
    ClosureUnconfirmed(Arc<AtomicBool>),
    /// The Agent's own CLI reports no login; no model request was made.
    LoggedOut,
}

fn fails(reason: &str) -> Verdict {
    Verdict::Fails(reason.into())
}

fn label(category: &str) -> &'static str {
    match category {
        "auth_required" => "需要登录或认证",
        "model_unavailable" => "模型不可用",
        "quota_exceeded" => "额度不足",
        "rate_limited" => "请求过于频繁",
        "upstream_transient" => "上游暂时不可用",
        _ => "检测未通过",
    }
}

/// What kind of event the channel reported; never its content.
fn kind(event: &ChannelEvent) -> &'static str {
    match event {
        ChannelEvent::InputReady => "input_ready",
        ChannelEvent::Ready { .. } => "ready",
        ChannelEvent::WriteCompleted { .. } => "write_completed",
        ChannelEvent::InputAccepted { .. } => "input_accepted",
        ChannelEvent::TurnStarted { .. } => "turn_started",
        ChannelEvent::AssistantText { .. } => "assistant_text",
        ChannelEvent::Reasoning { .. } => "reasoning",
        ChannelEvent::TurnError { .. } => "turn_error",
        ChannelEvent::TurnEnded { .. } => "turn_ended",
        ChannelEvent::StartupFailed { .. } => "startup_failed",
        ChannelEvent::ProcessExited { .. } => "process_exited",
        ChannelEvent::PermissionRequested { .. } => "permission_requested",
        ChannelEvent::PermissionResolved { .. } => "permission_resolved",
        ChannelEvent::McpStartupStatus { .. } => "mcp_startup_status",
        ChannelEvent::PiSkillsReported { .. } => "pi_skills_reported",
        ChannelEvent::PlanUpdated { .. } => "plan_updated",
        ChannelEvent::UsageUpdated { .. } => "usage_updated",
        ChannelEvent::ContextUsage { .. } => "context_usage",
        ChannelEvent::ContextCompacted { .. } => "context_compacted",
        ChannelEvent::ToolObserved { .. } => "tool_observed",
        ChannelEvent::ToolOutput { .. } => "tool_output",
        ChannelEvent::QuestionRequested { .. } => "question_requested",
        ChannelEvent::QuestionClosed { .. } => "question_closed",
        ChannelEvent::QuestionUnsupported { .. } => "question_unsupported",
        ChannelEvent::QuestionStopFailed { .. } => "question_stop_failed",
        ChannelEvent::FinalResult { .. } => "final_result",
        ChannelEvent::Diagnostic { .. } => "diagnostic",
        ChannelEvent::Unassociated { .. } => "unassociated",
        #[allow(unreachable_patterns)]
        _ => "other",
    }
}

/// When each kind of event first arrived in a check, in milliseconds from
/// the launch, with how many of that kind followed in a row.
#[derive(Default)]
struct Trace(Vec<(u128, &'static str, usize)>);

impl Trace {
    fn note(&mut self, started: Instant, kind: &'static str) {
        match self.0.last_mut() {
            Some((_, last, count)) if *last == kind => *count += 1,
            _ => self.0.push((started.elapsed().as_millis(), kind, 1)),
        }
    }

    /// Kept beside the scratch workspace so that a slow or failed check can
    /// be read afterwards: which step took the time.
    fn save(
        &self,
        registration: &ProjectRegistration,
        instance: &AgentInstance,
        verdict: &Verdict,
    ) {
        let outcome = match verdict {
            Verdict::Works(seconds) => format!("passed in {seconds} s"),
            Verdict::Fails(reason) => format!("failed: {reason}"),
            Verdict::Unknown => "not made".to_owned(),
            Verdict::ConfigurationDiffers => {
                "not made: project configuration cannot be projected into this isolated check"
                    .to_owned()
            }
            Verdict::ClosureUnconfirmed(_) => {
                "native check closure is not confirmed; capacity remains reserved".to_owned()
            }
            Verdict::LoggedOut => "skipped: its CLI reports no login".to_owned(),
        };
        let mut text = format!(
            "{} ({}) {outcome}
",
            instance.instance_id,
            instance.runtime.as_str()
        );
        for (at_ms, kind, count) in &self.0 {
            text.push_str(&format!(
                "{at_ms:>7} ms  {kind} x{count}
"
            ));
        }
        let file = registration
            .private_state
            .join("readiness")
            .join(format!("last-check-{}.txt", instance.instance_id));
        let _ = std::fs::write(file, text);
    }
}

fn close(channel: &mut Box<dyn NativeChannel>) -> bool {
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        match channel.shutdown_step(Duration::from_millis(50)) {
            Ok(report)
                if report.complete
                    && report.termination_error.is_none()
                    && report.wait_error.is_none() =>
            {
                return true;
            }
            Ok(_) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return false,
        }
    }
    false
}

/// Runs the check. The Agent works in `<private state>/readiness/workspace`,
/// never in the Project's workspace, and on the instance's own profile root,
/// so a private login or copied configuration is the one a task would use.
#[allow(clippy::too_many_arguments)]
fn check(
    factory: &mut NativeFactory,
    registration: &ProjectRegistration,
    instance: &AgentInstance,
    mode: ControlMode,
    bridge_url: &str,
    failures: &RecentFailures,
    admission: &prismlab_collaboration::SharedAdmissionPool,
    cleanups: &Checks,
    cancel: &AtomicBool,
    conversation: &str,
) -> Verdict {
    let mut trace = Trace::default();
    let verdict = attempt(
        factory,
        registration,
        instance,
        mode,
        bridge_url,
        failures,
        admission,
        cleanups,
        cancel,
        conversation,
        &mut trace,
    );
    trace.save(registration, instance, &verdict);
    verdict
}

#[allow(clippy::too_many_arguments)]
fn attempt(
    factory: &mut NativeFactory,
    registration: &ProjectRegistration,
    instance: &AgentInstance,
    mode: ControlMode,
    bridge_url: &str,
    failures: &RecentFailures,
    admission: &prismlab_collaboration::SharedAdmissionPool,
    cleanups: &Checks,
    cancel: &AtomicBool,
    conversation: &str,
    trace: &mut Trace,
) -> Verdict {
    let started = Instant::now();
    if cancel.load(Ordering::Acquire) {
        return Verdict::Unknown;
    }
    if factory.availability(instance).availability != "available" {
        return fails("无法启动");
    }
    // Project-local provider settings may change both model and credentials.
    // A scratch launch that omits them says nothing about the real member.
    // Never copy secrets or run an unattended Agent in the real workspace
    // merely because a prompt asks it not to use tools.
    let native_root = readiness_config_root(factory, registration, instance);
    let configuration = prismlab_host::readiness_project_configuration(
        instance.runtime.as_str(),
        &registration.workspace,
        native_root.as_deref(),
        instance.model.as_deref(),
        instance.reasoning_effort.as_deref(),
    );
    if !configuration.complete {
        trace.note(started, "configuration_differs");
        return Verdict::ConfigurationDiffers;
    }
    if cancel.load(Ordering::Acquire) {
        return Verdict::Unknown;
    }
    // Login and version commands can also spawn native helpers. Reserve the
    // check's process slot before either call and keep typed cleanup ownership.
    let lease = match admission.reserve_readiness(&registration.project_id, instance) {
        Ok(Some(lease)) => lease,
        Ok(None) => {
            trace.note(started, "capacity_delayed");
            return Verdict::Unknown;
        }
        Err(_) => return Verdict::Unknown,
    };
    if cancel.load(Ordering::Acquire) {
        lease.confirm_closed();
        return Verdict::Unknown;
    }
    let login = match crate::login_status::probe_checked(factory, registration, instance, failures)
    {
        Ok(status) => status,
        Err(id) => {
            return failed_start(
                prismlab_collaboration::CollaborationError::StartupClosureUnconfirmed(id),
                lease,
                registration,
                instance,
                failures,
                cleanups,
                conversation,
            );
        }
    };
    trace.note(
        started,
        match login.state {
            LoginState::LoggedOut => "login_logged_out",
            LoginState::LoggedIn => "login_logged_in",
            LoginState::Unknown => "login_unknown",
            LoginState::NotOffered => "login_not_offered",
        },
    );
    if login.state == LoginState::LoggedOut || cancel.load(Ordering::Acquire) {
        lease.confirm_closed();
        return if login.state == LoginState::LoggedOut {
            Verdict::LoggedOut
        } else {
            Verdict::Unknown
        };
    }
    let runtime_version = match factory.runtime_version_checked(instance) {
        Ok(version) => version,
        Err(error) => {
            return failed_start(
                error,
                lease,
                registration,
                instance,
                failures,
                cleanups,
                conversation,
            );
        }
    };
    let scratch: PathBuf = registration
        .private_state
        .join("readiness")
        .join("workspace");
    if std::fs::create_dir_all(&scratch).is_err() {
        lease.confirm_closed();
        return Verdict::Unknown;
    }
    let mut check_instance = instance.clone();
    if check_instance.model.is_none() {
        check_instance.model = configuration.model.clone();
    }
    if check_instance.reasoning_effort.is_none() {
        check_instance.reasoning_effort = configuration.reasoning_effort.clone();
    }
    let summary_only = factory.supports_summary_only(&check_instance);
    let workspace = if summary_only {
        registration.workspace.clone()
    } else {
        scratch.clone()
    };
    let (Ok(session_id), Ok(attempt_id), Ok(bridge_token)) = (
        fresh_id("check-session-"),
        fresh_id("check-attempt-"),
        fresh_id("check-bridge-"),
    ) else {
        lease.confirm_closed();
        return Verdict::Unknown;
    };
    let mut context = ChannelContext {
        private_state: profile_directory(registration, instance),
        runtime_version,
        launch: factory.launch_observation_in(instance, false, &workspace),
        project: ProjectRegistration {
            workspace,
            ..registration.clone()
        },
        instance: check_instance,
        session_id,
        attempt_id,
        resume_native: None,
        bridge_url: bridge_url.into(),
        bridge_token,
        mode,
        summary_only,
        restricted_builtin_tools: None,
        frozen_tools: None,
    };
    if cancel.load(Ordering::Acquire) {
        lease.confirm_closed();
        return Verdict::Unknown;
    }
    let mut channel = match factory.start_readiness(&context, &configuration) {
        Ok(channel) => channel,
        Err(prismlab_collaboration::CollaborationError::Unsupported) if summary_only => {
            context.summary_only = false;
            context.project.workspace = scratch;
            context.launch =
                factory.launch_observation_in(instance, false, &context.project.workspace);
            match factory.start_readiness(&context, &configuration) {
                Ok(channel) => channel,
                Err(error) => {
                    return failed_start(
                        error,
                        lease,
                        registration,
                        instance,
                        failures,
                        cleanups,
                        conversation,
                    );
                }
            }
        }
        Err(error) => {
            return failed_start(
                error,
                lease,
                registration,
                instance,
                failures,
                cleanups,
                conversation,
            );
        }
    };
    let deadline = Instant::now() + LIMIT;
    let mut sent: Option<Instant> = None;
    let mut answered = false;
    // When the assistant first announced a retry, and whether it has said
    // anything since the prompt.
    let mut retrying: Option<Instant> = None;
    let mut spoke = false;
    let mut replied = false;
    let mut failure: Option<&'static str> = None;
    let verdict = 'turn: loop {
        if cancel.load(Ordering::Acquire) {
            break Verdict::Unknown;
        }
        if Instant::now() >= deadline {
            break fails(if sent.is_some() {
                "回复超时"
            } else {
                "启动超时"
            });
        }
        if !answered && sent.is_some_and(|at| at.elapsed() >= UNANSWERED) {
            break fails("无响应");
        }
        if retrying.is_none() && channel.last_retry().is_some() {
            trace.note(started, "retry_announced");
            retrying = Some(Instant::now());
        }
        if !spoke && retrying.is_some_and(|since| since.elapsed() >= RETRYING) {
            break fails("反复重试");
        }
        let Ok(events) = channel.poll(32) else {
            break fails("检测未通过");
        };
        let idle = events.is_empty();
        for event in events {
            trace.note(started, kind(&event));
            answered |= matches!(
                event,
                ChannelEvent::InputAccepted { .. }
                    | ChannelEvent::TurnStarted { .. }
                    | ChannelEvent::AssistantText { .. }
                    | ChannelEvent::Reasoning { .. }
            );
            spoke |= matches!(
                event,
                ChannelEvent::AssistantText { .. } | ChannelEvent::Reasoning { .. }
            );
            replied |= match &event {
                ChannelEvent::AssistantText { text, .. } => !text.trim().is_empty(),
                ChannelEvent::FinalResult {
                    result: Some(text), ..
                } => !text.trim().is_empty(),
                _ => false,
            };
            match event {
                ChannelEvent::TurnError { error, .. } => {
                    failure = Some(label(error.category.as_str()));
                }
                ChannelEvent::TurnEnded { outcome, .. } => {
                    break 'turn match outcome {
                        ChannelTurnOutcome::Completed if replied => {
                            Verdict::Works(started.elapsed().as_secs().max(1) as u32)
                        }
                        _ => fails(failure.unwrap_or("检测未通过")),
                    };
                }
                ChannelEvent::StartupFailed { error, .. } => {
                    let reason = error
                        .as_ref()
                        .map(|err| label(err.category.as_str()))
                        .filter(|text| *text != "检测未通过")
                        .unwrap_or("无法启动");
                    break 'turn fails(reason);
                }
                ChannelEvent::ProcessExited(_) => {
                    break 'turn fails(failure.unwrap_or("进程提前退出"));
                }
                // A check asks for no tool; anything it wants to do is declined.
                ChannelEvent::PermissionRequested { request_id, .. } => {
                    let _ = channel.permission(&request_id, ChannelPermissionDecision::Deny);
                }
                _ => {}
            }
        }
        if sent.is_none() && channel.ready() {
            if cancel.load(Ordering::Acquire) {
                break Verdict::Unknown;
            }
            if channel.send_turn("readiness-check", PROMPT).is_err() {
                break fails("检测未通过");
            }
            trace.note(started, "prompt_sent");
            sent = Some(Instant::now());
        }
        if idle {
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    if close(&mut channel) {
        lease.confirm_closed();
        verdict
    } else {
        cleanups.retain(
            &registration.project_id,
            conversation,
            &instance.instance_id,
            failures.clone(),
            lease,
            CleanupTarget::Channel(channel),
            CleanupOutcome::of(verdict),
        )
    }
}

fn failed_start(
    error: prismlab_collaboration::CollaborationError,
    lease: prismlab_collaboration::ReadinessAdmission,
    registration: &ProjectRegistration,
    instance: &AgentInstance,
    failures: &RecentFailures,
    cleanups: &Checks,
    conversation: &str,
) -> Verdict {
    if let prismlab_collaboration::CollaborationError::StartupClosureUnconfirmed(id) = error {
        cleanups.retain(
            &registration.project_id,
            conversation,
            &instance.instance_id,
            failures.clone(),
            lease,
            CleanupTarget::Startup(id),
            CleanupOutcome::Failed("无法启动".into()),
        )
    } else {
        // Host startup errors now certify either no spawn or complete owned
        // cleanup; only the typed closure identity above can retain a process.
        lease.confirm_closed();
        fails("无法启动")
    }
}

/// Ends the member's check in the health record whatever happens to the
/// thread that runs it.
struct InFlight {
    failures: RecentFailures,
    instance: String,
    verdict: Verdict,
    checks: Arc<Checks>,
    control_id: String,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        match &self.verdict {
            Verdict::Works(seconds) => self.failures.end_check(&self.instance, Ok(*seconds)),
            Verdict::Fails(reason) => self.failures.end_check(&self.instance, Err(reason)),
            // The login answer is already recorded; no failure is noted, so
            // the roster says "not logged in" rather than "just failed".
            Verdict::ConfigurationDiffers => self
                .failures
                .end_check_unknown(&self.instance, CONFIGURATION_NOTICE),
            Verdict::ClosureUnconfirmed(armed) => {
                self.failures.end_check_unknown(
                    &self.instance,
                    "临时检测会话正在继续关闭，原生会话位保留到关闭确认。服务退出会一并核对。",
                );
                armed.store(true, Ordering::Release);
            }
            Verdict::Unknown | Verdict::LoggedOut => self.failures.cancel_check(&self.instance),
        }
        if let Ok(mut active) = self.checks.active.lock() {
            active.remove(&self.control_id);
        }
        self.checks.publish_agents();
    }
}

/// What a check needs from the host, apart from the conversation.
pub(crate) struct Launcher {
    pub agents: Arc<AgentDirectory>,
    pub bridge_executable: PathBuf,
    pub bridge_url: String,
    pub admission: prismlab_collaboration::SharedAdmissionPool,
    pub checks: Arc<Checks>,
}

struct CheckControl {
    project: String,
    conversation: String,
    instance: String,
    cancel: Arc<AtomicBool>,
}
enum CleanupTarget {
    Startup(prismlab_host::StartupClosureId),
    Channel(Box<dyn NativeChannel>),
}
enum CleanupOutcome {
    Passed(u32),
    Failed(String),
    Unknown,
}
impl CleanupOutcome {
    fn of(verdict: Verdict) -> Self {
        match verdict {
            Verdict::Works(seconds) => Self::Passed(seconds),
            Verdict::Fails(reason) => Self::Failed(reason),
            _ => Self::Unknown,
        }
    }
}
struct PendingCleanup {
    project: String,
    conversation: String,
    instance: String,
    failures: RecentFailures,
    lease: prismlab_collaboration::ReadinessAdmission,
    target: CleanupTarget,
    outcome: CleanupOutcome,
    armed: Arc<AtomicBool>,
}

const MAX_CONCURRENT_CHECKS: usize = 2;

/// Readiness has no task or native-session registration. Its temporary
/// channels still have one owner, cancellation and actual closure evidence.
#[derive(Default)]
pub(crate) struct Checks {
    active: Mutex<BTreeMap<String, CheckControl>>,
    pending: Mutex<VecDeque<PendingCleanup>>,
    running: Mutex<usize>,
    available: Condvar,
    events: OnceLock<Arc<crate::events::EventBus>>,
}

struct CheckSlot<'a> {
    checks: &'a Checks,
}

impl Drop for CheckSlot<'_> {
    fn drop(&mut self) {
        let mut running = self
            .checks
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *running -= 1;
        self.checks.available.notify_one();
    }
}

pub(crate) struct CheckOperation {
    checks: Arc<Checks>,
    id: String,
    cancel: Arc<AtomicBool>,
}

impl CheckOperation {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

impl Drop for CheckOperation {
    fn drop(&mut self) {
        if let Ok(mut active) = self.checks.active.lock() {
            active.remove(&self.id);
        }
    }
}

impl Checks {
    pub(crate) fn attach_events(&self, events: Arc<crate::events::EventBus>) {
        let _ = self.events.set(events);
    }

    fn publish_agents(&self) {
        if let Some(events) = self.events.get() {
            events.agents_changed();
        }
    }

    fn acquire_slot(&self, cancel: &AtomicBool) -> Option<CheckSlot<'_>> {
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            // Queued checks stay visible, but cancellation never consumes a
            // slot or reaches the login/version/native-process probes.
            if cancel.load(Ordering::Acquire) {
                return None;
            }
            if *running < MAX_CONCURRENT_CHECKS {
                *running += 1;
                return Some(CheckSlot { checks: self });
            }
            let (next, _) = self
                .available
                .wait_timeout(running, Duration::from_millis(100))
                .unwrap_or_else(|e| e.into_inner());
            running = next;
        }
    }

    /// Global file/version discovery has no conversation authority. Its guard
    /// stops later probes at service exit without pausing another conversation.
    pub(crate) fn operation(self: &Arc<Self>) -> Result<CheckOperation, ApiError> {
        let id = fresh_id("service-check-")?;
        let cancel = Arc::new(AtomicBool::new(false));
        self.active.lock().map_err(|_| ApiError::storage())?.insert(
            id.clone(),
            CheckControl {
                project: String::new(),
                conversation: String::new(),
                instance: id.clone(),
                cancel: cancel.clone(),
            },
        );
        Ok(CheckOperation {
            checks: self.clone(),
            id,
            cancel,
        })
    }

    pub(crate) fn operation_count(&self) -> Result<usize, ApiError> {
        Ok(self
            .active
            .lock()
            .map_err(|_| ApiError::storage())?
            .values()
            .filter(|control| control.project.is_empty())
            .count())
    }
    #[allow(clippy::too_many_arguments)]
    fn retain(
        &self,
        project: &str,
        conversation: &str,
        instance: &str,
        failures: RecentFailures,
        lease: prismlab_collaboration::ReadinessAdmission,
        target: CleanupTarget,
        outcome: CleanupOutcome,
    ) -> Verdict {
        let armed = Arc::new(AtomicBool::new(false));
        if let Ok(mut pending) = self.pending.lock() {
            pending.push_back(PendingCleanup {
                project: project.into(),
                conversation: conversation.into(),
                instance: instance.into(),
                failures,
                lease,
                target,
                outcome,
                armed: armed.clone(),
            });
        }
        Verdict::ClosureUnconfirmed(armed)
    }
    fn register(
        &self,
        project: &str,
        conversation: &str,
        instance: &str,
    ) -> Option<(String, Arc<AtomicBool>)> {
        if self
            .pending
            .lock()
            .ok()?
            .iter()
            .any(|item| item.project == project && item.instance == instance)
        {
            return None;
        }
        let id = fresh_id("readiness-control-").ok()?;
        let cancel = Arc::new(AtomicBool::new(false));
        let mut active = self.active.lock().ok()?;
        if active
            .values()
            .any(|control| control.project == project && control.instance == instance)
        {
            return None;
        }
        active.insert(
            id.clone(),
            CheckControl {
                project: project.into(),
                conversation: conversation.into(),
                instance: instance.into(),
                cancel: cancel.clone(),
            },
        );
        Some((id, cancel))
    }
    pub(crate) fn stop_all(&self) {
        if let Ok(active) = self.active.lock() {
            for control in active.values() {
                control.cancel.store(true, Ordering::Release);
            }
        }
        self.available.notify_all();
    }
    pub(crate) fn stop_conversation(&self, project: &str, conversation: &str) {
        if let Ok(active) = self.active.lock() {
            for control in active.values().filter(|control| {
                control.project == project && control.conversation == conversation
            }) {
                control.cancel.store(true, Ordering::Release);
            }
        }
        self.available.notify_all();
    }
    pub(crate) fn counts(
        &self,
        project: &str,
        conversation: &str,
    ) -> Result<(usize, usize), ApiError> {
        let active = self
            .active
            .lock()
            .map_err(|_| ApiError::storage())?
            .values()
            .filter(|control| control.project == project && control.conversation == conversation)
            .count();
        let pending = self
            .pending
            .lock()
            .map_err(|_| ApiError::storage())?
            .iter()
            .filter(|item| item.project == project && item.conversation == conversation)
            .count();
        Ok((active, pending))
    }
    pub(crate) fn is_closed(&self) -> bool {
        self.active.lock().is_ok_and(|active| active.is_empty())
            && self.pending.lock().is_ok_and(|pending| pending.is_empty())
    }
    pub(crate) fn stop_if_not_permitted(&self, owner: &ProjectController) {
        if permitted(owner).is_err() {
            self.stop_conversation(
                &owner.registration.project_id,
                &owner.conversation_registration.conversation_id,
            );
        }
    }
    /// Temporary checks participate in service closure even though they have
    /// no Lab Run. Unconfirmed processes and their capacity stay owned.
    pub(crate) fn close_until(&self, timeout: Duration) -> bool {
        self.stop_all();
        let deadline = Instant::now() + timeout;
        while !self.all_native_helpers_closed() && Instant::now() < deadline {
            prismlab_host::reconcile_pending_startup_closures();
            self.tick();
            std::thread::sleep(Duration::from_millis(25));
        }
        self.all_native_helpers_closed()
    }

    pub(crate) fn all_native_helpers_closed(&self) -> bool {
        let inventory = prismlab_host::startup_closure_inventory();
        self.is_closed() && inventory.active_captures == 0 && inventory.pending_closures == 0
    }
    pub(crate) fn tick(&self) {
        let Ok(mut pending) = self.pending.lock() else {
            return;
        };
        let Some(mut item) = pending.pop_front() else {
            return;
        };
        if !item.armed.load(Ordering::Acquire) {
            pending.push_back(item);
            return;
        }
        let closed = match &mut item.target {
            CleanupTarget::Startup(id) => prismlab_host::reconcile_startup_closure(
                *id,
                Duration::from_millis(5),
            )
            .is_ok_and(|report| {
                report.complete && report.termination_error.is_none() && report.wait_error.is_none()
            }),
            CleanupTarget::Channel(channel) => channel
                .shutdown_step(Duration::from_millis(5))
                .is_ok_and(|report| {
                    report.complete
                        && report.termination_error.is_none()
                        && report.wait_error.is_none()
                }),
        };
        if !closed {
            pending.push_back(item);
            return;
        }
        item.lease.confirm_closed();
        match item.outcome {
            CleanupOutcome::Passed(seconds) => item.failures.end_check(&item.instance, Ok(seconds)),
            CleanupOutcome::Failed(reason) => item.failures.end_check(&item.instance, Err(&reason)),
            CleanupOutcome::Unknown => item.failures.cancel_check(&item.instance),
        }
        drop(pending);
        self.publish_agents();
    }
}

/// Starts a background check of each member in `targets` that has none in
/// flight and returns the ids whose check began. The roster shows them as
/// `checking` from this moment.
fn begin(
    owner: &ProjectController,
    launcher: &Launcher,
    mode: ControlMode,
    targets: Vec<AgentInstance>,
) -> Vec<String> {
    launcher.checks.attach_events(launcher.agents.events());
    let mut started = vec![];
    for instance in targets {
        let failures = owner.recent_failures.clone();
        let Some((control_id, cancel)) = launcher.checks.register(
            &owner.registration.project_id,
            &owner.conversation_registration.conversation_id,
            &instance.instance_id,
        ) else {
            continue;
        };
        if !failures.begin_check(&instance.instance_id) {
            if let Ok(mut active) = launcher.checks.active.lock() {
                active.remove(&control_id);
            }
            continue;
        }
        let mut flight = InFlight {
            failures,
            instance: instance.instance_id.clone(),
            verdict: Verdict::Unknown,
            checks: launcher.checks.clone(),
            control_id,
        };
        // The conversation's private state, as for its runs: the profile
        // root checked and probed is the one a task would launch on.
        let registration = owner.runtime_registration();
        let mut factory = NativeFactory {
            bridge_executable: launcher.bridge_executable.clone(),
            agents: launcher.agents.clone(),
        };
        let bridge_url = launcher.bridge_url.clone();
        let admission = launcher.admission.clone();
        let checks = launcher.checks.clone();
        let conversation = owner.conversation_registration.conversation_id.clone();
        let id = instance.instance_id.clone();
        // A thread that cannot be created drops `flight`, which ends the
        // check as unknown.
        if std::thread::Builder::new()
            .name("readiness-check".into())
            .spawn(move || {
                let Some(_slot) = checks.acquire_slot(&cancel) else {
                    return;
                };
                let failures = flight.failures.clone();
                flight.verdict = check(
                    &mut factory,
                    &registration,
                    &instance,
                    mode,
                    &bridge_url,
                    &failures,
                    &admission,
                    &checks,
                    &cancel,
                    &conversation,
                );
            })
            .is_ok()
        {
            started.push(id);
        }
    }
    started
}

/// The user asked: checks the named members, or with none named every member
/// that is not known to work. Only members that can start are checked.
pub(crate) fn begin_requested(
    owner: &ProjectController,
    launcher: &Launcher,
    named: &[String],
) -> Result<Vec<String>, ApiError> {
    permitted(owner)?;
    let state = owner.state()?;
    let targets = owner
        .team()?
        .members
        .into_iter()
        .filter(|member| {
            member.available
                && if named.is_empty() {
                    // A member at work proves itself by working; a check
                    // beside its Run could only mark it failed wrongly.
                    !member.verified && member.active_runs == 0
                } else {
                    named.contains(&member.instance_id)
                }
        })
        .filter_map(|member| state.instances.get(&member.instance_id).cloned())
        .collect();
    Ok(begin(owner, launcher, state.mode, targets))
}

/// The user wrote to the conversation: with an automatic team, checks the
/// members nothing is known about, so that the coordinator's roster says who
/// works before it hands out work. The coordinator's own instance proves
/// itself by answering, a busy member by working. A selected team is the
/// user's choice and is left alone, as is a paused conversation.
pub(crate) fn begin_unknown(owner: &ProjectController, launcher: &Launcher) {
    if permitted(owner).is_err() {
        return;
    }
    let (Ok(state), Ok(team)) = (owner.state(), owner.team()) else {
        return;
    };
    if !team.automatic || state.control == LabControl::Paused || state.coordinator.is_none() {
        return;
    }
    let targets = team
        .members
        .into_iter()
        .filter(|member| {
            member.available
                && !member.coordinates
                && !member.verified
                && member.recent_failure.is_none()
                && member.check_notice.is_none()
                && member.active_runs == 0
        })
        .filter_map(|member| state.instances.get(&member.instance_id).cloned())
        .collect();
    begin(owner, launcher, state.mode, targets);
}

/// A readiness request uses a real model call. Its admission follows the
/// same conversation permission, pause and exhausted-budget fences as work.
fn permitted(owner: &ProjectController) -> Result<(), ApiError> {
    use prismlab_collaboration::{BudgetBlocker, CollaborationError};

    let state = owner.state()?;
    if state.control != LabControl::Active
        || !state.authorization.native_config
        || !state.authorization.model_calls
    {
        return Err(CollaborationError::Forbidden.into());
    }
    if state.authorization.turns_exhausted() {
        return Err(CollaborationError::BudgetExhausted.into());
    }
    if state.authorization.reported_budget.enabled() {
        let budget = owner.conversation.reported_budget()?;
        if budget.blockers.iter().any(|blocker| {
            matches!(
                blocker,
                BudgetBlocker::TokenUsageUnknown | BudgetBlocker::CostUsageUnknown
            )
        }) {
            return Err(CollaborationError::BudgetUsageUnknown.into());
        }
        if budget.blocked() {
            return Err(CollaborationError::ReportedBudgetExhausted.into());
        }
    }
    Ok(())
}

const CONFIGURATION_NOTICE: &str =
    "项目包含原生配置覆盖，当前隔离检测无法沿用该配置；助手实际能否运行将由本项目的任务启动确认。";

fn readiness_config_root(
    factory: &NativeFactory,
    registration: &ProjectRegistration,
    instance: &AgentInstance,
) -> Option<PathBuf> {
    if let Some(native) = crate::native::runtime(&instance.runtime) {
        return match profile_choice(instance) {
            Some(choice)
                if choice.selection.source != prismlab_host::NativeProfileSource::DirectLocal =>
            {
                Some(profile_directory(registration, instance))
            }
            _ => prismlab_host::direct_native_source(native, &factory.agents.environment())
                .map(|source| source.source_root),
        };
    }
    if instance.runtime.as_str() == "pi" {
        let environment = factory.agents.environment();
        return environment
            .variables
            .get("PI_CODING_AGENT_DIR")
            .cloned()
            .or_else(|| environment.home.as_ref().map(|home| home.join(".pi/agent")));
    }
    None
}

#[cfg(test)]
mod slot_tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn completed_readiness_publishes_agent_invalidation_after_removing_active_check() {
        let checks = Arc::new(Checks::default());
        let events = crate::events::EventBus::new();
        checks.attach_events(events.clone());
        let (control_id, _) = checks
            .register("project", "conversation", "worker")
            .unwrap();
        let failures = RecentFailures::default();
        assert!(failures.begin_check("worker"));
        let flight = InFlight {
            failures: failures.clone(),
            instance: "worker".into(),
            verdict: Verdict::Works(1),
            checks: checks.clone(),
            control_id,
        };
        drop(flight);
        assert!(checks.is_closed());
        assert!(failures.verified("worker"));
        assert_eq!(
            events.recorded("agents"),
            vec![serde_json::json!({"generation":1})]
        );
    }

    #[test]
    fn checks_wait_at_capacity_and_resume_when_a_slot_is_released() {
        let checks = Arc::new(Checks::default());
        let cancel = AtomicBool::new(false);
        let first = checks.acquire_slot(&cancel).unwrap();
        let second = checks.acquire_slot(&cancel).unwrap();
        let queued = checks.clone();
        let (started, waiting) = mpsc::channel();
        let (acquired, result) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            started.send(()).unwrap();
            let _slot = queued.acquire_slot(&AtomicBool::new(false)).unwrap();
            acquired.send(()).unwrap();
        });
        waiting.recv().unwrap();
        assert!(result.recv_timeout(Duration::from_millis(30)).is_err());
        assert_eq!(*checks.running.lock().unwrap(), MAX_CONCURRENT_CHECKS);
        drop(first);
        result.recv_timeout(Duration::from_secs(1)).unwrap();
        worker.join().unwrap();
        drop(second);
        assert_eq!(*checks.running.lock().unwrap(), 0);
    }

    #[test]
    fn queued_checks_cancel_without_waiting_for_a_free_slot() {
        for stop_all in [false, true] {
            let checks = Arc::new(Checks::default());
            let cancel = AtomicBool::new(false);
            let _first = checks.acquire_slot(&cancel).unwrap();
            let _second = checks.acquire_slot(&cancel).unwrap();
            let (_, cancelled) = checks
                .register("project", "conversation", "worker")
                .unwrap();
            let queued = checks.clone();
            let (started, waiting) = mpsc::channel();
            let (finished, result) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                started.send(()).unwrap();
                finished
                    .send(queued.acquire_slot(&cancelled).is_none())
                    .unwrap();
            });
            waiting.recv().unwrap();
            if stop_all {
                checks.stop_all();
            } else {
                checks.stop_conversation("project", "conversation");
            }
            assert!(result.recv_timeout(Duration::from_secs(1)).unwrap());
            worker.join().unwrap();
            assert_eq!(*checks.running.lock().unwrap(), MAX_CONCURRENT_CHECKS);
        }
    }

    #[test]
    fn check_slot_is_released_on_unwind_and_cancelled_checks_take_no_slot() {
        let checks = Checks::default();
        let cancel = AtomicBool::new(false);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _slot = checks.acquire_slot(&cancel).unwrap();
                panic!("synthetic readiness failure");
            }))
            .is_err()
        );
        assert_eq!(*checks.running.lock().unwrap(), 0);
        cancel.store(true, Ordering::Release);
        assert!(checks.acquire_slot(&cancel).is_none());
        assert_eq!(*checks.running.lock().unwrap(), 0);
    }
}
