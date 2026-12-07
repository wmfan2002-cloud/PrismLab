//! Real durable controller with a synthetic native request/response peer.
use super::*;
use prismlab_collaboration::NativeQuestionDelivery as Delivery;
use prismlab_host::{ChannelQuestionAnswer as Answer, ChannelQuestionInput as Input};

fn ask(owner: &mut ProjectController, harness: &Harness, instance: &str, input: Input) -> String {
    let peer = harness.peer(instance);
    let turn = peer.lock().unwrap().turns.last().unwrap().0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::QuestionRequested {
            turn_key: turn.clone(),
            request_id: "native-question".into(),
            question: "是否重试同一任务？".into(),
            input,
        });
    tick(owner, 1);
    format!("{turn}:question:native-question")
}

fn choices() -> Input {
    Input::Select {
        options: vec!["1. 重试 — 同一任务".into(), "2. 不重试 — 如实结束".into()],
    }
}

fn form() -> Input {
    serde_json::from_value(json!({"kind":"form","questions":[
        {"id":"scope","header":"范围","question":"选择范围","allow_other":false,"options":[
            {"label":"当前模块","description":"保持其他模块原样"},{"label":"所有模块","description":"整体处理"}]},
        {"id":"note","header":"补充","question":"补充要求","allow_other":true,"options":null}
    ]})).unwrap()
}

#[test]
fn native_form_routes_full_question_set_and_pauses_the_first_answer_until_resume() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let id = ask(&mut owner, &harness, "worker", form());
    let question = &owner.state().unwrap().questions[&id];
    assert!(question.task_id.is_some() && question.run_id.is_some() && question.revision.is_some());
    let message = owner.conversation.message(&id).unwrap();
    assert_eq!(message.recipient.as_deref(), Some("main"));
    assert!(message.text.contains("保持其他模块原样"));
    let first = r#"{"scope":["当前模块"],"note":["保留既有行为"]}"#;
    let late = r#"{"scope":["所有模块"],"note":["迟到意见"]}"#;
    for text in [
        r#"{"scope":["当前模块"]}"#,
        r#"{"scope":["不存在"],"note":["x"]}"#,
        r#"{"scope":["当前模块"],"note":["x"],"extra":["x"]}"#,
        r#"{"scope":["当前模块","所有模块"],"note":["x"]}"#,
        r#"{"scope":["当前模块"],"scope":["所有模块"],"note":["x"]}"#,
    ] {
        assert_eq!(
            owner.answer("invalid-form", &id, text, None),
            Err(CollaborationError::InvalidInput)
        );
    }
    owner
        .control("pause-form", owner.state().unwrap().version, "pause")
        .unwrap();
    owner.answer("user-form", &id, first, None).unwrap();
    owner
        .answer("coordinator-late-form", &id, late, Some("main"))
        .unwrap();
    tick(&mut owner, 2);
    assert!(harness.peer("worker").lock().unwrap().questions.is_empty());
    assert_eq!(
        owner.state().unwrap().questions[&id].answer.as_deref(),
        Some(first)
    );
    owner
        .control("resume-form", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(
        harness.peer("worker").lock().unwrap().questions,
        [("native-question".into(), form().answer(first).unwrap())]
    );
    assert!(!owner.state().unwrap().questions[&id].answers[1].effective);
    owner.shutdown().unwrap();
}

#[test]
fn native_form_coordinator_answer_uses_existing_lab_answer_tool() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let id = ask(&mut owner, &harness, "worker", form());
    let text = r#"{"scope":["当前模块"],"note":["检查边界"]}"#;
    let result = tool(
        &mut owner,
        &harness,
        "main",
        86,
        "lab_answer",
        json!({"id":id,"text":text}),
    );
    assert_eq!(result["effective"], true);
    assert_eq!(
        harness.peer("worker").lock().unwrap().questions,
        [("native-question".into(), form().answer(text).unwrap())]
    );
    owner.shutdown().unwrap();
}

