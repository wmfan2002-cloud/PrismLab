//! Ordinary Lab answers must survive both gaps between saving the decision
//! and saving its delivery messages. All native output is synthetic.

use super::*;

fn pending_question(owner: &mut ProjectController, harness: &Harness) -> String {
    dispatch(owner, harness);
    tick(owner, 3);
    let question = tool(
        owner,
        harness,
        "worker",
        90,
        "lab_question",
        json!({"question":"Which dataset?","dependent_work":"evaluation"}),
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(owner, 2);
    owner
        .control("hold-answers", owner.state().unwrap().version, "pause")
        .unwrap();
    question["question_id"].as_str().unwrap().into()
}

fn fail_projection(fixture: &Fixture, copy: bool) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch(if copy {
        "CREATE TRIGGER fail_answer BEFORE INSERT ON messages WHEN NEW.id='saved-answer-coordinator' BEGIN SELECT RAISE(ABORT,'answer copy failure'); END;"
    } else {
        "CREATE TRIGGER fail_answer BEFORE INSERT ON messages WHEN NEW.id='saved-answer' BEGIN SELECT RAISE(ABORT,'answer delivery failure'); END;"
    }).unwrap();
    db
}

#[test]
fn tick_repairs_each_answer_projection_gap_while_paused_without_reanswering() {
    for copy in [false, true] {
        let (fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
        let id = pending_question(&mut owner, &harness);
        let db = fail_projection(&fixture, copy);
        assert_eq!(
            owner.answer("saved-answer", &id, "dataset A", None),
            Err(CollaborationError::Storage)
        );
        assert_eq!(
            owner.state().unwrap().questions[&id].answer.as_deref(),
            Some("dataset A")
        );
        db.execute_batch("DROP TRIGGER fail_answer").unwrap();
        let before = harness.peer("worker").lock().unwrap().turns.len();
        let used = owner.state().unwrap().authorization.used_turns;
        tick(&mut owner, 2);
        let primary = owner.conversation.message("saved-answer").unwrap();
        let mirror = owner
            .conversation
            .message("saved-answer-coordinator")
            .unwrap();
        assert_eq!(primary.delivery, MessageDelivery::Queued);
        assert_eq!(primary.recipient.as_deref(), Some("worker"));
        assert_eq!(
            primary.target_run,
            owner.state().unwrap().questions[&id].run_id
        );
        assert_eq!(mirror.recipient.as_deref(), Some("main"));
        assert_eq!(mirror.delivery, MessageDelivery::Queued);
        assert_eq!(owner.state().unwrap().authorization.used_turns, used);
        assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), before);
        assert_eq!(owner.state().unwrap().questions[&id].answers.len(), 1);
        owner
            .answer("late-answer", &id, "dataset B", Some("main"))
            .unwrap();
        owner
            .control("resume-answers", owner.state().unwrap().version, "resume")
            .unwrap();
        tick(&mut owner, 3);
        assert_eq!(
            owner.state().unwrap().questions[&id].answer.as_deref(),
            Some("dataset A")
        );
        assert_eq!(
            owner.conversation.message("saved-answer").unwrap().delivery,
            MessageDelivery::Accepted
        );
        assert_eq!(
            owner.conversation.message("late-answer").unwrap().delivery,
            MessageDelivery::Processed
        );
        let peer = harness.peer("worker");
        assert_eq!(peer.lock().unwrap().turns.len(), before + 1);
        assert!(
            peer.lock()
                .unwrap()
                .turns
                .last()
                .unwrap()
                .1
                .contains("dataset A")
        );
        assert!(
            !peer
                .lock()
                .unwrap()
                .turns
                .last()
                .unwrap()
                .1
                .contains("dataset B")
        );
        tick(&mut owner, 2);
        assert_eq!(peer.lock().unwrap().turns.len(), before + 1);
        owner.shutdown().unwrap();
    }
}

