//! Coordinator auto-start on open and RestartInstance over synthetic channels.
//! No external Agent is started and no model is called.

use super::*;
use prismlab_application::SessionAttemptState;
use std::sync::atomic::AtomicBool;

/// Synthetic factory with switchable availability, Fine support, launch
/// failure, silent launches, and Claude-style identity confirmed by the first input.
#[derive(Clone)]
struct GatedFactory {
    harness: Harness,
    available: Arc<AtomicBool>,
    fine: Arc<AtomicBool>,
    fail: Arc<AtomicBool>,
    silent: Arc<AtomicBool>,
    attempts: Arc<AtomicU64>,
    late_identity: bool,
}
impl GatedFactory {
    fn new(harness: &Harness, late_identity: bool) -> Self {
        Self {
            harness: harness.clone(),
            available: Arc::new(AtomicBool::new(true)),
            fine: Arc::new(AtomicBool::new(true)),
            fail: Arc::new(AtomicBool::new(false)),
            silent: Arc::new(AtomicBool::new(false)),
            attempts: Arc::new(AtomicU64::new(0)),
            late_identity,
        }
    }
}
impl ChannelFactory for GatedFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        if self.available.load(Ordering::SeqCst) {
            FakeFactory(self.harness.clone()).availability(instance)
        } else {
            Availability {
                availability: "missing",
                detail: Some("synthetic executable missing".into()),
            }
        }
    }
    fn runtime_version(&self, _: &AgentInstance) -> String {
        "synthetic-1".into()
    }
    fn supports_mode(&self, _: &AgentInstance, mode: ControlMode) -> bool {
        mode == ControlMode::Automatic || self.fine.load(Ordering::SeqCst)
    }
    /// Synthetic profiles marked `direct` read the runtime's own configuration.
    fn reads_native_config(&self, instance: &AgentInstance, _: &NativeConfigChange) -> bool {
        instance
            .profile
            .as_ref()
            .is_some_and(|profile| profile["direct"] == true)
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(CollaborationError::Unsupported);
        }
        let channel = FakeFactory(self.harness.clone()).start(context)?;
        let peer = self.harness.0.lock().unwrap()[&context.attempt_id].clone();
        let mut peer = peer.lock().unwrap();
        if self.silent.load(Ordering::SeqCst) {
            peer.events.clear();
        } else if self.late_identity {
            peer.events
                .retain(|event| !matches!(event, ChannelEvent::Ready { .. }));
            peer.confirm_identity_on_input = true;
        }
        Ok(channel)
    }
}

#[derive(Clone)]
struct ExitFirstResumeFactory {
    harness: Harness,
    fail_next_resume: Arc<AtomicBool>,
}

impl ChannelFactory for ExitFirstResumeFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.harness.clone()).availability(instance)
    }

    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        let channel = FakeFactory(self.harness.clone()).start(context)?;
        if context.resume_native.is_some() && self.fail_next_resume.swap(false, Ordering::SeqCst) {
            let peer = self.harness.peer(&context.instance.instance_id);
            let mut peer = peer.lock().unwrap();
            peer.events = VecDeque::from([ChannelEvent::ProcessExited(ProcessExit {
                success: true,
                code: Some(0),
            })]);
            peer.closed = true;
        }
        Ok(channel)
    }
}

#[derive(Clone)]
struct CoordinatorStartupFailureFactory {
    harness: Harness,
    fail_resumed: bool,
    exit_after_failure: bool,
}

impl ChannelFactory for CoordinatorStartupFailureFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.harness.clone()).availability(instance)
    }

    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        let channel = FakeFactory(self.harness.clone()).start(context)?;
        if context.instance.instance_id == "main"
            && context.resume_native.is_some() == self.fail_resumed
        {
            let peer = self.harness.peer("main");
            let mut peer = peer.lock().unwrap();
            let mut events = VecDeque::from([ChannelEvent::StartupFailed {
                code: "synthetic_startup_failure",
                error: None,
            }]);
            if self.exit_after_failure {
                events.push_back(ChannelEvent::ProcessExited(ProcessExit {
                    success: false,
                    code: Some(1),
                }));
            }
            peer.events = events;
        }
        Ok(channel)
    }
}

fn context(harness: &Harness, instance: &str) -> ChannelContext {
    harness
        .peer(instance)
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap()
}
fn starts(harness: &Harness) -> usize {
    harness.0.lock().unwrap().len()
}
fn process(owner: &ProjectController) -> CoordinatorProcess {
    owner.coordinator_process().unwrap().unwrap()
}
fn native_id(owner: &ProjectController, session: &str) -> Option<String> {
    owner
        .application
        .session(session)
        .unwrap()
        .native_session_id
}
fn edit_model(owner: &mut ProjectController, command: &str, model: &str) {
    let mut main = owner.state().unwrap().instances["main"].clone();
    let version = main.version;
    main.model = Some(model.into());
    owner.put_instance(command, version, main).unwrap();
}
fn pending(owner: &ProjectController, instance: &str) -> PendingRestartView {
    owner
        .instance_restarts()
        .unwrap()
        .into_iter()
        .find(|view| view.instance_id == instance)
        .and_then(|view| view.pending)
        .expect("a pending restart")
}
fn prompt_input(owner: &ProjectController, when: RestartWhen) -> RestartInput {
    let pending = pending(owner, "main");
    RestartInput {
        expected_instance_version: pending.instance_version.parse().unwrap(),
        target_revision: pending.revision.parse().unwrap(),
        when,
    }
}
fn restart(
    owner: &mut ProjectController,
    command: &str,
    when: RestartWhen,
) -> Result<RestartRequest, CollaborationError> {
    let input = prompt_input(owner, when);
    owner.restart_instance(command, "main", input)
}
/// A coordinator whose first turn has completed: its process is idle.
fn idle(main: AgentRuntime) -> (Fixture, Harness, ProjectController) {
    let (fixture, harness, mut owner) = running(main, AgentRuntime::Claude);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    (fixture, harness, owner)
}

#[test]
fn idle_coordinator_warmup_startup_failure_stays_out_of_chat() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = CoordinatorStartupFailureFactory {
        harness: harness.clone(),
        fail_resumed: false,
        exit_after_failure: false,
    };
    let mut owner = fixture.owner_factory(Box::new(factory));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    let started = context(&harness, "main");
    tick(&mut owner, 3);

    assert_eq!(
        owner
            .state()
            .unwrap()
            .session_startup_failures
            .get(&started.session_id)
            .unwrap()
            .code,
        "synthetic_startup_failure"
    );
    assert!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .all(|message| !message.text.contains("原生 Agent 未能完成启动或握手"))
    );
    owner.shutdown().unwrap();
}

#[test]
fn fresh_coordinator_startup_failure_for_a_user_turn_remains_visible() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = CoordinatorStartupFailureFactory {
        harness: harness.clone(),
        fail_resumed: false,
        exit_after_failure: false,
    };
    let mut owner = fixture.owner_factory(Box::new(factory));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "startup-failure-user-turn",
            owner.state().unwrap().version,
            "Please start this research task",
        )
        .unwrap();
    tick(&mut owner, 3);

    let started = context(&harness, "main");
    assert_eq!(
        owner
            .state()
            .unwrap()
            .session_startup_failures
            .get(&started.session_id)
            .unwrap()
            .code,
        "synthetic_startup_failure"
    );
    assert!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .any(|message| message.text.contains("原生 Agent 未能完成启动或握手"))
    );
    owner.shutdown().unwrap();
}

#[test]
fn resumed_coordinator_startup_failure_and_exit_remain_structured_without_chat_rows() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = CoordinatorStartupFailureFactory {
        harness: harness.clone(),
        fail_resumed: true,
        exit_after_failure: true,
    };
    let mut owner = fixture.owner_factory(Box::new(factory));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "resume-startup-seed",
            owner.state().unwrap().version,
            "Seed the registered coordinator session",
        )
        .unwrap();
    tick(&mut owner, 3);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    let original = context(&harness, "main");
    edit_model(&mut owner, "resume-startup-model", "synthetic-next");
    restart(&mut owner, "resume-startup-restart", RestartWhen::Now).unwrap();
    tick(&mut owner, 3);
    let resumed = context(&harness, "main");
    assert_eq!(resumed.session_id, original.session_id);
    assert!(resumed.resume_native.is_some());

    let state = owner.state().unwrap();
    let failure = state
        .session_startup_failures
        .get(&resumed.session_id)
        .unwrap();
    assert_eq!(failure.attempt_id, resumed.attempt_id);
    assert_eq!(failure.code, "synthetic_startup_failure");
    let messages = owner.conversation.messages(None, None, 256).unwrap().items;
    assert!(
        messages
            .iter()
            .all(|message| message.id != format!("{}-startup-failure-notice", resumed.attempt_id))
    );
    assert!(messages.iter().any(|message| {
        message.id == format!("{}-resume-exited-notice", resumed.attempt_id)
            && message.text.contains("登记会话和已保存输入保留")
    }));
    owner.shutdown().unwrap();
}

