//! A real process-exit observation is not evidence of a successful native turn.
//! Exercise persistence, queued coordinator feedback and the existing recovery API.
use super::*;

struct StartupFailureFactory(Harness);

impl ChannelFactory for StartupFailureFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.0.clone()).availability(instance)
    }

    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        let channel = FakeFactory(self.0.clone()).start(context)?;
        if context.instance.instance_id == "worker" {
            let worker = self.0.peer("worker");
            let mut worker = worker.lock().unwrap();
            worker.events = VecDeque::from([
                ChannelEvent::Diagnostic {
                    code: "acp_auth_required",
                },
                ChannelEvent::StartupFailed {
                    code: "acp_auth_required",
                    error: None,
                },
            ]);
        }
        Ok(channel)
    }
}

#[test]
fn a_worker_startup_failure_returns_to_its_coordinator_and_keeps_explicit_closure() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(StartupFailureFactory(harness.clone())));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::parse("antigravity").unwrap(),
        ControlMode::Automatic,
    );
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "Synthetic research",
        )
        .unwrap();
    tick(&mut owner, 3);
    let task_id = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let context = peer.lock().unwrap().context.clone().unwrap();
    assert!(peer.lock().unwrap().turns.is_empty());
    let record = owner.application.session(&context.session_id).unwrap();
    assert_eq!(
        record.current_attempt().state,
        prismlab_application::SessionAttemptState::Reconcile
    );
    assert!(record.native_session_id.is_none());
    assert_eq!(
        peer.lock().unwrap().shutdown_calls,
        0,
        "failure is not closure evidence"
    );
    let task = owner
        .application
        .task(&TaskId::new(&task_id).unwrap())
        .unwrap()
        .task;
    assert!(!task.runs()[0].started);
    assert_eq!(task.runs()[0].exit, None);
    assert!(task.submissions().is_empty());
    let feedback = owner
        .conversation
        .messages(None, None, 256)
        .unwrap()
        .items
        .into_iter()
        .find(|message| message.text.contains("native_startup_failed"))
        .unwrap();
    assert_eq!(feedback.recipient.as_deref(), Some("main"));
    assert_eq!(feedback.task_id.as_deref(), Some(task_id.as_str()));
    assert_eq!(feedback.run_id.as_deref(), Some(task.runs()[0].id.as_str()));
    assert!(feedback.text.contains("需要登录"));
    owner
        .control("stop-failed-worker", owner.state().unwrap().version, "stop")
        .unwrap();
    let item = owner
        .recovery_items()
        .unwrap()
        .into_iter()
        .find(|item| item.session_id == context.session_id)
        .unwrap();
    assert!(item.can_end && !item.can_start_new && !item.can_resume);
    assert!(item.reason.contains("需要登录"));
    assert_eq!(
        owner
            .application
            .session(&context.session_id)
            .unwrap()
            .current_attempt()
            .state,
        prismlab_application::SessionAttemptState::Closed
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task_id).unwrap())
            .unwrap()
            .task
            .runs()[0]
            .exit,
        Some(prismlab_domain::RunExit::Interrupted)
    );
    owner
        .recover_session(
            "confirm-startup-ended",
            owner.state().unwrap().version,
            SessionRecoveryRequest {
                session_id: context.session_id.clone(),
                action: RecoveryAction::ConfirmEnded,
                process_stopped: true,
                effects_checked: true,
                reason: "Synthetic startup checked after process closure".into(),
            },
        )
        .unwrap();
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task_id).unwrap())
            .unwrap()
            .task
            .runs()[0]
            .exit,
        Some(prismlab_domain::RunExit::Interrupted)
    );
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    assert!(
        !owner
            .state()
            .unwrap()
            .session_startup_failures
            .contains_key(&context.session_id)
    );
    owner.shutdown().unwrap();
}

struct ExitBeforeInputFactory {
    harness: Harness,
    ready_first: bool,
}

impl ChannelFactory for ExitBeforeInputFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.harness.clone()).availability(instance)
    }

    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        let channel = FakeFactory(self.harness.clone()).start(context)?;
        if context.instance.instance_id == "worker" {
            let peer = self.harness.peer("worker");
            let mut peer = peer.lock().unwrap();
            if !self.ready_first {
                peer.events.clear();
            }
            peer.events
                .push_back(ChannelEvent::ProcessExited(ProcessExit {
                    success: true,
                    code: Some(0),
                }));
            peer.closed = true;
        }
        Ok(channel)
    }
}

