//! R4 (2026-10-24) fixes: which returned material wakes the coordinator
//! (F2), how stopped and failed turns label their inputs (F5, F6), what still
//! blocks a roster edit (F7) and listing visible Tasks (F1). All native output
//! is synthetic.

use super::*;
use prismlab_application::Command;

const PROGRESS: &str = "\n\nProgress records";

fn main_turns(harness: &Harness) -> Vec<(String, String)> {
    harness.peer("main").lock().unwrap().turns.clone()
}

/// Lab copies of executor feedback whose recorded command names `kind`.
fn feedback(owner: &ProjectController, kind: &str) -> Vec<ChatMessage> {
    owner
        .conversation
        .messages(None, None, 256)
        .unwrap()
        .items
        .into_iter()
        .filter(|m| {
            m.author == MessageAuthor::Lab && m.source_outbox.is_some() && m.text.contains(kind)
        })
        .collect()
}

fn submit(owner: &mut ProjectController, harness: &Harness, id: i64) -> Value {
    let submitted = tool(
        owner,
        harness,
        "worker",
        id,
        "lab_submit",
        json!({"adopted_revision":1,"summary":"finished","artifacts":["result.txt"],"checks":["synthetic check"],"remaining_work":[]}),
    );
    assert_eq!(submitted["applied"], true, "{submitted}");
    submitted
}

fn assignment(owner: &ProjectController, task: &str) -> ChatMessage {
    owner
        .conversation
        .messages(None, Some(task), 256)
        .unwrap()
        .items
        .into_iter()
        .find(|m| m.id.ends_with("-assignment"))
        .unwrap()
}

/// The executor roster changes; coordinator and mode stay the same.
fn change_roster(owner: &mut ProjectController, command: &str) -> Result<(), CollaborationError> {
    owner.select_coordinator(
        command,
        owner.state().unwrap().version,
        "main",
        vec![],
        ControlMode::Automatic,
    )
}

#[test]
fn progress_only_records_wait_and_travel_with_the_next_input_that_needs_the_coordinator() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let task = dispatch(&mut owner, &harness);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    // Delivery and start are saved and shown (Run facts, feedback copies)
    // but start no coordinator turn.
    let run = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .clone();
    assert!(run.delivered && run.started);
    for kind in ["\"Delivery\"", "\"Started\""] {
        let records = feedback(&owner, kind);
        assert_eq!(records.len(), 1, "{kind}");
        assert_eq!(records[0].delivery, MessageDelivery::Queued, "{kind}");
    }
    assert_eq!(main_turns(&harness).len(), 1);
    // Queued progress is not unfinished coordinator input.
    assert_eq!(owner.roster_lock_reason().unwrap(), None);
    // Adopting the delivered revision is progress as well.
    let adopted = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_adopt_revision",
        json!({"revision":1}),
    );
    assert_eq!(adopted["adopted"], true);
    tick(&mut owner, 3);
    assert!(!feedback(&owner, "\"Adoption\"").is_empty());
    assert_eq!(main_turns(&harness).len(), 1);
    // The formal submission wakes the coordinator once, with the summary.
    submit(&mut owner, &harness, 2);
    tick(&mut owner, 2);
    let turns = main_turns(&harness);
    assert_eq!(turns.len(), 2);
    let (inputs, progress) = turns[1].1.split_once(PROGRESS).unwrap();
    assert!(inputs.contains("Lab return card:") && inputs.contains("kind=submitted"));
    for kind in ["\"Delivery\"", "\"Started\"", "\"Adoption\""] {
        assert!(!inputs.contains(kind), "{kind} is not repeated in full");
    }
    for note in [
        "native input receipt recorded",
        "native execution start observed",
        "executor reported adopting the delivered revision",
    ] {
        assert!(progress.contains(note), "{note}: {progress}");
    }
    // Attached records are delivered with that turn, not dropped.
    for record in feedback(&owner, "\"Delivery\"")
        .into_iter()
        .chain(feedback(&owner, "\"Started\""))
    {
        assert_eq!(record.delivery, MessageDelivery::Accepted);
        assert_eq!(record.turn_id.as_deref(), Some(turns[1].0.as_str()));
    }
    // A normal exit after the submission arrives later: still no new turn.
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    harness.finish("worker", ChannelTurnOutcome::Completed);
    harness
        .peer("worker")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 3);
    let exits = feedback(&owner, "\"Exited\"");
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].delivery, MessageDelivery::Queued);
    assert_eq!(main_turns(&harness).len(), 2);
    assert_eq!(owner.roster_lock_reason().unwrap(), None);
    // It travels with the next input that needs the coordinator.
    owner
        .send(
            "next-user",
            owner.state().unwrap().version,
            "NEXT-USER-QUESTION",
        )
        .unwrap();
    tick(&mut owner, 2);
    let turns = main_turns(&harness);
    assert_eq!(turns.len(), 3);
    let (inputs, progress) = turns[2].1.split_once(PROGRESS).unwrap();
    assert!(inputs.contains("NEXT-USER-QUESTION"));
    assert!(progress.contains("process exited normally after this Run's formal submission"));
    assert!(progress.contains(&exits[0].id));
    owner.shutdown().unwrap();
}

