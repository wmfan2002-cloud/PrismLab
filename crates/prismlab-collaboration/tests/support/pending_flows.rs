//! Task control must not let an undeliverable queue prefix starve other
//! inputs. Native turns and feedback are synthetic; scheduling is real.

use super::*;
use prismlab_application::Command;

fn blocked_task(owner: &mut ProjectController, task: &str, control: Command) {
    let mut requirements = requirement();
    requirements["goal"] = json!(format!("blocked {task} work"));
    user_task_command(
        owner,
        &format!("create-{task}"),
        task,
        Command::Create {
            coordinator: Some("main".into()),
            requirements: serde_json::from_value(requirements).unwrap(),
        },
    );
    user_task_command(owner, &format!("block-{task}"), task, control);
}

fn queued_material(owner: &mut ProjectController, task: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| {
            let id = format!("{task}-material-{index:03}");
            owner
                .conversation
                .append(ChatMessage {
                    id: id.clone(),
                    sequence: 0,
                    author: MessageAuthor::Lab,
                    instance_id: None,
                    task_id: Some(task.into()),
                    run_id: None,
                    kind: MessageKind::Status,
                    text: format!("Returned material {index}"),
                    delivery: MessageDelivery::Queued,
                    turn_id: None,
                    recipient: Some("main".into()),
                    source_outbox: None,
                    target_run: None,
                })
                .unwrap();
            id
        })
        .collect()
}

fn assert_queued(owner: &ProjectController, ids: &[String]) {
    for id in ids {
        let message = owner.conversation.message(id).unwrap();
        assert_eq!(message.delivery, MessageDelivery::Queued, "{id}");
        assert_eq!(message.turn_id, None, "{id}");
    }
}

fn main_turns(harness: &Harness) -> Vec<(String, String)> {
    harness.peer("main").lock().unwrap().turns.clone()
}

#[test]
fn paused_backlog_preserves_messages_without_starving_questions_or_automatic_user_input() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    blocked_task(
        &mut owner,
        "paused",
        Command::Pause {
            reason: "Wait for user material".into(),
        },
    );
    let paused = queued_material(&mut owner, "paused", 270);
    blocked_task(
        &mut owner,
        "cancelled",
        Command::Cancel {
            reason: "No longer needed".into(),
        },
    );
    let cancelled = queued_material(&mut owner, "cancelled", 1);
    // A different, active Task reports after the entire blocked prefix.
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let question = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_question",
        json!({"question":"QUESTION-AFTER-PAUSED-PREFIX"}),
    );
    let question_id = question["question_id"].as_str().unwrap();
    assert_eq!(
        owner.conversation.message(question_id).unwrap().task_id,
        Some(task)
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let turns = main_turns(&harness);
    assert_eq!(
        turns.len(),
        2,
        "an active Task question must reach the coordinator"
    );
    assert!(turns[1].1.contains("QUESTION-AFTER-PAUSED-PREFIX"));
    assert_eq!(
        owner.conversation.message(question_id).unwrap().delivery,
        MessageDelivery::Accepted
    );
    assert_queued(&owner, &paused);
    assert_queued(&owner, &cancelled);
    // Repeated ticks neither resend this question nor consume paused input.
    tick(&mut owner, 3);
    assert_eq!(main_turns(&harness).len(), 2);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    assert_eq!(main_turns(&harness).len(), 2);
    owner
        .send(
            "user-after-paused",
            owner.state().unwrap().version,
            "AUTOMATIC-USER-AFTER-PAUSED-PREFIX",
        )
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(main_turns(&harness).len(), 3);
    assert!(
        main_turns(&harness)[2]
            .1
            .contains("AUTOMATIC-USER-AFTER-PAUSED-PREFIX")
    );
    assert_queued(&owner, &paused);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    // Resuming the Task starts from its oldest retained message, not the
    // cursor used to find another Task's input. Each bounded batch is unique.
    user_task_command(&mut owner, "resume-paused", "paused", Command::Resume);
    tick(&mut owner, 2);
    for (index, expected) in paused.chunks(16).enumerate() {
        let turns = main_turns(&harness);
        assert_eq!(turns.len(), index + 4);
        let turn = owner.conversation.turn(&turns.last().unwrap().0).unwrap();
        assert_eq!(turn.messages, expected);
        tick(&mut owner, 2);
        assert_eq!(main_turns(&harness).len(), turns.len());
        harness.finish("main", ChannelTurnOutcome::Completed);
        tick(&mut owner, 2);
    }
    assert_eq!(main_turns(&harness).len(), 20);
    for id in &paused {
        assert_eq!(
            owner.conversation.message(id).unwrap().delivery,
            MessageDelivery::Processed
        );
    }
    assert_eq!(
        owner.conversation.message(question_id).unwrap().delivery,
        MessageDelivery::Processed
    );
    assert_queued(&owner, &cancelled);
    owner.shutdown().unwrap();
}

