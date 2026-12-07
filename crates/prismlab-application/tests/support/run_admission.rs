use super::*;
use rusqlite::Connection;

fn configured() -> (FileDb, App, TaskId) {
    let file = FileDb::new();
    let mut app = app(&file);
    materialize(&mut app, single_step());
    dispatch(&mut app, "upstream");
    (file, app, tid("upstream"))
}

#[test]
fn pending_inputs_count_toward_the_same_limit_and_absent_inputs_release_idempotently() {
    let (_file, mut app, task) = configured();
    let before = app.run_customization(&task, "upstream-run").unwrap();
    app.admit_pending_run_turn(&task, "upstream-run", "pending-1", "conversation")
        .unwrap();
    app.admit_pending_run_turn(&task, "upstream-run", "pending-1", "conversation")
        .unwrap();
    assert_eq!(app.pending_run_turn_admissions().unwrap().len(), 1);
    for (task, run) in [(&task, "other-run"), (&tid("other-task"), "upstream-run")] {
        assert_eq!(
            app.admit_pending_run_turn(task, run, "pending-1", "conversation"),
            Err(ApplicationError::IdempotencyConflict)
        );
    }
    app.admit_pending_run_turn(&task, "upstream-run", "pending-2", "conversation")
        .unwrap();
    assert_eq!(
        app.admit_pending_run_turn(&task, "upstream-run", "pending-3", "conversation"),
        Err(ApplicationError::BudgetExhausted)
    );
    let pending = app.pending_run_turn_admissions().unwrap();
    assert_eq!(pending.len(), 2);
    assert!(
        app.run_customization(&task, "upstream-run")
            .unwrap()
            .turn_budget_exhausted
    );
    for _ in 0..2 {
        app.resolve_run_turn_admission(&pending[0], RunTurnAdmissionResolution::ConversationAbsent)
            .unwrap();
    }
    let released = app.run_customization(&task, "upstream-run").unwrap();
    assert_eq!(released.admitted_turns, 1);
    assert!(!released.turn_budget_exhausted);
    assert_eq!(released.execution_snapshot, before.execution_snapshot);
    assert_eq!(released.authorized_turn_limit, before.authorized_turn_limit);
    assert_eq!(released.budget_grants, before.budget_grants);
    app.admit_pending_run_turn(&task, "upstream-run", "pending-3", "conversation")
        .unwrap();
}

#[test]
fn recorded_inputs_survive_reopen_and_cannot_be_refunded_or_marked_pending_again() {
    let (file, mut app, task) = configured();
    app.admit_pending_run_turn(&task, "upstream-run", "recorded", "conversation")
        .unwrap();
    let pending = app.pending_run_turn_admissions().unwrap().remove(0);
    drop(app);
    let mut app = super::app(&file);
    assert_eq!(
        app.pending_run_turn_admissions().unwrap(),
        vec![pending.clone()]
    );
    for _ in 0..2 {
        app.resolve_run_turn_admission(&pending, RunTurnAdmissionResolution::ConversationRecorded)
            .unwrap();
    }
    app.admit_pending_run_turn(&task, "upstream-run", "recorded", "conversation")
        .unwrap();
    app.resolve_run_turn_admission(&pending, RunTurnAdmissionResolution::ConversationAbsent)
        .unwrap();
    assert!(app.pending_run_turn_admissions().unwrap().is_empty());
    assert_eq!(
        app.run_customization(&task, "upstream-run")
            .unwrap()
            .admitted_turns,
        1
    );
    drop(app);
    let app = super::app(&file);
    assert!(app.pending_run_turn_admissions().unwrap().is_empty());
    assert_eq!(
        app.run_customization(&task, "upstream-run")
            .unwrap()
            .admitted_turns,
        1
    );
}