#[test]
fn native_question_waits_even_in_automatic_and_first_answer_resumes_only_original_turn() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let id = ask(&mut owner, &harness, "main", choices());
    let peer = harness.peer("main");
    let before = owner.state().unwrap().authorization.used_turns;
    assert_eq!(owner.pending_questions().unwrap().len(), 1);
    assert!(owner.state().unwrap().approvals.is_empty());
    tick(&mut owner, 3);
    assert!(peer.lock().unwrap().questions.is_empty());
    assert!(peer.lock().unwrap().permissions.is_empty());
    assert_eq!(
        owner.answer("self", &id, "1. 重试 — 同一任务", Some("main")),
        Err(CollaborationError::Forbidden)
    );
    assert_eq!(
        owner.answer("bad", &id, "yes", None),
        Err(CollaborationError::InvalidInput)
    );
    owner
        .answer("human", &id, "2. 不重试 — 如实结束", None)
        .unwrap();
    owner
        .answer("human", &id, "2. 不重试 — 如实结束", None)
        .unwrap();
    owner
        .answer("late", &id, "1. 重试 — 同一任务", None)
        .unwrap();
    assert_eq!(
        peer.lock().unwrap().questions,
        [("native-question".into(), Answer::Select(1))]
    );
    assert_eq!(
        owner.state().unwrap().questions[&id].answer.as_deref(),
        Some("2. 不重试 — 如实结束")
    );
    assert_eq!(owner.state().unwrap().questions[&id].answers.len(), 2);
    assert!(!owner.state().unwrap().questions[&id].answers[1].effective);
    assert_eq!(
        owner.state().unwrap().questions[&id]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        Delivery::Queued
    );
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 2001,
            turn_key: Some(turn.clone()),
            outcome: WriteOutcome::Written { bytes: 10 },
        });
    tick(&mut owner, 1);
    assert_eq!(
        owner.state().unwrap().questions[&id]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        Delivery::Written
    );
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Running
    );
    assert_eq!(owner.conversation.message("human").unwrap().recipient, None);
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::QuestionClosed {
            turn_key: turn,
            request_id: "native-question".into(),
        });
    tick(&mut owner, 1);
    assert_eq!(
        owner.state().unwrap().questions[&id]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        Delivery::Resolved
    );
    assert_eq!(owner.state().unwrap().authorization.used_turns, before);
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn native_answers_are_saved_while_paused_then_written_at_the_last_authorized_turn() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let id = ask(
        &mut owner,
        &harness,
        "main",
        Input::Input {
            placeholder: Some("1,3".into()),
        },
    );
    owner
        .control("pause-question", owner.state().unwrap().version, "pause")
        .unwrap();
    owner
        .conversation
        .decide("limit-last-turn", None, &"limit", |state| {
            state.authorization.max_turns = state.authorization.used_turns;
            Ok(())
        })
        .unwrap();
    owner.answer("empty-answer", &id, "", None).unwrap();
    tick(&mut owner, 2);
    assert!(harness.peer("main").lock().unwrap().questions.is_empty());
    assert_eq!(
        owner.state().unwrap().questions[&id]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        Delivery::Saved
    );
    owner
        .control("resume-question", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(
        harness.peer("main").lock().unwrap().questions,
        [("native-question".into(), Answer::Text(String::new()))]
    );
    owner.shutdown().unwrap();
}

#[test]
fn native_worker_question_uses_run_coordinator_and_preserves_user_first_answer() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let id = ask(&mut owner, &harness, "worker", choices());
    let prompt = owner.conversation.message(&id).unwrap();
    assert_eq!(prompt.recipient.as_deref(), Some("main"));
    assert_eq!(prompt.delivery, MessageDelivery::Queued);
    assert!(prompt.text.contains("2. 不重试"));
    assert_eq!(
        owner.answer(
            "wrong-coordinator",
            &id,
            "1. 重试 — 同一任务",
            Some("other")
        ),
        Err(CollaborationError::Forbidden)
    );
    owner
        .answer("worker-human", &id, "2. 不重试 — 如实结束", None)
        .unwrap();
    owner
        .answer("worker-late", &id, "1. 重试 — 同一任务", Some("main"))
        .unwrap();
    assert_eq!(
        harness.peer("worker").lock().unwrap().questions,
        [("native-question".into(), Answer::Select(1))]
    );
    assert_eq!(
        owner
            .conversation
            .message("worker-human-coordinator")
            .unwrap()
            .recipient
            .as_deref(),
        Some("main")
    );
    assert!(!owner.state().unwrap().questions[&id].answers[1].effective);
    owner.shutdown().unwrap();
}

#[test]
fn native_worker_question_can_be_answered_by_its_run_coordinator() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let id = ask(&mut owner, &harness, "worker", choices());
    let answer = tool(
        &mut owner,
        &harness,
        "main",
        77,
        "lab_answer",
        json!({"id":id,"text":"2. 不重试 — 如实结束"}),
    );
    assert_eq!(answer["effective"], true);
    assert_eq!(
        harness.peer("worker").lock().unwrap().questions,
        [("native-question".into(), Answer::Select(1))]
    );
    owner.shutdown().unwrap();
}