#[test]
fn a_worker_that_exits_before_its_first_input_never_becomes_a_successful_run() {
    for ready_first in [false, true] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner_factory(Box::new(ExitBeforeInputFactory {
            harness: harness.clone(),
            ready_first,
        }));
        configured(
            &mut owner,
            AgentRuntime::Claude,
            AgentRuntime::Codex,
            ControlMode::Automatic,
        );
        owner
            .send(
                "first-user",
                owner.state().unwrap().version,
                "Synthetic research",
            )
            .unwrap();
        tick(&mut owner, 3);
        let task_id = dispatch(&mut owner, &harness);
        tick(&mut owner, 3);
        let worker = harness
            .0
            .lock()
            .unwrap()
            .values()
            .find(|peer| {
                peer.lock()
                    .unwrap()
                    .context
                    .as_ref()
                    .unwrap()
                    .instance
                    .instance_id
                    == "worker"
            })
            .cloned()
            .unwrap();
        let context = worker.lock().unwrap().context.clone().unwrap();
        assert!(worker.lock().unwrap().turns.is_empty());
        let task = owner
            .application
            .task(&TaskId::new(&task_id).unwrap())
            .unwrap()
            .task;
        assert!(!task.runs()[0].started);
        assert_eq!(
            task.runs()[0].exit,
            None,
            "no turn ever ran on this attempt"
        );
        assert!(task.submissions().is_empty());
        let feedback = owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .into_iter()
            .filter(|message| message.text.contains("native_exit_unconfirmed"))
            .collect::<Vec<_>>();
        assert_eq!(feedback.len(), 1);
        assert_eq!(feedback[0].recipient.as_deref(), Some("main"));
        assert!(
            owner
                .recovery_items()
                .unwrap()
                .iter()
                .any(|item| item.session_id == context.session_id && item.can_end)
        );
        owner
            .control("pause", owner.state().unwrap().version, "pause")
            .unwrap();
        owner
            .recover_session(
                "confirm-never-started",
                owner.state().unwrap().version,
                SessionRecoveryRequest {
                    session_id: context.session_id,
                    action: RecoveryAction::ConfirmEnded,
                    process_stopped: true,
                    effects_checked: true,
                    reason: "Synthetic user confirms the startup failure".into(),
                },
            )
            .unwrap();
        assert_eq!(
            owner
                .application
                .task(&TaskId::new(&task_id).unwrap())
                .unwrap()
                .task
                .runs()[0]
                .exit,
            Some(prismlab_domain::RunExit::Interrupted)
        );
        assert_eq!(owner.state().unwrap().control, LabControl::Paused);
        owner.shutdown().unwrap();
    }
}

#[test]
fn a_clean_exit_without_a_confirmed_turn_end_stays_unknown_until_reconciled() {
    for diagnostic in [false, true] {
        let (fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
        let task_id = dispatch(&mut owner, &harness);
        tick(&mut owner, 3);
        let worker = harness.peer("worker");
        let (context, turn_id) = {
            let peer = worker.lock().unwrap();
            (
                peer.context.clone().unwrap(),
                peer.turns.last().unwrap().0.clone(),
            )
        };
        harness.finish("main", ChannelTurnOutcome::Completed);
        tick(&mut owner, 2);
        owner
            .control("pause", owner.state().unwrap().version, "pause")
            .unwrap();
        let main_turns = harness.peer("main").lock().unwrap().turns.len();
        {
            let mut peer = worker.lock().unwrap();
            // Models a lost terminal, including a host failure waiting for a
            // stop write receipt that never arrives. Exit itself is confirmed.
            if diagnostic {
                peer.events.push_back(ChannelEvent::Diagnostic {
                    code: "native_write_requires_reconciliation",
                });
            }
            let exit = ChannelEvent::ProcessExited(ProcessExit {
                success: true,
                code: Some(0),
            });
            peer.events.extend([exit.clone(), exit]);
            peer.closed = true;
        }
        tick(&mut owner, 3);
        assert_eq!(
            owner.conversation.turn(&turn_id).unwrap().state,
            TurnState::Reconcile
        );
        let task = owner
            .application
            .task(&TaskId::new(&task_id).unwrap())
            .unwrap()
            .task;
        assert_eq!(
            task.runs()[0].exit,
            None,
            "zero process exit cannot manufacture Run success"
        );
        assert!(task.submissions().is_empty());
        let messages = owner.conversation.messages(None, None, 256).unwrap().items;
        let feedback = messages
            .iter()
            .filter(|message| message.text.contains("native_exit_unconfirmed"))
            .collect::<Vec<_>>();
        assert_eq!(feedback.len(), 1);
        assert_eq!(feedback[0].recipient.as_deref(), Some("main"));
        assert_eq!(feedback[0].task_id.as_deref(), Some(task_id.as_str()));
        assert_eq!(feedback[0].delivery, MessageDelivery::Queued);
        assert_eq!(
            harness.peer("main").lock().unwrap().turns.len(),
            main_turns,
            "pause must not wake the coordinator"
        );
        assert!(
            owner
                .recovery_items()
                .unwrap()
                .iter()
                .any(|item| item.session_id == context.session_id && item.can_end)
        );
        owner.shutdown().unwrap();
        drop(owner);
        let mut owner = fixture.owner(harness.clone());
        // Reopen converges the unsettled live Run to Interrupted while keeping
        // the user's explicit pause intact.
        assert_eq!(
            owner
                .application
                .task(&TaskId::new(&task_id).unwrap())
                .unwrap()
                .task
                .runs()[0]
                .exit,
            Some(prismlab_domain::RunExit::Interrupted)
        );
        assert!(owner.recovery_items().unwrap().is_empty());
        assert_eq!(owner.state().unwrap().control, LabControl::Paused);
        owner.shutdown().unwrap();
    }
}
