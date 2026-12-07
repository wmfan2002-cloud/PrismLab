use crate::{
    close_behavior::CloseBehavior,
    closing::{BridgeReply, CloseAction, CloseDecision, GenerationStamp},
    config::Options,
    connection::Connection,
    lifecycle::ConnectionMode,
    window_close::{
        ACK_TIMEOUT, CloseRoute, DecisionGate, DecisionSource, RequestPlan, WindowClose,
        close_route, decision_allowed_for_page,
    },
};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[test]
fn all_close_modes_and_unavailable_tray_have_explicit_routes() {
    for (behavior, expected) in [
        (CloseBehavior::Ask, CloseRoute::Ask),
        (CloseBehavior::Tray, CloseRoute::Tray),
        (CloseBehavior::Quit, CloseRoute::Quit),
    ] {
        assert_eq!(close_route(true, true, behavior), expected);
        assert_eq!(close_route(true, false, behavior), CloseRoute::Quit);
        assert_eq!(close_route(false, true, behavior), CloseRoute::Quit);
    }
}

#[test]
fn fallback_uses_the_requested_ack_deadline() {
    assert_eq!(ACK_TIMEOUT.as_millis(), 1500);
}

#[test]
fn setup_and_navigation_do_not_authorize_exit() {
    let (send, receive) = mpsc::channel();
    let exiting = Arc::new(AtomicBool::new(false));
    let close = WindowClose::new(send, exiting.clone(), Arc::new(Mutex::new(None)));
    close.set_smoke(false);
    close.document_changed();
    assert!(!close.is_exiting());
    assert!(!close.may_exit());
    assert!(!close.retains_workbench());
    assert!(receive.try_recv().is_err());
    exiting.store(true, Ordering::SeqCst);
    assert!(close.is_exiting());
    assert!(
        !close.may_exit(),
        "repeat ExitRequested must wait for lifecycle completion"
    );
}

#[test]
fn navigation_acceptance_keeps_legacy_workbench_content() {
    use crate::window_close::establishes_workbench;
    assert!(!establishes_workbench(false, false));
    assert!(establishes_workbench(false, true));
    assert!(establishes_workbench(true, false));
}

#[test]
fn status_title_keeps_the_unverified_service_warning() {
    use crate::{lifecycle::ConnectionMode, window_close::status_window_title};
    assert!(
        status_window_title(ConnectionMode::ExistingUnverified, "后台已结束")
            .contains("使用版本未匹配的现有后台")
    );
    assert!(
        !status_window_title(ConnectionMode::Existing, "后台已结束").contains("已连接现有后台")
    );
}

fn connected_close() -> WindowClose {
    let (send, _receive) = mpsc::channel();
    let exiting = Arc::new(AtomicBool::new(false));
    let close = WindowClose::new(send, exiting, Arc::new(Mutex::new(None)));
    close.set_smoke(false);
    let options = Options::parse(["--smoke".into()], PathBuf::from("unused")).unwrap();
    let token = "c".repeat(64);
    let ready_path = options.private_state.join("ready.json");
    fs::write(
        &ready_path,
        serde_json::to_vec(&json!({
            "url": format!("http://127.0.0.1:43210/#token={token}"),
            "service_id": "service-close-test",
            "project_id": options.project,
            "workspace": options.workspace,
        }))
        .unwrap(),
    )
    .unwrap();
    let connection = Connection::read(&ready_path, &options, None)
        .unwrap()
        .unwrap();
    assert!(close.connected(&connection, ConnectionMode::Owned));
    assert!(close.retains_workbench());
    close
}

#[test]
fn ack_close_marks_request_presented_and_tracks_active_agents() {
    let close = connected_close();
    close.set_active_agents(4);
    assert_eq!(close.active_agents(), 4);

    let RequestPlan::AskWeb { request, .. } = close.begin_request_at(Instant::now(), 4, true)
    else {
        panic!("expected web prompt request");
    };
    assert_eq!(request.active_agents, 4);
    assert!(!close.ack_close("wrong-request-id"));
    assert!(close.ack_close(&request.request_id));

    // Document change clears any in-flight close prompt so stale acks fail.
    close.document_changed();
    assert!(!close.ack_close(&request.request_id));
}

