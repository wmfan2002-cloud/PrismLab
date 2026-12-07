use super::*;

fn launch(space: &Space, behavior: &str) -> SessionChannel {
    let mut plan = space.plan("codex", behavior);
    plan.arguments[0] = "codex-approval".into();
    let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("first", "Synthetic input").unwrap();
    channel
}

fn assert_closed_request_stays_closed(behavior: &str) {
    let space = Space::new();
    let mut channel = launch(&space, behavior);
    let events = ended(&mut channel);
    assert!(
        !events.iter().any(|event| matches!(
            event,
            ChannelEvent::PermissionRequested { .. } | ChannelEvent::QuestionRequested { .. }
        )),
        "an already-closed native request cannot become a Lab decision: {events:?}"
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::Diagnostic { .. } | ChannelEvent::Unassociated { .. }
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event,
        ChannelEvent::TurnEnded { turn_key, outcome: ChannelTurnOutcome::Completed, .. }
            if turn_key == "first"))
            .count(),
        1
    );
    assert!(!space.work.join("codex-approval-response.json").exists());
    channel.send_turn("next", "Still usable").unwrap();
    let next = ended(&mut channel);
    assert!(next.iter().any(|event| matches!(event,
        ChannelEvent::TurnEnded { turn_key, outcome: ChannelTurnOutcome::Completed, .. }
            if turn_key == "next")));
    shutdown(&mut channel);
}

#[test]
fn codex_resolved_approvals_do_not_reopen_after_a_late_start_receipt() {
    for behavior in ["resolved-command", "resolved-file"] {
        assert_closed_request_stays_closed(behavior);
    }
}

#[test]
fn codex_turn_end_retires_buffered_approvals_before_the_start_receipt() {
    for behavior in ["ended-command", "ended-file"] {
        assert_closed_request_stays_closed(behavior);
    }
}

#[test]
fn codex_native_terminal_closes_published_approvals_without_answering_dead_requests() {
    for (behavior, expected) in [
        ("published-completed", ChannelTurnOutcome::Completed),
        ("published-failed", ChannelTurnOutcome::Failed),
        ("published-interrupted", ChannelTurnOutcome::Interrupted),
    ] {
        let space = Space::new();
        let mut channel = launch(&space, behavior);
        let events = ended(&mut channel);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ChannelEvent::PermissionResolved { .. }))
                .count(),
            1
        );
        assert!(
            !events.iter().any(|event| matches!(
                event,
                ChannelEvent::Diagnostic {
                    code: "native_terminal_permission_unresolved"
                }
            )),
            "a native terminal already retired the request: {events:?}"
        );
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::TurnEnded { turn_key, outcome, .. } if turn_key == "first" && *outcome == expected)));
        assert!(!space.work.join("codex-approval-response.json").exists());
        channel.send_turn("next", "Still usable").unwrap();
        ended(&mut channel);
        shutdown(&mut channel);
    }
}

#[test]
fn codex_replaying_requests_preserves_the_one_still_awaiting_a_decision() {
    let space = Space::new();
    let mut channel = launch(&space, "mixed");
    let events = collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
    });
    let requests = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::PermissionRequested {
                turn_key,
                request_id,
                ..
            } => {
                assert_eq!(turn_key, "first");
                Some(request_id.clone())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        requests.len(),
        1,
        "only the live request may surface: {events:?}"
    );
    let write = channel
        .answer_permission(&requests[0], ChannelPermissionDecision::Deny)
        .unwrap();
    let events = ended_with_control_receipt(&mut channel, write, "first");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event,
                ChannelEvent::PermissionResolved { request_id, .. } if request_id == &requests[0]
            ))
            .count(),
        1
    );
    let response: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(space.work.join("codex-approval-response.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        response,
        json!({"id":"live","result":{"decision":"decline"}})
    );
    channel.send_turn("next", "Still usable").unwrap();
    ended(&mut channel);
    shutdown(&mut channel);
}
