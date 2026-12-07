//! Native turn failures and session-cumulative costs, through the actor.
//! Every event is synthetic; no external Agent or configuration is used.

use super::*;
use prismlab_domain::RunExit;
use prismlab_host::{NativeTurnError, TurnErrorCategory, TurnErrorSource};

fn native_error(message: &str) -> NativeTurnError {
    NativeTurnError {
        code: "codex_turn_failed",
        category: TurnErrorCategory::ModelUnavailable,
        source: TurnErrorSource::Native,
        message: Some(message.into()),
        truncated: false,
    }
}

#[test]
fn an_executor_failure_reason_reaches_its_turn_its_run_and_the_coordinator() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let worker = harness.peer("worker");
    let turn = worker.lock().unwrap().turns[0].0.clone();
    let error = ChannelEvent::TurnError {
        turn_key: turn.clone(),
        error: native_error(
            "my-workbuddy-free: 非法模型 (invalid_request_error)\nAuthorization: Bearer leaked",
        ),
    };
    worker.lock().unwrap().events.extend([
        error.clone(),
        // A repeated report changes nothing.
        error,
        ChannelEvent::TurnEnded {
            turn_key: turn.clone(),
            outcome: ChannelTurnOutcome::Failed,
            usage: None,
        },
    ]);
    tick(&mut owner, 3);
    let stored = owner.conversation.turn_error(&turn).unwrap().unwrap();
    assert_eq!(
        (
            stored.code.as_str(),
            stored.category.as_str(),
            stored.source.as_str()
        ),
        ("codex_turn_failed", "model_unavailable", "native")
    );
    let message = stored.message.unwrap();
    assert!(message.starts_with("my-workbuddy-free: 非法模型 (invalid_request_error)\n"));
    assert!(!message.contains("leaked"));
    // The fact for the coordinator is queued once, bound to the Run.
    let feedback = owner
        .conversation
        .message(&format!("turn-error-{turn}"))
        .unwrap();
    assert_eq!(feedback.recipient.as_deref(), Some("main"));
    assert_eq!(feedback.author, MessageAuthor::Lab);
    assert!(feedback.text.contains("非法模型") && feedback.text.contains("codex_turn_failed"));
    assert!(!feedback.text.contains("leaked"));
    let copies = owner
        .conversation
        .messages(None, None, 256)
        .unwrap()
        .items
        .into_iter()
        .filter(|item| item.id.starts_with("turn-error-"))
        .count();
    assert_eq!(copies, 1);
    // The Run view carries it; the main conversation does not.
    let main = owner
        .conversation
        .feed(&FeedQuery {
            scope: FeedScope::Main,
            cursor: FeedCursor::Latest,
            limit: 500,
        })
        .unwrap();
    assert!(
        main.messages
            .iter()
            .all(|item| !item.message.text.contains("非法模型"))
    );
    // Exit code 0 after a native error is a failed Run exit.
    let run = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .clone();
    assert_eq!(run.exit, Some(RunExit::Failed));
    // The coordinator's next turn carries the reason.
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let main = harness.peer("main");
    let delivered = main
        .lock()
        .unwrap()
        .turns
        .iter()
        .any(|(_, text)| text.contains("非法模型") && text.contains("model_unavailable"));
    assert!(delivered);
    owner.shutdown().unwrap();
}