#[test]
fn reopening_repairs_a_saved_coordinator_answer_without_starting_a_channel() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let id = pending_question(&mut owner, &harness);
    let db = fail_projection(&fixture, false);
    assert_eq!(
        owner.answer("saved-answer", &id, "dataset A", Some("main")),
        Err(CollaborationError::Storage)
    );
    db.execute_batch("DROP TRIGGER fail_answer").unwrap();
    drop(db);
    let attempts = harness.0.lock().unwrap().len();
    drop(owner);
    let mut owner = fixture.owner(harness.clone());
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(harness.0.lock().unwrap().len(), attempts);
    let primary = owner.conversation.message("saved-answer").unwrap();
    assert_eq!(primary.author, MessageAuthor::Coordinator);
    assert_eq!(primary.instance_id.as_deref(), Some("main"));
    assert_eq!(primary.delivery, MessageDelivery::Queued);
    assert!(matches!(
        owner.conversation.message("saved-answer-coordinator"),
        Err(CollaborationError::NotFound)
    ));
    tick(&mut owner, 2);
    assert_eq!(
        owner.conversation.message("saved-answer").unwrap().sequence,
        primary.sequence
    );
    assert_eq!(owner.state().unwrap().questions[&id].answers.len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn legacy_answers_recover_the_original_command_without_inventing_audit_entries() {
    for coordinator in [None, Some("main")] {
        let (fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
        let id = pending_question(&mut owner, &harness);
        let db = fail_projection(&fixture, false);
        assert_eq!(
            owner.answer("saved-answer", &id, "dataset A", coordinator),
            Err(CollaborationError::Storage)
        );
        db.execute_batch("DROP TRIGGER fail_answer").unwrap();
        let mut state = serde_json::to_value(owner.state().unwrap()).unwrap();
        state["questions"][&id]["answers"] = json!([]);
        state["questions"][&id]["answered_by"] = json!(
            coordinator
                .map(|id| format!("coordinator:{id}"))
                .unwrap_or_else(|| "user".into())
        );
        db.execute("UPDATE lab_state SET state=?1", [state.to_string()])
            .unwrap();
        drop(db);
        drop(owner);
        let mut owner = fixture.owner(harness.clone());
        let message = owner.conversation.message("saved-answer").unwrap();
        assert_eq!(message.instance_id.as_deref(), coordinator);
        assert_eq!(message.delivery, MessageDelivery::Queued);
        assert_eq!(message.text, "问题答复：dataset A");
        assert!(owner.state().unwrap().questions[&id].answers.is_empty());
        owner
            .answer("saved-answer", &id, "dataset A", coordinator)
            .unwrap();
        tick(&mut owner, 2);
        assert_eq!(
            owner.conversation.message("saved-answer").unwrap().sequence,
            message.sequence
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn repaired_answer_to_a_cancelled_run_stays_bound_to_that_run_and_never_wakes_it() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let id = pending_question(&mut owner, &harness);
    let question = owner.state().unwrap().questions[&id].clone();
    let task = TaskId::new(question.task_id.clone().unwrap()).unwrap();
    let db = fail_projection(&fixture, false);
    assert_eq!(
        owner.answer("saved-answer", &id, "dataset A", None),
        Err(CollaborationError::Storage)
    );
    db.execute_batch("DROP TRIGGER fail_answer").unwrap();
    let peer = harness.peer("worker");
    let turns = peer.lock().unwrap().turns.len();
    owner
        .application
        .execute(
            "user-token",
            prismlab_application::CommandRequest {
                id: "cancel-before-answer-repair".into(),
                expected_version: Some(owner.application.task(&task).unwrap().version),
                task_id: task,
                command: prismlab_application::Command::Cancel {
                    reason: "user cancelled".into(),
                },
            },
        )
        .unwrap();
    owner
        .control(
            "resume-cancelled-answer",
            owner.state().unwrap().version,
            "resume",
        )
        .unwrap();
    tick(&mut owner, 3);
    let message = owner.conversation.message("saved-answer").unwrap();
    assert_eq!(message.target_run, question.run_id);
    assert_eq!(message.delivery, MessageDelivery::Queued);
    assert_eq!(peer.lock().unwrap().turns.len(), turns);
    assert!(peer.lock().unwrap().closed);
    owner.shutdown().unwrap();
}

#[test]
fn maximum_length_answer_ids_keep_a_bounded_copy_and_reopen_after_partial_delivery() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let id = pending_question(&mut owner, &harness);
    let command = "a".repeat(512);
    owner.answer(&command, &id, "dataset A", None).unwrap();
    let primary = owner.conversation.message(&command).unwrap();
    let mirror_id = format!("answer-coordinator-{}", primary.sequence);
    let mirror = owner.conversation.message(&mirror_id).unwrap();
    assert_eq!(mirror.recipient.as_deref(), Some("main"));
    owner.answer(&command, &id, "dataset A", None).unwrap();
    assert_eq!(
        owner.conversation.message(&mirror_id).unwrap().sequence,
        mirror.sequence
    );
    drop(owner);
    // Reproduce the historical gap: decision and primary saved, but the old
    // suffix exceeded the message ID limit before the mirror could be saved.
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute("DELETE FROM messages WHERE id=?1", [&mirror_id])
        .unwrap();
    drop(db);
    let mut owner = fixture.owner(harness);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(
        owner
            .conversation
            .message(&mirror_id)
            .unwrap()
            .recipient
            .as_deref(),
        Some("main")
    );
    tick(&mut owner, 2);
    assert_eq!(owner.state().unwrap().questions[&id].answers.len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn legacy_winner_is_repaired_even_when_a_late_answer_has_an_audit_entry() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let id = pending_question(&mut owner, &harness);
    let db = fail_projection(&fixture, false);
    assert_eq!(
        owner.answer("saved-answer", &id, "dataset A", None),
        Err(CollaborationError::Storage)
    );
    db.execute_batch("DROP TRIGGER fail_answer").unwrap();
    let mut state = serde_json::to_value(owner.state().unwrap()).unwrap();
    state["questions"][&id]["answers"] = json!([]);
    db.execute("UPDATE lab_state SET state=?1", [state.to_string()])
        .unwrap();
    owner
        .answer("late-audit", &id, "dataset B", Some("main"))
        .unwrap();
    assert_eq!(owner.state().unwrap().questions[&id].answers.len(), 1);
    drop(db);
    drop(owner);
    let mut owner = fixture.owner(harness);
    assert_eq!(
        owner.conversation.message("saved-answer").unwrap().text,
        "问题答复：dataset A"
    );
    assert_eq!(
        owner
            .conversation
            .message("saved-answer-coordinator")
            .unwrap()
            .recipient
            .as_deref(),
        Some("main")
    );
    assert_eq!(
        owner.conversation.message("late-audit").unwrap().delivery,
        MessageDelivery::Processed
    );
    assert_eq!(owner.state().unwrap().questions[&id].answers.len(), 1);
    tick(&mut owner, 2);
    owner.shutdown().unwrap();
}

#[test]
fn conflicting_answer_message_is_preserved_and_does_not_prevent_opening() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let id = pending_question(&mut owner, &harness);
    let db = fail_projection(&fixture, false);
    assert_eq!(
        owner.answer("saved-answer", &id, "dataset A", None),
        Err(CollaborationError::Storage)
    );
    db.execute_batch("DROP TRIGGER fail_answer").unwrap();
    let saved = owner
        .conversation
        .append(ChatMessage {
            id: "saved-answer".into(),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Status,
            text: "Earlier independent record".into(),
            delivery: MessageDelivery::Processed,
            turn_id: None,
            recipient: None,
            source_outbox: None,
            target_run: None,
        })
        .unwrap();
    drop(db);
    drop(owner);
    let mut owner = fixture.owner(harness);
    let notice = format!("answer-conflict-{}", saved.sequence);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(
        owner.conversation.message("saved-answer").unwrap().text,
        saved.text
    );
    assert_eq!(
        owner.conversation.message(&notice).unwrap().delivery,
        MessageDelivery::Failed
    );
    assert!(
        owner
            .conversation
            .message(&notice)
            .unwrap()
            .text
            .contains("冲突")
    );
    assert_eq!(
        owner.state().unwrap().questions[&id].answer.as_deref(),
        Some("dataset A")
    );
    tick(&mut owner, 2);
    owner.shutdown().unwrap();
}
