use crate::close_behavior::CloseBehavior;
use crate::closing::{
    BridgeReply, CloseAction, CloseAttempt, CloseDecision, ClosePhase, CloseRequest,
    GenerationStamp, Ownership,
};

fn attempt() -> CloseAttempt {
    CloseAttempt {
        generation: GenerationStamp {
            connection_generation: 1,
            document_generation: 2,
        },
        request: CloseRequest {
            request_id: "a".repeat(32),
            ownership: Ownership::Owned,
            active_agents: 3,
            tray_available: true,
        },
        phase: ClosePhase::AwaitingReply,
    }
}

#[test]
fn request_carries_only_the_dialog_contract() {
    assert_eq!(
        serde_json::to_value(&attempt().request).unwrap(),
        serde_json::json!({
            "requestId": "a".repeat(32), "ownership": "owned",
            "activeAgents": 3, "trayAvailable": true,
        })
    );
}

#[test]
fn ack_disables_the_native_timeout() {
    let mut a = attempt();
    assert_eq!(a.observe(BridgeReply::Acknowledged), None);
    assert_eq!(a.phase, ClosePhase::Presented);
    assert!(!a.ack_timeout());
}

#[test]
fn fallback_owns_the_attempt_and_discards_late_web_decisions() {
    let mut a = attempt();
    assert!(a.ack_timeout());
    for action in [CloseAction::Tray, CloseAction::Quit, CloseAction::Cancel] {
        assert_eq!(
            a.observe(BridgeReply::Decided(CloseDecision {
                action,
                remember: true
            })),
            None
        );
    }
    assert!(!a.ack_timeout());
    assert_eq!(a.phase, ClosePhase::Fallback);
}

#[test]
fn each_decision_is_consumed_once() {
    for action in [CloseAction::Tray, CloseAction::Quit, CloseAction::Cancel] {
        let mut a = attempt();
        let decision = CloseDecision {
            action,
            remember: true,
        };
        let expected = CloseDecision {
            action,
            remember: action != CloseAction::Cancel,
        };
        assert_eq!(a.observe(BridgeReply::Decided(decision)), Some(expected));
        assert_eq!(a.observe(BridgeReply::Decided(decision)), None);
    }
}

#[test]
fn cancel_never_changes_the_saved_behavior() {
    for remember in [true, false] {
        assert_eq!(
            CloseDecision {
                action: CloseAction::Cancel,
                remember
            }
            .remembered_behavior(),
            None
        );
    }
    for (action, behavior) in [
        (CloseAction::Tray, CloseBehavior::Tray),
        (CloseAction::Quit, CloseBehavior::Quit),
    ] {
        assert_eq!(
            CloseDecision {
                action,
                remember: true
            }
            .remembered_behavior(),
            Some(behavior)
        );
        assert_eq!(
            CloseDecision {
                action,
                remember: false
            }
            .remembered_behavior(),
            None
        );
    }
}

#[test]
fn old_document_connection_and_request_do_not_match_a_live_prompt() {
    let a = attempt();
    assert!(a.matches(a.generation, &a.request.request_id));
    assert!(!a.matches(
        GenerationStamp {
            document_generation: 3,
            ..a.generation
        },
        &a.request.request_id
    ));
    assert!(!a.matches(
        GenerationStamp {
            connection_generation: 2,
            ..a.generation
        },
        &a.request.request_id
    ));
    assert!(!a.matches(a.generation, &"b".repeat(32)));
}

#[test]
fn close_action_parser_accepts_only_tray_quit_and_cancel() {
    assert_eq!(CloseAction::parse("tray"), Some(CloseAction::Tray));
    assert_eq!(CloseAction::parse("quit"), Some(CloseAction::Quit));
    assert_eq!(CloseAction::parse("cancel"), Some(CloseAction::Cancel));
    for invalid in ["", "stop", "exit", "TRAY", "shutdown"] {
        assert_eq!(CloseAction::parse(invalid), None, "{invalid}");
    }
}
