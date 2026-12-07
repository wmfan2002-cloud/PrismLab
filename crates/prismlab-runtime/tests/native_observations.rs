//! Consumer-side checks of bytes -> native protocol -> fixed Lab run attribution.
//! These transcripts are synthetic; no process, configuration or model is used.

use prismlab_domain::*;
use prismlab_runtime::{
    BindingError, NativeRunScope, NativeTurnId, NdjsonDecoder, RunBinding,
    claude::{ClaudeCodec, ClaudeEvent, NativeOutcome},
    codex::{ClientInfo, CodexEvent, CodexProtocol, NotificationKind, RequestId, TurnOutcome},
};
use serde_json::{Value, json};

fn task(run: &str) -> Task {
    let mut task = Task::new(
        ProjectId::new("project-1").unwrap(),
        TaskId::new("task-1").unwrap(),
        Some(InstanceId::new("chosen-coordinator").unwrap()),
        requirements(),
    );
    let grant = AuthorizationId::new("grant-1").unwrap();
    task.authorize_execution(
        grant.clone(),
        RevisionNumber::first(),
        InstanceId::new("chosen-worker").unwrap(),
        ExecutionTarget::NewRun,
    )
    .unwrap();
    task.dispatch(RunId::new(run).unwrap(), &grant, RunReason::Initial)
        .unwrap();
    task
}

fn requirements() -> TaskRequirements {
    TaskRequirements::new(
        "Investigate a question",
        "shared project directory",
        vec!["Findings".into()],
        vec!["Evidence for the conclusion".into()],
    )
    .unwrap()
}

fn binding(task: &Task, native_session: &str, scope: NativeRunScope) -> RunBinding {
    let session = SessionRegistration::record_created(
        task.project_id().clone(),
        InstanceId::new("chosen-worker").unwrap(),
        SessionId::new("lab-session-1").unwrap(),
        NativeSessionId::new(native_session).unwrap(),
    );
    RunBinding::for_run(task, &task.runs()[0].id, &session, scope).unwrap()
}

fn frames(transcript: &str) -> Vec<Value> {
    let mut decoder = NdjsonDecoder::new(4096).unwrap();
    let mut frames = Vec::new();
    for bytes in transcript.as_bytes().chunks(7) {
        frames.extend(decoder.push(bytes).into_iter().map(Result::unwrap));
    }
    decoder.finish().unwrap();
    frames
}

#[test]
fn claude_replay_is_not_a_new_result_and_correlated_output_retains_old_revision() {
    const SESSION: &str = "10000000-0000-4000-8000-000000000001";
    const INPUT: &str = "20000000-0000-4000-8000-000000000001";
    let mut task = task("run-1");
    let binding = binding(&task, SESSION, NativeRunScope::DedicatedStream);
    let mut codec = ClaudeCodec::new(NativeSessionId::new(SESSION).unwrap()).unwrap();
    codec.initialize("init-1").unwrap();
    for frame in frames(include_str!("fixtures/claude/initialize-success.json")) {
        let event = codec.receive(frame).unwrap();
        assert_eq!(
            binding.bind(event).unwrap_err(),
            BindingError::UnscopedEvent
        );
    }
    codec
        .user_input(INPUT, "Inspect the synthetic fixture.")
        .unwrap();

    // A restored conversation can send its old result before echoing this input.
    for frame in frames(include_str!("fixtures/claude/native-success.json")) {
        let event = codec.receive(frame).unwrap();
        assert!(matches!(event, ClaudeEvent::Unassociated { .. }));
        assert_eq!(
            binding.bind(event).unwrap_err(),
            BindingError::UnscopedEvent
        );
    }
    for frame in frames(include_str!("fixtures/claude/input-echo.json")) {
        let event = binding.bind(codec.receive(frame).unwrap()).unwrap();
        assert!(matches!(
            event.event(),
            ClaudeEvent::InputAcknowledged { .. }
        ));
    }
    // Input attribution is not a native start or an adopted Lab revision.
    assert!(!task.runs()[0].started);
    assert!(task.runs()[0].adopted_revisions.is_empty());
    task.revise(
        RevisionNumber::first(),
        requirements(),
        "Clarify the criterion",
    )
    .unwrap();
    task.pause("User paused while output was in flight")
        .unwrap();
    for frame in frames(include_str!("fixtures/claude/native-success.json")) {
        let event = binding.bind(codec.receive(frame).unwrap()).unwrap();
        assert!(matches!(
            event.event(),
            ClaudeEvent::NativeResult {
                outcome: NativeOutcome::Success,
                ..
            }
        ));
        assert_eq!(
            event.context().dispatched_revision(),
            RevisionNumber::first()
        );
        assert_eq!(
            event.context().reply_to().unwrap().as_str(),
            "chosen-coordinator"
        );
    }
    assert_eq!(task.status(), TaskStatus::Paused);
    assert!(task.submissions().is_empty());
    assert!(task.reviews().is_empty());
    assert!(
        task.runs()[0].exit.is_none(),
        "a result is not a process-exit observation"
    );
}

