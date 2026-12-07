mod support;
use prismlab_application::*;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::atomic::Ordering,
};
use support::*;

#[test]
fn claim_pipe_write_and_native_confirmation_have_distinct_states() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    let claim = app
        .claim_message("dispatch", id, "token".into(), 10, 100)
        .unwrap();
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Claimed);
    assert_eq!(
        app.acknowledge_native("runtime", &claim),
        Err(ApplicationError::InvalidTransition)
    );
    let state = app
        .deliver_claim("dispatch", &claim, 11, |message| {
            assert_eq!(message.requirements.as_ref().unwrap().goal, "goal");
            WriteReceipt::Written { bytes: 16 }
        })
        .unwrap();
    assert_eq!(state, DeliveryState::Written);
    assert!(!app.task(&task_id()).unwrap().task.runs()[0].delivered);
    app.acknowledge_native("runtime", &claim).unwrap();
    app.acknowledge_native("runtime", &claim).unwrap();
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Confirmed);
    assert_eq!(
        app.attempts(id).unwrap()[0].receipt,
        Some(WriteReceipt::Written { bytes: 16 })
    );
    assert!(!app.task(&task_id()).unwrap().task.runs()[0].started);
}

#[test]
fn paused_cancelled_or_revised_claim_is_rechecked_before_callback() {
    for control in [
        Command::Pause {
            reason: "hold".into(),
        },
        Command::Cancel {
            reason: "stop".into(),
        },
        Command::Revise {
            revision: 1,
            requirements: requirements("new goal"),
            reason: "approved".into(),
        },
    ] {
        let file = FileDb::new();
        let mut app = file.app();
        let id = dispatch(&mut app);
        let claim = app
            .claim_message("dispatch", id, "token".into(), 0, 100)
            .unwrap();
        execute(&mut app, "control", control);
        assert_eq!(
            app.deliver_claim("dispatch", &claim, 1, |_| panic!(
                "blocked callback must not run"
            )),
            Err(ApplicationError::DeliveryBlocked)
        );
        assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Claimed);
    }
}

#[test]
fn policy_revocation_between_claim_and_write_prevents_sending() {
    let file = FileDb::new();
    let policy = TestPolicy::default();
    let denied = policy.deny.clone();
    let mut app = Application::new(file.open(), policy);
    let id = dispatch(&mut app);
    denied.store(true, Ordering::SeqCst);
    assert_eq!(
        app.claim_message("dispatch", id, "denied".into(), 0, 10),
        Err(ApplicationError::PolicyDenied)
    );
    denied.store(false, Ordering::SeqCst);
    let claim = app
        .claim_message("dispatch", id, "token".into(), 0, 10)
        .unwrap();
    denied.store(true, Ordering::SeqCst);
    assert_eq!(
        app.deliver_claim("dispatch", &claim, 1, |_| panic!("revoked")),
        Err(ApplicationError::PolicyDenied)
    );
}

#[test]
fn definite_nonwrite_is_requeueable_but_previous_token_cannot_confirm_new_attempt() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    let old = app
        .claim_message("dispatch", id, "old".into(), 0, 100)
        .unwrap();
    assert_eq!(
        app.deliver_claim("dispatch", &old, 1, |_| WriteReceipt::NotWritten)
            .unwrap(),
        DeliveryState::Queued
    );
    assert_eq!(
        app.claim_message("dispatch", id, "old".into(), 2, 100),
        Err(ApplicationError::StaleClaim)
    );
    let new = app
        .claim_message("dispatch", id, "new".into(), 2, 100)
        .unwrap();
    assert_eq!(new.attempt, 2);
    assert_eq!(
        app.acknowledge_native("runtime", &old),
        Err(ApplicationError::StaleClaim)
    );
    assert_eq!(
        app.deliver_claim("dispatch", &old, 3, |_| panic!("stale")),
        Err(ApplicationError::StaleClaim)
    );
    app.deliver_claim("dispatch", &new, 3, |_| WriteReceipt::Written { bytes: 20 })
        .unwrap();
    assert_eq!(app.attempts(id).unwrap().len(), 2);
    assert_eq!(app.attempts(id).unwrap()[0].state, "not_written");
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Written);
}

