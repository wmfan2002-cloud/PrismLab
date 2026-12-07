use prismlab_domain::*;
use prismlab_runtime::*;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Observation {
    scope: Option<NativeEventScope>,
    text: String,
}

impl ScopedNativeEvent for Observation {
    fn scope(&self) -> Option<NativeEventScope> {
        self.scope.clone()
    }
}

fn observation(session: &str, turn: Option<&str>) -> Observation {
    Observation {
        scope: Some(NativeEventScope::new(
            NativeSessionId::new(session).unwrap(),
            turn.map(|id| NativeTurnId::new(id).unwrap()),
        )),
        text: "private-result".into(),
    }
}

fn requirements() -> TaskRequirements {
    TaskRequirements::new(
        "Research",
        "shared directory",
        vec!["Findings".into()],
        vec!["Evidence".into()],
    )
    .unwrap()
}

fn dispatched(with_coordinator: bool) -> Task {
    let mut task = Task::new(
        ProjectId::new("p").unwrap(),
        TaskId::new("task").unwrap(),
        with_coordinator.then(|| InstanceId::new("coordinator").unwrap()),
        requirements(),
    );
    let grant = AuthorizationId::new("grant").unwrap();
    task.authorize_execution(
        grant.clone(),
        RevisionNumber::first(),
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::NewRun,
    )
    .unwrap();
    task.dispatch(RunId::new("run").unwrap(), &grant, RunReason::Initial)
        .unwrap();
    task
}

fn session(project: &str, instance: &str) -> SessionRegistration {
    SessionRegistration::record_created(
        ProjectId::new(project).unwrap(),
        InstanceId::new(instance).unwrap(),
        SessionId::new("lab-session").unwrap(),
        NativeSessionId::new("native-session").unwrap(),
    )
}

fn binding(task: &Task, scope: NativeRunScope) -> RunBinding {
    RunBinding::for_run(
        task,
        &RunId::new("run").unwrap(),
        &session("p", "worker"),
        scope,
    )
    .unwrap()
}

#[test]
fn fixed_context_keeps_dispatch_revision_and_destination_after_task_changes() {
    let mut task = dispatched(true);
    let binding = binding(
        &task,
        NativeRunScope::Turn(NativeTurnId::new("turn").unwrap()),
    );
    task.revise(RevisionNumber::first(), requirements(), "new requirement")
        .unwrap();
    task.pause("User paused").unwrap();
    let before = task.clone();
    let event = binding
        .bind(observation("native-session", Some("turn")))
        .unwrap();
    let context = event.context();
    assert_eq!(context, binding.context());
    assert_eq!(context.project_id().as_str(), "p");
    assert_eq!(context.task_id().as_str(), "task");
    assert_eq!(context.run_id().as_str(), "run");
    assert_eq!(context.instance_id().as_str(), "worker");
    assert_eq!(context.session_id().as_str(), "lab-session");
    assert_eq!(context.native_session_id().as_str(), "native-session");
    assert_eq!(context.dispatched_revision(), RevisionNumber::first());
    assert_eq!(context.reply_to().unwrap().as_str(), "coordinator");
    assert_eq!(event.event().text, "private-result");
    assert!(!format!("{event:?}").contains("private-result"));
    assert!(!format!("{event:?}").contains("native-session"));
    assert!(!format!("{binding:?}").contains("native-session"));
    let (context, payload) = event.into_parts();
    assert_eq!(&context, binding.context());
    assert_eq!(payload.text, "private-result");
    assert_eq!(task, before, "binding must not wake or mutate the task");
    assert!(task.runs()[0].adopted_revisions.is_empty());
    assert!(task.submissions().is_empty());
}

#[test]
fn foreign_sessions_turns_and_unscoped_control_frames_cannot_be_relabelled() {
    let task = dispatched(false);
    let binding = binding(
        &task,
        NativeRunScope::Turn(NativeTurnId::new("turn").unwrap()),
    );
    assert!(binding.context().reply_to().is_none());
    assert_eq!(
        binding
            .bind(observation("other", Some("turn")))
            .unwrap_err(),
        BindingError::NativeSessionMismatch
    );
    assert_eq!(
        binding
            .bind(observation("native-session", Some("other")))
            .unwrap_err(),
        BindingError::TurnMismatch
    );
    assert_eq!(
        binding
            .bind(observation("native-session", None))
            .unwrap_err(),
        BindingError::TurnMismatch
    );
    assert_eq!(
        binding
            .bind(Observation {
                scope: None,
                text: String::new()
            })
            .unwrap_err(),
        BindingError::UnscopedEvent
    );
}

#[test]
fn dedicated_stream_preserves_late_facts_without_claiming_a_turn_id() {
    let mut task = dispatched(false);
    let binding = binding(&task, NativeRunScope::DedicatedStream);
    task.cancel("Stop").unwrap();
    assert!(binding.bind(observation("native-session", None)).is_ok());
    assert_eq!(
        binding
            .bind(observation("native-session", Some("turn")))
            .unwrap_err(),
        BindingError::TurnMismatch
    );
    assert_eq!(task.status(), TaskStatus::Cancelled);
}

#[test]
fn creation_requires_a_registered_run_with_matching_project_and_instance() {
    let task = dispatched(true);
    let id = RunId::new("run").unwrap();
    assert_eq!(
        RunBinding::for_run(
            &task,
            &id,
            &session("other", "worker"),
            NativeRunScope::DedicatedStream
        )
        .unwrap_err(),
        BindingError::ProjectMismatch
    );
    assert_eq!(
        RunBinding::for_run(
            &task,
            &id,
            &session("p", "other"),
            NativeRunScope::DedicatedStream
        )
        .unwrap_err(),
        BindingError::InstanceMismatch
    );
    assert_eq!(
        RunBinding::for_run(
            &task,
            &RunId::new("missing").unwrap(),
            &session("p", "worker"),
            NativeRunScope::DedicatedStream
        )
        .unwrap_err(),
        BindingError::UnknownRun
    );
}

#[test]
fn turn_ids_and_errors_follow_domain_identity_and_safe_diagnostic_rules() {
    for invalid in ["", "two words", "bad\nline"] {
        assert!(NativeTurnId::new(invalid).is_err());
    }
    let id = NativeTurnId::new("native-turn").unwrap();
    assert_eq!(id.as_str(), "native-turn");
    assert_eq!(id.to_string(), "native-turn");
    assert!(!format!("{id:?}").contains("native-turn"));
    let scope = NativeEventScope::new(
        NativeSessionId::new("PRIVATE_TOKEN").unwrap(),
        Some(NativeTurnId::new("PRIVATE_TURN").unwrap()),
    );
    assert!(!format!("{scope:?}").contains("PRIVATE"));
    for error in [
        BindingError::UnknownRun,
        BindingError::ProjectMismatch,
        BindingError::InstanceMismatch,
        BindingError::UnscopedEvent,
        BindingError::NativeSessionMismatch,
        BindingError::TurnMismatch,
    ] {
        let as_error: &dyn std::error::Error = &error;
        assert!(!as_error.to_string().is_empty());
        assert!(as_error.source().is_none());
    }
}
