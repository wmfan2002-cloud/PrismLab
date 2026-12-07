//! Phase-two display projections. These events are synthetic and never start
//! an external Agent or read a real Agent configuration.

use super::*;
use prismlab_host::{ChannelPlanStep, ChannelPlanStepStatus};

fn plan(turn: &str, text: &str, status: ChannelPlanStepStatus) -> ChannelEvent {
    ChannelEvent::PlanUpdated {
        turn_key: turn.into(),
        steps: vec![ChannelPlanStep {
            text: text.into(),
            status,
        }],
    }
}

fn reasoning(turn: &str, text: &str, delta: bool) -> ChannelEvent {
    ChannelEvent::Reasoning {
        turn_key: turn.into(),
        item_id: "thought".into(),
        text: text.into(),
        delta,
        completed: false,
    }
}

fn started(turn: &str) -> ChannelEvent {
    ChannelEvent::ToolObserved {
        turn_key: turn.into(),
        item_id: "tool".into(),
        name: "Bash".into(),
        completed: false,
        payload: json!({"type":"tool_use","input":{"command":"echo safe"}}),
        duration_ms: None,
    }
}

fn request(turn: &str) -> ChannelEvent {
    ChannelEvent::PermissionRequested {
        turn_key: turn.into(),
        request_id: "permission".into(),
        tool_item_id: Some("tool".into()),
        kind: "Bash".into(),
        payload: json!({"command":"echo safe"}),
    }
}

fn tool_record(owner: &ProjectController, turn: &str) -> ActivityRecord {
    owner
        .conversation
        .activity(&format!("act:{turn}:tool"))
        .unwrap()
}

#[test]
fn reasoning_plan_and_usage_are_coalesced_redacted_turn_projections() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let before = owner.conversation.feed_rev().unwrap();
    peer.lock().unwrap().events.extend([
        reasoning(&turn, "Initial thought\nAPI_", true),
        reasoning(&turn, "KEY=not-stored\n", true),
        plan(&turn, "First plan", ChannelPlanStepStatus::Pending),
        plan(&turn, "Current plan", ChannelPlanStepStatus::InProgress),
    ]);
    tick(&mut owner, 1);
    // Two coalesced content records and their single turn activity-clock update.
    assert_eq!(owner.conversation.feed_rev().unwrap(), before + 3);
    let id = format!("act-reasoning:{turn}:thought");
    let first = owner.conversation.activity(&id).unwrap();
    assert_eq!(first.kind, ActivityKind::Reasoning);
    assert_eq!(first.status, ActivityStatus::Started);
    assert!(
        first
            .output
            .as_ref()
            .unwrap()
            .head
            .contains("Initial thought")
    );
    let detail = owner
        .conversation
        .activity_detail(&id, "reasoning")
        .unwrap();
    assert_eq!(detail.kind, ActivityDetailKind::Reasoning);
    assert!(!detail.text.contains("not-stored"));
    assert!(detail.text.contains("已隐藏"));
    let plan_id = format!("act-plan:{turn}");
    let first_plan = owner.conversation.activity(&plan_id).unwrap();
    assert_eq!(first_plan.plan.as_ref().unwrap()[0].text, "Current plan");
    peer.lock().unwrap().events.extend([
        reasoning(&turn, "Final snapshot\nunfinished", false),
        ChannelEvent::UsageUpdated {
            turn_key: turn.clone(), usage: json!({"source":"upstream","scope":"turn_total","input_includes_cache":false,"input_tokens":1200,"output_tokens":null,"unknown":"not-persisted"}),
        },
        ChannelEvent::TurnEnded {
            turn_key: turn.clone(), outcome: ChannelTurnOutcome::Completed,
            usage: Some(json!({"scope":"turn_total","input_includes_cache":false,"tokens":{"output_tokens":300},"cost_usd":0.01})),
        },
    ]);
    tick(&mut owner, 1);
    let final_record = owner.conversation.activity(&id).unwrap();
    assert_eq!(final_record.order, first.order);
    assert_eq!(final_record.status, ActivityStatus::Completed);
    assert_eq!(
        owner
            .conversation
            .activity_detail(&id, "reasoning")
            .unwrap()
            .text,
        "Final snapshot\nunfinished"
    );
    let last_plan = owner.conversation.activity(&plan_id).unwrap();
    assert_eq!(last_plan.order, first_plan.order);
    assert_eq!(last_plan.status, ActivityStatus::Completed);
    assert_eq!(
        last_plan.plan.as_ref().unwrap()[0].status,
        PlanStepStatus::InProgress
    );
    assert_eq!(
        serde_json::to_value(owner.conversation.turn_usage(&turn).unwrap().unwrap()).unwrap(),
        json!({"source":"upstream","scope":"turn_total","input_includes_cache":false,"input_tokens":1200,"output_tokens":300,"cost_usd":0.01,"session_cost_usd":null,"cost_source":"native",
            "metering":{"token_coverage":null,"cache_read_tokens":null,"cache_write_tokens":null,"cost_usd":"0.01","session_cost_usd":null,"token_counter_regressed":false,"cumulative_regressed":false,"cost_counter_regressed":false,"cost_lower_bound":"0.01","cost_incomplete":false,"token_incomplete":false}})
    );
    let before_late = owner.conversation.feed_rev().unwrap();
    peer.lock().unwrap().events.extend([
        reasoning(&turn, "late secret", true),
        plan(&turn, "late plan", ChannelPlanStepStatus::Completed),
    ]);
    tick(&mut owner, 1);
    assert_eq!(owner.conversation.feed_rev().unwrap(), before_late);
    assert_eq!(owner.conversation.activity(&id).unwrap(), final_record);
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::UsageUpdated {
            turn_key: turn.clone(),
            usage: json!({"input_tokens":9999}),
        });
    tick(&mut owner, 1);
    assert!(owner.conversation.feed_rev().unwrap() > before_late);
    assert_eq!(owner.conversation.activity(&id).unwrap(), final_record);
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Completed
    );
    assert_eq!(
        owner
            .conversation
            .turn_usage(&turn)
            .unwrap()
            .unwrap()
            .input_tokens,
        Some(9999)
    );
    assert!(
        owner
            .conversation
            .messages(None, None, 100)
            .unwrap()
            .items
            .iter()
            .all(|message| !message.text.contains("Final snapshot")
                && !message.text.contains("Current plan"))
    );
    owner.shutdown().unwrap();
}

