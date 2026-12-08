//! One native session's protocol processing runs away from the shared Lab
//! scheduler. The existing process readers and their fair queues stay intact.
//! Events are bounded and ordered; full output applies backpressure without
//! blocking permission, stop or shutdown commands.

use std::{
    collections::VecDeque,
    fmt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::SessionChannel;
use crate::{
    AcpAgentInfo, ChannelError, ChannelEvent, ChannelPermissionDecision, ChannelQuestionAnswer,
    ChannelShutdown, NativeControlMode, NativeModeOptions, NativeModelOptions, NativeModelReport,
    NativeReasoningOptions, NativeRetryProgress, PinnedResourceReport,
};
use prismlab_runtime::process::TransportError;

const COMMAND_CAPACITY: usize = 16;
const POLL_BATCH: usize = 16;
const POLL_WAIT: Duration = Duration::from_millis(5);
const CONTROL_MODE_ACK_TIMEOUT: Duration = Duration::from_millis(200);
const LIVE_SETTINGS_ACK_TIMEOUT: Duration = Duration::from_secs(5);

type Reply = SyncSender<Result<u64, ChannelError>>;

enum Command {
    Turn(String, String, Reply),
    Compact(Reply),
    Steer(String, crate::ChannelSteeringTarget, String, Reply),
    Interrupt(String, Reply),
    Permission(String, ChannelPermissionDecision, Option<String>, Reply),
    Question(String, ChannelQuestionAnswer, Reply),
    ApplySettings(
        crate::RuntimeSettingsUpdate,
        SyncSender<Result<crate::LiveSettingsOutcome, ChannelError>>,
    ),
    UpdateControlMode(NativeControlMode, SyncSender<Result<bool, ChannelError>>),
    Shutdown(Duration, SyncSender<ChannelShutdown>),
    Wake,
}

#[derive(Default)]
struct Snapshot {
    ready: bool,
    compacting: bool,
    supports_compaction: bool,
    owned_process: Option<prismlab_runtime::process::OwnedProcessView>,
    active: Option<String>,
    steering: Option<crate::ChannelSteeringTarget>,
    native_model: Option<NativeModelReport>,
    models: Option<NativeModelOptions>,
    modes: Option<NativeModeOptions>,
    reasoning: Option<NativeReasoningOptions>,
    pinned: Option<PinnedResourceReport>,
    pi_record: Option<PathBuf>,
    acp_agent: Option<AcpAgentInfo>,
    last_frame: Option<Instant>,
    last_retry: Option<Instant>,
    retry: Option<NativeRetryProgress>,
    background: Option<bool>,
    header_observation: Option<crate::NativeHeaderObservation>,
}

impl Snapshot {
    fn read(channel: &SessionChannel) -> Self {
        Self {
            ready: channel.is_ready(),
            compacting: channel.is_compacting(),
            supports_compaction: channel.supports_compaction(),
            owned_process: Some(channel.owned_process()),
            active: channel.active_turn_key().map(str::to_owned),
            steering: channel.steering_target(),
            native_model: channel.native_model(),
            models: channel.native_model_options(),
            modes: channel.native_mode_options(),
            reasoning: channel.reasoning_options(),
            pinned: channel.pinned_report(),
            pi_record: channel.pi_session_record().map(PathBuf::from),
            acp_agent: channel.acp_agent().cloned(),
            last_frame: channel.last_frame(),
            last_retry: channel.last_retry(),
            retry: channel.retry_progress(),
            background: channel.background_work(),
            header_observation: channel.header_observation(),
        }
    }
}

/// An opt-in owner for an already authorized/spawned SessionChannel. Native
/// request methods preserve their queue receipt contract: the returned ID is
/// the actual process write ID, not a delivery or execution acknowledgement.
pub struct SessionWorker {
    commands: Option<SyncSender<Command>>,
    events: Receiver<ChannelEvent>,
    snapshot: Arc<Mutex<Snapshot>>,
    finished: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    event_capacity: usize,
}

impl fmt::Debug for SessionWorker {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionWorker")
            .field("ready", &self.is_ready())
            .field("finished", &self.finished.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl SessionWorker {
    pub fn new(channel: SessionChannel) -> Result<Self, ChannelError> {
        let capacity = channel.plan.limits.event_queue_capacity;
        let (commands, input) = mpsc::sync_channel(COMMAND_CAPACITY);
        let (output, events) = mpsc::sync_channel(capacity);
        let snapshot = Arc::new(Mutex::new(Snapshot::read(&channel)));
        let finished = Arc::new(AtomicBool::new(false));
        let state = snapshot.clone();
        let ended = finished.clone();
        // Keep the native owner outside the spawn closure until the thread is
        // actually created, so WorkerStart follows the same bounded cleanup
        // and typed reconciliation contract as SessionChannel startup.
        let owned = Arc::new(Mutex::new(Some(channel)));
        let worker_owner = owned.clone();
        let worker = match thread::Builder::new()
            .name("prismlab-native-session".into())
            .spawn(move || {
                let channel = worker_owner
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                if let Some(channel) = channel {
                    run(channel, input, output, state, ended);
                }
            }) {
            Ok(worker) => worker,
            Err(error) => {
                let channel = owned
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take()
                    .ok_or(ChannelError::NeedsReconciliation)?;
                return Err(channel.startup_failed(TransportError::WorkerStart(error.kind())));
            }
        };
        Ok(Self {
            commands: Some(commands),
            events,
            snapshot,
            finished,
            worker: Some(worker),
            event_capacity: capacity,
        })
    }

    fn send(&self, command: Command) -> Result<(), ChannelError> {
        self.commands
            .as_ref()
            .ok_or(ChannelError::NeedsReconciliation)?
            .try_send(command)
            .map_err(|error| match error {
                TrySendError::Full(_) => ChannelError::Transport(TransportError::QueueFull),
                TrySendError::Disconnected(_) => ChannelError::NeedsReconciliation,
            })
    }

    fn request(&self, command: impl FnOnce(Reply) -> Command) -> Result<u64, ChannelError> {
        let (reply, answer) = mpsc::sync_channel(1);
        self.send(command(reply))?;
        answer
            .recv()
            .map_err(|_| ChannelError::NeedsReconciliation)?
    }

    pub fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, ChannelError> {
        self.request(|reply| Command::Turn(id.to_owned(), text.to_owned(), reply))
    }

    pub fn compact(&mut self) -> Result<u64, ChannelError> {
        self.request(Command::Compact)
    }

    pub fn is_compacting(&self) -> bool {
        !self.finished.load(Ordering::Acquire)
            && self.snapshot.lock().is_ok_and(|state| state.compacting)
    }

    pub fn supports_compaction(&self) -> bool {
        !self.finished.load(Ordering::Acquire)
            && self
                .snapshot
                .lock()
                .is_ok_and(|state| state.supports_compaction)
    }

    pub fn steer(
        &mut self,
        input: &str,
        target: &crate::ChannelSteeringTarget,
        text: &str,
    ) -> Result<u64, ChannelError> {
        self.request(|reply| Command::Steer(input.into(), target.clone(), text.into(), reply))
    }
    pub fn steering_target(&self) -> Option<crate::ChannelSteeringTarget> {
        if self.finished.load(Ordering::Acquire) {
            return None;
        }
        self.snapshot.lock().ok()?.steering.clone()
    }
    pub fn header_observation(&self) -> Option<crate::NativeHeaderObservation> {
        self.snapshot.lock().ok()?.header_observation.clone()
    }

    pub fn interrupt(&mut self, id: &str) -> Result<u64, ChannelError> {
        self.request(|reply| Command::Interrupt(id.to_owned(), reply))
    }

    pub fn answer_permission(
        &mut self,
        id: &str,
        decision: ChannelPermissionDecision,
    ) -> Result<u64, ChannelError> {
        self.permission_with_reason(id, decision, None)
    }

    pub fn permission_with_reason(
        &mut self,
        id: &str,
        decision: ChannelPermissionDecision,
        reason: Option<&str>,
    ) -> Result<u64, ChannelError> {
        self.request(|reply| {
            Command::Permission(id.to_owned(), decision, reason.map(str::to_owned), reply)
        })
    }

    pub fn answer_question(
        &mut self,
        id: &str,
        answer: ChannelQuestionAnswer,
    ) -> Result<u64, ChannelError> {
        self.request(|reply| Command::Question(id.to_owned(), answer, reply))
    }

    pub fn apply_runtime_settings(
        &mut self,
        update: crate::RuntimeSettingsUpdate,
    ) -> Result<crate::LiveSettingsOutcome, ChannelError> {
        let (reply, answer) = mpsc::sync_channel(1);
        self.send(Command::ApplySettings(update, reply))?;
        answer
            .recv()
            .map_err(|_| ChannelError::NeedsReconciliation)?
    }

    /// Runs a control-mode transition on the native session's owner thread.
    /// `true` means the existing channel must be closed and resumed before the
    /// next turn can use the new mode.
    pub fn update_control_mode(&mut self, mode: NativeControlMode) -> Result<bool, ChannelError> {
        let (reply, answer) = mpsc::sync_channel(1);
        self.send(Command::UpdateControlMode(mode, reply))?;
        answer
            .recv()
            .map_err(|_| ChannelError::NeedsReconciliation)?
    }

    /// Poll only the bounded, translated event queue. No native reads, JSON
    /// parsing, protocol processing or process wait occurs in this caller.
    pub fn poll(&mut self, limit: usize, timeout: Duration) -> Vec<ChannelEvent> {
        if limit == 0 {
            return Vec::new();
        }
        let _ = self.send(Command::Wake);
        self.drain(limit, timeout)
    }

    fn drain(&mut self, limit: usize, timeout: Duration) -> Vec<ChannelEvent> {
        let mut output = Vec::new();
        for index in 0..limit.min(self.event_capacity) {
            let event = if index == 0 {
                self.events.recv_timeout(timeout).ok()
            } else {
                self.events.try_recv().ok()
            };
            match event {
                Some(event) => output.push(event),
                None => break,
            }
        }
        output
    }

    /// The worker pauses event publication around this reply. Older queued
    /// events precede the shutdown batch, including EOF and write receipts.
    pub fn shutdown(&mut self, timeout: Duration) -> ChannelShutdown {
        let mut prior = self.drain(self.event_capacity, Duration::ZERO);
        let (reply, answer) = mpsc::sync_channel(1);
        let sent = self.send(Command::Shutdown(timeout, reply));
        let mut report = if sent.is_ok() {
            answer.recv().unwrap_or_else(|_| unavailable_shutdown())
        } else {
            unavailable_shutdown()
        };
        prior.extend(self.drain(self.event_capacity, Duration::ZERO));
        prior.append(&mut report.events);
        report.events = prior;
        let _ = self.send(Command::Wake);
        report
    }

    pub fn is_ready(&self) -> bool {
        !self.finished.load(Ordering::Acquire)
            && self.snapshot.lock().is_ok_and(|state| state.ready)
    }
    pub fn owned_process(&self) -> Option<prismlab_runtime::process::OwnedProcessView> {
        if self.finished.load(Ordering::Acquire) {
            return None;
        }
        self.snapshot.lock().ok()?.owned_process.clone()
    }
    pub fn active_turn_key(&self) -> Option<String> {
        self.snapshot.lock().ok()?.active.clone()
    }
    pub fn native_model(&self) -> Option<NativeModelReport> {
        self.snapshot.lock().ok()?.native_model.clone()
    }
    pub fn native_model_options(&self) -> Option<NativeModelOptions> {
        self.snapshot.lock().ok()?.models.clone()
    }
    pub fn native_mode_options(&self) -> Option<NativeModeOptions> {
        self.snapshot.lock().ok()?.modes.clone()
    }
    pub fn reasoning_options(&self) -> Option<NativeReasoningOptions> {
        self.snapshot.lock().ok()?.reasoning.clone()
    }
    pub fn pinned_report(&self) -> Option<PinnedResourceReport> {
        self.snapshot.lock().ok()?.pinned.clone()
    }
    pub fn pi_session_record(&self) -> Option<PathBuf> {
        self.snapshot.lock().ok()?.pi_record.clone()
    }
    pub fn acp_agent(&self) -> Option<AcpAgentInfo> {
        self.snapshot.lock().ok()?.acp_agent.clone()
    }
    pub fn last_frame(&self) -> Option<Instant> {
        self.snapshot.lock().ok()?.last_frame
    }
    pub fn last_retry(&self) -> Option<Instant> {
        self.snapshot.lock().ok()?.last_retry
    }
    pub fn retry_progress(&self) -> Option<NativeRetryProgress> {
        self.snapshot.lock().ok()?.retry
    }
    pub fn background_work(&self) -> Option<bool> {
        self.snapshot.lock().ok()?.background
    }
}

impl Drop for SessionWorker {
    fn drop(&mut self) {
        self.commands.take();
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
        // Closing both receivers unblocks the owned transport. The session
        // worker drops ManagedProcess, which only terminates its own group.
    }
}

fn unavailable_shutdown() -> ChannelShutdown {
    ChannelShutdown {
        events: Vec::new(),
        leader_exit: None,
        termination_error: None,
        wait_error: Some(std::io::ErrorKind::BrokenPipe),
        complete: false,
        timed_out: false,
        batch_limit_reached: false,
    }
}

fn publish_snapshot(channel: &SessionChannel, snapshot: &Mutex<Snapshot>) {
    if let Ok(mut state) = snapshot.lock() {
        *state = Snapshot::read(channel);
    }
}

fn run(
    mut channel: SessionChannel,
    commands: Receiver<Command>,
    events: SyncSender<ChannelEvent>,
    snapshot: Arc<Mutex<Snapshot>>,
    finished: Arc<AtomicBool>,
) {
    let mut pending = VecDeque::new();
    let mut paused = false;
    'running: loop {
        for _ in 0..COMMAND_CAPACITY {
            let command = match commands.try_recv() {
                Ok(command) => command,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'running,
            };
            match command {
                Command::Shutdown(timeout, reply) => {
                    let mut report = channel.shutdown(timeout);
                    let mut older = pending.drain(..).collect::<Vec<_>>();
                    older.append(&mut report.events);
                    report.events = older;
                    publish_snapshot(&channel, &snapshot);
                    let _ = reply.send(report);
                    paused = true;
                    continue;
                }
                Command::Turn(id, text, reply) => {
                    // Never pipeline a new turn ahead of an unacknowledged
                    // live model/effort switch (e.g. Pi's non-serialized stdin
                    // loop running `set_model` checkAuth concurrently with `prompt`).
                    channel.flush_pending_settings();
                    let mut settings_failed = false;
                    if channel.live_settings_pending() {
                        let deadline = Instant::now() + LIVE_SETTINGS_ACK_TIMEOUT;
                        while channel.live_settings_pending()
                            && channel.is_ready()
                            && Instant::now() < deadline
                        {
                            channel.flush_pending_settings();
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            for event in channel.poll(POLL_BATCH, POLL_WAIT.min(remaining)) {
                                if let ChannelEvent::LiveSettingRejected { ref categories, .. } =
                                    event
                                    && categories
                                        .iter()
                                        .any(|cat| cat == "model" || cat == "reasoning_effort")
                                {
                                    settings_failed = true;
                                }
                                pending.push_back(event);
                            }
                        }
                        if channel.live_settings_pending() {
                            channel.fail_pending_live_settings();
                            pending.extend(channel.poll(POLL_BATCH, Duration::ZERO));
                            settings_failed = true;
                        }
                    }
                    let result = if settings_failed {
                        Err(ChannelError::NotReady)
                    } else {
                        channel.send_turn(&id, &text)
                    };
                    let _ = reply.send(result);
                }
                Command::Compact(reply) => {
                    let _ = reply.send(channel.compact());
                }
                // SessionChannel rechecks native thread, active turn and stop
                // state here, not just in the caller's older snapshot.
                Command::Steer(id, target, text, reply) => {
                    let _ = reply.send(channel.steer(&id, &target, &text));
                }
                Command::Interrupt(id, reply) => {
                    let _ = reply.send(channel.interrupt(&id));
                }
                Command::Permission(id, decision, reason, reply) => {
                    let _ = reply.send(channel.permission_with_reason(
                        &id,
                        decision,
                        reason.as_deref(),
                    ));
                }
                Command::Question(id, answer, reply) => {
                    let _ = reply.send(channel.answer_question(&id, answer));
                }
                Command::ApplySettings(update, reply) => {
                    let mut result = channel.apply_runtime_settings(&update);
                    if let Ok(ref mut outcome) = result
                        && channel.live_settings_pending()
                    {
                        let deadline = Instant::now() + LIVE_SETTINGS_ACK_TIMEOUT;
                        let mut rejected = std::collections::BTreeSet::new();
                        let mut rejected_reason: Option<String> = None;
                        while channel.live_settings_pending()
                            && channel.is_ready()
                            && Instant::now() < deadline
                        {
                            channel.flush_pending_settings();
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            for event in channel.poll(POLL_BATCH, POLL_WAIT.min(remaining)) {
                                if let ChannelEvent::LiveSettingRejected {
                                    ref categories,
                                    ref reason,
                                } = event
                                {
                                    rejected.extend(categories.iter().cloned());
                                    if rejected_reason.is_none() {
                                        rejected_reason = reason.clone();
                                    }
                                }
                                pending.push_back(event);
                            }
                        }
                        if channel.live_settings_pending() {
                            channel.fail_pending_live_settings();
                            for event in channel.poll(POLL_BATCH, Duration::ZERO) {
                                if let ChannelEvent::LiveSettingRejected {
                                    ref categories,
                                    ref reason,
                                } = event
                                {
                                    rejected.extend(categories.iter().cloned());
                                    if rejected_reason.is_none() {
                                        rejected_reason = reason.clone();
                                    }
                                }
                                pending.push_back(event);
                            }
                        }
                        if !rejected.is_empty() {
                            for (name, slot) in [
                                ("model", &mut outcome.model),
                                ("reasoning_effort", &mut outcome.reasoning_effort),
                                ("service_tier", &mut outcome.service_tier),
                                ("fast_mode", &mut outcome.fast_mode),
                                ("ultracode", &mut outcome.ultracode),
                            ] {
                                if rejected.contains(name) {
                                    *slot = Some(crate::LiveSettingStatus::RequiresRestart);
                                }
                            }
                            if outcome.reason.is_none() {
                                outcome.reason = rejected_reason;
                            }
                        }
                    }
                    let _ = reply.send(result);
                }
                Command::UpdateControlMode(mode, reply) => {
                    let mut result = channel.update_control_mode(mode);
                    if result.is_ok() && channel.control_mode_update_pending() {
                        let deadline = Instant::now() + CONTROL_MODE_ACK_TIMEOUT;
                        while channel.control_mode_update_pending() && Instant::now() < deadline {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            pending.extend(channel.poll(POLL_BATCH, POLL_WAIT.min(remaining)));
                        }
                        if channel.control_mode_update_pending() {
                            channel.fail_control_mode_update();
                            result = Ok(true);
                        } else if !channel.is_ready() {
                            result = Ok(true);
                        }
                    }
                    let _ = reply.send(result);
                }
                Command::Wake => {}
            }
            paused = false;
            publish_snapshot(&channel, &snapshot);
        }
        if !paused {
            while let Some(event) = pending.pop_front() {
                match events.try_send(event) {
                    Ok(()) => {}
                    Err(TrySendError::Full(event)) => {
                        pending.push_front(event);
                        break;
                    }
                    Err(TrySendError::Disconnected(_)) => break 'running,
                }
            }
            if pending.is_empty() {
                let output = channel.poll(POLL_BATCH, POLL_WAIT);
                let quiet = output.is_empty();
                pending.extend(output);
                publish_snapshot(&channel, &snapshot);
                if quiet {
                    thread::sleep(POLL_WAIT);
                }
                continue;
            }
        }
        // A full event queue never holds a stop/permission response hostage.
        publish_snapshot(&channel, &snapshot);
        thread::sleep(POLL_WAIT);
    }
    finished.store(true, Ordering::Release);
}
