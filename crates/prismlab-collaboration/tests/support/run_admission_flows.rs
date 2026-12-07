use super::*;
use rusqlite::{Connection, OptionalExtension};

fn configured_run(owner: &mut ProjectController) -> (TaskId, DispatchReceipt) {
    configured_run_with_cap(owner, Some(1))
}

fn configured_run_with_cap(
    owner: &mut ProjectController,
    cap: Option<u32>,
) -> (TaskId, DispatchReceipt) {
    direct(owner, ControlMode::Automatic);
    let task = create(owner, definition(cap));
    let preview = owner.execution_preview(&task, "worker", 1).unwrap();
    let receipt = owner
        .dispatch_task_configured("dispatch", request(&task), preview.expected_configuration)
        .unwrap();
    (TaskId::new(task).unwrap(), receipt)
}

fn reopen(fixture: &Fixture, harness: Harness) -> Result<ProjectController, CollaborationError> {
    ProjectController::open(
        WorkspaceLease::acquire(
            &fixture.root.join("work"),
            &fixture.root.join("private"),
            ProjectId::new("project").unwrap(),
        )
        .unwrap(),
        "Test".into(),
        "user-token".into(),
        Box::new(FakeFactory(harness)),
        "http://127.0.0.1:1/api/bridge/v1".into(),
    )
}

fn admitted(owner: &ProjectController, task: &TaskId, run: &str) -> u32 {
    owner
        .application
        .run_customization(task, run)
        .unwrap()
        .admitted_turns
}

#[test]
fn failed_conversation_insert_releases_unsent_run_admission_and_retries_without_new_budget() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    let (task, receipt) = configured_run(&mut owner);
    let db = Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_turn BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'injected turn failure'); END;",
    )
    .unwrap();
    let error = (0..3).find_map(|_| owner.tick().err());
    assert_eq!(error, Some(CollaborationError::Storage));
    let peer = harness.peer("worker");
    assert!(peer.lock().unwrap().turns.is_empty());
    assert_eq!(owner.state().unwrap().authorization.used_turns, 0);
    let inputs = owner
        .conversation
        .pending_for("worker", Some(&receipt.run_id), 16)
        .unwrap();
    assert_eq!(inputs.len(), 2);
    assert!(
        inputs
            .iter()
            .all(|input| input.delivery == MessageDelivery::Queued && input.turn_id.is_none())
    );
    assert_eq!(
        owner
            .application
            .run_customization(&task, &receipt.run_id)
            .unwrap()
            .admitted_turns,
        0,
        "a Conversation rollback must not consume an unsent Run input"
    );

    db.execute_batch("DROP TRIGGER reject_turn;").unwrap();
    tick(&mut owner, 3);
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 1);
    let budget = owner
        .application
        .run_customization(&task, &receipt.run_id)
        .unwrap();
    assert_eq!(budget.admitted_turns, 1);
    assert_eq!(budget.authorized_turn_limit, Some(1));
    assert!(budget.budget_grants.is_empty());
    owner.shutdown().unwrap();
}

#[test]
fn a_pending_input_without_a_turn_is_repaired_on_reopen_without_waking_paused_work() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    let (task, receipt) = configured_run(&mut owner);
    owner
        .application
        .admit_pending_run_turn(
            &task,
            &receipt.run_id,
            "crash-before-turn",
            owner.conversation.store_id(),
        )
        .unwrap();
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    owner
        .control(
            "pause-before-reopen",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    drop(owner);
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 0);
    assert!(
        owner
            .application
            .pending_run_turn_admissions()
            .unwrap()
            .is_empty()
    );
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    tick(&mut owner, 2);
    assert!(harness.0.lock().unwrap().is_empty());
    assert_eq!(owner.state().unwrap().authorization.used_turns, 0);
    assert_eq!(
        owner
            .conversation
            .pending_for("worker", Some(&receipt.run_id), 16)
            .unwrap()
            .len(),
        2
    );
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    assert!(
        owner
            .application
            .run_customization(&task, &receipt.run_id)
            .unwrap()
            .budget_grants
            .is_empty()
    );
    owner.shutdown().unwrap();
}