#[test]
fn original_api_finalizes_pending_inputs_and_old_counts_never_enter_reconciliation() {
    let (_file, mut app, task) = configured();
    app.admit_run_turn(&task, "upstream-run", "legacy").unwrap();
    app.admit_pending_run_turn(&task, "upstream-run", "legacy", "conversation")
        .unwrap();
    assert!(app.pending_run_turn_admissions().unwrap().is_empty());
    app.admit_pending_run_turn(&task, "upstream-run", "pending", "conversation")
        .unwrap();
    let pending = app.pending_run_turn_admissions().unwrap().remove(0);
    app.admit_run_turn(&task, "upstream-run", "pending")
        .unwrap();
    assert!(app.pending_run_turn_admissions().unwrap().is_empty());
    for turn in ["legacy", "pending"] {
        app.resolve_run_turn_admission(
            &RunTurnAdmission {
                turn_id: turn.into(),
                ..pending.clone()
            },
            RunTurnAdmissionResolution::ConversationAbsent,
        )
        .unwrap();
    }
    assert_eq!(
        app.run_customization(&task, "upstream-run")
            .unwrap()
            .admitted_turns,
        2
    );
}

#[test]
fn resolution_checks_identity_and_retains_pending_on_persistence_failures() {
    let (file, mut app, task) = configured();
    app.admit_pending_run_turn(&task, "upstream-run", "pending", "conversation")
        .unwrap();
    let pending = app.pending_run_turn_admissions().unwrap().remove(0);
    for admission in [
        RunTurnAdmission {
            task_id: "other".into(),
            ..pending.clone()
        },
        RunTurnAdmission {
            run_id: "other".into(),
            ..pending.clone()
        },
    ] {
        assert_eq!(
            app.resolve_run_turn_admission(
                &admission,
                RunTurnAdmissionResolution::ConversationAbsent
            ),
            Err(ApplicationError::IdempotencyConflict)
        );
    }
    let db = Connection::open(&file.0).unwrap();
    for (sql, resolution) in [
        (
            "CREATE TRIGGER fail_resolution BEFORE DELETE ON run_turn_admissions BEGIN SELECT RAISE(ABORT, 'injected delete failure'); END;",
            RunTurnAdmissionResolution::ConversationAbsent,
        ),
        (
            "CREATE TRIGGER fail_resolution BEFORE UPDATE ON run_turn_admissions BEGIN SELECT RAISE(ABORT, 'injected update failure'); END;",
            RunTurnAdmissionResolution::ConversationRecorded,
        ),
    ] {
        db.execute_batch(sql).unwrap();
        assert_eq!(
            app.resolve_run_turn_admission(&pending, resolution),
            Err(ApplicationError::Storage)
        );
        assert_eq!(
            app.pending_run_turn_admissions().unwrap(),
            vec![pending.clone()]
        );
        db.execute_batch("DROP TRIGGER fail_resolution;").unwrap();
    }
    db.execute_batch("BEGIN IMMEDIATE;").unwrap();
    assert_eq!(
        app.resolve_run_turn_admission(&pending, RunTurnAdmissionResolution::ConversationAbsent),
        Err(ApplicationError::Busy)
    );
    db.execute_batch("ROLLBACK;").unwrap();
    drop(app);
    let mut app = super::app(&file);
    assert_eq!(
        app.pending_run_turn_admissions().unwrap(),
        vec![pending.clone()]
    );
    app.resolve_run_turn_admission(&pending, RunTurnAdmissionResolution::ConversationAbsent)
        .unwrap();
    assert_eq!(
        app.run_customization(&task, "upstream-run")
            .unwrap()
            .admitted_turns,
        0
    );
}