#[test]
fn resumed_coordinator_startup_failure_for_live_user_turn_is_visible() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = CoordinatorStartupFailureFactory {
        harness: harness.clone(),
        fail_resumed: true,
        exit_after_failure: false,
    };
    let mut owner = fixture.owner_factory(Box::new(factory));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "resume-live-seed",
            owner.state().unwrap().version,
            "Start the coordinator session",
        )
        .unwrap();
    tick(&mut owner, 3);
    let original = context(&harness, "main");
    assert!(native_id(&owner, &original.session_id).is_some());
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);

    harness
        .peer("main")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);

    owner
        .send(
            "resume-live-turn",
            owner.state().unwrap().version,
            "Continue with this new request",
        )
        .unwrap();
    tick(&mut owner, 3);
    let resumed = context(&harness, "main");
    assert_eq!(resumed.session_id, original.session_id);
    assert!(resumed.resume_native.is_some());
    let notice = owner
        .conversation
        .message(&format!("{}-startup-failure-notice", resumed.attempt_id))
        .unwrap();
    assert_eq!(notice.author, MessageAuthor::Lab);
    assert_eq!(notice.kind, MessageKind::Status);
    assert_eq!(
        owner
            .conversation
            .message("resume-live-turn")
            .unwrap()
            .delivery,
        MessageDelivery::Queued
    );
    owner.shutdown().unwrap();
}

#[test]
fn detached_conversation_rejects_stale_state_reads_without_panicking_on_shutdown() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());

    owner.detach_storage().unwrap();

    assert!(matches!(owner.state(), Err(CollaborationError::NotFound)));
    let _ = owner.shutdown();
}

#[test]
fn mid_conversation_model_changes_add_idempotent_divider_messages() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "Conversation already started",
        )
        .unwrap();

    for (command, model, expected_text) in [
        ("model-select", Some("model-a"), "已将模型切换为 model-a"),
        (
            "model-change",
            Some("model-b"),
            "已将模型从 model-a 切换为 model-b",
        ),
        ("model-reset", None, "已将模型从 model-b 切换为原生默认"),
    ] {
        let mut instance = owner.state().unwrap().instances["main"].clone();
        let expected_version = instance.version;
        instance.model = model.map(str::to_owned);
        owner
            .put_instance(command, expected_version, instance.clone())
            .unwrap();
        // A matching command replay leaves exactly one marker with this id.
        owner
            .put_instance(command, expected_version, instance)
            .unwrap();
        let marker = owner
            .conversation
            .message(&format!("{command}-model-switch"))
            .unwrap();
        assert_eq!(marker.author, MessageAuthor::Lab);
        assert_eq!(marker.instance_id.as_deref(), Some("main"));
        assert_eq!(marker.kind, MessageKind::Status);
        assert_eq!(marker.delivery, MessageDelivery::Processed);
        assert_eq!(marker.text, expected_text);
    }
}

#[test]
fn mid_conversation_coordinator_switch_adds_one_divider_message() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "Conversation already started",
        )
        .unwrap();

    let mut next = owner.state().unwrap().instances["worker"].clone();
    next.label = "New Lead".into();
    next.model = Some("model-next".into());
    owner
        .put_instance("prepare-next-coordinator", next.version, next)
        .unwrap();
    let state = owner.state().unwrap();
    owner
        .select_coordinator(
            "switch-coordinator",
            state.version,
            "worker",
            vec!["main".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    owner
        .select_coordinator(
            "switch-coordinator",
            state.version,
            "worker",
            vec!["main".into()],
            ControlMode::Automatic,
        )
        .unwrap();

    let markers = owner
        .conversation
        .messages(None, None, 256)
        .unwrap()
        .items
        .into_iter()
        .filter(|message| message.id == "switch-coordinator-coordinator-switch")
        .collect::<Vec<_>>();
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0].author, MessageAuthor::Lab);
    assert_eq!(markers[0].instance_id.as_deref(), Some("worker"));
    assert_eq!(markers[0].kind, MessageKind::Status);
    assert_eq!(markers[0].delivery, MessageDelivery::Processed);
    assert_eq!(markers[0].text, "已将主控切换为 New Lead · model-next");
}

#[test]
fn initial_model_and_coordinator_setup_add_no_divider_before_first_user_message() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    let mut main = owner.state().unwrap().instances["main"].clone();
    let expected = main.version;
    main.model = Some("initial-model".into());
    owner.put_instance("initial-model", expected, main).unwrap();
    assert!(matches!(
        owner.conversation.message("initial-model-model-switch"),
        Err(CollaborationError::NotFound)
    ));
    assert!(matches!(
        owner.conversation.message("select-coordinator-switch"),
        Err(CollaborationError::NotFound)
    ));

    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "The first visible chat message",
        )
        .unwrap();
    assert!(matches!(
        owner.conversation.message("initial-model-model-switch"),
        Err(CollaborationError::NotFound)
    ));
    assert!(matches!(
        owner.conversation.message("select-coordinator-switch"),
        Err(CollaborationError::NotFound)
    ));
}

#[test]
fn reopen_and_resume_exit_converge_silently_and_accept_fresh_input() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = ExitFirstResumeFactory {
        harness: harness.clone(),
        fail_next_resume: Arc::new(AtomicBool::new(true)),
    };
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "Conversation before restart",
        )
        .unwrap();
    tick(&mut owner, 3);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    let first = context(&harness, "main");
    let native = native_id(&owner, &first.session_id).unwrap();
    let before_restart_messages = owner
        .conversation
        .messages(None, None, 256)
        .unwrap()
        .items
        .len();
    owner.shutdown().unwrap();
    let stopped_attempt = owner
        .application
        .session(&first.session_id)
        .unwrap()
        .current_attempt()
        .id
        .clone();
    owner
        .conversation
        .decide(
            "seed-stale-resume-state",
            None,
            &first.session_id,
            |state| {
                state.session_startup_failures.insert(
                    first.session_id.clone(),
                    SessionStartupFailure {
                        attempt_id: stopped_attempt.clone(),
                        code: "native_resume_startup_interrupted".into(),
                        error: None,
                    },
                );
                state.session_resume_retries.insert(
                    first.session_id.clone(),
                    SessionResumeRetry {
                        instance_id: "main".into(),
                        worker: None,
                        failed_attempt_id: stopped_attempt.clone(),
                        attempts: 1,
                        due_ms: 0,
                        started_attempt_id: Some(stopped_attempt.clone()),
                        summary_only: false,
                    },
                );
                state.worker_resumes.insert(
                    first.session_id.clone(),
                    WorkerAssignment {
                        task_id: "stale-task".into(),
                        run_id: "stale-run".into(),
                        instance_id: "worker".into(),
                        revision: 1,
                        authorization_id: "stale-authorization".into(),
                        session_id: Some(first.session_id.clone()),
                    },
                );
                Ok(())
            },
        )
        .unwrap();
    drop(owner);

    let mut owner = fixture.owner_factory(Box::new(factory));
    assert_eq!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .len(),
        before_restart_messages,
        "reopen should not add recovery chatter for the completed turn"
    );
    assert!(owner.state().unwrap().session_resume_retries.is_empty());
    assert!(owner.state().unwrap().worker_resumes.is_empty());
    assert!(owner.state().unwrap().session_startup_failures.is_empty());
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 3);
    assert!(owner.state().unwrap().session_startup_failures.is_empty());
    assert!(owner.recovery_items().unwrap().is_empty());
    assert_eq!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .len(),
        before_restart_messages,
        "resume exit before input should be recorded without a chat status row"
    );

    owner
        .send(
            "fresh-after-silent-exit",
            owner.state().unwrap().version,
            "Continue after the quiet resume exit",
        )
        .unwrap();
    owner
        .control(
            "resume-after-silent-exit",
            owner.state().unwrap().version,
            "resume",
        )
        .unwrap();
    tick(&mut owner, 5);
    let resumed = context(&harness, "main");
    assert_eq!(resumed.session_id, first.session_id);
    assert_eq!(resumed.resume_native.as_deref(), Some(native.as_str()));
    assert!(
        harness
            .peer("main")
            .lock()
            .unwrap()
            .turns
            .iter()
            .any(|(_, text)| text.contains("Continue after the quiet resume exit"))
    );
    assert!(owner.recovery_items().unwrap().is_empty());
    assert!(owner.state().unwrap().session_startup_failures.is_empty());
    owner.shutdown().unwrap();
}