#[test]
fn recorded_pending_inputs_are_finalized_on_reopen_including_finished_and_uncertain_turns() {
    for state in [
        TurnState::Writing,
        TurnState::Completed,
        TurnState::Reconcile,
    ] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        let (task, receipt) = configured_run(&mut owner);
        tick(&mut owner, 2);
        let pending = owner.application.pending_run_turn_admissions().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
        owner
            .conversation
            .update_turn(&pending[0].turn_id, state, None)
            .unwrap();
        drop(owner);
        let after = Harness::default();
        let mut owner = fixture.owner(after.clone());
        assert!(
            owner
                .application
                .pending_run_turn_admissions()
                .unwrap()
                .is_empty()
        );
        assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
        assert_eq!(owner.state().unwrap().authorization.used_turns, 1);
        let stored = owner.conversation.turn(&pending[0].turn_id).unwrap();
        assert_eq!(
            stored.state,
            if state == TurnState::Completed {
                state
            } else {
                TurnState::Interrupted
            }
        );
        tick(&mut owner, 2);
        assert!(after.0.lock().unwrap().is_empty());
        assert_eq!(owner.state().unwrap().control, LabControl::Active);
        owner.shutdown().unwrap();
    }
}

#[test]
fn tick_repairs_pending_inputs_while_paused_and_at_the_project_turn_limit() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    let (task, receipt) = configured_run_with_cap(&mut owner, Some(2));
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    owner
        .application
        .admit_pending_run_turn(
            &task,
            &receipt.run_id,
            "paused-pending",
            owner.conversation.store_id(),
        )
        .unwrap();
    tick(&mut owner, 1);
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 0);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert!(harness.0.lock().unwrap().is_empty());
    owner
        .authorize(
            "one-project-turn",
            owner.state().unwrap().version,
            true,
            true,
            1,
        )
        .unwrap();
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    owner
        .application
        .admit_pending_run_turn(
            &task,
            &receipt.run_id,
            "budget-pending",
            owner.conversation.store_id(),
        )
        .unwrap();
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 2);
    tick(&mut owner, 2);
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    let state = owner.state().unwrap();
    assert_eq!(state.authorization.used_turns, 1);
    assert_eq!(state.authorization.max_turns, 1);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
    assert!(
        owner
            .application
            .pending_run_turn_admissions()
            .unwrap()
            .is_empty()
    );
    owner.shutdown().unwrap();
}

#[test]
fn failed_compensation_is_durable_and_retries_before_run_budget_gating() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    let (task, receipt) = configured_run(&mut owner);
    let conversation = Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    conversation.execute_batch("CREATE TRIGGER fail_turn BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT, 'turn failure'); END;").unwrap();
    let app = Connection::open(owner.lease.database_path()).unwrap();
    app.execute_batch("CREATE TRIGGER fail_compensation BEFORE DELETE ON run_turn_admissions BEGIN SELECT RAISE(ABORT, 'compensation failure'); END;").unwrap();
    assert_eq!(
        (0..3).find_map(|_| owner.tick().err()),
        Some(CollaborationError::Storage)
    );
    let peer = harness.peer("worker");
    assert!(peer.lock().unwrap().turns.is_empty());
    let pending = owner.application.pending_run_turn_admissions().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    conversation
        .execute_batch("DROP TRIGGER fail_turn;")
        .unwrap();
    assert_eq!(owner.tick(), Err(CollaborationError::Storage));
    assert_eq!(
        owner.application.pending_run_turn_admissions().unwrap(),
        pending
    );
    assert!(peer.lock().unwrap().turns.is_empty());
    app.execute_batch("DROP TRIGGER fail_compensation;")
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    assert_ne!(peer.lock().unwrap().turns[0].0, pending[0].turn_id);
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 1);
    owner.shutdown().unwrap();
}

