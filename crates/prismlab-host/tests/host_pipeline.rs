use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use prismlab_application::*;
use prismlab_domain::{InstanceId, NativeSessionId, ProjectId, RunId, SessionId, TaskId};
use prismlab_host::*;

static NEXT: AtomicU64 = AtomicU64::new(1);
const WAIT: Duration = Duration::from_secs(5);

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("work")).unwrap();
        std::fs::create_dir(root.join("private")).unwrap();
        Self(root)
    }
    fn lease(&self) -> WorkspaceLease {
        WorkspaceLease::acquire(
            &self.0.join("work"),
            &self.0.join("private"),
            ProjectId::new("project").unwrap(),
        )
        .unwrap()
    }
    fn host(&self) -> TestHost {
        Host::open(
            self.lease(),
            TestPolicy::default(),
            TestLaunch::default(),
            HostLimits::default(),
        )
        .unwrap()
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        assert!(self.0.starts_with(std::env::temp_dir()));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Default)]
struct TestPolicy {
    denied: Arc<AtomicBool>,
}
impl Policy for TestPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        let role = match credential {
            "user" => Role::User,
            "dispatch" => Role::Dispatcher,
            "runtime" => Role::Runtime {
                task: "task".into(),
                run: "run".into(),
                instance: "worker".into(),
            },
            "runtime-2" => Role::Runtime {
                task: "task".into(),
                run: "run-2".into(),
                instance: "worker".into(),
            },
            _ => return Err(PolicyDenied),
        };
        Ok(Principal {
            project: "project".into(),
            subject: credential.into(),
            role,
        })
    }
    fn authorize(&self, _: &Principal, _: PolicyOperation<'_>) -> Result<(), PolicyDenied> {
        if self.denied.load(Ordering::SeqCst) {
            Err(PolicyDenied)
        } else {
            Ok(())
        }
    }
}
#[derive(Default)]
struct TestLaunch {
    deny: bool,
}
impl LaunchPolicy for TestLaunch {
    fn authorize_launch(
        &self,
        plan: &LaunchPlan,
        workspace: &Path,
        private: &Path,
    ) -> Result<(), LaunchDenied> {
        if self.deny
            || plan.private_state.evidence != "synthetic-fixture-only"
            || !workspace.is_dir()
            || !private.is_dir()
        {
            Err(LaunchDenied)
        } else {
            Ok(())
        }
    }
}
type TestHost = Host<TestPolicy, TestLaunch>;