#[test]
fn reasoning_changes_require_restart_and_native_clear_stays_versioned_after_ready() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    let original = context(&harness, "main");
    let mut main = owner.state().unwrap().instances["main"].clone();
    let version = main.version;
    main.reasoning_effort = Some("high".into());
    let explicit = owner
        .put_instance("effort-explicit", version, main)
        .unwrap();
    assert!(
        pending(&owner, "main")
            .categories
            .contains(&"reasoning_effort".into())
    );
    assert!(pending(&owner, "main").reason.contains("思考档位"));
    assert_eq!(context(&harness, "main").attempt_id, original.attempt_id);
    assert_eq!(context(&harness, "main").instance.reasoning_effort, None);
    restart(&mut owner, "effort-restart", RestartWhen::Now).unwrap();
    tick(&mut owner, 5);
    assert_eq!(
        context(&harness, "main")
            .instance
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    let mut clear = explicit.clone();
    clear.reasoning_effort = None;
    clear.reasoning_native_reset = false; // Direct callers cannot forget the transition.
    let cleared = owner
        .put_instance("effort-clear", explicit.version, clear.clone())
        .unwrap();
    assert!(cleared.reasoning_native_reset);
    restart(&mut owner, "effort-clear-restart", RestartWhen::Now).unwrap();
    tick(&mut owner, 5);
    assert!(context(&harness, "main").instance.reasoning_native_reset);
    assert!(owner.state().unwrap().instances["main"].reasoning_native_reset);
    let mut renamed = owner.state().unwrap().instances["main"].clone();
    renamed.label = "After clear".into();
    owner
        .put_instance("effort-rename", renamed.version, renamed)
        .unwrap();
    let before = owner.state().unwrap();
    assert!(before.instance_versions["main"][&cleared.version].reasoning_native_reset);
    owner
        .put_instance("effort-clear", explicit.version, clear)
        .unwrap();
    assert_eq!(owner.state().unwrap().version, before.version);
    assert!(owner.state().unwrap().instances["main"].reasoning_native_reset);
}

#[test]
fn opening_resumes_the_registered_coordinator_session_without_input_or_unpausing() {
    let (fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    let first = context(&harness, "main");
    let native = native_id(&owner, &first.session_id).unwrap();
    let used = owner.state().unwrap().authorization.used_turns;
    owner
        .control(
            "pause-before-shutdown",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    owner.shutdown().unwrap();
    drop(owner);
    let mut owner = fixture.owner(harness.clone());
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    // Opening the controller alone starts nothing; the open request does.
    let before = process(&owner);
    assert_eq!(before.state, CoordinatorProcessState::NotStarted);
    assert_eq!(
        before.session_id.as_deref(),
        Some(first.session_id.as_str())
    );
    owner
        .send(
            "queued-while-paused",
            owner.state().unwrap().version,
            "wait for an explicit resume",
        )
        .unwrap();
    owner.autostart_coordinator().unwrap();
    let resumed = context(&harness, "main");
    assert_eq!(resumed.session_id, first.session_id);
    assert_ne!(resumed.attempt_id, first.attempt_id);
    assert_eq!(resumed.resume_native.as_deref(), Some(native.as_str()));
    assert_eq!(process(&owner).state, CoordinatorProcessState::Starting);
    tick(&mut owner, 3);
    let ready = process(&owner);
    assert_eq!(ready.state, CoordinatorProcessState::Ready);
    assert!(ready.native_confirmed);
    assert!(ready.reason.unwrap().contains("暂停"));
    assert!(harness.peer("main").lock().unwrap().turns.is_empty());
    let state = owner.state().unwrap();
    assert_eq!(state.control, LabControl::Paused);
    assert_eq!(state.authorization.used_turns, used);
    // Re-entering an open Project keeps the live process.
    owner.autostart_coordinator().unwrap();
    assert_eq!(context(&harness, "main").attempt_id, resumed.attempt_id);
    // Only the explicit resume delivers the queued input to that process.
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    let turns = harness.peer("main").lock().unwrap().turns.clone();
    assert_eq!(turns.len(), 1);
    assert!(turns[0].1.contains("wait for an explicit resume"));
    assert_eq!(process(&owner).state, CoordinatorProcessState::Running);
}

#[test]
fn permission_write_receipts_are_unique_after_registered_session_cold_resume() {
    for mode in [ControlMode::Automatic, ControlMode::Fine] {
        for written in [true, false] {
            let (fixture, harness, mut owner) =
                running_in(AgentRuntime::Codex, AgentRuntime::Claude, mode);
            let first = context(&harness, "main");
            let native = native_id(&owner, &first.session_id).unwrap();
            let mut approvals = vec![];
            for pass in 0..2 {
                let peer = harness.peer("main");
                let turn = peer.lock().unwrap().turns[0].0.clone();
                let approval = format!("{turn}:permission");
                peer.lock()
                    .unwrap()
                    .events
                    .push_back(ChannelEvent::PermissionRequested {
                        turn_key: turn,
                        request_id: "permission".into(),
                        tool_item_id: None,
                        kind: "Read".into(),
                        payload: json!({"file_path":"safe.txt"}),
                    });
                tick(&mut owner, 1);
                if mode == ControlMode::Fine {
                    owner
                        .approve(&format!("allow-{pass}"), &approval, true)
                        .unwrap();
                }
                // Both process attempts begin their native write counter at 1001.
                let outcome = if pass == 0 || written {
                    WriteOutcome::Written { bytes: 7 }
                } else {
                    WriteOutcome::Indeterminate {
                        bytes_confirmed: 1,
                        kind: std::io::ErrorKind::BrokenPipe,
                    }
                };
                let receipt = ChannelEvent::WriteCompleted {
                    write_id: 1001,
                    turn_key: None,
                    outcome,
                };
                peer.lock().unwrap().events.push_back(receipt.clone());
                tick(&mut owner, 1);
                let expected = if pass == 0 || written {
                    "written"
                } else {
                    "reconcile"
                };
                assert_eq!(
                    owner.state().unwrap().approvals[&approval].payload["response_delivery"],
                    expected
                );
                assert_eq!(peer.lock().unwrap().permissions.len(), 1);
                if pass == 0 || written {
                    let version = owner.state().unwrap().version;
                    peer.lock().unwrap().events.push_back(receipt);
                    tick(&mut owner, 1);
                    assert_eq!(owner.state().unwrap().version, version);
                    assert_eq!(process(&owner).state, CoordinatorProcessState::Running);
                    harness.finish("main", ChannelTurnOutcome::Completed);
                    tick(&mut owner, 2);
                } else {
                    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
                    assert_eq!(
                        process(&owner).state,
                        CoordinatorProcessState::NeedsAttention
                    );
                }
                approvals.push(approval);
                if pass == 0 {
                    owner.shutdown().unwrap();
                    drop(owner);
                    owner = fixture.owner(harness.clone());
                    owner
                        .send(
                            "after-reopen",
                            owner.state().unwrap().version,
                            "check again",
                        )
                        .unwrap();
                    owner.autostart_coordinator().unwrap();
                    tick(&mut owner, 3);
                    let resumed = context(&harness, "main");
                    assert_eq!(resumed.session_id, first.session_id);
                    assert_ne!(resumed.attempt_id, first.attempt_id);
                    assert_eq!(resumed.resume_native.as_deref(), Some(native.as_str()));
                    owner
                        .control("resume", owner.state().unwrap().version, "resume")
                        .unwrap();
                    tick(&mut owner, 3);
                }
            }
            assert_ne!(approvals[0], approvals[1]);
            assert_eq!(
                owner.state().unwrap().approvals[&approvals[0]].payload["response_delivery"],
                "written"
            );
            owner.shutdown().unwrap();
        }
    }
}

#[test]
fn opening_prepares_a_session_only_when_none_is_registered_and_never_starts_executors() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    assert!(owner.coordinator_process().unwrap().is_none());
    owner.autostart_coordinator().unwrap();
    assert_eq!(starts(&harness), 0);
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    let created = context(&harness, "main");
    assert!(created.resume_native.is_none());
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().session_id,
        Some(created.session_id.clone())
    );
    tick(&mut owner, 2);
    let ready = process(&owner);
    assert_eq!(ready.state, CoordinatorProcessState::Ready);
    assert!(ready.native_confirmed && ready.reason.is_none());
    assert_eq!(starts(&harness), 1);
    assert!(harness.peer("main").lock().unwrap().turns.is_empty());
    assert_eq!(owner.state().unwrap().authorization.used_turns, 0);
}