#[test]
fn interrupted_and_failed_display_streams_keep_native_step_states() {
    for (outcome, status) in [
        (ChannelTurnOutcome::Failed, ActivityStatus::Completed),
        (ChannelTurnOutcome::Interrupted, ActivityStatus::Completed),
    ] {
        let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
        let peer = harness.peer("main");
        let turn = peer.lock().unwrap().turns[0].0.clone();
        peer.lock().unwrap().events.extend([
            reasoning(&turn, "safe last line", false),
            plan(&turn, "Still pending", ChannelPlanStepStatus::Pending),
            ChannelEvent::TurnEnded {
                turn_key: turn.clone(),
                outcome,
                usage: None,
            },
        ]);
        tick(&mut owner, 1);
        assert_eq!(
            owner
                .conversation
                .activity(&format!("act-reasoning:{turn}:thought"))
                .unwrap()
                .status,
            status
        );
        let plan = owner
            .conversation
            .activity(&format!("act-plan:{turn}"))
            .unwrap();
        assert_eq!(plan.status, status);
        assert_eq!(plan.plan.unwrap()[0].status, PlanStepStatus::Pending);
        owner.shutdown().unwrap();
    }
}

#[test]
fn approval_before_tool_is_one_anchor_and_native_completion_stays_final() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let approval = format!("{turn}:permission");
    peer.lock().unwrap().events.push_back(request(&turn));
    tick(&mut owner, 1);
    let waiting = tool_record(&owner, &turn);
    assert_eq!(waiting.status, ActivityStatus::AwaitingApproval);
    assert_eq!(waiting.approval_id.as_deref(), Some(approval.as_str()));
    assert!(waiting.started_at_ms.is_none());
    peer.lock().unwrap().events.push_back(started(&turn));
    tick(&mut owner, 1);
    assert_eq!(
        tool_record(&owner, &turn).status,
        ActivityStatus::AwaitingApproval
    );
    let before = owner.conversation.feed_rev().unwrap();
    let before_activity = owner.conversation.turn(&turn).unwrap().last_activity_at_ms;
    owner.approve("allow", &approval, true).unwrap();
    let allowed = tool_record(&owner, &turn);
    assert_eq!(allowed.status, ActivityStatus::Started);
    assert!(allowed.rev > before);
    assert_eq!(allowed.order, waiting.order);
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().last_activity_at_ms,
        before_activity
    );
    peer.lock().unwrap().events.extend([
        ChannelEvent::PermissionResolved {
            turn_key: turn.clone(),
            request_id: "permission".into(),
        },
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "Bash".into(),
            completed: true,
            payload: json!({"type":"tool_result","content":"done","is_error":false}),
            duration_ms: None,
        },
    ]);
    tick(&mut owner, 1);
    let complete = tool_record(&owner, &turn);
    assert_eq!(complete.status, ActivityStatus::Completed);
    peer.lock().unwrap().events.extend([
        started(&turn),
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "Bash".into(),
            text: "late\n".into(),
            delta: true,
        },
        ChannelEvent::WriteCompleted {
            write_id: 1001,
            turn_key: Some(turn.clone()),
            outcome: WriteOutcome::Written { bytes: 3 },
        },
    ]);
    tick(&mut owner, 1);
    assert_eq!(tool_record(&owner, &turn), complete);
    owner.shutdown().unwrap();
}