#[test]
fn coordinator_answer_to_a_paused_native_question_reports_saved_not_queued() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let id = ask(&mut owner, &harness, "worker", choices());
    owner
        .control(
            "pause-before-coordinator-answer",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    let receipt = tool(
        &mut owner,
        &harness,
        "main",
        88,
        "lab_answer",
        json!({"id":id,"text":"2. 不重试 — 如实结束"}),
    );
    assert_eq!(receipt["effective"], true);
    assert_eq!(receipt["state"], "answer_saved");
    assert!(harness.peer("worker").lock().unwrap().questions.is_empty());
    owner.shutdown().unwrap();
}

#[test]
fn explicit_native_cancellation_is_journaled_and_never_overwritten() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let id = ask(&mut owner, &harness, "main", choices());
    owner.cancel_question("cancel-dialog", &id).unwrap();
    owner.cancel_question("cancel-dialog", &id).unwrap();
    owner
        .answer("late-after-cancel", &id, "1. 重试 — 同一任务", None)
        .unwrap();
    assert_eq!(
        harness.peer("main").lock().unwrap().questions,
        [("native-question".into(), Answer::Cancel)]
    );
    assert!(
        owner.state().unwrap().questions[&id]
            .native
            .as_ref()
            .unwrap()
            .cancelled
    );
    assert_eq!(
        owner.answer("cancel-dialog", &id, "1. 重试 — 同一任务", None),
        Err(CollaborationError::IdempotencyConflict)
    );
    owner.shutdown().unwrap();
}

#[test]
fn scoped_or_project_stop_blocks_native_answers_even_if_interrupt_could_not_queue() {
    for (scope, fail) in [
        (ControlScope::Coordinator, false),
        (ControlScope::Coordinator, true),
        (ControlScope::Project, true),
    ] {
        let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
        let id = ask(&mut owner, &harness, "main", choices());
        let peer = harness.peer("main");
        peer.lock().unwrap().interrupt_failures = usize::from(fail);
        let result = owner.control_scoped(
            "stop-question",
            owner.state().unwrap().version,
            "stop",
            scope,
        );
        assert_eq!(
            result,
            if fail {
                Err(CollaborationError::Busy)
            } else {
                Ok(())
            }
        );
        owner
            .answer("late-stopped", &id, "1. 重试 — 同一任务", None)
            .unwrap();
        assert!(peer.lock().unwrap().questions.is_empty());
        assert!(owner.pending_questions().unwrap().is_empty());
        assert!(!owner.state().unwrap().questions[&id].answers[0].effective);
        owner.shutdown().unwrap();
    }
}

#[test]
fn native_enqueue_failure_is_retryable_but_uncertain_write_never_replays() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let id = ask(&mut owner, &harness, "main", choices());
    let peer = harness.peer("main");
    peer.lock().unwrap().question_failures = 1;
    assert_eq!(
        owner.answer("retry-answer", &id, "2. 不重试 — 如实结束", None),
        Err(CollaborationError::Busy)
    );
    assert_eq!(
        owner.state().unwrap().questions[&id]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        Delivery::NotQueued
    );
    tick(&mut owner, 2);
    assert!(peer.lock().unwrap().questions.is_empty());
    owner
        .answer("retry-answer", &id, "2. 不重试 — 如实结束", None)
        .unwrap();
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 2001,
            turn_key: Some(turn.clone()),
            outcome: WriteOutcome::Indeterminate {
                bytes_confirmed: 1,
                kind: std::io::ErrorKind::BrokenPipe,
            },
        });
    tick(&mut owner, 1);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(
        owner.state().unwrap().questions[&id]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        Delivery::Reconcile
    );
    owner
        .answer("retry-answer", &id, "2. 不重试 — 如实结束", None)
        .unwrap();
    assert_eq!(peer.lock().unwrap().questions.len(), 1);
    // A control receipt never rewrites the ordinary prompt's native receipt.
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Running
    );
    owner.shutdown().unwrap();
}