#[test]
fn invalid_page_fallback_executes_native_decision_and_rejects_stale_or_duplicate() {
    assert!(decision_allowed_for_page(DecisionSource::WebPrompt, true));
    assert!(!decision_allowed_for_page(DecisionSource::WebPrompt, false));
    assert!(decision_allowed_for_page(
        DecisionSource::NativeFallback,
        true
    ));
    assert!(decision_allowed_for_page(
        DecisionSource::NativeFallback,
        false
    ));

    let close = connected_close();
    let t0 = Instant::now();
    let RequestPlan::AskWeb {
        generation,
        request,
    } = close.begin_request_at(t0, 1, true)
    else {
        panic!("expected initial web prompt request");
    };

    // Entering native fallback on an invalid page succeeds once and blocks late web replies.
    assert!(close.enter_fallback(generation, &request.request_id));
    assert!(!close.enter_fallback(generation, &request.request_id));
    assert_eq!(
        close.observe_reply(
            generation,
            &request.request_id,
            BridgeReply::Decided(CloseDecision {
                action: CloseAction::Quit,
                remember: false,
            })
        ),
        None
    );

    // Stale generation or wrong request_id must be rejected without clearing the active fallback.
    assert_eq!(
        close.consume_decision(
            GenerationStamp {
                document_generation: generation.document_generation + 1,
                ..generation
            },
            &request.request_id,
            DecisionSource::NativeFallback,
            false,
        ),
        DecisionGate::Reject
    );
    assert_eq!(
        close.consume_decision(
            generation,
            "wrong-request-id",
            DecisionSource::NativeFallback,
            false,
        ),
        DecisionGate::Reject
    );

    // Native fallback decision is allowed even when the page is invalid, and fires only once.
    assert_eq!(
        close.consume_decision(
            generation,
            &request.request_id,
            DecisionSource::NativeFallback,
            false,
        ),
        DecisionGate::Execute
    );
    assert_eq!(
        close.consume_decision(
            generation,
            &request.request_id,
            DecisionSource::NativeFallback,
            false,
        ),
        DecisionGate::Reject
    );

    // A rejected WebPrompt decision on an invalid page must clear the attempt rather than wedging it.
    let RequestPlan::AskWeb {
        generation: gen2,
        request: req2,
    } = close.begin_request_at(t0 + Duration::from_millis(10), 0, true)
    else {
        panic!("expected fresh attempt after fallback completed");
    };
    assert_eq!(
        close.consume_decision(gen2, &req2.request_id, DecisionSource::WebPrompt, false),
        DecisionGate::Reject
    );
    assert!(matches!(
        close.begin_request_at(t0 + Duration::from_millis(20), 0, true),
        RequestPlan::AskWeb { .. }
    ));
}

#[test]
fn second_close_after_ack_timeout_escapes_stuck_web_prompt_to_native_fallback() {
    let close = connected_close();
    let t0 = Instant::now();
    let RequestPlan::AskWeb {
        generation,
        request: req1,
    } = close.begin_request_at(t0, 2, true)
    else {
        panic!("expected initial web prompt request");
    };
    assert!(close.ack_close(&req1.request_id));

    // Rapid duplicate click before ACK_TIMEOUT is ignored to avoid double-prompting.
    assert_eq!(
        close.begin_request_at(t0 + ACK_TIMEOUT - Duration::from_millis(1), 2, true),
        RequestPlan::Ignore
    );

    // A second close request at/after ACK_TIMEOUT cancels the stuck HTML prompt and
    // immediately escalates to the native fallback dialog with a fresh request ID.
    let RequestPlan::EscapeToFallback {
        generation: gen2,
        request: req2,
        cancel_previous,
    } = close.begin_request_at(t0 + ACK_TIMEOUT, 2, true)
    else {
        panic!("expected second close to escalate to native fallback");
    };
    assert_eq!(gen2, generation);
    assert_ne!(req2.request_id, req1.request_id);
    assert_eq!(cancel_previous, Some(req1.request_id.clone()));

    // Further close requests while native fallback is already open must not spawn duplicates.
    assert_eq!(
        close.begin_request_at(t0 + ACK_TIMEOUT * 2, 2, true),
        RequestPlan::Ignore
    );

    // Late replies or decisions for the superseded HTML prompt are rejected without clearing req2.
    assert_eq!(
        close.observe_reply(
            generation,
            &req1.request_id,
            BridgeReply::Decided(CloseDecision {
                action: CloseAction::Tray,
                remember: false,
            })
        ),
        None
    );
    assert_eq!(
        close.consume_decision(
            generation,
            &req1.request_id,
            DecisionSource::WebPrompt,
            true
        ),
        DecisionGate::Reject
    );

    // The replacement native fallback decision executes even on an invalid page and clears state.
    assert_eq!(
        close.consume_decision(
            gen2,
            &req2.request_id,
            DecisionSource::NativeFallback,
            false
        ),
        DecisionGate::Execute
    );
    assert!(matches!(
        close.begin_request_at(t0 + ACK_TIMEOUT * 3, 0, true),
        RequestPlan::AskWeb { .. }
    ));
}

#[test]
fn request_without_context_routes_to_clean_quit() {
    let (send, _receive) = mpsc::channel();
    let close = WindowClose::new(
        send,
        Arc::new(AtomicBool::new(false)),
        Arc::new(Mutex::new(None)),
    );
    assert!(!close.retains_workbench());
    assert_eq!(
        close_route(close.retains_workbench(), true, CloseBehavior::Ask),
        CloseRoute::Quit
    );
    assert_eq!(
        close.begin_request_at(Instant::now(), 0, true),
        RequestPlan::QuitWithoutContext
    );
}