#[test]
fn expired_unattempted_claim_is_safe_but_written_and_uncertain_attempts_never_auto_replay() {
    for receipt in [
        None,
        Some(WriteReceipt::Written { bytes: 20 }),
        Some(WriteReceipt::Indeterminate { bytes_confirmed: 0 }),
    ] {
        let file = FileDb::new();
        let mut app = file.app();
        let id = dispatch(&mut app);
        let claim = app
            .claim_message("dispatch", id, "first".into(), 0, 10)
            .unwrap();
        if let Some(receipt) = receipt.clone() {
            app.deliver_claim("dispatch", &claim, 1, |_| receipt)
                .unwrap();
        }
        drop(app);
        let mut app = file.app();
        let recovered = app.recover_expired("dispatch", 10).unwrap();
        if receipt.is_none() {
            assert_eq!(recovered.safely_requeued, 1);
            assert_eq!(
                app.deliver_claim("dispatch", &claim, 11, |_| panic!("expired")),
                Err(ApplicationError::StaleClaim)
            );
            app.claim_message("dispatch", id, "next".into(), 11, 10)
                .unwrap();
        } else {
            assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Reconcile);
            assert_eq!(
                app.claim_message("dispatch", id, "next".into(), 11, 10),
                Err(ApplicationError::InvalidTransition)
            );
            assert_eq!(
                app.recover_expired("dispatch", 20)
                    .unwrap()
                    .needs_reconciliation,
                0
            );
            app.acknowledge_native("runtime", &claim).unwrap();
            assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Confirmed);
        }
    }
}

#[test]
fn crash_between_write_fence_and_result_keeps_uncertainty_on_reopen() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    let claim = app
        .claim_message("dispatch", id, "token".into(), 0, 10)
        .unwrap();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        app.deliver_claim("dispatch", &claim, 1, |_| panic!("synthetic crash"))
    }));
    assert!(outcome.is_err());
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Writing);
    drop(app);
    let mut app = file.app();
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Writing);
    assert_eq!(
        app.recover_expired("dispatch", 10)
            .unwrap()
            .needs_reconciliation,
        1
    );
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Reconcile);
    assert_eq!(app.attempts(id).unwrap()[0].receipt, None);
}

#[test]
fn native_ack_before_pipe_receipt_is_retained_without_downgrade() {
    for receipt in [
        WriteReceipt::Written { bytes: 20 },
        WriteReceipt::Indeterminate {
            bytes_confirmed: 20,
        },
    ] {
        let file = FileDb::new();
        let mut app = file.app();
        let id = dispatch(&mut app);
        let mut observer = file.app();
        let claim = app
            .claim_message("dispatch", id, "token".into(), 0, 10)
            .unwrap();
        let state = app
            .deliver_claim("dispatch", &claim, 1, |_| {
                observer.acknowledge_native("runtime", &claim).unwrap();
                receipt.clone()
            })
            .unwrap();
        assert_eq!(state, DeliveryState::Confirmed);
        assert_eq!(app.attempts(id).unwrap()[0].receipt, Some(receipt));
    }
}

#[test]
fn recovery_during_callback_keeps_later_receipt_from_the_same_attempt() {
    for receipt in [
        WriteReceipt::Written { bytes: 20 },
        WriteReceipt::Indeterminate { bytes_confirmed: 1 },
        WriteReceipt::NotWritten,
    ] {
        let file = FileDb::new();
        let mut app = file.app();
        let id = dispatch(&mut app);
        let mut recovery = file.app();
        let claim = app
            .claim_message("dispatch", id, "token".into(), 0, 10)
            .unwrap();
        let state = app
            .deliver_claim("dispatch", &claim, 1, |_| {
                assert_eq!(
                    recovery
                        .recover_expired("dispatch", 10)
                        .unwrap()
                        .needs_reconciliation,
                    1
                );
                receipt.clone()
            })
            .unwrap();
        assert_eq!(
            state,
            if receipt == WriteReceipt::NotWritten {
                DeliveryState::Queued
            } else {
                DeliveryState::Reconcile
            }
        );
        assert_eq!(app.attempts(id).unwrap()[0].receipt, Some(receipt));
    }
}