#[test]
fn opening_reports_why_the_coordinator_was_not_started() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = GatedFactory::new(&harness, false);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    let reason = |owner: &mut ProjectController| {
        owner.autostart_coordinator().unwrap();
        let process = process(owner);
        assert_eq!(process.state, CoordinatorProcessState::NotStarted);
        process.reason.unwrap()
    };
    owner
        .authorize("revoke", owner.state().unwrap().version, false, false, 5)
        .unwrap();
    assert!(reason(&mut owner).contains("授权"));
    owner
        .authorize("grant", owner.state().unwrap().version, true, true, 5)
        .unwrap();
    factory.available.store(false, Ordering::SeqCst);
    assert_eq!(reason(&mut owner), "synthetic executable missing");
    factory.available.store(true, Ordering::SeqCst);
    factory.fine.store(false, Ordering::SeqCst);
    assert_eq!(
        owner.select_coordinator(
            "fine",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into()],
            ControlMode::Fine,
        ),
        Err(CollaborationError::Unsupported)
    );
    assert_eq!(owner.state().unwrap().mode, ControlMode::Automatic);
    factory.fail.store(true, Ordering::SeqCst);
    assert!(reason(&mut owner).contains("自动启动主控未成功"));
    let attempts = factory.attempts.load(Ordering::SeqCst);
    // Re-entering without a change neither repeats the failed launch nor hides it.
    assert!(reason(&mut owner).contains("自动启动主控未成功"));
    assert_eq!(factory.attempts.load(Ordering::SeqCst), attempts);
    factory.fail.store(false, Ordering::SeqCst);
    // A changed authorization allows the next open to try again.
    owner
        .authorize("regrant", owner.state().unwrap().version, true, true, 6)
        .unwrap();
    owner.autostart_coordinator().unwrap();
    assert_eq!(factory.attempts.load(Ordering::SeqCst), attempts + 1);
    owner.shutdown().unwrap();
    drop(owner);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    let preview = owner
        .coordinator_preview(Some("worker"), vec![], ControlMode::Automatic)
        .unwrap();
    owner
        .conversation
        .decide("fence", None, &"fence", |state| {
            state.pending_handoff = Some(PendingHandoff {
                command_id: "handoff".into(),
                confirmation: HandoffConfirmation {
                    expected_preview: preview,
                    note: String::new(),
                },
            });
            Ok(())
        })
        .unwrap();
    assert!(reason(&mut owner).contains("交接"));
    owner
        .conversation
        .decide("unfence", None, &"unfence", |state| {
            state.pending_handoff = None;
            Ok(())
        })
        .unwrap();
    owner.pause_for_shutdown().unwrap();
    assert!(reason(&mut owner).contains("退出"));
    // Only the launch after the authorization change started a process.
    assert_eq!(starts(&harness), 1);
    drop(owner);
    // A coordinator turn of unknown outcome needs reconciliation first.
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    owner.autostart_coordinator().unwrap();
    owner
        .send(
            "unknown-outcome",
            owner.state().unwrap().version,
            "side effect",
        )
        .unwrap();
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    let started = starts(&harness);
    harness
        .peer("main")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    assert!(owner.recovery().unwrap().is_some());
    assert!(reason(&mut owner).contains("尚未核对"));
    assert_eq!(starts(&harness), started);
}

#[test]
fn a_changed_native_source_blocks_resume_instead_of_starting_another_session() {
    let (fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    let original = context(&harness, "main");
    // A newer instance version with another source, as legacy state may hold.
    owner
        .conversation
        .decide("other-source", None, &"other-source", |state| {
            let main = state.instances.get_mut("main").unwrap();
            main.version += 1;
            main.profile = Some(json!({"synthetic_profile":"other source"}));
            Ok(())
        })
        .unwrap();
    edit_model(&mut owner, "model-after-source", "synthetic-next");
    let blocked = restart(&mut owner, "restart-other-source", RestartWhen::Now).unwrap();
    assert_eq!(blocked.state, RestartState::Blocked);
    assert!(blocked.reason.unwrap().contains("配置来源已改变"));
    assert_eq!(context(&harness, "main").attempt_id, original.attempt_id);
    owner.shutdown().unwrap();
    drop(owner);
    let mut owner = fixture.owner(harness.clone());
    let started = starts(&harness);
    owner.autostart_coordinator().unwrap();
    assert_eq!(starts(&harness), started);
    assert!(process(&owner).reason.unwrap().contains("配置来源已改变"));
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().session_id,
        Some(original.session_id)
    );
}

#[test]
fn a_session_without_conversation_gets_a_fresh_process_in_the_same_record_on_open() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = GatedFactory::new(&harness, true);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 2);
    let first = context(&harness, "main");
    let ready = process(&owner);
    assert_eq!(ready.state, CoordinatorProcessState::Ready);
    assert!(!ready.native_confirmed);
    let mut previous = first;
    for _reopen in 0..2 {
        owner.shutdown().unwrap();
        drop(owner);
        owner = fixture.owner_factory(Box::new(factory.clone()));
        owner.autostart_coordinator().unwrap();
        let next = context(&harness, "main");
        // Unconfirmed zero-turn sessions are cleared on reopen so a fresh session starts.
        assert_ne!(next.session_id, previous.session_id);
        assert_ne!(next.attempt_id, previous.attempt_id);
        assert!(next.resume_native.is_none());
        let record = owner.application.session(&next.session_id).unwrap();
        assert_eq!(record.attempts.len(), 1);
        assert!(
            record
                .attempts
                .iter()
                .all(|attempt| attempt.kind == prismlab_application::SessionAttemptKind::Creation)
        );
        previous = next;
    }
    assert_eq!(
        owner
            .application
            .session_page(None, 256)
            .unwrap()
            .items
            .len(),
        3
    );
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().session_id,
        Some(previous.session_id.clone())
    );
    // The first input confirms the fresh native identity in the current record.
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    owner
        .send("first", owner.state().unwrap().version, "first input")
        .unwrap();
    tick(&mut owner, 3);
    assert!(native_id(&owner, &previous.session_id).is_some());
}

