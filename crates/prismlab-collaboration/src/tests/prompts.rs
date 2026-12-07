use super::*;
use crate::{
    AgentInstance, AgentRuntime, Coordinator, MessageDelivery, MessageKind, PARALLEL_EXECUTORS,
    TeamMember, TurnState, tool_descriptions,
};
use serde_json::Value;
use std::collections::BTreeSet;

fn turn(role: MessageAuthor) -> ChatTurn {
    ChatTurn {
        id: "turn-1".into(),
        instance_id: "lead".into(),
        session_id: "session-1".into(),
        attempt_id: "attempt-1".into(),
        role,
        task_id: None,
        run_id: None,
        revision: None,
        messages: vec![],
        redelivered: vec![],
        continuation_of: None,
        auto_continued_by: None,
        state: TurnState::Writing,
        native_turn_id: None,
        summary_only: false,
        last_activity_at_ms: None,
        context: None,
    }
}

fn state() -> LabState {
    let mut state = LabState::new("project-1".into());
    state.coordinator = Some(Coordinator {
        instance_id: "lead".into(),
        session_id: Some("session-1".into()),
    });
    state
}

fn team(ids: &[&str]) -> Team {
    Team {
        automatic: true,
        members: ids
            .iter()
            .map(|id| TeamMember {
                instance_id: (*id).into(),
                label: format!("{id} assistant"),
                runtime: "codex".into(),
                model: Some("team-model".into()),
                available: true,
                active_runs: 0,
                coordinates: false,
                recent_failure: None,
                verified: false,
                checking: false,
                check_notice: None,
                response_seconds: None,
                login: None,
                login_checking: false,
                model_choice: None,
                role_description: None,
            })
            .collect(),
        parallel_limit: PARALLEL_EXECUTORS,
        return_gather_seconds: Default::default(),
    }
}

fn context(prompt: &str) -> Value {
    let line = prompt
        .lines()
        .find_map(|line| line.strip_prefix("Current PrismLab turn context: "))
        .unwrap();
    serde_json::from_str(line).unwrap()
}

fn roster(prompt: &str) -> Option<Value> {
    prompt
        .lines()
        .find_map(|line| line.strip_prefix("Team: "))
        .map(|line| serde_json::from_str(line).unwrap())
}

#[test]
fn coordinator_leads_and_can_work_without_executors() {
    let prompt = render_turn(
        &turn(MessageAuthor::Coordinator),
        &[],
        &[],
        &state(),
        &team(&[]),
    );
    assert!(prompt.starts_with("# PrismLab collaboration: coordinator v2\n"));
    assert!(prompt.contains("You lead, executors do the work."));
    assert!(prompt.contains("continue with what you can do yourself"));
    assert!(!prompt.contains("# PrismLab collaboration: executor"));
    assert_eq!(context(&prompt)["approved_executors"], json!([]));
    assert_eq!(context(&prompt)["task"], Value::Null);
    assert_eq!(roster(&prompt).unwrap()["members"], json!([]));
}

#[test]
fn team_ids_and_coordinator_are_explicit() {
    let prompt = render_turn(
        &turn(MessageAuthor::Coordinator),
        &[],
        &[],
        &state(),
        &team(&["analysis-a", "review-b"]),
    );
    assert_eq!(
        context(&prompt),
        json!({
            "project": "project-1", "instance": "lead", "task": null,
            "run": null, "revision": null, "coordinator_instance": "lead",
            "approved_executors": ["analysis-a", "review-b"],
        })
    );
    let roster = roster(&prompt).unwrap();
    assert_eq!(roster["automatic"], true);
    assert_eq!(roster["parallel_limit"], PARALLEL_EXECUTORS);
    assert_eq!(
        roster["members"][0],
        json!({
            "instance_id": "analysis-a", "label": "analysis-a assistant", "runtime": "codex",
            "model": "team-model", "available": true, "active_runs": 0, "coordinates": false,
        })
    );
    assert!(prompt.contains("end the turn"));
    assert!(prompt.contains("Do not poll"));
}

#[test]
fn executor_receives_assignment_and_submission_guidance() {
    let mut turn = turn(MessageAuthor::Executor);
    turn.instance_id = "analysis-a".into();
    turn.task_id = Some("task-3".into());
    turn.run_id = Some("run-2".into());
    turn.revision = Some(4);
    let prompt = render_turn(&turn, &[], &[], &state(), &team(&["analysis-a"]));
    assert!(prompt.starts_with("# PrismLab collaboration: executor v2\n"));
    assert_eq!(context(&prompt)["instance"], "analysis-a");
    assert_eq!(context(&prompt)["task"], "task-3");
    assert_eq!(context(&prompt)["run"], "run-2");
    assert_eq!(context(&prompt)["revision"], 4);
    assert_eq!(context(&prompt)["coordinator_instance"], "lead");
    assert_eq!(
        context(&prompt)["approved_executors"],
        json!(["analysis-a"])
    );
    // Peers are addressed by ID; the roster with models is the coordinator's.
    assert!(roster(&prompt).is_none());
    assert!(prompt.contains("`lab_submit`"));
    assert!(prompt.contains("Do not dispatch new tasks."));
    assert!(prompt.contains("Do not poll"));
}