#[test]
fn stop_delivery_is_allowed_while_paused_but_feedback_waits_for_resume() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    let stopped = execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "hold".into(),
        },
    )
    .outbox_ids[0];
    let feedback = record(&mut app, "start", fact(FactKind::Started)).outbox_ids[0];
    assert_eq!(
        app.claim_message("dispatch", feedback, "blocked".into(), 0, 10),
        Err(ApplicationError::DeliveryBlocked)
    );
    let claim = app
        .claim_message("dispatch", stopped, "stop".into(), 0, 10)
        .unwrap();
    app.deliver_claim("dispatch", &claim, 1, |m| {
        assert_eq!(m.kind, MessageKind::Stop);
        WriteReceipt::Written { bytes: 20 }
    })
    .unwrap();
    execute(&mut app, "resume", Command::Resume);
    let feedback_claim = app
        .claim_message("dispatch", feedback, "feedback".into(), 2, 10)
        .unwrap();
    app.deliver_claim("dispatch", &feedback_claim, 3, |m| {
        assert_eq!(m.recipient, Recipient::Instance("coordinator".into()));
        WriteReceipt::Written { bytes: 20 }
    })
    .unwrap();
    assert_eq!(
        app.acknowledge_native("runtime", &feedback_claim),
        Err(ApplicationError::Forbidden)
    );
    app.acknowledge_native("coordinator-runtime", &feedback_claim)
        .unwrap();
}

#[test]
fn obsolete_stop_after_resume_and_execution_after_exit_are_blocked() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    let stop = execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "hold".into(),
        },
    )
    .outbox_ids[0];
    execute(&mut app, "resume", Command::Resume);
    assert_eq!(
        app.claim_message("dispatch", stop, "stop".into(), 0, 10),
        Err(ApplicationError::DeliveryBlocked)
    );
    record(&mut app, "exit", fact(FactKind::Exited(Exit::Failed)));
    assert_eq!(
        app.claim_message("dispatch", id, "execute".into(), 0, 10),
        Err(ApplicationError::DeliveryBlocked)
    );
}

#[test]
fn invalid_claims_permissions_and_times_do_not_invoke_transport() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    assert_eq!(
        app.claim_message("user", id, "token".into(), 0, 10),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.claim_message("dispatch", id, "".into(), 0, 10),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.claim_message("dispatch", id, "zero".into(), 0, 0),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.claim_message("dispatch", id, "overflow".into(), u64::MAX, 1),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.recover_expired("dispatch", u64::MAX),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(app.outbox(999), Err(ApplicationError::NotFound));
    let claim = app
        .claim_message("dispatch", id, "token".into(), 0, 10)
        .unwrap();
    let mut wrong = claim.clone();
    wrong.token = "other".into();
    assert_eq!(
        app.deliver_claim("dispatch", &wrong, 1, |_| panic!("wrong token")),
        Err(ApplicationError::StaleClaim)
    );
    wrong = claim.clone();
    wrong.lease_until += 1;
    assert_eq!(
        app.deliver_claim("dispatch", &wrong, 1, |_| panic!("wrong lease")),
        Err(ApplicationError::StaleClaim)
    );
    assert_eq!(
        app.deliver_claim("dispatch", &claim, 10, |_| panic!("expired")),
        Err(ApplicationError::StaleClaim)
    );
    assert_eq!(
        app.deliver_claim("dispatch", &claim, 1, |_| WriteReceipt::Written {
            bytes: 0
        }),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Writing);
}

#[test]
fn user_routing_is_fixed_when_no_coordinator_is_selected() {
    let file = FileDb::new();
    let mut app = file.app();
    execute(
        &mut app,
        "create",
        Command::Create {
            coordinator: None,
            requirements: requirements("goal"),
        },
    );
    authorize(&mut app, "grant-1", 1, Target::NewRun);
    execute(
        &mut app,
        "dispatch",
        Command::Dispatch {
            run: "run-1".into(),
            authorization: "grant-1".into(),
            retry: None,
        },
    );
    let id = record(&mut app, "start", fact(FactKind::Started)).outbox_ids[0];
    let claim = app
        .claim_message("dispatch", id, "user-receipt".into(), 0, 10)
        .unwrap();
    app.deliver_claim("dispatch", &claim, 1, |m| {
        assert_eq!(m.recipient, Recipient::User);
        assert_eq!(m.reply_to, Recipient::User);
        WriteReceipt::Written { bytes: 20 }
    })
    .unwrap();
    app.acknowledge_native("user", &claim).unwrap();
}