#[test]
fn a_failed_auto_start_keeps_one_bound_session_and_reuses_it() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = GatedFactory::new(&harness, true);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    factory.fail.store(true, Ordering::SeqCst);
    owner.autostart_coordinator().unwrap();
    let sessions = owner.application.session_page(None, 256).unwrap().items;
    assert_eq!(sessions.len(), 1);
    let session = sessions[0].session_id.clone();
    // Bound to the coordinator and closed: no orphan, nothing to reconcile.
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().session_id,
        Some(session.clone())
    );
    assert_eq!(
        sessions[0].current_attempt().state,
        SessionAttemptState::Closed
    );
    assert!(owner.recovery().unwrap().is_none());
    assert!(owner.recovery_items().unwrap().is_empty());
    assert!(!owner.shutdown_reconciliation_pending().unwrap());
    assert!(
        process(&owner)
            .reason
            .unwrap()
            .contains("自动启动主控未成功")
    );
    factory.fail.store(false, Ordering::SeqCst);
    owner
        .authorize("regrant", owner.state().unwrap().version, true, true, 9)
        .unwrap();
    owner.autostart_coordinator().unwrap();
    assert_eq!(context(&harness, "main").session_id, session);
    let record = owner.application.session(&session).unwrap();
    assert_eq!(record.attempts.len(), 2);
    assert_eq!(
        owner
            .application
            .session_page(None, 256)
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn a_model_edit_marks_the_live_coordinator_and_now_resumes_the_same_session() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    let before = context(&harness, "main");
    let native = native_id(&owner, &before.session_id);
    let used = owner.state().unwrap().authorization.used_turns;
    let mut renamed = owner.state().unwrap().instances["main"].clone();
    renamed.label = "renamed".into();
    owner
        .put_instance("rename-only", renamed.version, renamed)
        .unwrap();
    assert!(owner.instance_restarts().unwrap().is_empty());
    edit_model(&mut owner, "edit-model", "synthetic-next");
    let prompt = pending(&owner, "main");
    assert!(prompt.restartable && !prompt.turn_active && !prompt.native_config);
    assert_eq!(prompt.categories, ["model"]);
    assert_eq!(prompt.hot_reload, "unknown");
    assert!(prompt.reason.contains("模型") && prompt.terminal_hint.is_none());
    let input = prompt_input(&owner, RestartWhen::Now);
    let started = owner
        .restart_instance("restart-now", "main", input.clone())
        .unwrap();
    assert_eq!(started.state, RestartState::Restarting);
    assert_eq!(process(&owner).state, CoordinatorProcessState::Restarting);
    tick(&mut owner, 2);
    let after = context(&harness, "main");
    assert_eq!(after.session_id, before.session_id);
    assert_eq!(after.resume_native, native);
    assert_eq!(after.instance.model.as_deref(), Some("synthetic-next"));
    assert_ne!(after.instance.version, before.instance.version);
    // The registered private root of the session, not a new profile root.
    assert_eq!(after.private_state, before.private_state);
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::Resumed);
    assert_eq!(record.old_attempt_id, Some(before.attempt_id));
    assert_eq!(record.new_attempt_id, Some(after.attempt_id));
    assert_eq!(record.native_session_id, native);
    assert!(!record.fresh_process && record.reason.is_none());
    // The browser learns only that the identity is confirmed, never its value.
    let view = RestartRequestView::from(&record);
    assert!(view.native_confirmed && !view.fresh_process);
    assert!(
        !serde_json::to_string(&view)
            .unwrap()
            .contains(native.as_deref().unwrap())
    );
    assert!(owner.instance_restarts().unwrap().is_empty());
    assert!(harness.peer("main").lock().unwrap().turns.is_empty());
    assert_eq!(owner.state().unwrap().authorization.used_turns, used);
    assert_eq!(process(&owner).state, CoordinatorProcessState::Ready);
    assert_eq!(
        owner
            .restart_instance("restart-now", "main", input.clone())
            .unwrap()
            .state,
        RestartState::Resumed
    );
    assert_eq!(
        owner.restart_instance(
            "restart-now",
            "main",
            RestartInput {
                when: RestartWhen::Later,
                ..input
            }
        ),
        Err(CollaborationError::IdempotencyConflict)
    );
}

#[test]
fn now_is_refused_during_a_turn_and_after_turn_restarts_before_the_next_input() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    assert_eq!(process(&owner).state, CoordinatorProcessState::Running);
    edit_model(&mut owner, "edit-during-turn", "synthetic-next");
    assert!(pending(&owner, "main").turn_active);
    assert_eq!(
        restart(&mut owner, "restart-now", RestartWhen::Now),
        Err(CollaborationError::TurnActive)
    );
    let scheduled = restart(&mut owner, "restart-after", RestartWhen::AfterTurn).unwrap();
    assert_eq!(scheduled.state, RestartState::Scheduled);
    owner
        .send(
            "next-input",
            owner.state().unwrap().version,
            "input after the barrier",
        )
        .unwrap();
    let old = harness.peer("main");
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    assert_eq!(old.lock().unwrap().turns.len(), 1);
    assert!(old.lock().unwrap().closed);
    tick(&mut owner, 3);
    let resumed = harness.peer("main");
    let context = resumed.lock().unwrap().context.clone().unwrap();
    assert_eq!(
        context.session_id,
        old.lock().unwrap().context.as_ref().unwrap().session_id
    );
    assert_eq!(context.instance.model.as_deref(), Some("synthetic-next"));
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Resumed
    );
    // The Project is active: the queued input continues in the new process.
    let turns = resumed.lock().unwrap().turns.clone();
    assert_eq!(turns.len(), 1);
    assert!(turns[0].1.contains("input after the barrier"));
}

#[test]
fn later_keeps_the_prompt_and_a_stop_cancels_a_scheduled_restart() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    edit_model(&mut owner, "edit", "synthetic-next");
    let later_input = prompt_input(&owner, RestartWhen::Later);
    let later = owner
        .restart_instance("later", "main", later_input.clone())
        .unwrap();
    assert_eq!(later.state, RestartState::Deferred);
    let view = owner.instance_restarts().unwrap().remove(0);
    assert!(view.pending.is_some());
    assert_eq!(view.request.unwrap().state, RestartState::Deferred);
    let scheduled = restart(&mut owner, "after", RestartWhen::AfterTurn).unwrap();
    assert_eq!(scheduled.state, RestartState::Scheduled);
    // A replayed command returns its own record, not the newer choice.
    let replayed = owner
        .restart_instance("later", "main", later_input)
        .unwrap();
    assert_eq!(
        (replayed.command_id.as_str(), replayed.state),
        ("later", RestartState::Deferred)
    );
    let old = context(&harness, "main");
    owner
        .control_scoped(
            "stop-coordinator",
            owner.state().unwrap().version,
            "stop",
            ControlScope::Coordinator,
        )
        .unwrap();
    let cancelled = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(cancelled.state, RestartState::Blocked);
    assert!(cancelled.reason.unwrap().contains("停止"));
    tick(&mut owner, 3);
    // The interrupted turn ended; the process was not restarted.
    assert_eq!(context(&harness, "main").attempt_id, old.attempt_id);
    assert!(pending(&owner, "main").restartable);
    // A project-wide stop also outranks a scheduled restart.
    let scheduled = restart(&mut owner, "after-again", RestartWhen::AfterTurn).unwrap();
    assert_eq!(scheduled.state, RestartState::Restarting);
    tick(&mut owner, 2);
    edit_model(&mut owner, "edit-again", "synthetic-third");
    owner
        .send("keep-busy", owner.state().unwrap().version, "another turn")
        .unwrap();
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    assert!(pending(&owner, "main").turn_active);
    assert_eq!(
        restart(&mut owner, "after-third", RestartWhen::AfterTurn)
            .unwrap()
            .state,
        RestartState::Scheduled
    );
    owner
        .control("stop-project", owner.state().unwrap().version, "stop")
        .unwrap();
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Blocked
    );
}

#[test]
fn restart_requests_check_the_prompt_revision_instance_version_and_authorization() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    let blind = RestartInput {
        expected_instance_version: 1,
        target_revision: 1,
        when: RestartWhen::Now,
    };
    assert_eq!(
        owner.restart_instance("no-prompt", "main", blind.clone()),
        Err(CollaborationError::VersionConflict)
    );
    assert_eq!(
        owner.restart_instance("unknown", "nobody", blind),
        Err(CollaborationError::NotFound)
    );
    edit_model(&mut owner, "edit", "synthetic-next");
    let input = prompt_input(&owner, RestartWhen::Now);
    for wrong in [
        RestartInput {
            target_revision: input.target_revision - 1,
            ..input.clone()
        },
        RestartInput {
            expected_instance_version: input.expected_instance_version + 1,
            ..input.clone()
        },
    ] {
        assert_eq!(
            owner.restart_instance("stale", "main", wrong),
            Err(CollaborationError::VersionConflict)
        );
    }
    assert!(pending(&owner, "main").launch_blocked.is_none());
    owner
        .authorize("revoke", owner.state().unwrap().version, false, false, 30)
        .unwrap();
    assert!(
        pending(&owner, "main")
            .launch_blocked
            .unwrap()
            .contains("授权")
    );
    assert_eq!(
        owner.restart_instance("unauthorized", "main", input.clone()),
        Err(CollaborationError::AuthorizationRequired)
    );
    // Later needs no launch authorization: nothing starts.
    assert_eq!(
        owner
            .restart_instance(
                "later-unauthorized",
                "main",
                RestartInput {
                    when: RestartWhen::Later,
                    ..input.clone()
                }
            )
            .unwrap()
            .state,
        RestartState::Deferred
    );
    owner
        .authorize("grant", owner.state().unwrap().version, true, true, 30)
        .unwrap();
    let preview = owner
        .coordinator_preview(Some("worker"), vec![], ControlMode::Automatic)
        .unwrap();
    owner
        .conversation
        .decide("fence", None, &"fence", |state| {
            state.pending_handoff = Some(PendingHandoff {
                command_id: "handoff".into(),
                confirmation: HandoffConfirmation {
                    expected_preview: preview,
                    note: String::new(),
                },
            });
            Ok(())
        })
        .unwrap();
    assert_eq!(
        owner.restart_instance("during-handoff", "main", input),
        Err(CollaborationError::CoordinatorLocked)
    );
    assert_eq!(starts(&harness), 1);
}