#[test]
fn message_text_order_and_attribution_are_preserved() {
    let messages = vec![
        ChatMessage {
            id: "message-user".into(),
            sequence: 1,
            author: MessageAuthor::User,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Text,
            text: "先直接聊聊，再决定是否协作。\n```json\n{\"keep\":true}\n```".into(),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some("lead".into()),
            source_outbox: None,
            target_run: None,
        },
        ChatMessage {
            id: "message-worker".into(),
            sequence: 2,
            author: MessageAuthor::Executor,
            instance_id: Some("analysis-a".into()),
            task_id: Some("task-3".into()),
            run_id: Some("run-2".into()),
            kind: MessageKind::Question,
            text: "Which dataset should I use?".into(),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some("lead".into()),
            source_outbox: None,
            target_run: None,
        },
    ];
    let prompt = render_turn(
        &turn(MessageAuthor::Coordinator),
        &messages,
        &[],
        &state(),
        &team(&[]),
    );
    let after_messages = prompt.split_once("\nMessages:\n").unwrap().1;
    let (rendered, tail) = after_messages
        .split_once("\n\nCurrent PrismLab turn context: ")
        .unwrap();
    assert!(tail.contains("\nTeam: "));
    let expected = messages
        .iter()
        .map(|message| {
            format!(
                "Message metadata: {}\nContent:\n{}",
                json!({
                    "message_id": message.id, "author": message.author,
                    "sender_instance": message.instance_id, "task_id": message.task_id,
                    "run_id": message.run_id, "kind": message.kind,
                }),
                message.text
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    assert_eq!(rendered, expected);
}

#[test]
fn progress_records_follow_the_messages_as_one_compact_section() {
    let coordinator = turn(MessageAuthor::Coordinator);
    let plain = render_turn(&coordinator, &[], &[], &state(), &team(&[]));
    assert!(!plain.contains(PROGRESS));
    let notes = [
        "- message_id=feedback-1 task=t run=r revision=1 executor=w: start".to_owned(),
        "- message_id=feedback-2 task=t run=r revision=1 executor=w: exit".to_owned(),
    ];
    let prompt = render_turn(&coordinator, &[], &notes, &state(), &team(&[]));
    let (head, section) = prompt.split_once(&format!("\n\n{PROGRESS}\n")).unwrap();
    assert!(head.contains("\nMessages:\n"));
    assert!(head.contains("\nCurrent PrismLab turn context: "));
    assert!(head.ends_with('\n'));
    assert_eq!(section, notes.join("\n"));
}

#[test]
fn guidance_uses_only_tools_published_for_its_role() {
    for (role, instructions) in [
        (MessageAuthor::Coordinator, COORDINATOR),
        (MessageAuthor::Executor, EXECUTOR),
    ] {
        let referenced: BTreeSet<_> = instructions
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|name| name.starts_with("lab_"))
            .map(|name| name.split('.').next().unwrap().to_owned())
            .collect();
        let published: BTreeSet<_> = tool_descriptions(role)
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect();
        assert!(!referenced.is_empty());
        let unexpected: Vec<_> = referenced.difference(&published).cloned().collect();
        assert!(
            unexpected.is_empty(),
            "guidance for {role:?} references unpublished tools: {unexpected:?}"
        );
    }
}

#[test]
fn native_configuration_is_not_rendered_or_required() {
    let turn = turn(MessageAuthor::Coordinator);
    let mut state = state();
    let team = team(&["lead"]);
    let original = render_turn(&turn, &[], &[], &state, &team);
    for runtime in [AgentRuntime::Claude, AgentRuntime::Codex] {
        state.instances.insert(
            "lead".into(),
            AgentInstance {
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                instance_id: "lead".into(),
                version: 1,
                label: "Native instance".into(),
                runtime,
                model: Some("user-selected-model".into()),
                role_description: None,
                profile: Some(json!({"synthetic_private_configuration": "not-for-prompt"})),
            },
        );
        let prompt = render_turn(&turn, &[], &[], &state, &team);
        assert_eq!(prompt, original);
        assert!(!prompt.contains("not-for-prompt"));
    }
}