#[test]
fn native_question_is_invalidated_on_terminal_and_on_process_reopen() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let id = ask(&mut owner, &harness, "main", choices());
    let peer = harness.peer("main");
    peer.lock().unwrap().closed = true; // independently stopped after host loss
    drop(owner);
    let new_harness = Harness::default();
    let mut owner = fixture.owner(new_harness.clone());
    assert!(
        owner.state().unwrap().questions[&id]
            .closed_reason
            .is_some()
    );
    owner
        .answer("late-after-reopen", &id, "1. 重试 — 同一任务", None)
        .unwrap();
    assert!(!owner.state().unwrap().questions[&id].answers[0].effective);
    assert!(owner.pending_questions().unwrap().is_empty());
    owner.shutdown().unwrap();

    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let id = ask(&mut owner, &harness, "main", choices());
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    owner
        .answer("late-after-terminal", &id, "1. 重试 — 同一任务", None)
        .unwrap();
    assert!(harness.peer("main").lock().unwrap().questions.is_empty());
    assert!(
        owner.state().unwrap().questions[&id]
            .closed_reason
            .is_some()
    );
    owner.shutdown().unwrap();
}

#[test]
fn unsupported_native_question_closes_owned_process_without_fabricating_an_answer() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::QuestionUnsupported {
            turn_key: turn.clone(),
        });
    tick(&mut owner, 1);
    assert!(peer.lock().unwrap().closed);
    assert!(peer.lock().unwrap().questions.is_empty());
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Reconcile
    );
    assert!(owner.pending_questions().unwrap().is_empty());
    owner.shutdown().unwrap();
}

#[test]
fn cancelled_or_paused_task_never_receives_a_late_native_answer() {
    for cancel in [true, false] {
        let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
        let task = dispatch(&mut owner, &harness);
        tick(&mut owner, 3);
        let id = ask(&mut owner, &harness, "worker", choices());
        let task = TaskId::new(task).unwrap();
        let version = owner.application.task(&task).unwrap().version;
        owner
            .application
            .execute(
                "user-token",
                prismlab_application::CommandRequest {
                    id: "task-control".into(),
                    task_id: task,
                    expected_version: Some(version),
                    command: if cancel {
                        prismlab_application::Command::Cancel {
                            reason: "stop task".into(),
                        }
                    } else {
                        prismlab_application::Command::Pause {
                            reason: "hold task".into(),
                        }
                    },
                },
            )
            .unwrap();
        owner
            .answer("late-task-control", &id, "1. 重试 — 同一任务", None)
            .unwrap();
        assert!(harness.peer("worker").lock().unwrap().questions.is_empty());
        assert!(owner.pending_questions().unwrap().is_empty());
        assert!(!owner.state().unwrap().questions[&id].answers[0].effective);
        owner.shutdown().unwrap();
    }
}

