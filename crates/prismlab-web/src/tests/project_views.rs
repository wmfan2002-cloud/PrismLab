use super::*;
use prismlab_collaboration::{ControlBinding, NativeQuestion, NativeQuestionDelivery, Question};
use prismlab_domain::*;

#[test]
fn scheduler_wake_preserves_notifications_before_wait_and_wakes_sleepers() {
    let wake = Arc::new(SchedulerWake::default());
    let observed = wake.generation();
    wake.notify();
    let started = std::time::Instant::now();
    wake.wait(observed, std::time::Duration::from_secs(3));
    assert!(started.elapsed() < std::time::Duration::from_secs(1));

    let observed = wake.generation();
    let waiting = wake.clone();
    let (began, started_rx) = std::sync::mpsc::channel();
    let (finished, finished_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        began.send(()).unwrap();
        waiting.wait(observed, std::time::Duration::from_secs(3));
        finished.send(()).unwrap();
    });
    started_rx.recv().unwrap();
    wake.notify();
    let result = finished_rx.recv_timeout(std::time::Duration::from_secs(1));
    worker.join().unwrap();
    result.expect("a mutation must wake the scheduler before its idle timeout");
}

fn requirements(goal: &str) -> TaskRequirements {
    TaskRequirements::new(
        goal,
        "workspace",
        vec!["artifact".into()],
        vec!["check".into()],
    )
    .unwrap()
}

fn task() -> Task {
    Task::new(
        ProjectId::new("project").unwrap(),
        TaskId::new("task").unwrap(),
        None,
        requirements("Original work"),
    )
}

fn begin(task: &mut Task, suffix: &str) -> RunId {
    let run = RunId::new(format!("run-{suffix}")).unwrap();
    let authorization = AuthorizationId::new(format!("authorization-{suffix}")).unwrap();
    let reason = task
        .runs()
        .last()
        .map(|previous| RunReason::Retry {
            after: previous.id.clone(),
            reason: "New authorized attempt".into(),
        })
        .unwrap_or(RunReason::Initial);
    task.authorize_execution(
        authorization.clone(),
        task.current_revision().number,
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::NewRun,
    )
    .unwrap();
    task.dispatch(run.clone(), &authorization, reason).unwrap();
    task.observe_delivery(&run).unwrap();
    task.observe_start(&run).unwrap();
    task.observe_revision_adoption(&run, &authorization)
        .unwrap();
    run
}

fn submitted(task: &mut Task, run: &RunId) {
    task.submit(
        SubmissionId::new("submission-one").unwrap(),
        run,
        task.current_revision().number,
        SubmissionContent::new(
            "Original result",
            vec!["old.txt".into()],
            vec!["check passed".into()],
            vec!["Review actual file".into()],
        )
        .unwrap(),
    )
    .unwrap();
}

fn view(task: &Task) -> Value {
    view_with_turn(task, None)
}

fn view_with_turn(task: &Task, turn: Option<TurnState>) -> Value {
    worker_value(
        &prismlab_application::TaskView {
            task: task.clone(),
            version: 12,
        },
        &LabState::new("project".into()),
        turn,
    )
    .unwrap()
}

#[test]
fn worker_card_carries_the_latest_turn_state_of_its_run() {
    let task = task();
    assert_eq!(view(&task)["turn_state"], Value::Null);
    for (state, label) in [
        (TurnState::Failed, "failed"),
        (TurnState::Interrupted, "interrupted"),
        (TurnState::Reconcile, "reconcile"),
    ] {
        assert_eq!(view_with_turn(&task, Some(state))["turn_state"], label);
    }
}

#[test]
fn worker_card_pending_question_excludes_closed_answered_and_other_run_history() {
    let mut task = task();
    let run = begin(&mut task, "one");
    let mut state = LabState::new("project".into());
    let question = Question {
        id: "a-closed".into(),
        task_id: Some(task.id().as_str().into()),
        run_id: Some(run.as_str().into()),
        instance_id: "worker".into(),
        question: "A historical unanswered dialog".into(),
        answer: None,
        answered_by: None,
        revision: Some(1),
        dependent_work: None,
        answers: vec![],
        closed_reason: Some("native_dialog_closed".into()),
        native: None,
        options: vec![],
        allow_custom: true,
    };
    state
        .questions
        .insert(question.id.clone(), question.clone());
    let card = |state: &LabState| {
        worker_value(
            &prismlab_application::TaskView {
                task: task.clone(),
                version: 12,
            },
            state,
            Some(TurnState::Running),
        )
        .unwrap()
    };
    assert_eq!(card(&state)["pending_question"], Value::Null);
    let mut other_run = question.clone();
    other_run.id = "b-other-run".into();
    other_run.run_id = Some("run-old".into());
    other_run.closed_reason = None;
    state.questions.insert(other_run.id.clone(), other_run);
    let mut answered = question.clone();
    answered.id = "c-answer-saved".into();
    answered.closed_reason = None;
    answered.answer = Some("User answer retained while paused".into());
    answered.answered_by = Some("user".into());
    answered.native = Some(NativeQuestion {
        binding: ControlBinding {
            session_id: "session".into(),
            attempt_id: "attempt".into(),
            turn_id: Some("turn".into()),
        },
        request_id: "dialog".into(),
        input: prismlab_host::ChannelQuestionInput::Input { placeholder: None },
        response_delivery: NativeQuestionDelivery::Saved,
        cancelled: false,
    });
    state.questions.insert(answered.id.clone(), answered);
    assert_eq!(card(&state)["pending_question"], Value::Null);
    let mut pending = question;
    pending.id = "d-pending".into();
    pending.closed_reason = None;
    pending.question = "The current unanswered question".into();
    state.questions.insert(pending.id.clone(), pending);
    let before = state.clone();
    assert_eq!(
        card(&state)["pending_question"],
        "The current unanswered question"
    );
    assert_eq!(
        state, before,
        "projection must not discard saved answers or question history"
    );
    assert_eq!(
        state.questions["c-answer-saved"]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        NativeQuestionDelivery::Saved
    );
}

