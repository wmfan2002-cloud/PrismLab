use super::*;
use serde_json::Value;

fn plan(space: &Space, behavior: &str, resumed: bool) -> ChannelLaunch {
    let mut plan = space.plan("codex", behavior);
    plan.arguments[0] = "codex-reasoning".into();
    if resumed {
        plan.resume_native = Some(NativeSessionId::new("registered-reasoning-thread").unwrap());
    }
    plan
}

fn requests(space: &Space) -> Vec<Value> {
    std::fs::read_to_string(space.work.join("reasoning-requests.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn ready_and_two_turns(channel: &mut SessionChannel) -> Vec<ChannelEvent> {
    let mut events = input_ready(channel);
    for key in ["first", "second"] {
        channel.send_turn(key, "Synthetic reasoning check").unwrap();
        events.extend(ended(channel));
    }
    events
}

fn assert_private_reply_absent(events: &[ChannelEvent]) {
    assert!(!format!("{events:?}").contains("PRIVATE_REASONING_CONFIG_SENTINEL"));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Unassociated { .. })),
        "private replies must not become raw transcript events: {events:?}"
    );
}

fn thread_request(frames: &[Value]) -> &Value {
    frames
        .iter()
        .find(|frame| {
            matches!(
                frame["method"].as_str(),
                Some("thread/start" | "thread/resume")
            )
        })
        .unwrap()
}

#[test]
fn reasoning_explicit_effort_reaches_create_resume_and_every_turn() {
    for resumed in [false, true] {
        let space = Space::new();
        let mut launch = plan(&space, "explicit", resumed);
        launch
            .codex_thread_options
            .insert("model".into(), json!("selected-model"));
        launch
            .codex_thread_options
            .insert("effort".into(), json!("high"));
        launch
            .codex_thread_options
            .insert("config".into(), json!({"existing_setting":"kept"}));
        let mut channel = SessionChannel::spawn(launch, &Permit(true)).unwrap();
        let events = ready_and_two_turns(&mut channel);
        assert!(events.iter().any(|event| matches!(event, ChannelEvent::Ready { resumed: actual, .. } if *actual == resumed)));
        assert_eq!(
            channel.native_model().unwrap().reasoning_effort.as_deref(),
            Some("high")
        );
        assert_private_reply_absent(&events);
        shutdown(&mut channel);
        let frames = requests(&space);
        assert!(
            !frames.iter().any(|frame| matches!(
                frame["method"].as_str(),
                Some("config/read" | "model/list")
            ))
        );
        let thread = thread_request(&frames);
        assert_eq!(
            thread["method"],
            if resumed {
                "thread/resume"
            } else {
                "thread/start"
            }
        );
        assert_eq!(
            thread["params"]["config"],
            json!({"existing_setting":"kept","model_reasoning_effort":"high"})
        );
        assert!(thread["params"].get("effort").is_none());
        assert!(thread["params"].get("_prismlabReasoningReset").is_none());
        let turns: Vec<_> = frames
            .iter()
            .filter(|frame| frame["method"] == "turn/start")
            .collect();
        assert_eq!(turns.len(), 2);
        for turn in turns {
            assert_eq!(turn["params"]["effort"], "high");
            assert_eq!(
                turn["params"]["threadId"],
                if resumed {
                    "registered-reasoning-thread"
                } else {
                    "reasoning-thread"
                }
            );
        }
    }
}

#[test]
fn reasoning_legacy_inheritance_adds_no_queries_or_effort_parameters() {
    for resumed in [false, true] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(plan(&space, "legacy", resumed), &Permit(true)).unwrap();
        let events = ready_and_two_turns(&mut channel);
        assert_eq!(channel.native_model().unwrap().reasoning_effort, None);
        assert_private_reply_absent(&events);
        shutdown(&mut channel);
        let frames = requests(&space);
        assert!(frames.iter().all(|frame| matches!(
            frame["method"].as_str(),
            Some("initialize" | "initialized" | "thread/start" | "thread/resume" | "turn/start")
        )));
        assert!(thread_request(&frames)["params"].get("config").is_none());
        assert!(
            frames
                .iter()
                .filter(|frame| frame["method"] == "turn/start")
                .all(|frame| frame["params"].get("effort").is_none())
        );
    }
}

#[test]
fn reasoning_requested_effort_does_not_invent_an_absent_native_report() {
    let space = Space::new();
    let mut launch = plan(&space, "explicit-missing", true);
    launch
        .codex_thread_options
        .insert("effort".into(), json!("high"));
    let mut channel = SessionChannel::spawn(launch, &Permit(true)).unwrap();
    ready_and_two_turns(&mut channel);
    assert_eq!(channel.native_model().unwrap().reasoning_effort, None);
    shutdown(&mut channel);
    assert!(
        requests(&space)
            .iter()
            .filter(|frame| frame["method"] == "turn/start")
            .all(|frame| frame["params"]["effort"] == "high")
    );
}

#[test]
fn reasoning_reset_uses_native_config_and_drops_duplicate_private_replies() {
    for resumed in [false, true] {
        let space = Space::new();
        let mut launch = plan(&space, "reset-config-duplicate", resumed);
        launch
            .codex_thread_options
            .insert("_prismlabReasoningReset".into(), json!(true));
        let mut channel = SessionChannel::spawn(launch, &Permit(true)).unwrap();
        let events = ready_and_two_turns(&mut channel);
        assert_eq!(
            channel.native_model().unwrap().reasoning_effort.as_deref(),
            Some("low")
        );
        assert_private_reply_absent(&events);
        shutdown(&mut channel);
        let frames = requests(&space);
        let config: Vec<_> = frames
            .iter()
            .filter(|frame| frame["method"] == "config/read")
            .collect();
        assert_eq!(config.len(), 1);
        assert_eq!(config[0]["params"]["includeLayers"], false);
        assert_eq!(
            std::path::Path::new(config[0]["params"]["cwd"].as_str().unwrap()),
            space.work
        );
        assert!(!frames.iter().any(|frame| frame["method"] == "model/list"));
        assert_eq!(
            thread_request(&frames)["params"]["config"]["model_reasoning_effort"],
            "low"
        );
        assert!(
            frames
                .iter()
                .filter(|frame| frame["method"] == "turn/start")
                .all(|frame| frame["params"]["effort"] == "low")
        );
    }
}