#[test]
fn an_unconfirmed_shutdown_requires_reconciliation_and_starts_no_second_process() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    edit_model(&mut owner, "edit", "synthetic-next");
    harness
        .peer("main")
        .lock()
        .unwrap()
        .shutdown_reports
        .push_back(ChannelShutdown {
            events: vec![],
            leader_exit: None,
            termination_error: None,
            wait_error: None,
            complete: false,
            timed_out: true,
            batch_limit_reached: false,
        });
    // The close budget is exhausted by this incomplete report.
    owner.set_close_budget(std::time::Duration::ZERO);
    let started = starts(&harness);
    let result = restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    assert_eq!(result.state, RestartState::ReconciliationRequired);
    assert!(result.reason.unwrap().contains("未启动第二个进程"));
    assert_eq!(starts(&harness), started);
    assert_eq!(
        process(&owner).state,
        CoordinatorProcessState::NeedsAttention
    );
    assert_eq!(
        owner.instance_restarts().unwrap()[0]
            .request
            .as_ref()
            .unwrap()
            .state,
        RestartState::ReconciliationRequired
    );
}

fn attempt_state(owner: &ProjectController, session: &str, attempt: &str) -> SessionAttemptState {
    owner
        .application
        .session(session)
        .unwrap()
        .attempts
        .iter()
        .find(|a| a.id == attempt)
        .unwrap()
        .state
}

#[test]
fn a_restart_waits_for_a_slow_exit_and_never_overlaps_the_old_process() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    let before = context(&harness, "main");
    let native = native_id(&owner, &before.session_id);
    edit_model(&mut owner, "edit", "synthetic-next");
    let old = harness.peer("main");
    slow_exit(&old, 2);
    let processes = starts(&harness);
    let result = restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    assert_eq!(result.state, RestartState::Restarting);
    assert!(result.new_attempt_id.is_none());
    assert_eq!(shutdown_calls(&old), 1);
    assert_eq!(process(&owner).state, CoordinatorProcessState::Stopping);
    // Past its safe shutdown: a second choice keeps the real state.
    assert_eq!(
        restart(&mut owner, "again", RestartWhen::Now),
        Err(CollaborationError::InvalidTransition)
    );
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&old), 2);
    assert_eq!(starts(&harness), processes);
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Restarting
    );
    tick(&mut owner, 1);
    // Closure is confirmed before exactly one process starts in the session.
    assert_eq!(shutdown_calls(&old), 3);
    assert_eq!(
        attempt_state(&owner, &before.session_id, &before.attempt_id),
        SessionAttemptState::Closed
    );
    assert_eq!(starts(&harness), processes + 1);
    tick(&mut owner, 2);
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::Resumed);
    let after = context(&harness, "main");
    assert_eq!(after.session_id, before.session_id);
    assert_eq!(after.resume_native, native);
    assert_eq!(after.instance.model.as_deref(), Some("synthetic-next"));
    assert_eq!(record.old_attempt_id, Some(before.attempt_id));
    assert_eq!(record.new_attempt_id, Some(after.attempt_id));
    assert_eq!(process(&owner).state, CoordinatorProcessState::Ready);
    assert_eq!(shutdown_calls(&old), 3);
}

#[test]
fn a_restart_whose_old_process_never_exits_needs_reconciliation_after_its_budget() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    edit_model(&mut owner, "edit", "synthetic-next");
    let old = harness.peer("main");
    old.lock().unwrap().never_closes = true;
    let processes = starts(&harness);
    let result = restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    assert_eq!(result.state, RestartState::Restarting);
    tick(&mut owner, 3);
    assert_eq!(shutdown_calls(&old), 4);
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Restarting
    );
    owner.set_close_budget(std::time::Duration::ZERO);
    // The restart owns this close: its record, not a tick failure, says so.
    tick(&mut owner, 1);
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::ReconciliationRequired);
    assert!(record.reason.unwrap().contains("未启动第二个进程"));
    assert!(record.new_attempt_id.is_none());
    assert_eq!(
        process(&owner).state,
        CoordinatorProcessState::NeedsAttention
    );
    tick(&mut owner, 2);
    assert_eq!(shutdown_calls(&old), 5);
    assert_eq!(starts(&harness), processes);
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
}

#[test]
fn an_after_turn_restart_holds_new_input_until_a_slow_exit_is_confirmed() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    edit_model(&mut owner, "edit", "synthetic-next");
    let scheduled = restart(&mut owner, "after", RestartWhen::AfterTurn).unwrap();
    assert_eq!(scheduled.state, RestartState::Scheduled);
    let old = harness.peer("main");
    slow_exit(&old, 2);
    let processes = starts(&harness);
    owner
        .send(
            "next-input",
            owner.state().unwrap().version,
            "input after the restart",
        )
        .unwrap();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&old), 1);
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Restarting
    );
    tick(&mut owner, 1);
    // The stopping process gets no input and has no successor yet.
    assert_eq!(shutdown_calls(&old), 2);
    assert_eq!(old.lock().unwrap().turns.len(), 1);
    assert_eq!(starts(&harness), processes);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&old), 3);
    assert_eq!(starts(&harness), processes + 1);
    tick(&mut owner, 3);
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Resumed
    );
    let resumed = harness.peer("main").lock().unwrap().turns.clone();
    assert_eq!(resumed.len(), 1);
    assert!(resumed[0].1.contains("input after the restart"));
    assert_eq!(old.lock().unwrap().turns.len(), 1);
}

#[test]
fn a_change_while_the_old_process_is_stopping_blocks_the_older_restart() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    edit_model(&mut owner, "edit", "synthetic-next");
    let old = harness.peer("main");
    slow_exit(&old, 1);
    let processes = starts(&harness);
    restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    edit_model(&mut owner, "edit-again", "synthetic-latest");
    tick(&mut owner, 1);
    // Closed, then checked again before any launch: the intent is stale.
    assert_eq!(shutdown_calls(&old), 2);
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::Blocked);
    let reason = record.reason.unwrap();
    assert!(reason.contains("配置又有更新") && reason.contains("原进程已安全关闭"));
    tick(&mut owner, 2);
    assert_eq!(starts(&harness), processes);
}

#[test]
fn a_stop_during_a_restart_close_starts_no_new_process() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    edit_model(&mut owner, "edit", "synthetic-next");
    let old = harness.peer("main");
    let session = context(&harness, "main").session_id;
    slow_exit(&old, 2);
    let processes = starts(&harness);
    restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    owner
        .control("stop", owner.state().unwrap().version, "stop")
        .unwrap();
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::Blocked);
    assert!(record.reason.unwrap().contains("已请求停止"));
    // The stop keeps closing the old process; nothing replaces it.
    assert_eq!(shutdown_calls(&old), 2);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&old), 3);
    assert_eq!(
        owner
            .application
            .session(&session)
            .unwrap()
            .current_attempt()
            .state,
        SessionAttemptState::Closed
    );
    tick(&mut owner, 2);
    assert_eq!(starts(&harness), processes);
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Blocked
    );
    assert_eq!(process(&owner).state, CoordinatorProcessState::NotStarted);
}

#[test]
fn a_failed_resume_keeps_the_session_for_recovery_and_creates_no_other() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = GatedFactory::new(&harness, false);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 2);
    let session = context(&harness, "main").session_id;
    edit_model(&mut owner, "edit", "synthetic-next");
    factory.fail.store(true, Ordering::SeqCst);
    let failed = restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    assert_eq!(failed.state, RestartState::Failed);
    assert!(failed.reason.unwrap().contains("恢复同一 Lab 会话未成功"));
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().session_id,
        Some(session.clone())
    );
    // A resume failure before process spawn closes its attempt cleanly (no ghost Reconcile).
    assert!(owner.recovery().unwrap().is_none());
    assert_eq!(
        owner
            .application
            .session(&session)
            .unwrap()
            .current_attempt()
            .state,
        prismlab_application::SessionAttemptState::Closed
    );
    let view = owner.instance_restarts().unwrap().remove(0);
    assert!(view.pending.is_none());
    assert_eq!(view.request.unwrap().state, RestartState::Failed);
    assert_eq!(process(&owner).state, CoordinatorProcessState::NotStarted);
}