#[test]
fn queued_denial_is_not_declined_until_written_and_late_output_is_dropped() {
    for resolved in [false, true] {
        let (_fixture, harness, mut owner) =
            running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
        let peer = harness.peer("main");
        let turn = peer.lock().unwrap().turns[0].0.clone();
        peer.lock()
            .unwrap()
            .events
            .extend([started(&turn), request(&turn)]);
        tick(&mut owner, 1);
        owner
            .approve("deny", &format!("{turn}:permission"), false)
            .unwrap();
        assert_eq!(tool_record(&owner, &turn).status, ActivityStatus::Started);
        peer.lock().unwrap().events.push_back(if resolved {
            ChannelEvent::PermissionResolved {
                turn_key: turn.clone(),
                request_id: "permission".into(),
            }
        } else {
            ChannelEvent::WriteCompleted {
                write_id: 1001,
                turn_key: Some(turn.clone()),
                outcome: WriteOutcome::Written { bytes: 3 },
            }
        });
        tick(&mut owner, 1);
        let denied = tool_record(&owner, &turn);
        assert_eq!(denied.status, ActivityStatus::Declined);
        assert!(denied.ended_at_ms.is_some());
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::ToolOutput {
                turn_key: turn.clone(),
                item_id: "tool".into(),
                name: "Bash".into(),
                text: "late\n".into(),
                delta: true,
            });
        tick(&mut owner, 1);
        assert_eq!(tool_record(&owner, &turn), denied);
        owner.shutdown().unwrap();
    }
}

#[test]
fn failed_denial_enqueue_can_be_retried_with_an_allow_without_freezing_activity() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let approval = format!("{turn}:permission");
    peer.lock()
        .unwrap()
        .events
        .extend([started(&turn), request(&turn)]);
    tick(&mut owner, 1);
    peer.lock().unwrap().permission_failures = 1;
    assert_eq!(
        owner.approve("deny", &approval, false),
        Err(CollaborationError::Busy)
    );
    assert_eq!(
        tool_record(&owner, &turn).status,
        ActivityStatus::AwaitingApproval
    );
    owner.approve("allow-instead", &approval, true).unwrap();
    assert_eq!(tool_record(&owner, &turn).status, ActivityStatus::Started);
    assert_eq!(
        peer.lock().unwrap().permissions,
        [("permission".into(), ChannelPermissionDecision::AllowOnce)]
    );
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 1001,
            turn_key: Some(turn.clone()),
            outcome: WriteOutcome::Indeterminate {
                bytes_confirmed: 1,
                kind: std::io::ErrorKind::BrokenPipe,
            },
        });
    tick(&mut owner, 1);
    assert_eq!(tool_record(&owner, &turn).status, ActivityStatus::Started);
    assert_eq!(
        owner.state().unwrap().approvals[&approval].payload["response_delivery"],
        "reconcile"
    );
    owner.shutdown().unwrap();
}