#[test]
fn failed_pending_resolution_on_open_keeps_the_same_recoverable_admission() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    let (task, receipt) = configured_run(&mut owner);
    owner
        .application
        .admit_pending_run_turn(
            &task,
            &receipt.run_id,
            "pending-on-open",
            owner.conversation.store_id(),
        )
        .unwrap();
    let pending = owner.application.pending_run_turn_admissions().unwrap();
    let app = Connection::open(owner.lease.database_path()).unwrap();
    app.execute_batch("CREATE TRIGGER fail_compensation BEFORE DELETE ON run_turn_admissions BEGIN SELECT RAISE(ABORT, 'compensation failure'); END;").unwrap();
    drop(owner);
    assert_eq!(
        reopen(&fixture, Harness::default()).unwrap_err(),
        CollaborationError::Storage
    );
    assert_eq!(
        app.query_row(
            "SELECT count(*) FROM run_turn_admissions WHERE pending_conversation=1",
            [],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
    app.execute_batch("DROP TRIGGER fail_compensation;")
        .unwrap();
    let mut owner = fixture.owner(Harness::default());
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 0);
    assert!(
        owner
            .application
            .pending_run_turn_admissions()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        owner.conversation.turn(&pending[0].turn_id),
        Err(CollaborationError::NotFound)
    );
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    owner.shutdown().unwrap();
}

#[test]
fn failed_marker_cleanup_does_not_insert_a_new_gate_between_turn_commit_and_native_send() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    let (task, receipt) = configured_run(&mut owner);
    let app = Connection::open(owner.lease.database_path()).unwrap();
    app.execute_batch("CREATE TRIGGER fail_finalize BEFORE UPDATE ON run_turn_admissions BEGIN SELECT RAISE(ABORT, 'finalization failure'); END;").unwrap();
    tick(&mut owner, 2);
    let peer = harness.peer("worker");
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    let pending = owner.application.pending_run_turn_admissions().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(owner.tick(), Err(CollaborationError::Storage));
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    assert_eq!(
        owner.application.pending_run_turn_admissions().unwrap(),
        pending
    );
    app.execute_batch("DROP TRIGGER fail_finalize;").unwrap();
    tick(&mut owner, 2);
    assert!(
        owner
            .application
            .pending_run_turn_admissions()
            .unwrap()
            .is_empty()
    );
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn failed_and_mismatched_turn_queries_never_refund_pending_inputs() {
    for (mutation, restore, expected) in [
        (
            "ALTER TABLE turns RENAME TO saved_turns;",
            "ALTER TABLE saved_turns RENAME TO turns;",
            CollaborationError::Storage,
        ),
        (
            "UPDATE turns SET record='not-json';",
            "",
            CollaborationError::CorruptStore,
        ),
        (
            "UPDATE turns SET record=json_set(record,'$.id','different-turn');",
            "",
            CollaborationError::CorruptStore,
        ),
        (
            "UPDATE turns SET record=json_set(record,'$.task_id','different-task');",
            "",
            CollaborationError::CorruptStore,
        ),
        (
            "UPDATE turns SET record=json_set(record,'$.run_id','different-run');",
            "",
            CollaborationError::CorruptStore,
        ),
    ] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        let (task, receipt) = configured_run(&mut owner);
        tick(&mut owner, 2);
        let pending = owner.application.pending_run_turn_admissions().unwrap();
        assert_eq!(pending.len(), 1);
        let turn = owner.conversation.turn(&pending[0].turn_id).unwrap();
        let db = Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
        db.execute_batch(mutation).unwrap();
        for _ in 0..2 {
            assert_eq!(owner.tick(), Err(expected));
            assert_eq!(
                owner.application.pending_run_turn_admissions().unwrap(),
                pending
            );
            assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
            assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
        }
        if restore.is_empty() {
            db.execute(
                "UPDATE turns SET record=?1",
                [serde_json::to_string(&turn).unwrap()],
            )
            .unwrap();
        } else {
            db.execute_batch(restore).unwrap();
        }
        tick(&mut owner, 2);
        assert!(
            owner
                .application
                .pending_run_turn_admissions()
                .unwrap()
                .is_empty()
        );
        assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
        owner.shutdown().unwrap();
    }
}