#[test]
fn native_config_changes_mark_only_running_instances_that_read_the_written_file() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(GatedFactory::new(&harness, false)));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    // `direct` reads the runtime's own configuration; `copy` is a Lab private copy.
    for (id, runtime, profile) in [
        ("main", AgentRuntime::Codex, json!({"direct": true})),
        ("worker", AgentRuntime::Claude, json!({"direct": true})),
        ("helper", AgentRuntime::Claude, json!({"copy": true})),
        ("spare", AgentRuntime::Codex, json!({"direct": true})),
    ] {
        let version = owner
            .state()
            .unwrap()
            .instances
            .get(id)
            .map_or(0, |i| i.version);
        owner
            .put_instance(
                &format!("profile-{id}"),
                version,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: id.into(),
                    version,
                    label: id.into(),
                    runtime,
                    model: None,
                    role_description: None,
                    profile: Some(profile),
                },
            )
            .unwrap();
    }
    owner
        .select_coordinator(
            "roster",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into(), "helper".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    owner
        .send("work", owner.state().unwrap().version, "dispatch both")
        .unwrap();
    tick(&mut owner, 3);
    let task = dispatch(&mut owner, &harness);
    let mut helper_req = requirement();
    helper_req["goal"] = json!("helper task work");
    tool(
        &mut owner,
        &harness,
        "main",
        21,
        "lab_dispatch",
        json!({"instance_id":"helper","requirements":helper_req}),
    );
    tick(&mut owner, 3);
    let run = context(&harness, "worker");
    context(&harness, "helper");
    let change = |runtime, applied_version| NativeConfigChange {
        runtime,
        target_path: PathBuf::from("synthetic-native-config.toml"),
        categories: vec!["model".into(), "provider".into(), "Not Valid!".into()],
        applied_version,
    };
    assert_eq!(
        owner
            .native_config_changed(&change(AgentRuntime::Claude, 3))
            .unwrap(),
        NativeConfigImpact {
            marked: vec!["worker".into()],
            unaffected: vec!["helper".into()],
        }
    );
    assert!(
        owner
            .instance_restarts()
            .unwrap()
            .iter()
            .all(|view| view.instance_id != "helper")
    );
    let worker = pending(&owner, "worker");
    assert!(!worker.restartable && worker.native_config);
    assert_eq!(worker.categories, ["model", "other", "provider"]);
    assert!(worker.reason.contains("模型") && worker.reason.contains("其他设置"));
    assert!(worker.terminal_hint.unwrap().contains("普通终端"));
    assert_eq!(worker.executor_runs.len(), 1);
    assert_eq!(worker.executor_runs[0].task_id, task);
    let revision = worker.revision.clone();
    owner
        .native_config_changed(&change(AgentRuntime::Claude, 3))
        .unwrap();
    assert_eq!(pending(&owner, "worker").revision, revision);
    let deferred = owner
        .restart_instance(
            "restart-worker",
            "worker",
            RestartInput {
                expected_instance_version: worker.instance_version.parse().unwrap(),
                target_revision: revision.parse().unwrap(),
                when: RestartWhen::Now,
            },
        )
        .unwrap();
    assert_eq!(deferred.state, RestartState::Deferred);
    assert!(deferred.reason.unwrap().contains("执行者"));
    assert_eq!(context(&harness, "worker").attempt_id, run.attempt_id);
    assert_eq!(
        owner
            .native_config_changed(&change(AgentRuntime::Codex, 1))
            .unwrap(),
        NativeConfigImpact {
            marked: vec!["main".into()],
            unaffected: vec![],
        }
    );
    assert!(pending(&owner, "main").restartable);
    assert!(
        owner
            .instance_restarts()
            .unwrap()
            .iter()
            .all(|view| view.instance_id != "spare")
    );
}

#[test]
fn reopening_settles_restart_state_of_the_previous_owner() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = GatedFactory::new(&harness, false);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send("work", owner.state().unwrap().version, "long work")
        .unwrap();
    tick(&mut owner, 3);
    edit_model(&mut owner, "edit", "synthetic-next");
    restart(&mut owner, "after", RestartWhen::AfterTurn).unwrap();
    owner.pause_for_shutdown().unwrap();
    drop(owner);
    let owner = fixture.owner_factory(Box::new(factory.clone()));
    let state = owner.state().unwrap();
    assert!(state.restart_markers.is_empty());
    assert_eq!(state.restarts["main"].state, RestartState::Deferred);
    assert!(
        state.restarts["main"]
            .reason
            .as_deref()
            .unwrap()
            .contains("重新打开")
    );
    assert!(owner.instance_restarts().unwrap().is_empty());
    drop(owner);
    // A restart whose new process never became ready is reported, not continued.
    let fixture = Fixture::new();
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 2);
    edit_model(&mut owner, "edit", "synthetic-next");
    factory.silent.store(true, Ordering::SeqCst);
    assert_eq!(
        restart(&mut owner, "restart", RestartWhen::Now)
            .unwrap()
            .state,
        RestartState::Restarting
    );
    tick(&mut owner, 2);
    assert_eq!(process(&owner).state, CoordinatorProcessState::Restarting);
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Restarting
    );
    // A newer change during the restart keeps showing the restart in flight,
    // and no other choice is accepted until it settles.
    edit_model(&mut owner, "edit-during-restart", "synthetic-third");
    let view = owner.instance_restarts().unwrap().remove(0);
    assert!(view.pending.is_some());
    assert_eq!(view.request.unwrap().state, RestartState::Restarting);
    assert_eq!(
        restart(&mut owner, "while-restarting", RestartWhen::Now),
        Err(CollaborationError::InvalidTransition)
    );
    drop(owner);
    let owner = fixture.owner_factory(Box::new(factory));
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Deferred
    );
    assert!(owner.recovery().unwrap().is_none());
}

#[test]
fn a_newer_change_blocks_an_older_scheduled_restart() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    edit_model(&mut owner, "first-edit", "synthetic-a");
    restart(&mut owner, "after", RestartWhen::AfterTurn).unwrap();
    edit_model(&mut owner, "second-edit", "synthetic-b");
    let old = context(&harness, "main");
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    let blocked = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(blocked.state, RestartState::Blocked);
    assert!(blocked.reason.unwrap().contains("又有更新"));
    assert_eq!(context(&harness, "main").attempt_id, old.attempt_id);
    // The newest prompt stays and its request starts a fresh choice.
    let view = owner.instance_restarts().unwrap().remove(0);
    assert!(view.pending.unwrap().restartable && view.request.is_none());
    assert_eq!(
        restart(&mut owner, "now", RestartWhen::Now).unwrap().state,
        RestartState::Restarting
    );
}

#[test]
fn a_session_without_conversation_restarts_as_a_fresh_process_and_says_so() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = GatedFactory::new(&harness, true);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 2);
    let first = context(&harness, "main");
    edit_model(&mut owner, "edit", "synthetic-next");
    // Known before the click: there is no conversation to resume.
    assert!(pending(&owner, "main").fresh_process);
    let result = restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    assert_eq!(result.state, RestartState::Restarting);
    assert!(result.fresh_process);
    tick(&mut owner, 2);
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::Resumed);
    assert!(record.fresh_process);
    assert!(record.reason.as_deref().unwrap().contains("此前没有对话"));
    let second = context(&harness, "main");
    assert_eq!(second.session_id, first.session_id);
    assert_ne!(second.attempt_id, first.attempt_id);
    assert!(second.resume_native.is_none());
    assert_eq!(second.instance.model.as_deref(), Some("synthetic-next"));
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().session_id,
        Some(first.session_id.clone())
    );
    assert_eq!(
        owner
            .application
            .session_page(None, 256)
            .unwrap()
            .items
            .len(),
        1
    );
    // The result reaches the page while that process is current.
    let view = owner.instance_restarts().unwrap().remove(0);
    assert!(view.pending.is_none());
    let request = view.request.unwrap();
    assert_eq!(request.state, RestartState::Resumed);
    assert!(request.fresh_process && !request.native_confirmed);
    // A fresh process that cannot start keeps the same session for later.
    edit_model(&mut owner, "edit-again", "synthetic-third");
    factory.fail.store(true, Ordering::SeqCst);
    let failed = restart(&mut owner, "restart-again", RestartWhen::Now).unwrap();
    assert_eq!(failed.state, RestartState::Failed);
    assert!(failed.fresh_process);
    assert!(failed.reason.unwrap().contains("以新进程启动未成功"));
    assert_eq!(
        owner
            .application
            .session_page(None, 256)
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(owner.recovery().unwrap().is_none());
}

