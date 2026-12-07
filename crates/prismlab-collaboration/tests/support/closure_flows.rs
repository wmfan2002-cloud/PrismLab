//! Closing a channel whose process tree exits slowly (HOST_CONTRACTS §7): an
//! incomplete report keeps the channel stopping across ticks, within a bounded
//! budget, before anything falls back to reconciliation. Synthetic channels
//! only; no external Agent is started and no model is called.

use super::*;
use prismlab_application::SessionAttemptState;
use std::time::{Duration, Instant};

fn attempt_state(owner: &ProjectController, session: &str) -> SessionAttemptState {
    owner
        .application
        .session(session)
        .unwrap()
        .current_attempt()
        .state
}
fn process_state(owner: &ProjectController) -> CoordinatorProcessState {
    owner.coordinator_process().unwrap().unwrap().state
}
fn session_of(peer: &Arc<Mutex<Peer>>) -> String {
    peer.lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone()
}
fn token_of(peer: &Arc<Mutex<Peer>>) -> String {
    peer.lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .bridge_token
        .clone()
}
fn started(harness: &Harness) -> usize {
    harness.0.lock().unwrap().len()
}
/// A coordinator whose first turn has completed: its process is idle.
fn idle_coordinator() -> (Fixture, Harness, ProjectController) {
    let (fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    (fixture, harness, owner)
}
fn stop(owner: &mut ProjectController, command: &str) -> Result<(), CollaborationError> {
    let version = owner.state().unwrap().version;
    owner.control(command, version, "stop")
}

#[test]
fn project_stop_keeps_a_slow_exit_stopping_until_its_close_is_confirmed() {
    let (_fixture, harness, mut owner) = idle_coordinator();
    let peer = harness.peer("main");
    let (session, token) = (session_of(&peer), token_of(&peer));
    let processes = started(&harness);
    slow_exit(&peer, 3);
    stop(&mut owner, "stop").unwrap();
    // One incomplete report is not a failure: the process is still exiting.
    assert_eq!(shutdown_calls(&peer), 1);
    assert_eq!(process_state(&owner), CoordinatorProcessState::Stopping);
    assert_ne!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    assert!(owner.shutdown_reconciliation_pending().unwrap());
    assert!(owner.recovery().unwrap().is_none());
    assert!(owner.recovery_items().unwrap().is_empty());
    // A process being closed has no bridge capability.
    assert!(!owner.owns_bridge_token(&token));
    tick(&mut owner, 2);
    assert_eq!(shutdown_calls(&peer), 3);
    assert_eq!(process_state(&owner), CoordinatorProcessState::Stopping);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&peer), 4);
    assert_eq!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    assert!(!owner.shutdown_reconciliation_pending().unwrap());
    assert_eq!(process_state(&owner), CoordinatorProcessState::NotStarted);
    // Closed once: no further shutdown calls and no second process.
    tick(&mut owner, 3);
    assert_eq!(shutdown_calls(&peer), 4);
    assert_eq!(started(&harness), processes);
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    assert!(
        !owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .any(|m| m.delivery == MessageDelivery::Failed),
        "a confirmed slow exit records no problem"
    );
}

#[test]
fn a_close_that_never_completes_needs_reconciliation_only_after_its_budget() {
    let (_fixture, harness, mut owner) = idle_coordinator();
    let peer = harness.peer("main");
    let session = session_of(&peer);
    let processes = started(&harness);
    peer.lock().unwrap().never_closes = true;
    stop(&mut owner, "stop").unwrap();
    tick(&mut owner, 3);
    assert_eq!(shutdown_calls(&peer), 4);
    assert_eq!(process_state(&owner), CoordinatorProcessState::Stopping);
    // The budget runs out: only now is closure unknown.
    owner.set_close_budget(Duration::ZERO);
    assert_eq!(owner.tick(), Err(CollaborationError::InvalidTransition));
    assert_eq!(shutdown_calls(&peer), 5);
    assert_eq!(
        process_state(&owner),
        CoordinatorProcessState::NeedsAttention
    );
    assert_ne!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    assert!(owner.shutdown_reconciliation_pending().unwrap());
    // A failed close is not asked again by ticks, and nothing replaces it.
    tick(&mut owner, 3);
    assert_eq!(shutdown_calls(&peer), 5);
    assert_eq!(started(&harness), processes);
    // An explicit stop is a new bounded close of the same process.
    assert_eq!(
        stop(&mut owner, "stop-again"),
        Err(CollaborationError::InvalidTransition)
    );
    assert_eq!(shutdown_calls(&peer), 6);
    peer.lock().unwrap().never_closes = false;
    owner.set_close_budget(CLOSE_BUDGET);
    stop(&mut owner, "stop-after-exit").unwrap();
    assert_eq!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    assert!(!owner.shutdown_reconciliation_pending().unwrap());
    assert_eq!(started(&harness), processes);
}