#[test]
fn paused_slot_does_not_hide_actionable_input_after_255_progress_records() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    blocked_task(
        &mut owner,
        "paused",
        Command::Pause {
            reason: "Wait".into(),
        },
    );
    let paused = queued_material(&mut owner, "paused", 1);
    dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let initial = owner.conversation.pending_for("main", None, 256).unwrap();
    assert_eq!(initial[0].id, paused[0]);
    let progress_count = initial.iter().filter(|m| m.source_outbox.is_some()).count();
    assert_eq!(progress_count, 2, "delivery and start are progress");
    for index in progress_count..255 {
        let adopted = tool(
            &mut owner,
            &harness,
            "worker",
            1000 + index as i64,
            "lab_adopt_revision",
            json!({"revision":1}),
        );
        assert_eq!(adopted["adopted"], true);
    }
    tick(&mut owner, 2);
    let prefix = owner.conversation.pending_for("main", None, 256).unwrap();
    assert_eq!(prefix.len(), 256);
    assert!(prefix[1..].iter().all(|m| m.source_outbox.is_some()));
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    assert_eq!(
        main_turns(&harness).len(),
        1,
        "255 progress records alone still wait"
    );
    let question = tool(
        &mut owner,
        &harness,
        "worker",
        2000,
        "lab_question",
        json!({"question":"QUESTION-BEHIND-PROGRESS"}),
    );
    tick(&mut owner, 3);
    let turns = main_turns(&harness);
    assert_eq!(
        turns.len(),
        2,
        "fill the eligible window beyond the paused slot"
    );
    let turn = owner.conversation.turn(&turns[1].0).unwrap();
    assert_eq!(
        turn.messages.len(),
        33,
        "32 progress records plus the question"
    );
    assert_eq!(
        turn.messages.last().unwrap(),
        question["question_id"].as_str().unwrap()
    );
    assert!(turns[1].1.contains("QUESTION-BEHIND-PROGRESS"));
    assert!(turns[1].1.contains("\n\nProgress records"));
    assert_queued(&owner, &paused);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    assert_eq!(
        main_turns(&harness).len(),
        2,
        "remaining progress is not a new wakeup"
    );
    owner.shutdown().unwrap();
}

#[test]
fn fine_direct_input_keeps_priority_then_feedback_bypasses_the_paused_prefix() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Fine,
    );
    owner
        .send("initial-user", owner.state().unwrap().version, "Work")
        .unwrap();
    tick(&mut owner, 3);
    blocked_task(
        &mut owner,
        "paused",
        Command::Pause {
            reason: "Wait".into(),
        },
    );
    let paused = queued_material(&mut owner, "paused", 270);
    dispatch_fine(&mut owner, &harness);
    tick(&mut owner, 3);
    let question = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_question",
        json!({"question":"FINE-QUESTION-AFTER-PAUSED"}),
    );
    let question_id = question["question_id"].as_str().unwrap();
    owner
        .send(
            "direct-user",
            owner.state().unwrap().version,
            "DIRECT-INTENT-FIRST",
        )
        .unwrap();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let direct = harness.peer("main");
    let direct = direct.lock().unwrap();
    assert!(!direct.context.as_ref().unwrap().summary_only);
    assert_eq!(direct.turns.len(), 2);
    let turn_id = direct.turns[1].0.clone();
    let turn = owner.conversation.turn(&turn_id).unwrap();
    assert!(!turn.summary_only);
    assert!(turn.messages.iter().any(|id| id == "direct-user"));
    assert!(turn.messages.iter().any(|id| id == question_id));
    assert!(direct.turns[1].1.contains("DIRECT-INTENT-FIRST"));
    assert!(direct.turns[1].1.contains("FINE-QUESTION-AFTER-PAUSED"));
    assert_eq!(
        owner.conversation.message(question_id).unwrap().delivery,
        MessageDelivery::Accepted
    );
    assert_queued(&owner, &paused);
    drop(direct);
    owner.shutdown().unwrap();
}