#[test]
fn codex_turn_end_cannot_be_relabelled_as_another_run_or_task_acceptance() {
    let mut task = task("run-1");
    let binding = binding(
        &task,
        "thread-1",
        NativeRunScope::Turn(NativeTurnId::new("turn-1").unwrap()),
    );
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
        .start_thread(RequestId::Integer(2), "D:/synthetic-lab")
        .unwrap();
    codec
        .ingest(json!({"id":2,"result":{"thread":{"id":"thread-1"}}}))
        .unwrap();
    codec
        .start_turn(RequestId::Integer(3), "Investigate the fixture")
        .unwrap();
    let accepted = codec
        .ingest(json!({"id":3,"result":{"turn":{"id":"turn-1","status":"inProgress"}}}))
        .unwrap();
    binding.bind(accepted).unwrap();
    assert!(
        !task.runs()[0].started,
        "encoding and input acceptance are not projected starts"
    );

    let transcript = concat!(
        "{\"method\":\"turn/started\",\"params\":{\"threadId\":\"thread-1\",\"turn\":{\"id\":\"turn-1\",\"status\":\"inProgress\"}}}\n",
        "{\"method\":\"turn/completed\",\"params\":{\"threadId\":\"thread-1\",\"turn\":{\"id\":\"turn-1\",\"status\":\"completed\"}}}\n",
    );
    let events: Vec<_> = frames(transcript)
        .into_iter()
        .map(|frame| codec.ingest(frame).unwrap())
        .collect();
    assert!(matches!(
        events[0],
        CodexEvent::Notification {
            kind: NotificationKind::TurnStarted,
            ..
        }
    ));
    assert!(matches!(
        events[1],
        CodexEvent::Notification {
            kind: NotificationKind::TurnCompleted(TurnOutcome::Completed),
            ..
        }
    ));
    let completion = binding.bind(events[1].clone()).unwrap();
    assert_eq!(completion.context().run_id().as_str(), "run-1");
    assert!(task.submissions().is_empty());
    assert!(task.reviews().is_empty());
    assert_eq!(task.status(), TaskStatus::PendingExecution);
    assert!(task.runs()[0].exit.is_none());

    // A separately observed process exit and a fresh authorization permit retry.
    task.observe_exit(&RunId::new("run-1").unwrap(), RunExit::Succeeded)
        .unwrap();
    let retry_grant = AuthorizationId::new("grant-2").unwrap();
    task.authorize_execution(
        retry_grant.clone(),
        RevisionNumber::first(),
        InstanceId::new("chosen-worker").unwrap(),
        ExecutionTarget::NewRun,
    )
    .unwrap();
    task.dispatch(
        RunId::new("run-2").unwrap(),
        &retry_grant,
        RunReason::Retry {
            after: RunId::new("run-1").unwrap(),
            reason: "No formal submission".into(),
        },
    )
    .unwrap();

    let next_turn = RunBinding::for_run(
        &task,
        &RunId::new("run-2").unwrap(),
        &SessionRegistration::record_created(
            task.project_id().clone(),
            InstanceId::new("chosen-worker").unwrap(),
            SessionId::new("lab-session-1").unwrap(),
            NativeSessionId::new("thread-1").unwrap(),
        ),
        NativeRunScope::Turn(NativeTurnId::new("turn-2").unwrap()),
    )
    .unwrap();
    assert_eq!(
        next_turn.bind(events[1].clone()).unwrap_err(),
        BindingError::TurnMismatch
    );
    assert_eq!(
        binding
            .bind(events[1].clone())
            .unwrap()
            .context()
            .run_id()
            .as_str(),
        "run-1"
    );
    assert_eq!(task.status(), TaskStatus::PendingExecution);
    assert!(task.runs()[1].exit.is_none());
}