#[test]
fn reasoning_reset_uses_the_exact_models_default_not_first_or_global_default() {
    for (model, resumed, expected) in [
        (Some("selected-model"), false, "low"),
        (Some("selected-id"), true, "low"),
        (None, false, "medium"),
    ] {
        let space = Space::new();
        let mut launch = plan(&space, "reset-default-duplicate", resumed);
        launch
            .codex_thread_options
            .insert("_prismlabReasoningReset".into(), json!(true));
        if let Some(model) = model {
            launch
                .codex_thread_options
                .insert("model".into(), json!(model));
        }
        let mut channel = SessionChannel::spawn(launch, &Permit(true)).unwrap();
        let events = ready_and_two_turns(&mut channel);
        assert_eq!(
            channel.native_model().unwrap().reasoning_effort.as_deref(),
            Some(expected)
        );
        assert_private_reply_absent(&events);
        shutdown(&mut channel);
        let frames = requests(&space);
        assert_eq!(
            frames
                .iter()
                .filter(|frame| frame["method"] == "config/read")
                .count(),
            1
        );
        let models: Vec<_> = frames
            .iter()
            .filter(|frame| frame["method"] == "model/list")
            .collect();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["params"]["includeHidden"], true);
        assert_eq!(
            thread_request(&frames)["params"]["config"]["model_reasoning_effort"],
            expected
        );
        assert!(
            frames
                .iter()
                .filter(|frame| frame["method"] == "turn/start")
                .all(|frame| frame["params"]["effort"] == expected)
        );
    }
}

#[test]
fn reasoning_unresolved_or_unconfirmed_selection_never_opens_input() {
    for (behavior, resumed, model, expected, starts_thread) in [
        (
            "reset-unresolved",
            false,
            None,
            "native_reasoning_default_unresolved",
            false,
        ),
        (
            "reset-config-error",
            false,
            None,
            "native_reasoning_default_unresolved",
            false,
        ),
        (
            "reset-config-invalid",
            false,
            None,
            "native_reasoning_default_unresolved",
            false,
        ),
        (
            "reset-missing-model",
            false,
            Some("missing-model"),
            "native_reasoning_default_unresolved",
            false,
        ),
        (
            "reset-ambiguous-resume",
            true,
            None,
            "native_reasoning_default_unresolved",
            false,
        ),
        (
            "reset-config-missing",
            true,
            None,
            "native_reasoning_default_unconfirmed",
            true,
        ),
        (
            "reset-config-mismatch",
            true,
            None,
            "native_reasoning_default_unconfirmed",
            true,
        ),
        (
            "explicit-mismatch",
            true,
            None,
            "native_reasoning_effort_mismatch",
            true,
        ),
    ] {
        let space = Space::new();
        let mut launch = plan(&space, behavior, resumed);
        if let Some(model) = model {
            launch
                .codex_thread_options
                .insert("model".into(), json!(model));
        }
        if behavior == "explicit-mismatch" {
            launch
                .codex_thread_options
                .insert("effort".into(), json!("high"));
        } else {
            launch
                .codex_thread_options
                .insert("_prismlabReasoningReset".into(), json!(true));
        }
        let mut channel = SessionChannel::spawn(launch, &Permit(true)).unwrap();
        let events = collect_until(&mut channel, |events| {
            events.iter().any(
                |event| matches!(event, ChannelEvent::Diagnostic { code } if *code == expected),
            )
        });
        assert!(!channel.is_ready(), "{behavior}");
        assert!(
            !events.iter().any(|event| matches!(
                event,
                ChannelEvent::InputReady | ChannelEvent::Ready { .. }
            )),
            "{behavior}"
        );
        assert_private_reply_absent(&events);
        assert_eq!(
            channel.send_turn("must-not-send", "This input must be refused"),
            Err(ChannelError::NeedsReconciliation),
            "{behavior}"
        );
        shutdown(&mut channel);
        let frames = requests(&space);
        assert_eq!(
            frames.iter().any(|frame| matches!(
                frame["method"].as_str(),
                Some("thread/start" | "thread/resume")
            )),
            starts_thread,
            "{behavior}"
        );
        assert!(
            !frames.iter().any(|frame| frame["method"] == "turn/start"),
            "{behavior}"
        );
        if behavior == "reset-ambiguous-resume" {
            assert!(
                !frames.iter().any(|frame| frame["method"] == "model/list"),
                "the historical model is unknown; native default is not its identity"
            );
        }
    }
}

#[test]
fn reasoning_invalid_launch_values_are_rejected_before_the_peer_starts() {
    for (key, value) in [
        ("effort", json!("")),
        ("effort", json!("bad\nvalue")),
        ("effort", json!("x".repeat(129))),
        ("effort", Value::Null),
        ("effort", json!(2)),
        ("_prismlabReasoningReset", json!(false)),
    ] {
        let space = Space::new();
        let mut launch = plan(&space, "explicit", false);
        launch.codex_thread_options.insert(key.into(), value);
        assert!(matches!(
            SessionChannel::spawn(launch, &Permit(true)),
            Err(ChannelError::InvalidLaunch)
        ));
        assert!(!space.work.join("reasoning-requests.jsonl").exists());
    }
}