#[test]
fn display_stream_ids_do_not_collide_with_native_tools_and_late_anchors_only_add_metadata() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let command = |item: &str| ChannelEvent::ToolObserved {
        turn_key: turn.clone(),
        item_id: item.into(),
        name: "Bash".into(),
        completed: true,
        payload: json!({"type":"commandExecution","command":"echo safe","aggregatedOutput":"done\n","status":"completed","exitCode":0}),
        duration_ms: Some(10),
    };
    peer.lock().unwrap().events.extend([
        command("plan"),
        command("reasoning:thought"),
        command("tool"),
        reasoning(&turn, "Reasoning\n", true),
        plan(&turn, "Plan", ChannelPlanStepStatus::Pending),
    ]);
    tick(&mut owner, 1);
    assert_eq!(
        owner
            .conversation
            .activity(&format!("act:{turn}:plan"))
            .unwrap()
            .kind,
        ActivityKind::Command
    );
    assert_eq!(
        owner
            .conversation
            .activity(&format!("act:{turn}:reasoning:thought"))
            .unwrap()
            .kind,
        ActivityKind::Command
    );
    assert_eq!(
        owner
            .conversation
            .activity(&format!("act-plan:{turn}"))
            .unwrap()
            .kind,
        ActivityKind::Plan
    );
    assert_eq!(
        owner
            .conversation
            .activity(&format!("act-reasoning:{turn}:thought"))
            .unwrap()
            .kind,
        ActivityKind::Reasoning
    );
    let mut before = tool_record(&owner, &turn);
    peer.lock().unwrap().events.push_back(request(&turn));
    tick(&mut owner, 1);
    let after = tool_record(&owner, &turn);
    before.approval_id = Some(format!("{turn}:permission"));
    before.rev = after.rev;
    assert_eq!(after, before);
    assert_eq!(after.status, ActivityStatus::Completed);
    owner.shutdown().unwrap();
}

#[test]
fn reasoning_block_end_releases_last_line_and_authoritative_snapshots_can_refine_it() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let block = |text: &str, delta, completed| ChannelEvent::Reasoning {
        turn_key: turn.clone(),
        item_id: "block".into(),
        text: text.into(),
        delta,
        completed,
    };
    let id = format!("act-reasoning:{turn}:block");
    peer.lock()
        .unwrap()
        .events
        .extend([block("", true, true), block("   ", false, false)]);
    tick(&mut owner, 1);
    assert!(matches!(
        owner.conversation.activity(&id),
        Err(CollaborationError::NotFound)
    ));
    peer.lock().unwrap().events.extend([
        block("Without newline", true, false),
        block("", true, true),
        block("same-batch late addition", true, false),
    ]);
    tick(&mut owner, 1);
    let finished = owner.conversation.activity(&id).unwrap();
    assert_eq!(finished.status, ActivityStatus::Completed);
    assert_eq!(
        owner
            .conversation
            .activity_detail(&id, "reasoning")
            .unwrap()
            .text,
        "Without newline"
    );
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Running
    );
    peer.lock()
        .unwrap()
        .events
        .extend([block("late addition", true, false), block("", false, true)]);
    tick(&mut owner, 1);
    assert_eq!(owner.conversation.activity(&id).unwrap(), finished);
    peer.lock()
        .unwrap()
        .events
        .push_back(block("Corrected native snapshot", false, true));
    tick(&mut owner, 1);
    let corrected = owner.conversation.activity(&id).unwrap();
    assert_eq!(corrected.status, ActivityStatus::Completed);
    assert_eq!(corrected.order, finished.order);
    assert_eq!(corrected.ended_at_ms, finished.ended_at_ms);
    assert_eq!(
        owner
            .conversation
            .activity_detail(&id, "reasoning")
            .unwrap()
            .text,
        "Corrected native snapshot"
    );
    harness.finish("main", ChannelTurnOutcome::Failed);
    tick(&mut owner, 1);
    peer.lock()
        .unwrap()
        .events
        .push_back(block("too late snapshot", false, true));
    tick(&mut owner, 1);
    assert_eq!(owner.conversation.activity(&id).unwrap(), corrected);
    owner.shutdown().unwrap();
}

