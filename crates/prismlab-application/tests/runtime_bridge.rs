//! Real SQLite persistence consuming synthetic native protocol observations.
//! No Agent, model, credential store or external process is used by these tests.

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_application::*;
use prismlab_domain::{
    InstanceId, NativeSessionId, ProjectId, RunId, SessionId, SessionRegistration, TaskId,
    TaskStatus,
};
use prismlab_runtime::{
    NativeRunScope, NativeTurnId, RunBinding,
    codex::{ClientInfo, CodexEvent, CodexProtocol, NotificationKind, RequestId, TurnOutcome},
};
use serde_json::json;

static DIRECTORY_ID: AtomicU64 = AtomicU64::new(0);

struct TestDatabase(PathBuf);

impl TestDatabase {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "prismlab-runtime-bridge-{}-{unique}-{}",
            std::process::id(),
            DIRECTORY_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).unwrap();
        Self(directory)
    }

    fn open(&self) -> Application<SyntheticPolicy> {
        Application::new(
            Database::open(
                &self.0.join("state.sqlite"),
                ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            SyntheticPolicy,
        )
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        // Only this test's explicitly created files; no recursive directory cleanup.
        for name in ["state.sqlite", "state.sqlite-wal", "state.sqlite-shm"] {
            let _ = fs::remove_file(self.0.join(name));
        }
        let _ = fs::remove_dir(&self.0);
    }
}

struct SyntheticPolicy;

impl Policy for SyntheticPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        let role = match credential {
            "synthetic-user" => Role::User,
            "synthetic-dispatcher" => Role::Dispatcher,
            "synthetic-runtime" => Role::Runtime {
                task: "task".into(),
                run: "run".into(),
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
        // Explicit test policy: all tasks and transport receipts here are synthetic.
        Ok(())
    }
}

fn task_id() -> TaskId {
    TaskId::new("task").unwrap()
}

fn requirements(goal: &str) -> Requirements {
    Requirements {
        goal: goal.into(),
        work_scope: "synthetic project".into(),
        deliverables: vec!["findings".into()],
        acceptance_criteria: vec!["evidence supports the findings".into()],
        fine_rules: None,
    }
}

fn decision(app: &mut Application<SyntheticPolicy>, id: &str, command: Command) -> CommandResult {
    let version = if matches!(command, Command::Create { .. }) {
        0
    } else {
        app.task(&task_id()).unwrap().version
    };
    app.execute(
        "synthetic-user",
        CommandRequest {
            id: id.into(),
            task_id: task_id(),
            expected_version: Some(version),
            command,
        },
    )
    .unwrap()
}