#[test]
fn a_failed_executor_send_stays_local_retains_counts_and_never_replays_the_input() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    let (task, receipt) = configured_run(&mut owner);
    tick(&mut owner, 1);
    let peer = harness.peer("worker");
    peer.lock().unwrap().turn_send_failures = 1;
    owner.tick().unwrap();
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    let turn = peer.lock().unwrap().turns[0].0.clone();
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Reconcile
    );
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 1);
    tick(&mut owner, 2);
    assert!(
        owner
            .application
            .pending_run_turn_admissions()
            .unwrap()
            .is_empty()
    );
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    let diagnostics = owner
        .conversation
        .messages(None, Some(task.as_str()), 256)
        .unwrap();
    assert_eq!(
        diagnostics
            .items
            .iter()
            .filter(|message| {
                message.id.ends_with(&format!("{turn}-send-failed"))
                    && message.instance_id.as_deref() == Some("worker")
                    && message.run_id.as_deref() == Some(receipt.run_id.as_str())
            })
            .count(),
        1
    );
    owner.shutdown().unwrap();
}

#[test]
fn uncertain_executor_writes_keep_the_coordinator_active_and_do_not_replay_worker_input() {
    for failure in ["input", "permission", "stop"] {
        let (_fixture, harness, mut owner) = running_in(
            AgentRuntime::Codex,
            AgentRuntime::Claude,
            ControlMode::Automatic,
        );
        let task = dispatch(&mut owner, &harness);
        tick(&mut owner, 2);
        let peer = harness.peer("worker");
        let turn = peer.lock().unwrap().turns[0].0.clone();
        let run = owner.conversation.turn(&turn).unwrap().run_id.unwrap();
        let (write_id, turn_key) = match failure {
            "input" => (1, Some(turn.clone())),
            "permission" => {
                peer.lock()
                    .unwrap()
                    .events
                    .push_back(ChannelEvent::PermissionRequested {
                        turn_key: turn.clone(),
                        request_id: "uncertain-permission".into(),
                        tool_item_id: None,
                        kind: "Read".into(),
                        payload: json!({"file_path":"safe.txt"}),
                    });
                tick(&mut owner, 1);
                assert_eq!(peer.lock().unwrap().permissions.len(), 1);
                (1001, Some(turn.clone()))
            }
            "stop" => {
                tick(&mut owner, 1);
                owner
                    .control_scoped(
                        "stop-worker",
                        owner.state().unwrap().version,
                        "stop",
                        ControlScope::Run {
                            task_id: task.clone(),
                            run_id: run.clone(),
                        },
                    )
                    .unwrap();
                (1000, Some(turn.clone()))
            }
            _ => unreachable!(),
        };
        // Keep the native result uncertain: there is no subsequent terminal
        // event that could prove the turn completed or the process exited.
        peer.lock().unwrap().events = VecDeque::from([ChannelEvent::WriteCompleted {
            write_id,
            turn_key,
            outcome: WriteOutcome::Indeterminate {
                bytes_confirmed: 1,
                kind: std::io::ErrorKind::BrokenPipe,
            },
        }]);
        owner.tick().unwrap();
        assert_eq!(
            owner.state().unwrap().control,
            LabControl::Active,
            "{failure}"
        );
        assert_eq!(
            owner.conversation.turn(&turn).unwrap().state,
            TurnState::Reconcile
        );
        let notices = owner.conversation.messages(None, Some(&task), 256).unwrap();
        assert!(notices.items.iter().any(|message| {
            message.kind == MessageKind::Status
                && message.id.ends_with("unconfirmed")
                && message.instance_id.as_deref() == Some("worker")
                && message.run_id.as_deref() == Some(run.as_str())
        }));
        owner
            .send_worker("queued-worker", &task, &run, "wait for recovery")
            .unwrap();
        harness.finish("main", ChannelTurnOutcome::Completed);
        tick(&mut owner, 3);
        assert_eq!(owner.state().unwrap().control, LabControl::Active);
        assert_eq!(peer.lock().unwrap().turns.len(), 1);
        assert_eq!(
            owner
                .conversation
                .message("user-worker-queued-worker")
                .unwrap()
                .delivery,
            MessageDelivery::Queued
        );
        assert!(harness.peer("main").lock().unwrap().turns.len() > 1);
        owner.shutdown().unwrap();
    }
}