#[test]
fn failed_pending_admission_is_atomic_and_validates_input_and_existing_run() {
    let (file, mut app, task) = configured();
    assert_eq!(
        app.admit_pending_run_turn(&task, "upstream-run", "", "conversation"),
        Err(ApplicationError::InvalidPlan)
    );
    assert_eq!(
        app.admit_pending_run_turn(&task, "missing", "turn", "conversation"),
        Err(ApplicationError::NotFound)
    );
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch("CREATE TRIGGER fail_admission BEFORE INSERT ON run_turn_admissions BEGIN SELECT RAISE(ABORT, 'injected admission failure'); END;").unwrap();
    assert_eq!(
        app.admit_pending_run_turn(&task, "upstream-run", "turn", "conversation"),
        Err(ApplicationError::Storage)
    );
    assert!(app.pending_run_turn_admissions().unwrap().is_empty());
    assert_eq!(
        app.run_customization(&task, "upstream-run")
            .unwrap()
            .admitted_turns,
        0
    );
    assert_eq!(
        app.resolve_run_turn_admission(
            &RunTurnAdmission {
                task_id: task.as_str().into(),
                run_id: "upstream-run".into(),
                turn_id: "".into(),
                conversation_store_id: "conversation".into()
            },
            RunTurnAdmissionResolution::ConversationAbsent
        ),
        Err(ApplicationError::InvalidPlan)
    );
    db.execute_batch("DROP TRIGGER fail_admission;").unwrap();
    app.admit_pending_run_turn(&task, "upstream-run", "turn", "conversation")
        .unwrap();
}

#[test]
fn unconstrained_run_uses_the_new_protocol_without_requiring_configuration() {
    let file = FileDb::new();
    let mut app = file.app();
    let message = support::dispatch(&mut app);
    let task = support::task_id();
    for turn in ["legacy", "legacy-2"] {
        app.admit_run_turn(&task, "run-1", turn).unwrap();
    }
    app.admit_pending_run_turn(&task, "run-1", "pending", "conversation")
        .unwrap();
    let pending = app.pending_run_turn_admissions().unwrap().remove(0);
    assert_eq!(
        app.run_customization(&task, "run-1")
            .unwrap()
            .admitted_turns,
        3
    );
    app.resolve_run_turn_admission(&pending, RunTurnAdmissionResolution::ConversationAbsent)
        .unwrap();
    let budget = app.run_customization(&task, "run-1").unwrap();
    assert_eq!(budget.admitted_turns, 2);
    assert_eq!(budget.authorized_turn_limit, None);
    assert!(!budget.turn_budget_exhausted);
    assert!(budget.execution_snapshot.is_none());
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Queued);
}

#[test]
fn pending_admission_requires_and_freezes_its_conversation_store_identity() {
    let (file, mut app, task) = configured();
    assert_eq!(
        app.admit_pending_run_turn(&task, "upstream-run", "pending", ""),
        Err(ApplicationError::InvalidPlan)
    );
    app.admit_pending_run_turn(&task, "upstream-run", "pending", "original-store")
        .unwrap();
    let pending = app.pending_run_turn_admissions().unwrap().remove(0);
    assert_eq!(pending.conversation_store_id, "original-store");
    assert_eq!(
        app.admit_pending_run_turn(&task, "upstream-run", "pending", "replacement-store"),
        Err(ApplicationError::IdempotencyConflict)
    );
    let changed = RunTurnAdmission {
        conversation_store_id: "replacement-store".into(),
        ..pending.clone()
    };
    for resolution in [
        RunTurnAdmissionResolution::ConversationAbsent,
        RunTurnAdmissionResolution::ConversationRecorded,
    ] {
        assert_eq!(
            app.resolve_run_turn_admission(&changed, resolution),
            Err(ApplicationError::IdempotencyConflict)
        );
    }
    let db = Connection::open(&file.0).unwrap();
    assert!(
        db.execute(
            "UPDATE run_turn_admissions SET conversation_store_id=NULL WHERE turn_id='pending'",
            []
        )
        .is_err()
    );
    drop(app);
    let mut app = super::app(&file);
    assert_eq!(
        app.pending_run_turn_admissions().unwrap(),
        vec![pending.clone()]
    );
    app.resolve_run_turn_admission(&pending, RunTurnAdmissionResolution::ConversationRecorded)
        .unwrap();
    assert_eq!(
        app.admit_pending_run_turn(&task, "upstream-run", "pending", "replacement-store"),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(
        app.run_customization(&task, "upstream-run")
            .unwrap()
            .admitted_turns,
        1
    );
}