#[test]
fn an_executor_close_waits_for_a_slow_exit_before_closing_its_attempt() {
    let (_fixture, harness, mut owner) = manual_repair_task();
    owner
        .dispatch_task(
            "dispatch",
            TaskDispatchRequest {
                task_id: "repair-task".into(),
                expected_version: 1,
                revision: 1,
                instance_id: "worker".into(),
                reason: "slow exit".into(),
            },
        )
        .unwrap();
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let (session, token) = (session_of(&peer), token_of(&peer));
    let processes = started(&harness);
    slow_exit(&peer, 2);
    harness.finish("worker", ChannelTurnOutcome::Failed);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&peer), 1);
    assert_ne!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    assert!(!owner.owns_bridge_token(&token));
    assert!(owner.shutdown_reconciliation_pending().unwrap());
    tick(&mut owner, 1);
    assert_ne!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&peer), 3);
    assert_eq!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    assert!(!owner.shutdown_reconciliation_pending().unwrap());
    tick(&mut owner, 2);
    assert_eq!(shutdown_calls(&peer), 3);
    assert_eq!(started(&harness), processes);
}

#[test]
fn a_reselected_coordinator_waits_for_the_previous_process_to_close() {
    let (_fixture, harness, mut owner) = idle_coordinator();
    let peer = harness.peer("main");
    let session = session_of(&peer);
    let processes = started(&harness);
    slow_exit(&peer, 2);
    // A new mode for the same instance retains its session and closes the old process asynchronously.
    let version = owner.state().unwrap().version;
    owner
        .select_coordinator(
            "fine",
            version,
            "main",
            vec!["worker".into()],
            ControlMode::Fine,
        )
        .unwrap();
    assert_eq!(shutdown_calls(&peer), 0);
    let version = owner.state().unwrap().version;
    owner.send("next", version, "for the new session").unwrap();
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&peer), 1);
    // No second coordinator process while the first is still exiting.
    assert_eq!(started(&harness), processes);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&peer), 2);
    assert_eq!(started(&harness), processes);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&peer), 3);
    let record = owner.application.session(&session).unwrap();
    assert_eq!(record.attempts.len(), 2);
    assert_eq!(record.attempts[0].state, SessionAttemptState::Closed);
    assert_eq!(
        record.current_attempt().state,
        SessionAttemptState::Starting
    );
    assert_eq!(started(&harness), processes + 1);
    tick(&mut owner, 2);
    let next = harness.peer("main");
    assert_eq!(session_of(&next), session);
    assert_eq!(
        next.lock().unwrap().context.as_ref().unwrap().mode,
        ControlMode::Fine
    );
    assert_eq!(next.lock().unwrap().turns.len(), 1);
}

#[test]
fn lab_shutdown_keeps_closing_a_slow_exit_within_the_budget() {
    let (_fixture, harness, mut owner) = idle_coordinator();
    let peer = harness.peer("main");
    let session = session_of(&peer);
    slow_exit(&peer, 3);
    owner.shutdown().unwrap();
    assert_eq!(shutdown_calls(&peer), 4);
    assert_eq!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    assert!(!owner.shutdown_reconciliation_pending().unwrap());
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
}

#[test]
fn lab_shutdown_reports_a_close_that_never_completes_after_its_budget() {
    let (_fixture, harness, mut owner) = idle_coordinator();
    let peer = harness.peer("main");
    let session = session_of(&peer);
    peer.lock().unwrap().never_closes = true;
    let budget = Duration::from_millis(300);
    owner.set_close_budget(budget);
    let start = Instant::now();
    assert_eq!(owner.shutdown(), Err(CollaborationError::InvalidTransition));
    assert!(start.elapsed() >= budget);
    assert!(shutdown_calls(&peer) >= 2, "asked again before giving up");
    assert_ne!(attempt_state(&owner, &session), SessionAttemptState::Closed);
    assert!(owner.shutdown_reconciliation_pending().unwrap());
}