#[test]
fn a_coordinator_failure_keeps_its_reason_without_feedback_or_exit_change() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let main = harness.peer("main");
    let turn = main.lock().unwrap().turns[0].0.clone();
    main.lock().unwrap().events.extend([
        ChannelEvent::TurnError {
            turn_key: turn.clone(),
            error: native_error("429 Too Many Requests"),
        },
        ChannelEvent::TurnEnded {
            turn_key: turn.clone(),
            outcome: ChannelTurnOutcome::Failed,
            usage: None,
        },
        // A late report for an ended or unknown turn is ignored.
        ChannelEvent::TurnError {
            turn_key: turn.clone(),
            error: native_error("late"),
        },
        ChannelEvent::TurnError {
            turn_key: "unknown-turn".into(),
            error: native_error("unknown"),
        },
    ]);
    tick(&mut owner, 2);
    let stored = owner.conversation.turn_error(&turn).unwrap().unwrap();
    assert_eq!(stored.message.as_deref(), Some("429 Too Many Requests"));
    assert!(
        owner
            .conversation
            .message(&format!("turn-error-{turn}"))
            .is_err()
    );
    owner.shutdown().unwrap();
}

#[test]
fn claude_running_costs_become_per_turn_costs_in_the_actor() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let main = harness.peer("main");
    let mut turns = vec![];
    for (index, cumulative) in [0.258, 0.271].into_iter().enumerate() {
        if index > 0 {
            owner
                .send(
                    &format!("next-{index}"),
                    owner.state().unwrap().version,
                    "next",
                )
                .unwrap();
            tick(&mut owner, 3);
        }
        let turn = main.lock().unwrap().turns.last().unwrap().0.clone();
        main.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::TurnEnded {
                turn_key: turn.clone(),
                outcome: ChannelTurnOutcome::Completed,
                usage: Some(json!({"source":"upstream","scope":"turn_total",
                "input_includes_cache":false,"tokens":{"input_tokens":1200,"output_tokens":300},
                "cost_usd":null,"session_cost_usd":cumulative})),
            });
        tick(&mut owner, 2);
        turns.push(turn);
    }
    let costs = turns
        .iter()
        .map(|turn| {
            let usage = owner.conversation.turn_usage(turn).unwrap().unwrap();
            (usage.cost_usd, usage.session_cost_usd)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        costs,
        [(Some(0.258), Some(0.258)), (Some(0.013), Some(0.271))]
    );
    owner.shutdown().unwrap();
}
#[test]
fn a_reported_failure_wakes_the_coordinator_once_although_the_exit_comes_later() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let task = dispatch(&mut owner, &harness);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let main = harness.peer("main");
    let before = main.lock().unwrap().turns.len();
    assert!(
        owner
            .conversation
            .active_turns()
            .unwrap()
            .iter()
            .all(|turn| turn.instance_id != "main"),
        "progress records alone keep the coordinator idle"
    );
    let worker = harness.peer("worker");
    // The process takes two more close calls to exit after the failed turn.
    slow_exit(&worker, 2);
    let turn = worker.lock().unwrap().turns[0].0.clone();
    worker.lock().unwrap().events.extend([
        ChannelEvent::TurnError {
            turn_key: turn.clone(),
            error: native_error("model x is set not to be served by any account or key"),
        },
        ChannelEvent::TurnEnded {
            turn_key: turn,
            outcome: ChannelTurnOutcome::Failed,
            usage: None,
        },
    ]);
    tick(&mut owner, 1);
    // The failure, with its reason, needs the coordinator: one turn.
    let woke = main.lock().unwrap().turns.clone();
    assert_eq!(woke.len(), before + 1);
    assert!(woke.last().unwrap().1.contains("not to be served"));
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 4);
    let run = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .clone();
    assert_eq!(run.exit, Some(prismlab_domain::RunExit::Failed));
    // The later failed exit is a progress record: kept, not a second turn.
    assert_eq!(main.lock().unwrap().turns.len(), before + 1);
    let exit = owner
        .conversation
        .messages(None, None, 256)
        .unwrap()
        .items
        .into_iter()
        .find(|message| {
            message.source_outbox.is_some() && message.text.contains("\"Exited\":\"Failed\"")
        })
        .expect("the exit feedback is kept");
    assert_eq!(exit.delivery, MessageDelivery::Queued);
    assert_eq!(exit.recipient.as_deref(), Some("main"));
    owner.shutdown().unwrap();
}