#[test]
fn pending_recovery_refuses_missing_or_new_empty_conversation_stores_without_creating_evidence() {
    for replacement in ["missing", "uninitialized", "initialized", "initialized-v9"] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness);
        let (task, receipt) = configured_run(&mut owner);
        tick(&mut owner, 2);
        assert_eq!(
            owner
                .application
                .pending_run_turn_admissions()
                .unwrap()
                .len(),
            1
        );
        drop(owner);
        let path = fixture.root.join("private/collaboration.sqlite");
        let saved = fixture.root.join("private/original-conversation.sqlite");
        std::fs::rename(&path, &saved).unwrap();
        if replacement == "uninitialized" {
            std::fs::write(&path, []).unwrap();
        } else if replacement.starts_with("initialized") {
            drop(ConversationStore::open(&path, "project").unwrap());
            if replacement == "initialized-v9" {
                let db = Connection::open(&path).unwrap();
                db.execute_batch("DROP TABLE execution_control_records; DROP TABLE member_assignment_questions; DROP TABLE member_assignment_decisions; DROP TABLE member_assignment_sources; DROP TABLE cost_reservations; DROP TABLE run_usage_prices; DROP TABLE message_references; DROP TABLE material_evidence; DROP TABLE conversation_identity; DELETE FROM conversation_migrations WHERE version>=10; PRAGMA user_version=9;").unwrap();
            }
        }
        for _ in 0..2 {
            let expected = if replacement == "missing" {
                CollaborationError::Storage
            } else {
                CollaborationError::CorruptStore
            };
            assert_eq!(reopen(&fixture, Harness::default()).unwrap_err(), expected);
            if replacement == "uninitialized" {
                let empty = Connection::open(&path).unwrap();
                assert_eq!(
                    empty
                        .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                        .unwrap(),
                    0
                );
            } else if replacement == "missing" {
                assert!(!path.exists());
            }
            let app = Connection::open(fixture.root.join("private/lab.sqlite")).unwrap();
            assert_eq!(
                app.query_row(
                    "SELECT count(*) FROM run_turn_admissions WHERE pending_conversation=1",
                    [],
                    |r| r.get::<_, u32>(0)
                )
                .unwrap(),
                1
            );
        }
        if replacement != "missing" {
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::rename(&saved, &path).unwrap();
        let after = Harness::default();
        let mut owner = fixture.owner(after.clone());
        assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
        assert!(
            owner
                .application
                .pending_run_turn_admissions()
                .unwrap()
                .is_empty()
        );
        assert_eq!(owner.state().unwrap().authorization.used_turns, 1);
        tick(&mut owner, 2);
        assert!(after.0.lock().unwrap().is_empty());
        owner.shutdown().unwrap();
    }
}

#[test]
fn original_admission_does_not_require_a_conversation_record_on_open() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    let (task, receipt) = configured_run(&mut owner);
    owner
        .application
        .admit_run_turn(&task, &receipt.run_id, "legacy-direct-api")
        .unwrap();
    drop(owner);
    let path = fixture.root.join("private/collaboration.sqlite");
    std::fs::rename(
        &path,
        fixture.root.join("private/unused-conversation.sqlite"),
    )
    .unwrap();
    let mut owner = fixture.owner(Harness::default());
    assert!(path.is_file());
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    assert!(
        owner
            .application
            .pending_run_turn_admissions()
            .unwrap()
            .is_empty()
    );
    tick(&mut owner, 1);
    assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
    owner.shutdown().unwrap();
}