#[test]
fn a_native_write_does_not_ask_private_copies_to_restart() {
    let (_fixture, _harness, mut owner) = idle(AgentRuntime::Codex);
    let version = owner.state().unwrap().version;
    let impact = owner
        .native_config_changed(&NativeConfigChange {
            runtime: AgentRuntime::Codex,
            target_path: PathBuf::from("synthetic-config.toml"),
            categories: vec!["model".into()],
            applied_version: 1,
        })
        .unwrap();
    assert_eq!(
        impact,
        NativeConfigImpact {
            marked: vec![],
            unaffected: vec!["main".into()],
        }
    );
    assert_eq!(owner.state().unwrap().version, version);
    assert!(owner.instance_restarts().unwrap().is_empty());
}

#[test]
fn pause_holds_an_after_turn_restart_until_resume() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    edit_model(&mut owner, "edit", "synthetic-next");
    restart(&mut owner, "after", RestartWhen::AfterTurn).unwrap();
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    let old = context(&harness, "main");
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let held = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(held.state, RestartState::Scheduled);
    assert_eq!(context(&harness, "main").attempt_id, old.attempt_id);
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Resumed
    );
    assert_ne!(context(&harness, "main").attempt_id, old.attempt_id);
}

#[test]
fn a_cleared_codex_model_is_reported_as_not_applied_to_the_existing_thread() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    edit_model(&mut owner, "set", "synthetic-model");
    restart(&mut owner, "first", RestartWhen::Now).unwrap();
    tick(&mut owner, 2);
    let mut main = owner.state().unwrap().instances["main"].clone();
    main.model = None;
    owner.put_instance("clear", main.version, main).unwrap();
    restart(&mut owner, "second", RestartWhen::Now).unwrap();
    tick(&mut owner, 2);
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::Resumed);
    assert!(record.reason.as_deref().unwrap().contains("Codex"));
    assert!(context(&harness, "main").instance.model.is_none());
    let view = owner.instance_restarts().unwrap().remove(0);
    assert!(
        view.request
            .unwrap()
            .reason
            .unwrap()
            .contains("创建时的模型")
    );
}

#[test]
fn a_restart_while_paused_starts_the_process_and_keeps_queued_input_waiting() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    owner
        .send(
            "queued",
            owner.state().unwrap().version,
            "wait while paused",
        )
        .unwrap();
    edit_model(&mut owner, "edit", "synthetic-next");
    restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        owner.state().unwrap().restarts["main"].state,
        RestartState::Resumed
    );
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert!(harness.peer("main").lock().unwrap().turns.is_empty());
    assert_eq!(
        owner.conversation.message("queued").unwrap().delivery,
        MessageDelivery::Queued
    );
}

#[test]
fn a_scheduled_restart_of_a_process_that_ended_is_deferred_to_the_next_start() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    edit_model(&mut owner, "edit", "synthetic-next");
    restart(&mut owner, "after", RestartWhen::AfterTurn).unwrap();
    let started = starts(&harness);
    harness
        .peer("main")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: false,
            code: Some(1),
        }));
    tick(&mut owner, 2);
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::Deferred);
    assert!(record.reason.unwrap().contains("下次启动"));
    assert_eq!(starts(&harness), started);
    assert!(owner.state().unwrap().restart_markers.is_empty());
    assert!(owner.instance_restarts().unwrap().is_empty());
}

#[test]
fn a_resumed_process_that_exits_before_it_is_ready_is_a_failed_restart() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = GatedFactory::new(&harness, false);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 2);
    edit_model(&mut owner, "edit", "synthetic-next");
    factory.silent.store(true, Ordering::SeqCst);
    restart(&mut owner, "restart", RestartWhen::Now).unwrap();
    harness
        .peer("main")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: false,
            code: Some(2),
        }));
    tick(&mut owner, 2);
    let record = owner.state().unwrap().restarts["main"].clone();
    assert_eq!(record.state, RestartState::Failed);
    assert!(record.reason.unwrap().contains("就绪前已结束"));
    let view = owner.instance_restarts().unwrap().remove(0);
    assert_eq!(view.request.unwrap().state, RestartState::Failed);
}

#[test]
fn a_session_that_took_input_without_a_native_identity_is_never_replaced() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = GatedFactory::new(&harness, true);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 2);
    let first = context(&harness, "main");
    harness
        .peer("main")
        .lock()
        .unwrap()
        .confirm_identity_on_input = false;
    owner
        .send("input", owner.state().unwrap().version, "first input")
        .unwrap();
    tick(&mut owner, 3);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    assert!(native_id(&owner, &first.session_id).is_none());
    edit_model(&mut owner, "edit", "synthetic-next");
    // The unacknowledged input keeps `now` unavailable; the barrier is
    // refused at once instead of holding back the input that would confirm it.
    assert_eq!(
        restart(&mut owner, "restart-now", RestartWhen::Now),
        Err(CollaborationError::TurnActive)
    );
    let blocked = restart(&mut owner, "restart", RestartWhen::AfterTurn).unwrap();
    assert_eq!(blocked.state, RestartState::Blocked);
    assert!(blocked.reason.unwrap().contains("原生身份尚未确认"));
    assert_eq!(context(&harness, "main").attempt_id, first.attempt_id);
    owner.shutdown().unwrap();
    drop(owner);
    let mut owner = fixture.owner_factory(Box::new(factory));
    let started = starts(&harness);
    owner.autostart_coordinator().unwrap();
    // Reopen clears an unconfirmed coordinator session binding so autostart opens a fresh one,
    // while keeping the original unconfirmed session history intact and never replaying it.
    assert_eq!(starts(&harness), started + 1);
    let next = context(&harness, "main");
    assert_ne!(next.session_id, first.session_id);
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().session_id,
        Some(next.session_id)
    );
    assert!(owner.application.session(&first.session_id).is_ok());
}

#[test]
fn a_v4_conversation_store_is_backed_up_before_restart_intents_are_kept() {
    let fixture = Fixture::new();
    let path = fixture.root.join("private/conversation-v4.sqlite");
    drop(ConversationStore::open(&path, "project").unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE execution_control_records; DROP TABLE member_assignment_questions; DROP TABLE member_assignment_decisions; DROP TABLE member_assignment_sources; DROP TABLE cost_reservations; DROP TABLE run_usage_prices; DROP TABLE message_references; DROP TABLE material_evidence; DROP TABLE conversation_identity; DELETE FROM conversation_migrations WHERE version>=5; DROP TABLE turn_errors; DROP TABLE attempt_observations; DROP TABLE turn_usage; DROP INDEX activity_approval; ALTER TABLE activities DROP COLUMN approval_id; PRAGMA user_version=4;")
        .unwrap();
    drop(db);
    drop(ConversationStore::open(&path, "project").unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        15
    );
    let backup: String = db
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=5",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(backup.contains("schema-v4-backup"));
    let image = rusqlite::Connection::open(&backup).unwrap();
    assert_eq!(
        image
            .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        4
    );
}

#[test]
fn private_roots_follow_the_confirmed_profile_not_the_instance_version() {
    let (_fixture, harness, mut owner) = idle(AgentRuntime::Codex);
    let first = context(&harness, "main");
    let registration = owner.registration.clone();
    let mut instance = owner.state().unwrap().instances["main"].clone();
    let root = profile_directory(&registration, &instance);
    assert_eq!(first.private_state, root);
    instance.version += 3;
    instance.label = "renamed".into();
    instance.model = Some("synthetic-next".into());
    assert_eq!(profile_directory(&registration, &instance), root);
    instance.profile = Some(json!({"source":"copy","consent":{"credentials":false}}));
    let copied = profile_directory(&registration, &instance);
    assert_ne!(copied, root);
    // Another consent is another confirmation, so it never reuses that copy.
    instance.profile = Some(json!({"source":"copy","consent":{"credentials":true}}));
    assert_ne!(profile_directory(&registration, &instance), copied);
    // A new session after a model edit starts in the same root: no new copy.
    owner
        .select_coordinator(
            "reselect",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    edit_model(&mut owner, "edit", "synthetic-next");
    owner
        .send("next", owner.state().unwrap().version, "next session")
        .unwrap();
    tick(&mut owner, 3);
    let second = context(&harness, "main");
    assert_ne!(second.session_id, first.session_id);
    assert_eq!(second.private_state, root);
}