#[test]
fn permission_reply_without_native_start_stays_pending_and_queue_failure_stays_actionable() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let approval = format!("{turn}:permission");
    peer.lock().unwrap().events.push_back(request(&turn));
    tick(&mut owner, 1);
    peer.lock().unwrap().permission_failures = 1;
    assert_eq!(
        owner.approve("allow-failed", &approval, true),
        Err(CollaborationError::Busy)
    );
    assert_eq!(
        tool_record(&owner, &turn).status,
        ActivityStatus::AwaitingApproval
    );
    owner.approve("retry", &approval, true).unwrap();
    assert_eq!(tool_record(&owner, &turn).status, ActivityStatus::Pending);
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 1001,
            turn_key: Some(turn.clone()),
            outcome: WriteOutcome::Written { bytes: 3 },
        });
    tick(&mut owner, 1);
    assert_eq!(tool_record(&owner, &turn).status, ActivityStatus::Pending);
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ToolOutput {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "Bash".into(),
            text: "actual output\n".into(),
            delta: true,
        });
    tick(&mut owner, 1);
    assert_eq!(
        tool_record(&owner, &turn).status,
        ActivityStatus::OutputOnly
    );
    peer.lock().unwrap().events.push_back(started(&turn));
    tick(&mut owner, 1);
    assert_eq!(tool_record(&owner, &turn).status, ActivityStatus::Started);
    owner.shutdown().unwrap();
}

#[test]
fn denied_claude_tool_result_before_the_permission_write_is_declined_not_failed() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Codex);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .extend([request(&turn), started(&turn)]);
    tick(&mut owner, 1);
    owner
        .approve("deny", &format!("{turn}:permission"), false)
        .unwrap();
    peer.lock().unwrap().events.push_back(ChannelEvent::ToolObserved {
        turn_key: turn.clone(), item_id: "tool".into(), name: "Bash".into(), completed: true,
        payload: json!({"type":"tool_result","is_error":true,"content":"User denied this tool"}), duration_ms: None,
    });
    tick(&mut owner, 1);
    let declined = tool_record(&owner, &turn);
    assert_eq!(declined.status, ActivityStatus::Declined);
    peer.lock().unwrap().events.extend([
        ChannelEvent::WriteCompleted {
            write_id: 1001,
            turn_key: Some(turn.clone()),
            outcome: WriteOutcome::Written { bytes: 3 },
        },
        started(&turn),
    ]);
    tick(&mut owner, 1);
    assert_eq!(tool_record(&owner, &turn), declined);
    owner.shutdown().unwrap();
}

#[test]
fn stopped_observation_completes_display_streams_without_tool_failure_words() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events.extend([
        reasoning(&turn, "Observed reasoning\n", true),
        plan(&turn, "Unfinished plan", ChannelPlanStepStatus::Pending),
    ]);
    tick(&mut owner, 1);
    owner
        .control("stop", owner.state().unwrap().version, "stop")
        .unwrap();
    // Stop is a request. The native interrupt receipt ends this turn on the
    // next poll, not at the user's click.
    tick(&mut owner, 1);
    for id in [
        format!("act-reasoning:{turn}:thought"),
        format!("act-plan:{turn}"),
    ] {
        assert_eq!(
            owner.conversation.activity(&id).unwrap().status,
            ActivityStatus::Completed
        );
    }
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Interrupted
    );
    owner.shutdown().unwrap();
}

#[test]
fn a_denial_request_does_not_relabel_an_actual_nonzero_command_exit_as_unexecuted() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .extend([started(&turn), request(&turn)]);
    tick(&mut owner, 1);
    owner
        .approve("deny", &format!("{turn}:permission"), false)
        .unwrap();
    peer.lock().unwrap().events.push_back(ChannelEvent::ToolObserved {
        turn_key: turn.clone(), item_id: "tool".into(), name: "commandExecution".into(), completed: true,
        payload: json!({"type":"commandExecution","command":"run command","status":"failed","exitCode":7}), duration_ms: Some(5),
    });
    tick(&mut owner, 1);
    let failed = tool_record(&owner, &turn);
    assert_eq!(failed.status, ActivityStatus::Failed);
    assert_eq!(failed.exit_code, Some(7));
    peer.lock().unwrap().events.push_back(ChannelEvent::ToolObserved {
        turn_key: turn.clone(), item_id: "explicit-declined".into(), name: "commandExecution".into(), completed: true,
        payload: json!({"type":"commandExecution","command":"not run","status":"declined","error":{"message":"User denied"}}), duration_ms: None,
    });
    tick(&mut owner, 1);
    assert_eq!(
        owner
            .conversation
            .activity(&format!("act:{turn}:explicit-declined"))
            .unwrap()
            .status,
        ActivityStatus::Declined
    );
    owner.shutdown().unwrap();
}