#[test]
fn worker_card_never_labels_old_run_facts_as_a_new_revision() {
    let mut task = task();
    let initial = view(&task);
    assert_eq!(initial["run_id"], Value::Null);
    assert_eq!(initial["revision"], 1);
    assert_eq!(initial["submitted"], false);
    let old_run = begin(&mut task, "one");
    submitted(&mut task, &old_run);
    task.observe_exit(&old_run, RunExit::Succeeded).unwrap();
    task.revise(
        RevisionNumber::first(),
        requirements("New work"),
        "Changed objective",
    )
    .unwrap();
    let old = view(&task);
    assert_eq!(old["revision"], 1);
    assert_eq!(old["goal"], "Original work");
    assert_eq!(old["current_revision"], 2);
    assert_eq!(old["current_goal"], "New work");
    assert_eq!(old["status"], "awaiting_authorization");
    assert_eq!(old["submission_revision"], 1);
    assert_eq!(old["remaining_work"], json!(["Review actual file"]));
    let new_run = begin(&mut task, "two");
    let next = view(&task);
    assert_eq!(next["run_id"], new_run.as_str());
    assert_eq!(next["revision"], 2);
    assert_eq!(next["submitted"], false);
    assert_eq!(next["summary"], Value::Null);
    assert_eq!(next["artifacts"], json!([]));
    task.pause("Wait for user").unwrap();
    let paused = view(&task);
    assert_eq!(paused["control"], "paused");
    assert_eq!(paused["started"], true);
}

#[test]
fn latest_adoption_and_task_control_are_separate_from_native_observations() {
    let mut task = task();
    let run = begin(&mut task, "one");
    task.revise(
        RevisionNumber::first(),
        requirements("New method"),
        "Method adjustment",
    )
    .unwrap();
    let authorization = AuthorizationId::new("adopt-two").unwrap();
    task.authorize_execution(
        authorization.clone(),
        task.current_revision().number,
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::ExistingRun(run.clone()),
    )
    .unwrap();
    assert_eq!(
        view(&task)["revision"],
        1,
        "authorized does not mean adopted"
    );
    task.observe_revision_adoption(&run, &authorization)
        .unwrap();
    assert_eq!(view(&task)["revision"], 2);
    assert_eq!(view(&task)["goal"], "New method");
    task.cancel("User cancelled").unwrap();
    assert_eq!(view(&task)["control"], "cancelled");
    assert_eq!(
        view(&task)["exit"],
        Value::Null,
        "cancel does not invent exit"
    );
}

#[test]
fn delivery_visibility_uses_the_actual_recipient_not_author_or_kind() {
    for author in [
        MessageAuthor::User,
        MessageAuthor::Coordinator,
        MessageAuthor::Executor,
        MessageAuthor::Lab,
    ] {
        for recipient in [None, Some("worker".to_owned())] {
            let projected = message_value(ChatMessage {
                id: "message".into(),
                sequence: 1,
                author,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Text,
                text: "Content".into(),
                delivery: MessageDelivery::Reconcile,
                turn_id: None,
                recipient: recipient.clone(),
                source_outbox: None,
                target_run: None,
            });
            assert_eq!(projected["delivery_applicable"], recipient.is_some());
            assert_eq!(projected["recipient"], json!(recipient));
            assert_eq!(projected["delivery"], "reconcile");
        }
    }
}

#[test]
fn task_detail_exposes_review_evidence_and_existing_task_actions() {
    let mut task = task();
    let detail = |task: &Task| {
        serde_json::to_value(crate::dto::TaskDetail::from(
            &prismlab_application::TaskView {
                task: task.clone(),
                version: 17,
            },
        ))
        .unwrap()
    };
    assert_eq!(detail(&task)["execution_actions"], json!(["dispatch"]));
    let run = begin(&mut task, "one");
    assert_eq!(detail(&task)["execution_actions"], json!([]));
    submitted(&mut task, &run);
    assert_eq!(detail(&task)["execution_actions"], json!(["review"]));
    task.review(ReviewDecision {
        id: ReviewId::new("review").unwrap(),
        submission_id: SubmissionId::new("submission-one").unwrap(),
        revision: RevisionNumber::first(),
        actor: DecisionActor::User,
        outcome: ReviewOutcome::Accepted,
        rationale: "Read the output".into(),
        assessments: vec![CriterionAssessment {
            criterion_index: 0,
            verdict: CriterionVerdict::Satisfied,
            evidence: vec![Evidence {
                source: EvidenceSource::UserConfirmation,
                detail: "Checked content".into(),
            }],
        }],
    })
    .unwrap();
    let accepted = detail(&task);
    assert_eq!(accepted["execution_actions"], json!([]));
    assert_eq!(accepted["current_acceptance_id"], "review");
    assert_eq!(accepted["reviews"][0]["actor"]["kind"], "user");
    assert_eq!(
        accepted["reviews"][0]["assessments"][0]["evidence"][0]["detail"],
        "Checked content"
    );
}