#[test]
fn native_question_on_r1_remains_answerable_while_authorized_r2_waits_for_turn_boundary() {
    for question_before_revision in [true, false] {
        let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
        let task = dispatch(&mut owner, &harness);
        tick(&mut owner, 3);
        let peer = harness.peer("worker");
        let context = peer.lock().unwrap().context.clone().unwrap();
        let original_turn = peer.lock().unwrap().turns[0].0.clone();
        let question =
            question_before_revision.then(|| ask(&mut owner, &harness, "worker", choices()));
        let mut requirements: prismlab_application::Requirements =
            serde_json::from_value(requirement()).unwrap();
        requirements.goal = "r2 new authorized work".into();
        user_task_command(
            &mut owner,
            "revise-during-question",
            &task,
            prismlab_application::Command::Revise {
                revision: 1,
                requirements,
                reason: "User updates the pending work".into(),
            },
        );
        let current = owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap();
        let run = current.task.runs()[0].id.as_str().to_owned();
        owner
            .deliver_revision(
                "r2-authorization",
                TaskRevisionRequest {
                    task_id: task.clone(),
                    expected_version: current.version,
                    revision: 2,
                    run_id: run.clone(),
                    reason: "Authorize r2 after the running turn".into(),
                },
            )
            .unwrap();
        let question = question.unwrap_or_else(|| ask(&mut owner, &harness, "worker", choices()));
        tick(&mut owner, 2);
        assert!(
            owner
                .pending_questions()
                .unwrap()
                .iter()
                .any(|q| q.id == question)
        );
        assert_eq!(
            owner.state().unwrap().questions[&question].revision,
            Some(1)
        );
        assert_eq!(peer.lock().unwrap().turns.len(), 1);
        owner
            .answer("r1-decision", &question, "2. 不重试 — 如实结束", None)
            .unwrap();
        assert_eq!(
            peer.lock().unwrap().questions,
            [("native-question".into(), Answer::Select(1))]
        );
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 3);
        let worker = harness.peer("worker");
        assert_eq!(
            worker.lock().unwrap().context.as_ref().unwrap().session_id,
            context.session_id
        );
        assert_eq!(worker.lock().unwrap().turns.len(), 2);
        assert!(
            worker.lock().unwrap().turns[1]
                .1
                .contains("r2 new authorized work")
        );
        assert_eq!(
            owner.conversation.turn(&original_turn).unwrap().revision,
            Some(1)
        );
        assert_eq!(
            tool(
                &mut owner,
                &harness,
                "worker",
                92,
                "lab_adopt_revision",
                json!({"revision":2})
            )["adopted"],
            true
        );
        let task = owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task;
        assert_eq!(task.runs().len(), 1);
        assert_eq!(task.runs()[0].id.as_str(), run);
        assert_eq!(
            task.runs()[0]
                .adopted_revisions
                .iter()
                .map(|r| r.get())
                .collect::<Vec<_>>(),
            [2]
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn a_stop_with_an_unqueued_dialog_cancellation_uses_bounded_close_not_a_stuck_question() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let id = ask(&mut owner, &harness, "worker", choices());
    let peer = harness.peer("worker");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let run = owner.state().unwrap().questions[&id]
        .run_id
        .clone()
        .unwrap();
    peer.lock().unwrap().interrupt_cancel_failure = true;
    let expected = owner.state().unwrap().version;
    let scope = ControlScope::Run {
        task_id: task,
        run_id: run,
    };
    assert_eq!(
        owner.control_scoped("partial-stop", expected, "stop", scope.clone()),
        Err(CollaborationError::Busy)
    );
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Running
    );
    tick(&mut owner, 2);
    assert!(peer.lock().unwrap().closed);
    assert!(peer.lock().unwrap().questions.is_empty());
    assert!(!harness.peer("main").lock().unwrap().closed);
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Reconcile
    );
    assert!(owner.pending_questions().unwrap().is_empty());
    // Original stop remains retryable/idempotent after the managed close.
    owner
        .control_scoped("partial-stop", expected, "stop", scope)
        .unwrap();
    owner.shutdown().unwrap();
}

#[test]
fn native_answer_write_receipts_do_not_collide_when_a_resumed_attempt_reuses_write_ids() {
    let (fixture, first_harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let first_question = ask(&mut owner, &first_harness, "main", choices());
    let first_peer = first_harness.peer("main");
    let first_context = first_peer.lock().unwrap().context.clone().unwrap();
    owner
        .answer(
            "first-process-answer",
            &first_question,
            "1. 重试 — 同一任务",
            None,
        )
        .unwrap();
    let first_turn = first_peer.lock().unwrap().turns[0].0.clone();
    first_peer
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 2001,
            turn_key: Some(first_turn),
            outcome: WriteOutcome::Written { bytes: 11 },
        });
    tick(&mut owner, 1);
    first_harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    owner.shutdown().unwrap();
    drop(owner);

    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 2);
    owner
        .control(
            "resume-for-next-question",
            owner.state().unwrap().version,
            "resume",
        )
        .unwrap();
    owner
        .send(
            "second-process-prompt",
            owner.state().unwrap().version,
            "Ask a new question in the restored conversation",
        )
        .unwrap();
    tick(&mut owner, 3);
    let second_question = ask(&mut owner, &harness, "main", choices());
    let peer = harness.peer("main");
    let context = peer.lock().unwrap().context.clone().unwrap();
    assert_eq!(context.session_id, first_context.session_id);
    assert_ne!(context.attempt_id, first_context.attempt_id);
    owner
        .answer(
            "second-process-answer",
            &second_question,
            "2. 不重试 — 如实结束",
            None,
        )
        .unwrap();
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 2001,
            turn_key: Some(turn.clone()),
            outcome: WriteOutcome::Written { bytes: 12 },
        });
    tick(&mut owner, 1);
    let state = owner.state().unwrap();
    assert_eq!(
        state.questions[&first_question]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        Delivery::Written
    );
    assert_eq!(
        state.questions[&second_question]
            .native
            .as_ref()
            .unwrap()
            .response_delivery,
        Delivery::Written
    );
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Running
    );
    assert_eq!(state.control, LabControl::Active);
    assert_eq!(peer.lock().unwrap().questions.len(), 1);
    owner.shutdown().unwrap();
}