#[test]
fn a_failed_turn_without_submission_wakes_and_keeps_its_delivered_input_labelled_delivered() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let task = dispatch(&mut owner, &harness);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    assert_eq!(
        assignment(&owner, &task).delivery,
        MessageDelivery::Accepted
    );
    assert_eq!(main_turns(&harness).len(), 1);
    // The executor's turn fails (e.g. model unavailable); its process then
    // exits without a submission. That needs the coordinator.
    harness.finish("worker", ChannelTurnOutcome::Failed);
    tick(&mut owner, 3);
    let turns = main_turns(&harness);
    assert_eq!(turns.len(), 2);
    let head = turns[1].1.split(PROGRESS).next().unwrap();
    assert!(head.contains("Lab return card:") && head.contains("kind=failed_exit"));
    // F6: the dispatch input was confirmed by the native, so the failed turn
    // does not turn it into a failed delivery; the turn carries the failure.
    let message = assignment(&owner, &task);
    assert_eq!(message.delivery, MessageDelivery::Processed);
    let run = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .id
        .as_str()
        .to_owned();
    let failed = owner
        .conversation
        .latest_run_turn(&task, &run)
        .unwrap()
        .unwrap();
    assert_eq!(failed.state, TurnState::Failed);
    assert_eq!(Some(failed.id.as_str()), message.turn_id.as_deref());
    // F7: the coordinator is still handling the returned exit.
    assert!(owner.roster_lock_reason().unwrap().is_some());
    assert_eq!(
        change_roster(&mut owner, "roster-early"),
        Err(CollaborationError::CoordinatorLocked)
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    // Once the coordinator turn ends, an unfinished task no longer locks switching.
    assert_eq!(owner.coordinator_lock_reason().unwrap(), None);
    assert_eq!(owner.roster_lock_reason().unwrap(), None);
    let session = owner.state().unwrap().coordinator.unwrap().session_id;
    change_roster(&mut owner, "roster-after-failure").unwrap();
    let state = owner.state().unwrap();
    assert!(state.executor_ids.is_empty());
    assert_eq!(state.coordinator.unwrap().session_id, session);
    owner
        .configure_without_coordinator(
            "no-coordinator",
            owner.state().unwrap().version,
            vec![],
            ControlMode::Automatic,
        )
        .unwrap();
    assert!(owner.state().unwrap().coordinator.is_none());
    // The same facts after a restart.
    owner.shutdown().unwrap();
    drop(owner);
    let owner = fixture.owner(harness.clone());
    assert_eq!(
        assignment(&owner, &task).delivery,
        MessageDelivery::Processed
    );
    assert_eq!(
        owner
            .conversation
            .latest_run_turn(&task, &run)
            .unwrap()
            .unwrap()
            .state,
        TurnState::Failed
    );
    assert_eq!(owner.roster_lock_reason().unwrap(), None);
}

#[test]
fn a_failed_or_unsubmitted_exit_is_not_progress_even_after_earlier_records() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    dispatch(&mut owner, &harness);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    submit(&mut owner, &harness, 1);
    tick(&mut owner, 2);
    assert_eq!(main_turns(&harness).len(), 2);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    // The turn completes, but the process then fails after the submission.
    let worker = harness.peer("worker");
    {
        let mut peer = worker.lock().unwrap();
        let turn = peer.turns.last().unwrap().0.clone();
        peer.closed = true;
        peer.events.extend([
            ChannelEvent::TurnEnded {
                turn_key: turn,
                outcome: ChannelTurnOutcome::Completed,
                usage: None,
            },
            ChannelEvent::ProcessExited(ProcessExit {
                success: false,
                code: Some(1),
            }),
        ]);
    }
    tick(&mut owner, 3);
    let turns = main_turns(&harness);
    assert_eq!(turns.len(), 3, "a failed exit needs the coordinator");
    let head = turns[2].1.split(PROGRESS).next().unwrap();
    assert!(head.contains("Lab return card:") && head.contains("kind=failed_exit"));
    owner.shutdown().unwrap();
}