fn dispatched(app: &mut Application<SyntheticPolicy>) -> u64 {
    decision(
        app,
        "create",
        Command::Create {
            coordinator: Some("coordinator".into()),
            requirements: requirements("inspect fixture"),
        },
    );
    decision(
        app,
        "authorize",
        Command::Authorize {
            authorization: "grant".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    decision(
        app,
        "dispatch",
        Command::Dispatch {
            run: "run".into(),
            authorization: "grant".into(),
            retry: None,
        },
    )
    .outbox_ids[0]
}

fn codec_and_binding(app: &Application<SyntheticPolicy>) -> (CodexProtocol, RunBinding) {
    let task = app.task(&task_id()).unwrap().task;
    let registration = SessionRegistration::record_created(
        task.project_id().clone(),
        InstanceId::new("worker").unwrap(),
        SessionId::new("lab-session").unwrap(),
        NativeSessionId::new("native-thread").unwrap(),
    );
    let binding = RunBinding::for_run(
        &task,
        &RunId::new("run").unwrap(),
        &registration,
        NativeRunScope::Turn(NativeTurnId::new("native-turn").unwrap()),
    )
    .unwrap();
    let mut codec = CodexProtocol::new();
    codec
        .initialize(
            RequestId::Integer(1),
            ClientInfo {
                name: "prismlab-tests".into(),
                title: None,
                version: "0.1.0".into(),
            },
        )
        .unwrap();
    codec
        .ingest(json!({"id":1,"result":{"userAgent":"synthetic"}}))
        .unwrap();
    codec.initialized().unwrap();
    codec
        .start_thread(RequestId::Integer(2), "D:/synthetic-workspace")
        .unwrap();
    codec
        .ingest(json!({"id":2,"result":{"thread":{"id":"native-thread"}}}))
        .unwrap();
    codec
        .start_turn(RequestId::Integer(3), "Inspect synthetic input")
        .unwrap();
    let accepted = codec
        .ingest(json!({"id":3,"result":{"turn":{"id":"native-turn","status":"inProgress"}}}))
        .unwrap();
    binding.bind(accepted).unwrap();
    (codec, binding)
}

fn fact_request(binding: &RunBinding, id: &str, kind: FactKind) -> CommandRequest {
    let context = binding.context();
    CommandRequest {
        id: id.into(),
        task_id: context.task_id().clone(),
        expected_version: None,
        command: Command::RecordFact(Fact {
            run_id: context.run_id().as_str().into(),
            revision: context.dispatched_revision().get(),
            instance_id: context.instance_id().as_str().into(),
            kind,
        }),
    }
}

#[test]
fn late_native_completion_is_durable_without_becoming_submission_or_process_exit() {
    let database = TestDatabase::new();
    let mut app = database.open();
    dispatched(&mut app);
    let (mut codec, binding) = codec_and_binding(&app);
    let started = binding
        .bind(
            codec
                .ingest(json!({
                    "method":"turn/started", "params":{"threadId":"native-thread",
                        "turn":{"id":"native-turn","status":"inProgress"}}
                }))
                .unwrap(),
        )
        .unwrap();
    assert!(matches!(
        started.event(),
        CodexEvent::Notification {
            kind: NotificationKind::TurnStarted,
            ..
        }
    ));
    app.execute(
        "synthetic-runtime",
        fact_request(&binding, "native-start", FactKind::Started),
    )
    .unwrap();
    decision(
        &mut app,
        "revise",
        Command::Revise {
            revision: 1,
            requirements: requirements("updated requirements"),
            reason: "approved change".into(),
        },
    );
    decision(
        &mut app,
        "pause",
        Command::Pause {
            reason: "user paused".into(),
        },
    );

    let ended = binding
        .bind(
            codec
                .ingest(json!({
                    "method":"turn/completed", "params":{"threadId":"native-thread",
                        "turn":{"id":"native-turn","status":"completed"}}
                }))
                .unwrap(),
        )
        .unwrap();
    assert!(matches!(
        ended.event(),
        CodexEvent::Notification {
            kind: NotificationKind::TurnCompleted(TurnOutcome::Completed),
            ..
        }
    ));
    assert_eq!(ended.context().dispatched_revision().get(), 1);
    let request = fact_request(
        &binding,
        "native-end",
        FactKind::Observation {
            category: "codex.turn.completed".into(),
            detail: "Native turn ended successfully".into(),
        },
    );
    let result = app.execute("synthetic-runtime", request.clone()).unwrap();
    assert_eq!(result.fact, Some(FactDisposition::Applied));
    assert_eq!(app.execute("synthetic-runtime", request).unwrap(), result);
    let feedback_id = result.outbox_ids[0];
    drop(app);

    let mut restored = database.open();
    let task = restored.task(&task_id()).unwrap().task;
    assert_eq!(task.status(), TaskStatus::Paused);
    assert_eq!(task.current_revision().number.get(), 2);
    assert!(task.runs()[0].started);
    assert!(task.runs()[0].exit.is_none());
    assert!(task.runs()[0].adopted_revisions.is_empty());
    assert!(task.submissions().is_empty());
    assert!(task.reviews().is_empty());
    let inbox = restored.inbox("native-end").unwrap();
    assert_eq!(inbox.fact.revision, 1);
    let feedback = restored.outbox(feedback_id).unwrap();
    assert_eq!(feedback.message.kind, MessageKind::Feedback);
    assert_eq!(
        feedback.message.recipient,
        Recipient::Instance("coordinator".into())
    );
    assert_eq!(feedback.message.revision, 1);
    assert_eq!(
        restored.claim_message(
            "synthetic-dispatcher",
            feedback_id,
            "feedback-attempt".into(),
            0,
            10
        ),
        Err(ApplicationError::DeliveryBlocked)
    );
}

#[test]
fn partial_protocol_write_survives_reopen_as_reconciliation_not_retry() {
    let database = TestDatabase::new();
    let mut app = database.open();
    let message_id = dispatched(&mut app);
    let claim = app
        .claim_message(
            "synthetic-dispatcher",
            message_id,
            "attempt-1".into(),
            10,
            20,
        )
        .unwrap();
    assert_eq!(
        app.deliver_claim("synthetic-dispatcher", &claim, 11, |_| {
            WriteReceipt::Indeterminate { bytes_confirmed: 7 }
        })
        .unwrap(),
        DeliveryState::Reconcile
    );
    drop(app);

    let mut restored = database.open();
    let recovery = restored
        .recover_expired("synthetic-dispatcher", 40)
        .unwrap();
    assert_eq!(recovery.safely_requeued, 0);
    assert_eq!(
        restored.outbox(message_id).unwrap().state,
        DeliveryState::Reconcile
    );
    assert_eq!(
        restored.attempts(message_id).unwrap()[0].receipt,
        Some(WriteReceipt::Indeterminate { bytes_confirmed: 7 })
    );
    assert_eq!(
        restored.claim_message(
            "synthetic-dispatcher",
            message_id,
            "attempt-2".into(),
            40,
            10
        ),
        Err(ApplicationError::InvalidTransition)
    );
    let task = restored.task(&task_id()).unwrap().task;
    assert_eq!(task.status(), TaskStatus::PendingExecution);
    assert!(!task.runs()[0].delivered);
    assert!(!task.runs()[0].started);
}

#[test]
fn input_acknowledgement_is_not_start_or_adoption_and_does_not_duplicate_feedback() {
    let database = TestDatabase::new();
    let mut app = database.open();
    let message_id = dispatched(&mut app);
    let claim = app
        .claim_message("synthetic-dispatcher", message_id, "attempt".into(), 0, 10)
        .unwrap();
    app.deliver_claim("synthetic-dispatcher", &claim, 1, |_| {
        WriteReceipt::Written { bytes: 50 }
    })
    .unwrap();
    assert_eq!(
        app.outbox(message_id).unwrap().state,
        DeliveryState::Written
    );
    let (_, binding) = codec_and_binding(&app);
    app.acknowledge_native("synthetic-runtime", &claim).unwrap();
    let delivery = fact_request(&binding, "native-input", FactKind::Delivery);
    let result = app.execute("synthetic-runtime", delivery.clone()).unwrap();
    assert_eq!(app.execute("synthetic-runtime", delivery).unwrap(), result);
    drop(app);

    let restored = database.open();
    let task = restored.task(&task_id()).unwrap().task;
    assert_eq!(
        restored.outbox(message_id).unwrap().state,
        DeliveryState::Confirmed
    );
    assert!(task.runs()[0].delivered);
    assert!(!task.runs()[0].started);
    assert!(task.runs()[0].adopted_revisions.is_empty());
    assert_eq!(task.status(), TaskStatus::PendingExecution);
    assert_eq!(restored.audit(&task_id()).unwrap().len(), 4);
    assert_eq!(result.outbox_ids.len(), 1);
}
