//! Native events, rather than polling or user decisions, advance the display clock.
use super::*;
use prismlab_host::{ChannelPlanStep, ChannelPlanStepStatus};

#[test]
fn activity_clock_write_failure_keeps_saved_text_and_stops_observation_without_replay() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let connection =
        rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    connection.execute_batch(
        "CREATE TRIGGER reject_clock BEFORE UPDATE OF record ON turns WHEN json_extract(NEW.record,'$.last_activity_at_ms') IS NOT NULL BEGIN SELECT RAISE(FAIL, 'synthetic clock failure'); END;",
    ).unwrap();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "saved".into(),
            text: "saved before clock failure".into(),
            delta: false,
        });
    assert_eq!(owner.tick(), Err(CollaborationError::Storage));
    assert_eq!(
        owner
            .conversation
            .message(&format!("{turn}:saved"))
            .unwrap()
            .text,
        "saved before clock failure"
    );
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().last_activity_at_ms,
        None
    );
    connection
        .execute_batch("DROP TRIGGER reject_clock;")
        .unwrap();
    let before = owner.conversation.feed_rev().unwrap();
    owner.tick().unwrap();
    assert_eq!(owner.conversation.feed_rev().unwrap(), before);
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "later".into(),
            text: "not read from failed channel".into(),
            delta: false,
        });
    owner.tick().unwrap();
    assert_eq!(
        owner.conversation.message(&format!("{turn}:later")),
        Err(CollaborationError::NotFound)
    );
    owner.shutdown().unwrap();
}

#[test]
fn text_tools_reasoning_and_plans_advance_the_clock_even_after_output_is_bounded() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let used_turns = owner.conversation.state().unwrap().authorization.used_turns;
    let events = [
        ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "reply".into(),
            text: "streaming text".into(),
            delta: true,
        },
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "Bash".into(),
            completed: false,
            payload: json!({"type":"tool_use","input":{"command":"echo public"}}),
            duration_ms: None,
        },
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "Bash".into(),
            text: "public output line\n".repeat(5000),
            delta: true,
        },
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "Bash".into(),
            text: "still making progress\n".into(),
            delta: true,
        },
        ChannelEvent::Reasoning {
            turn_key: turn.clone(),
            item_id: "thought".into(),
            text: "public reasoning\n".repeat(4000),
            delta: true,
            completed: false,
        },
        ChannelEvent::Reasoning {
            turn_key: turn.clone(),
            item_id: "thought".into(),
            text: "more reasoning\n".into(),
            delta: true,
            completed: false,
        },
        ChannelEvent::PlanUpdated {
            turn_key: turn.clone(),
            steps: vec![ChannelPlanStep {
                text: "check facts".into(),
                status: ChannelPlanStepStatus::InProgress,
            }],
        },
    ];
    let mut previous = None;
    for event in events {
        // Distinguish consecutive wall-clock observations without a real Agent.
        std::thread::sleep(std::time::Duration::from_millis(2));
        peer.lock().unwrap().events.push_back(event);
        tick(&mut owner, 1);
        let observed = owner
            .conversation
            .turn(&turn)
            .unwrap()
            .last_activity_at_ms
            .unwrap();
        if let Some(previous) = previous {
            assert!(observed > previous);
        }
        previous = Some(observed);
    }
    let tool = owner
        .conversation
        .activity(&format!("act:{turn}:tool"))
        .unwrap();
    assert!(tool.output.unwrap().truncated());
    let thinking = owner
        .conversation
        .activity_detail(&format!("act-reasoning:{turn}:thought"), "reasoning")
        .unwrap();
    assert!(thinking.truncated);
    std::thread::sleep(std::time::Duration::from_millis(2));
    peer.lock().unwrap().events.extend([
        ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "reply".into(),
            text: String::new(),
            delta: true,
        },
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "Bash".into(),
            text: String::new(),
            delta: true,
        },
        ChannelEvent::UsageUpdated {
            turn_key: turn.clone(),
            usage: json!({"input_tokens":1200,"output_tokens":300}),
        },
        ChannelEvent::TurnEnded {
            turn_key: turn.clone(),
            outcome: ChannelTurnOutcome::Completed,
            usage: None,
        },
    ]);
    tick(&mut owner, 1);
    let ended = owner.conversation.turn(&turn).unwrap();
    assert_eq!(ended.last_activity_at_ms, previous);
    assert_eq!(ended.state, TurnState::Completed);
    assert_eq!(
        owner.conversation.state().unwrap().authorization.used_turns,
        used_turns
    );
    owner.shutdown().unwrap();
}