#[test]
fn paused_projects_wake_nobody_and_resume_delivers_one_batch() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    dispatch(&mut owner, &harness);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    submit(&mut owner, &harness, 1);
    harness.finish("worker", ChannelTurnOutcome::Completed);
    harness
        .peer("worker")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 4);
    assert_eq!(main_turns(&harness).len(), 1);
    for kind in ["\"Delivery\"", "\"Started\"", "\"Submitted\"", "\"Exited\""] {
        let records = feedback(&owner, kind);
        assert_eq!(records.len(), 1, "{kind}");
        assert_eq!(records[0].delivery, MessageDelivery::Queued, "{kind}");
    }
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 2);
    let turns = main_turns(&harness);
    assert_eq!(turns.len(), 2);
    assert!(turns[1].1.contains("Lab return card:") && turns[1].1.contains("kind=submitted"));
    owner.shutdown().unwrap();
}

#[test]
fn feedback_arriving_during_a_coordinator_turn_joins_one_next_turn() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    dispatch(&mut owner, &harness);
    // The coordinator's dispatching turn is still running.
    tick(&mut owner, 3);
    tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_send_message",
        json!({"recipient":"main","text":"MERGED-PEER-NOTE"}),
    );
    submit(&mut owner, &harness, 2);
    tick(&mut owner, 3);
    assert_eq!(main_turns(&harness).len(), 1);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let turns = main_turns(&harness);
    assert_eq!(turns.len(), 2);
    assert!(
        turns[1].1.contains("MERGED-PEER-NOTE")
            && turns[1].1.contains("Lab return card:")
            && turns[1].1.contains("kind=submitted")
    );
    owner.shutdown().unwrap();
}

#[test]
fn a_stopped_turn_is_interrupted_its_input_stays_delivered_and_the_roster_unlocks() {
    let (_fixture, _harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    assert_eq!(
        owner.conversation.message("first-user").unwrap().delivery,
        MessageDelivery::Accepted
    );
    owner
        .control_scoped(
            "stop-main",
            owner.state().unwrap().version,
            "stop",
            ControlScope::Coordinator,
        )
        .unwrap();
    tick(&mut owner, 2);
    let message = owner.conversation.message("first-user").unwrap();
    let turn = owner
        .conversation
        .turn(message.turn_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(turn.state, TurnState::Interrupted);
    assert_eq!(message.delivery, MessageDelivery::Processed);
    assert_eq!(owner.roster_lock_reason().unwrap(), None);
    assert_eq!(owner.coordinator_lock_reason().unwrap(), None);
    change_roster(&mut owner, "roster-after-stop").unwrap();
    assert!(owner.state().unwrap().executor_ids.is_empty());
    owner.shutdown().unwrap();
}

#[test]
fn an_input_never_confirmed_ends_as_a_failed_delivery_that_blocks_nothing() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    owner
        .send("unconfirmed", owner.state().unwrap().version, "second")
        .unwrap();
    tick(&mut owner, 1);
    // The native rejects the input before confirming it.
    let main = harness.peer("main");
    {
        let mut peer = main.lock().unwrap();
        let turn = peer.turns.last().unwrap().0.clone();
        peer.events.retain(|event| {
            !matches!(
                event,
                ChannelEvent::InputAccepted { .. } | ChannelEvent::TurnStarted { .. }
            )
        });
        peer.events.push_back(ChannelEvent::TurnEnded {
            turn_key: turn,
            outcome: ChannelTurnOutcome::Failed,
            usage: None,
        });
    }
    tick(&mut owner, 2);
    assert_eq!(
        owner.conversation.message("unconfirmed").unwrap().delivery,
        MessageDelivery::Failed
    );
    assert_eq!(owner.roster_lock_reason().unwrap(), None);
    change_roster(&mut owner, "roster-after-unconfirmed").unwrap();
    owner.shutdown().unwrap();
}

#[test]
fn input_still_waiting_for_the_coordinator_keeps_the_roster_locked_with_a_reason() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    owner
        .send("waiting", owner.state().unwrap().version, "queued input")
        .unwrap();
    assert_eq!(
        owner.roster_lock_reason().unwrap().as_deref(),
        Some("原主控仍有尚未处理的用户输入或反馈。")
    );
    assert_eq!(
        change_roster(&mut owner, "roster-while-queued"),
        Err(CollaborationError::CoordinatorLocked)
    );
    // Once the coordinator has processed it, the roster unlocks.
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 2);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    assert_eq!(owner.roster_lock_reason().unwrap(), None);
    owner.shutdown().unwrap();
}