#[test]
fn conversation_v9_migration_creates_one_persistent_identity_and_preserves_evidence() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured_run(&mut owner);
    tick(&mut owner, 3);
    let turn_id = harness.peer("worker").lock().unwrap().turns[0].0.clone();
    let turn = owner.conversation.turn(&turn_id).unwrap();
    let state = owner.state().unwrap();
    drop(owner);
    let path = fixture.root.join("private/collaboration.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE execution_control_records; DROP TABLE member_assignment_questions; DROP TABLE member_assignment_decisions; DROP TABLE member_assignment_sources; DROP TABLE cost_reservations; DROP TABLE run_usage_prices; DROP TABLE message_references; DROP TABLE material_evidence; DROP TABLE conversation_identity; DELETE FROM conversation_migrations WHERE version>=10; PRAGMA user_version=9;").unwrap();
    drop(db);
    let store = ConversationStore::open(&path, "project").unwrap();
    let source = store.store_id().to_owned();
    assert!(!source.is_empty());
    assert_eq!(store.turn(&turn_id).unwrap(), turn);
    assert!(store.state().unwrap() == state);
    let db = Connection::open(&path).unwrap();
    let backup: String = db
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=10",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let old = Connection::open(backup).unwrap();
    assert_eq!(
        old.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        9
    );
    assert!(old.prepare("SELECT id FROM conversation_identity").is_err());
    assert_eq!(
        old.query_row(
            "SELECT count(*) FROM turns WHERE id=?1",
            [&turn_id],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
    drop(old);
    drop(store);
    for _ in 0..2 {
        let store = ConversationStore::open(&path, "project").unwrap();
        assert_eq!(store.store_id(), source);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM conversation_migrations WHERE version=10",
                [],
                |row| row.get::<_, u32>(0)
            )
            .unwrap(),
            1
        );
    }
    let other = ConversationStore::open(
        &fixture.root.join("private/other-conversation.sqlite"),
        "project",
    )
    .unwrap();
    assert_ne!(other.store_id(), source);
}

#[test]
fn pending_recovery_never_regenerates_a_missing_or_changed_source_identity() {
    for mutation in [
        "DELETE FROM conversation_identity;",
        "UPDATE conversation_identity SET id='';",
        "UPDATE conversation_identity SET id='replacement-store';",
    ] {
        let fixture = Fixture::new();
        let mut owner = fixture.owner(Harness::default());
        let (task, receipt) = configured_run(&mut owner);
        tick(&mut owner, 2);
        let pending = owner
            .application
            .pending_run_turn_admissions()
            .unwrap()
            .remove(0);
        assert_eq!(pending.conversation_store_id, owner.conversation.store_id());
        drop(owner);
        let db = Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
        db.execute_batch(mutation).unwrap();
        let original: Option<String> = db
            .query_row(
                "SELECT id FROM conversation_identity WHERE singleton=1",
                [],
                |row| row.get(0),
            )
            .optional()
            .unwrap();
        for _ in 0..2 {
            assert_eq!(
                reopen(&fixture, Harness::default()).unwrap_err(),
                CollaborationError::CorruptStore
            );
            let retained: Option<String> = db
                .query_row(
                    "SELECT id FROM conversation_identity WHERE singleton=1",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .unwrap();
            assert_eq!(retained, original);
            let app = Connection::open(fixture.root.join("private/lab.sqlite")).unwrap();
            assert_eq!(app.query_row("SELECT conversation_store_id FROM run_turn_admissions WHERE pending_conversation=1", [], |row| row.get::<_, String>(0)).unwrap(), pending.conversation_store_id);
        }
        db.execute("DELETE FROM conversation_identity", []).unwrap();
        db.execute(
            "INSERT INTO conversation_identity(singleton,id) VALUES(1,?1)",
            [&pending.conversation_store_id],
        )
        .unwrap();
        let mut owner = fixture.owner(Harness::default());
        assert_eq!(owner.conversation.store_id(), pending.conversation_store_id);
        assert_eq!(admitted(&owner, &task, &receipt.run_id), 1);
        assert!(
            owner
                .application
                .pending_run_turn_admissions()
                .unwrap()
                .is_empty()
        );
        owner.shutdown().unwrap();
    }
}