fn fixture() -> PathBuf {
    let mut path = std::env::current_exe().unwrap();
    path.pop();
    path.pop();
    path.push("examples");
    path.push(if cfg!(windows) {
        "host_fixture.exe"
    } else {
        "host_fixture"
    });
    assert!(
        path.is_file(),
        "Cargo must build the host_fixture example before integration tests"
    );
    path
}
fn task() -> TaskId {
    TaskId::new("task").unwrap()
}
fn session() -> SessionId {
    SessionId::new("session").unwrap()
}
fn plan(mode: &str) -> LaunchPlan {
    LaunchPlan {
        session: session(),
        attempt: "attempt".into(),
        task: task(),
        run: RunId::new("run").unwrap(),
        instance: InstanceId::new("worker").unwrap(),
        runtime: if mode.starts_with("claude") {
            Runtime::Claude {
                native_session: NativeSessionId::new("10000000-0000-4000-8000-000000000001")
                    .unwrap(),
                input_uuid: "20000000-0000-4000-8000-000000000001".into(),
            }
        } else {
            Runtime::Codex
        },
        runtime_version: "synthetic-1".into(),
        executable: fixture(),
        arguments: vec![mode.into()],
        environment: vec![],
        private_state: PrivateStateBinding {
            environment_variable: "PRISMLAB_FIXTURE_STATE".into(),
            evidence: "synthetic-fixture-only".into(),
        },
        resume_verification: None,
    }
}
fn credentials() -> HostCredentials {
    HostCredentials {
        dispatcher: "dispatch".into(),
        runtime: "runtime".into(),
    }
}
fn execute(host: &mut TestHost, id: &str, command: Command) -> CommandResult {
    let version = host
        .application()
        .task(&task())
        .map(|view| view.version)
        .unwrap_or(0);
    host.application_mut()
        .execute(
            "user",
            CommandRequest {
                id: id.into(),
                task_id: task(),
                expected_version: Some(version),
                command,
            },
        )
        .unwrap()
}
fn dispatch(host: &mut TestHost) -> u64 {
    dispatch_goal(host, "synthetic task")
}
fn dispatch_goal(host: &mut TestHost, goal: &str) -> u64 {
    execute(
        host,
        "create",
        Command::Create {
            coordinator: Some("coordinator".into()),
            requirements: Requirements {
                goal: goal.into(),
                work_scope: "fixture".into(),
                deliverables: vec!["evidence".into()],
                acceptance_criteria: vec!["observed".into()],
                fine_rules: None,
            },
        },
    );
    execute(
        host,
        "authorize",
        Command::Authorize {
            authorization: "grant".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    execute(
        host,
        "dispatch",
        Command::Dispatch {
            run: "run".into(),
            authorization: "grant".into(),
            retry: None,
        },
    )
    .outbox_ids[0]
}
fn claim(host: &mut TestHost, id: u64, token: &str) -> DeliveryClaim {
    host.application_mut()
        .claim_message("dispatch", id, token.into(), 0, 100)
        .unwrap()
}
fn until(host: &mut TestHost, mut predicate: impl FnMut(&TestHost, &PumpReport) -> bool) {
    let deadline = Instant::now() + WAIT;
    loop {
        let report = host
            .pump(&session(), 32, Duration::from_millis(30))
            .unwrap();
        if predicate(host, &report) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out consuming synthetic native evidence"
        );
    }
}
fn ready(host: &mut TestHost) {
    until(host, |_, r| r.native_ready);
}
fn shutdown(host: &mut TestHost) {
    let deadline = Instant::now() + WAIT;
    loop {
        let report = host
            .shutdown(&session(), Duration::from_millis(100))
            .unwrap();
        if report.leader_exit.is_some()
            && report.stdout_closed
            && report.stderr_closed
            && report.writer_closed
        {
            break;
        }
        assert!(Instant::now() < deadline);
    }
    host.release(&session()).unwrap();
}
fn observations(host: &TestHost) -> Vec<String> {
    host.application()
        .audit(&task())
        .unwrap()
        .into_iter()
        .filter_map(|audit| host.application().inbox(&audit.command_id).ok())
        .filter_map(|inbox| {
            if let FactKind::Observation { category, .. } = inbox.fact.kind {
                Some(category)
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn codex_pipe_to_durable_feedback_preserves_distinct_facts_and_fixed_reply() {
    let directory = Directory::new();
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    host.launch(plan("codex"), credentials()).unwrap();
    ready(&mut host);
    assert_eq!(
        host.application()
            .session("session")
            .unwrap()
            .current_attempt()
            .state,
        SessionAttemptState::Active
    );
    host.deliver(&session(), &claim, 1).unwrap();
    until(&mut host, |h, _| {
        observations(h).contains(&"native_turn_completed".into())
    });
    let view = host.application().task(&task()).unwrap();
    let run = &view.task.runs()[0];
    assert!(run.delivered && run.started);
    assert!(run.adopted_revisions.is_empty());
    assert_eq!(run.exit, None);
    assert!(
        host.application()
            .task(&task())
            .unwrap()
            .task
            .submissions()
            .is_empty()
    );
    assert_eq!(
        host.application().outbox(input).unwrap().state,
        DeliveryState::Confirmed
    );
    assert!(observations(&host).contains(&"native_approval_requested".into()));
    let feedback = host
        .application()
        .outbox_page(DeliveryState::Queued, None, 256)
        .unwrap();
    assert!(!feedback.items.is_empty());
    assert!(
        feedback
            .items
            .iter()
            .all(|r| r.message.kind == MessageKind::Feedback
                && r.message.reply_to == Recipient::Instance("coordinator".into())
                && r.message.run == "run"
                && r.message.revision == 1)
    );
    let storage = host.workspace().session_directory(&session()).unwrap();
    assert!(storage.join("received-input").is_file());
    assert!(!directory.0.join("work").join("received-input").exists());
    shutdown(&mut host);
    drop(host);
    let host = directory.host();
    assert_eq!(host.active_count(), 0);
    assert_eq!(
        host.application()
            .session("session")
            .unwrap()
            .current_attempt()
            .state,
        SessionAttemptState::Closed
    );
    assert_eq!(
        host.application().outbox(input).unwrap().state,
        DeliveryState::Confirmed
    );
}

#[test]
fn claude_input_echo_and_result_do_not_invent_start_or_adoption() {
    let directory = Directory::new();
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    host.launch(plan("claude"), credentials()).unwrap();
    ready(&mut host);
    host.deliver(&session(), &claim, 1).unwrap();
    until(&mut host, |h, _| {
        observations(h).contains(&"native_result".into())
    });
    let view = host.application().task(&task()).unwrap();
    let run = &view.task.runs()[0];
    assert!(run.delivered);
    assert!(!run.started);
    assert!(run.adopted_revisions.is_empty());
    assert_eq!(run.exit, None);
    assert_eq!(
        host.application().outbox(input).unwrap().state,
        DeliveryState::Confirmed
    );
    assert!(observations(&host).contains(&"native_approval_requested".into()));
    shutdown(&mut host);
}

#[test]
fn codex_start_notification_can_arrive_before_correlated_turn_response() {
    let directory = Directory::new();
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    host.launch(plan("codex-notify-first"), credentials())
        .unwrap();
    ready(&mut host);
    host.deliver(&session(), &claim, 1).unwrap();
    until(&mut host, |h, _| {
        observations(h).contains(&"native_turn_completed".into())
    });
    assert!(host.application().task(&task()).unwrap().task.runs()[0].started);
    assert_eq!(
        host.application().outbox(input).unwrap().state,
        DeliveryState::Confirmed
    );
    shutdown(&mut host);
}

#[test]
fn late_claude_history_without_this_inputs_echo_stays_session_only() {
    let directory = Directory::new();
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    host.launch(plan("claude-no-echo"), credentials()).unwrap();
    ready(&mut host);
    host.deliver(&session(), &claim, 1).unwrap();
    until(&mut host, |h, _| {
        h.application()
            .session_audit("session")
            .unwrap()
            .iter()
            .filter(|r| r.operation == "observation")
            .count()
            >= 7
    });
    let view = host.application().task(&task()).unwrap();
    let run = &view.task.runs()[0];
    assert!(!run.delivered && !run.started);
    assert!(observations(&host).is_empty());
    assert_ne!(
        host.application().outbox(input).unwrap().state,
        DeliveryState::Confirmed
    );
    shutdown(&mut host);
}

#[test]
fn launch_policy_denial_happens_before_session_attempt_and_spawn() {
    let directory = Directory::new();
    let mut host = Host::open(
        directory.lease(),
        TestPolicy::default(),
        TestLaunch { deny: true },
        HostLimits::default(),
    )
    .unwrap();
    dispatch(&mut host);
    assert!(matches!(
        host.launch(plan("codex"), credentials()),
        Err(HostError::LaunchDenied)
    ));
    assert_eq!(host.active_count(), 0);
    assert!(matches!(
        host.application().session("session"),
        Err(ApplicationError::NotFound)
    ));
    assert!(
        !host
            .workspace()
            .session_directory(&session())
            .unwrap()
            .join("fixture-started")
            .exists()
    );
}

#[test]
fn paused_claim_cannot_send_but_stop_uses_its_own_control_path() {
    for mode in ["codex-hold", "claude-hold"] {
        let directory = Directory::new();
        let mut host = directory.host();
        let input = dispatch(&mut host);
        let claim = claim(&mut host, input, "input");
        host.launch(plan(mode), credentials()).unwrap();
        ready(&mut host);
        host.deliver(&session(), &claim, 1).unwrap();
        until(&mut host, |h, _| {
            h.application().outbox(input).unwrap().state == DeliveryState::Confirmed
        });
        let stop = execute(
            &mut host,
            "pause",
            Command::Pause {
                reason: "hold".into(),
            },
        )
        .outbox_ids[0];
        let stop_claim = self::claim(&mut host, stop, "stop");
        host.deliver(&session(), &stop_claim, 1).unwrap();
        until(&mut host, |h, _| {
            h.application().outbox(stop).unwrap().state == DeliveryState::Confirmed
        });
        assert_eq!(
            host.application().task(&task()).unwrap().task.runs()[0].exit,
            None
        );
        assert!(observations(&host).contains(&"native_interrupt_accepted".into()));
        shutdown(&mut host);
    }
}

#[test]
fn control_changed_between_claim_and_delivery_blocks_input_without_advancing_codec() {
    let directory = Directory::new();
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    host.launch(plan("codex"), credentials()).unwrap();
    ready(&mut host);
    execute(
        &mut host,
        "pause",
        Command::Pause {
            reason: "hold".into(),
        },
    );
    assert!(matches!(
        host.deliver(&session(), &claim, 1),
        Err(HostError::Application(ApplicationError::DeliveryBlocked))
    ));
    assert_eq!(
        host.application().outbox(input).unwrap().state,
        DeliveryState::Claimed
    );
    execute(&mut host, "resume", Command::Resume);
    host.deliver(&session(), &claim, 1).unwrap();
    until(&mut host, |h, _| {
        h.application().outbox(input).unwrap().state == DeliveryState::Confirmed
    });
    shutdown(&mut host);
}

#[test]
fn malformed_stream_retains_reconciliation_and_never_sends_work() {
    let directory = Directory::new();
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    host.launch(plan("malformed"), credentials()).unwrap();
    until(&mut host, |_, report| report.needs_reconciliation);
    assert!(matches!(
        host.deliver(&session(), &claim, 1),
        Err(HostError::NeedsReconciliation)
    ));
    assert_eq!(
        host.application()
            .session("session")
            .unwrap()
            .current_attempt()
            .state,
        SessionAttemptState::Reconcile
    );
    shutdown(&mut host);
}

#[test]
fn early_exit_and_failed_spawn_are_retained_without_native_identity_or_submission() {
    let directory = Directory::new();
    let mut host = directory.host();
    dispatch(&mut host);
    host.launch(plan("early-exit"), credentials()).unwrap();
    until(&mut host, |_, report| report.leader_exit.is_some());
    assert!(
        host.application()
            .session("session")
            .unwrap()
            .native_session_id
            .is_none()
    );
    assert!(!host.application().task(&task()).unwrap().task.runs()[0].started);
    shutdown(&mut host);
    let directory = Directory::new();
    let mut host = directory.host();
    dispatch(&mut host);
    let mut missing = plan("codex");
    missing.executable = directory.0.join("missing.exe");
    assert!(matches!(
        host.launch(missing, credentials()),
        Err(HostError::Transport(_))
    ));
    assert_eq!(host.active_count(), 0);
    assert_eq!(
        host.application()
            .session("session")
            .unwrap()
            .current_attempt()
            .state,
        SessionAttemptState::Reconcile
    );
}

#[test]
fn restart_never_replays_a_live_attempt_or_starts_from_old_begin_receipt() {
    let directory = Directory::new();
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    host.launch(plan("codex-hold"), credentials()).unwrap();
    ready(&mut host);
    host.deliver(&session(), &claim, 1).unwrap();
    drop(host);
    let mut host = directory.host();
    assert_eq!(host.active_count(), 0);
    assert!(matches!(
        host.launch(plan("codex-hold"), credentials()),
        Err(HostError::LaunchReplayed)
    ));
    let recovered = host
        .application_mut()
        .recover_expired("dispatch", 100)
        .unwrap();
    assert_eq!(recovered.needs_reconciliation, 1);
    assert_eq!(
        host.application().outbox(input).unwrap().state,
        DeliveryState::Reconcile
    );
}

#[test]
fn validation_binding_limits_and_debug_do_not_expose_native_data() {
    let directory = Directory::new();
    assert!(matches!(
        Host::open(
            directory.lease(),
            TestPolicy::default(),
            TestLaunch::default(),
            HostLimits {
                processes: 0,
                ..HostLimits::default()
            }
        ),
        Err(HostError::Limit)
    ));
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    assert!(matches!(
        host.pump(&session(), 0, Duration::ZERO),
        Err(HostError::Limit)
    ));
    assert!(matches!(
        host.pump(&session(), 1, Duration::ZERO),
        Err(HostError::UnknownSession)
    ));
    let mut invalid = plan("codex");
    invalid.executable = PathBuf::from("relative.exe");
    assert!(matches!(
        host.launch(invalid, credentials()),
        Err(HostError::InvalidPlan)
    ));
    let mut invalid = plan("codex");
    invalid
        .environment
        .push(("prismlab_fixture_state".into(), "elsewhere".into()));
    assert!(matches!(
        host.launch(invalid, credentials()),
        Err(HostError::InvalidPlan)
    ));
    let mut invalid = plan("codex");
    invalid.instance = InstanceId::new("other").unwrap();
    assert!(matches!(
        host.launch(invalid, credentials()),
        Err(HostError::Application(ApplicationError::Forbidden))
    ));
    let mut invalid = plan("claude");
    invalid.runtime = Runtime::Claude {
        native_session: NativeSessionId::new("not-a-uuid").unwrap(),
        input_uuid: "secret".into(),
    };
    assert!(matches!(
        host.launch(invalid, credentials()),
        Err(HostError::Claude(_))
    ));
    for selector in [
        "--resume",
        "--session-id",
        "--continue",
        "-r",
        "-c",
        "--resume=foreign-session",
        "--resume=",
        "--session-id=10000000-0000-4000-8000-000000000002",
        "--continue=true",
    ] {
        let mut invalid = plan("claude");
        invalid.arguments.push(selector.into());
        assert!(matches!(
            host.launch(invalid, credentials()),
            Err(HostError::InvalidPlan)
        ));
        assert_eq!(host.active_count(), 0);
    }
    assert!(matches!(
        host.application().session("session"),
        Err(ApplicationError::NotFound)
    ));
    assert!(!format!("{:?}", plan("claude")).contains("10000000"));
    assert!(!format!("{:?}", credentials()).contains("dispatch"));
    host.launch(plan("codex"), credentials()).unwrap();
    assert!(matches!(
        host.launch(plan("codex"), credentials()),
        Err(HostError::AlreadyActive)
    ));
    assert!(matches!(
        host.deliver(&session(), &claim, 1),
        Err(HostError::NotReady)
    ));
    assert!(matches!(
        host.release(&session()),
        Err(HostError::NeedsReconciliation)
    ));
    ready(&mut host);
    host.deliver(&session(), &claim, 1).unwrap();
    assert!(matches!(
        host.deliver(&session(), &claim, 1),
        Err(HostError::NeedsReconciliation)
    ));
    until(&mut host, |h, _| {
        h.application().outbox(input).unwrap().state == DeliveryState::Confirmed
    });
    shutdown(&mut host);
}

#[test]
fn feedback_is_explicitly_unsupported_and_remains_queued() {
    let directory = Directory::new();
    let mut host = directory.host();
    let input = dispatch(&mut host);
    let claim = claim(&mut host, input, "input");
    host.launch(plan("codex"), credentials()).unwrap();
    ready(&mut host);
    host.deliver(&session(), &claim, 1).unwrap();
    until(&mut host, |h, _| {
        observations(h).contains(&"native_turn_completed".into())
    });
    let feedback = host
        .application()
        .outbox_page(DeliveryState::Queued, None, 256)
        .unwrap()
        .items[0]
        .id;
    let feedback_claim = self::claim(&mut host, feedback, "feedback");
    assert!(matches!(
        host.deliver(&session(), &feedback_claim, 1),
        Err(HostError::UnsupportedDelivery)
    ));
    assert_eq!(
        host.application().outbox(feedback).unwrap().state,
        DeliveryState::Claimed
    );
    shutdown(&mut host);
}

#[test]
fn approved_new_run_resumes_only_the_exact_registered_session_after_closure() {
    for mode in ["codex", "claude"] {
        let directory = Directory::new();
        let mut host = directory.host();
        let input = dispatch(&mut host);
        let first = claim(&mut host, input, "first");
        host.launch(plan(mode), credentials()).unwrap();
        ready(&mut host);
        host.deliver(&session(), &first, 1).unwrap();
        until(&mut host, |h, _| {
            h.application().outbox(input).unwrap().state == DeliveryState::Confirmed
        });
        shutdown(&mut host);
        let record = host.application().session("session").unwrap();
        host.application_mut()
            .execute_session(
                "dispatch",
                SessionCommandRequest {
                    id: "verify-resume".into(),
                    session_id: "session".into(),
                    expected_version: None,
                    command: SessionCommand::VerifyResume {
                        verification_id: "exact-check".into(),
                        identity: record.identity().unwrap(),
                        evidence: "synthetic private native marker and explicit shutdown observed"
                            .into(),
                    },
                },
            )
            .unwrap();
        execute(
            &mut host,
            "grant-2",
            Command::Authorize {
                authorization: "grant-2".into(),
                revision: 1,
                instance: "worker".into(),
                target: Target::NewRun,
            },
        );
        let input = execute(
            &mut host,
            "dispatch-2",
            Command::Dispatch {
                run: "run-2".into(),
                authorization: "grant-2".into(),
                retry: Some((
                    "run".into(),
                    "synthetic process and effects reconciled".into(),
                )),
            },
        )
        .outbox_ids[0];
        let mut next = plan(mode);
        next.attempt = "attempt-2".into();
        next.run = RunId::new("run-2").unwrap();
        next.resume_verification = Some("exact-check".into());
        if let Runtime::Claude { input_uuid, .. } = &mut next.runtime {
            *input_uuid = "20000000-0000-4000-8000-000000000002".into();
        }
        host.launch(
            next,
            HostCredentials {
                dispatcher: "dispatch".into(),
                runtime: "runtime-2".into(),
            },
        )
        .unwrap();
        ready(&mut host);
        let second = claim(&mut host, input, "second");
        host.deliver(&session(), &second, 1).unwrap();
        until(&mut host, |h, _| {
            h.application().outbox(input).unwrap().state == DeliveryState::Confirmed
        });
        let updated = host.application().session("session").unwrap();
        assert_eq!(record.native_session_id, updated.native_session_id);
        assert_eq!(updated.attempts.len(), 2);
        assert!(matches!(
            updated.current_attempt().kind,
            SessionAttemptKind::Resume { .. }
        ));
        if mode == "codex" {
            let frame: serde_json::Value = serde_json::from_slice(
                &std::fs::read(
                    host.workspace()
                        .session_directory(&session())
                        .unwrap()
                        .join("thread-operation"),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(frame["method"], "thread/resume");
            assert_eq!(frame["params"]["threadId"], "fixture-thread");
        }
        shutdown(&mut host);
    }
}

#[test]
fn failed_shutdown_batch_keeps_the_error_and_every_unprocessed_event() {
    let directory = Directory::new();
    let mut host = directory.host();
    dispatch(&mut host);
    host.launch(plan("bad-protocol"), credentials()).unwrap();
    let started = host
        .workspace()
        .session_directory(&session())
        .unwrap()
        .join("protocol-output-complete");
    let deadline = Instant::now() + WAIT;
    while !started.is_file() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(
        host.shutdown(&session(), WAIT),
        Err(HostError::Codex(_))
    ));
    let retained = host.retained_event_count(&session()).unwrap();
    assert!(
        retained > 1,
        "failure must retain the full shutdown batch tail"
    );
    assert_eq!(
        host.retry_write_receipts(&session()).unwrap(),
        0,
        "a native protocol error cannot be retried as a pipe receipt"
    );
    assert!(matches!(
        host.shutdown(&session(), WAIT),
        Err(HostError::NeedsReconciliation)
    ));
    assert_eq!(host.retained_event_count(&session()).unwrap(), retained);
    assert!(matches!(
        host.pump(&session(), 1, Duration::ZERO),
        Err(HostError::NeedsReconciliation)
    ));
}

#[test]
fn correlated_native_initialization_rejections_remain_failed_attempts() {
    for mode in ["codex-reject", "claude-reject"] {
        let directory = Directory::new();
        let mut host = directory.host();
        let id = dispatch(&mut host);
        let claim = claim(&mut host, id, "input");
        host.launch(plan(mode), credentials()).unwrap();
        until(&mut host, |_, r| r.needs_reconciliation);
        assert!(
            host.application()
                .session("session")
                .unwrap()
                .native_session_id
                .is_none()
        );
        assert!(matches!(
            host.deliver(&session(), &claim, 1),
            Err(HostError::NeedsReconciliation)
        ));
        shutdown(&mut host);
    }
}

#[test]
fn same_run_cannot_acquire_a_second_native_writer_and_credentials_are_checked_before_spawn() {
    let directory = Directory::new();
    let mut host = directory.host();
    dispatch(&mut host);
    let mut bad = credentials();
    bad.runtime = "untrusted".into();
    assert!(matches!(
        host.launch(plan("codex"), bad),
        Err(HostError::Application(ApplicationError::Forbidden))
    ));
    assert!(matches!(
        host.application().session("session"),
        Err(ApplicationError::NotFound)
    ));
    host.launch(plan("codex"), credentials()).unwrap();
    let mut duplicate = plan("codex");
    duplicate.session = SessionId::new("another-session").unwrap();
    duplicate.attempt = "other".into();
    assert!(matches!(
        host.launch(duplicate, credentials()),
        Err(HostError::AlreadyActive)
    ));
    shutdown(&mut host);
}

#[test]
fn claude_session_identity_can_arrive_before_the_initialize_response() {
    let directory = Directory::new();
    let mut host = directory.host();
    let id = dispatch(&mut host);
    let claim = claim(&mut host, id, "input");
    host.launch(plan("claude-init-first"), credentials())
        .unwrap();
    ready(&mut host);
    host.deliver(&session(), &claim, 1).unwrap();
    until(&mut host, |h, _| {
        observations(h).contains(&"native_result".into())
    });
    shutdown(&mut host);
}

#[test]
fn turn_notification_without_response_stays_pending_after_process_exit() {
    let directory = Directory::new();
    let mut host = directory.host();
    let id = dispatch(&mut host);
    let input = claim(&mut host, id, "input");
    host.launch(plan("codex-notify-exit"), credentials())
        .unwrap();
    ready(&mut host);
    host.deliver(&session(), &input, 1).unwrap();
    until(&mut host, |h, r| {
        r.leader_exit.is_some() && h.retained_event_count(&session()).unwrap() > 0
    });
    assert!(!host.application().task(&task()).unwrap().task.runs()[0].started);
    let report = host.shutdown(&session(), WAIT).unwrap();
    assert!(report.leader_exit.unwrap().success);
    assert!(host.retained_event_count(&session()).unwrap() > 0);
    assert_eq!(
        host.application()
            .session("session")
            .unwrap()
            .current_attempt()
            .state,
        SessionAttemptState::Reconcile
    );
    assert!(matches!(
        host.release(&session()),
        Err(HostError::NeedsReconciliation)
    ));
}

#[test]
fn oversized_input_is_definitely_not_written_and_codec_can_be_inspected_without_replay() {
    let directory = Directory::new();
    let mut limits = HostLimits::default();
    limits.process.max_frame_bytes = 512;
    let mut host = Host::open(
        directory.lease(),
        TestPolicy::default(),
        TestLaunch::default(),
        limits,
    )
    .unwrap();
    let id = dispatch_goal(&mut host, &"x".repeat(2000));
    let input = claim(&mut host, id, "input");
    host.launch(plan("codex"), credentials()).unwrap();
    ready(&mut host);
    assert!(matches!(
        host.deliver(&session(), &input, 1),
        Err(HostError::Transport(
            prismlab_runtime::process::TransportError::FrameTooLarge
        ))
    ));
    assert_eq!(
        host.application().outbox(id).unwrap().state,
        DeliveryState::Queued
    );
    assert_eq!(
        host.application().attempts(id).unwrap()[0].receipt,
        Some(WriteReceipt::NotWritten)
    );
    assert_eq!(host.retry_write_receipts(&session()).unwrap(), 0);
    shutdown(&mut host);
}

#[test]
fn completed_task_without_process_exit_does_not_authorize_another_launch() {
    let directory = Directory::new();
    let mut host = directory.host();
    dispatch(&mut host);
    for (id, kind) in [
        ("started", FactKind::Started),
        (
            "adopted",
            FactKind::Adoption {
                authorization: "grant".into(),
            },
        ),
        (
            "submitted",
            FactKind::Submitted(Submission {
                id: "submission".into(),
                summary: "synthetic complete".into(),
                artifacts: vec!["fixture".into()],
                checks: vec!["checked".into()],
                remaining_work: vec![],
                outcome: Default::default(),
            }),
        ),
    ] {
        host.application_mut()
            .execute(
                "runtime",
                CommandRequest {
                    id: id.into(),
                    task_id: task(),
                    expected_version: None,
                    command: Command::RecordFact(Fact {
                        run_id: "run".into(),
                        revision: 1,
                        instance_id: "worker".into(),
                        kind,
                    }),
                },
            )
            .unwrap();
    }
    execute(
        &mut host,
        "review",
        Command::Review(Review {
            id: "review".into(),
            submission_id: "submission".into(),
            revision: 1,
            outcome: ReviewResult::Accepted,
            rationale: "checked".into(),
            assessments: vec![Assessment {
                criterion_index: 0,
                verdict: Verdict::Satisfied,
                evidence: vec![(Source::LabObservation, "synthetic evidence".into())],
            }],
        }),
    );
    assert_eq!(
        host.application().task(&task()).unwrap().task.runs()[0].exit,
        None
    );
    assert!(matches!(
        host.launch(plan("codex"), credentials()),
        Err(HostError::Application(ApplicationError::DeliveryBlocked))
    ));
    assert_eq!(host.active_count(), 0);
}