#[test]
fn task_status_without_an_id_lists_only_visible_tasks_unfinished_first_and_bounded() {
    use prismlab_application::Requirements;
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let empty = tool(
        &mut owner,
        &harness,
        "main",
        40,
        "lab_task_status",
        json!({}),
    );
    assert_eq!(
        empty,
        json!({"tasks":[],"total":0,"matched":0,"next_offset":null,"truncated":false})
    );
    let task = dispatch(&mut owner, &harness);
    let requirements = |goal: &str| Requirements {
        goal: goal.into(),
        work_scope: "shared directory".into(),
        deliverables: vec!["result".into()],
        acceptance_criteria: vec!["verified".into()],
        fine_rules: None,
    };
    // A Task without this coordinator is not visible to it.
    user_task_command(
        &mut owner,
        "direct-create",
        "direct-task",
        Command::Create {
            coordinator: None,
            requirements: requirements("direct work"),
        },
    );
    // A finished Task is listed after the unfinished ones.
    user_task_command(
        &mut owner,
        "a-create",
        "a-cancelled",
        Command::Create {
            coordinator: Some("main".into()),
            requirements: requirements(&"长".repeat(300)),
        },
    );
    user_task_command(
        &mut owner,
        "a-cancel",
        "a-cancelled",
        Command::Cancel {
            reason: "not needed".into(),
        },
    );
    let listed = tool(
        &mut owner,
        &harness,
        "main",
        41,
        "lab_task_status",
        json!({}),
    );
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["truncated"], false);
    let first = &listed["tasks"][0];
    assert_eq!(first["task_id"], task);
    assert_eq!(first["title"], "test work");
    assert_eq!(first["revision"], 1);
    assert_eq!(first["executor_id"], "worker");
    assert!(first["run_id"].is_string() && first["version"].is_string());
    assert_eq!(first["pending_submission"], false);
    let cancelled = &listed["tasks"][1];
    assert_eq!(cancelled["task_id"], "a-cancelled");
    assert_eq!(cancelled["status"], "Cancelled");
    assert_eq!(cancelled["executor_id"], Value::Null);
    let title = cancelled["title"].as_str().unwrap();
    assert_eq!(title.chars().count(), 201);
    assert!(title.ends_with('…'));
    // The detail form is unchanged, and `instance_id` needs a Task.
    let detail = tool(
        &mut owner,
        &harness,
        "main",
        42,
        "lab_task_status",
        json!({"task_id":task}),
    );
    assert_eq!(detail["task_id"], task);
    assert!(detail["runs"].is_array());
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        43,
        "lab_task_status",
        json!({"instance_id":"worker"}),
    );
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        44,
        "lab_task_status",
        json!({"task_id":"direct-task"}),
    );
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        45,
        "lab_task_status",
        json!({"task_id":7}),
    );
    // Bounded: unfinished Tasks fill the list, the rest is counted.
    for index in 0..55 {
        user_task_command(
            &mut owner,
            &format!("bulk-create-{index}"),
            &format!("bulk-{index:02}"),
            Command::Create {
                coordinator: Some("main".into()),
                requirements: requirements("bulk"),
            },
        );
    }
    let bounded = tool(
        &mut owner,
        &harness,
        "main",
        46,
        "lab_task_status",
        json!({}),
    );
    assert_eq!(bounded["total"], 57);
    assert_eq!(bounded["truncated"], true);
    let tasks = bounded["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 50);
    assert!(tasks.iter().all(|task| task["status"] != "Cancelled"));
    // An executor sees only its own Task.
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let list = owner
        .bridge(
            &harness.token("worker"),
            json!({"jsonrpc":"2.0","id":"tools","method":"tools/list"}),
        )
        .unwrap()
        .unwrap();
    let status = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "lab_task_status")
        .unwrap()
        .clone();
    assert_eq!(status["inputSchema"]["required"], json!([]));
    let own = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_task_status",
        json!({}),
    );
    assert_eq!(own["total"], 1);
    assert_eq!(own["tasks"][0]["task_id"], task);
    assert_eq!(own["tasks"][0]["status"], "Running");
    let named = tool(
        &mut owner,
        &harness,
        "worker",
        2,
        "lab_task_status",
        json!({"task_id":task}),
    );
    assert_eq!(named, own);
    rejected_tool(
        &mut owner,
        &harness,
        "worker",
        3,
        "lab_task_status",
        json!({"task_id":"bulk-00"}),
    );
    rejected_tool(
        &mut owner,
        &harness,
        "worker",
        4,
        "lab_task_status",
        json!({"task_id":task,"instance_id":"worker"}),
    );
    owner.shutdown().unwrap();
}
