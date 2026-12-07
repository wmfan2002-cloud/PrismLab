use super::*;
use prismlab_application::{Command, CommandRequest, Requirements, Target};

fn create(owner: &mut ProjectController, id: &str, coordinator: Option<&str>) {
    owner
        .application
        .execute(
            "user-token",
            CommandRequest {
                id: format!("create-{id}"),
                task_id: TaskId::new(id).unwrap(),
                expected_version: Some(0),
                command: Command::Create {
                    coordinator: coordinator.map(Into::into),
                    requirements: serde_json::from_value::<Requirements>(requirement()).unwrap(),
                },
            },
        )
        .unwrap();
}
fn execute(owner: &mut ProjectController, id: &str, command: &str, operation: Command) {
    let task = TaskId::new(id).unwrap();
    let version = owner.application.task(&task).unwrap().version;
    owner
        .application
        .execute(
            "user-token",
            CommandRequest {
                id: command.into(),
                task_id: task,
                expected_version: Some(version),
                command: operation,
            },
        )
        .unwrap();
}
fn queued(owner: &mut ProjectController, id: &str) {
    create(owner, id, Some("main"));
    execute(
        owner,
        id,
        &format!("grant-{id}"),
        Command::Authorize {
            authorization: format!("auth-{id}"),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    execute(
        owner,
        id,
        &format!("dispatch-{id}"),
        Command::Dispatch {
            run: format!("run-{id}"),
            authorization: format!("auth-{id}"),
            retry: None,
        },
    );
}
fn confirmation(owner: &ProjectController, to: Option<&str>) -> HandoffConfirmation {
    HandoffConfirmation {
        expected_preview: owner
            .coordinator_preview(to, vec!["main".into()], ControlMode::Fine)
            .unwrap(),
        note: "保留全部现有材料".into(),
    }
}
fn confirm(
    owner: &mut ProjectController,
    id: &str,
    confirmation: HandoffConfirmation,
) -> Result<(), CollaborationError> {
    let p = &confirmation.expected_preview;
    owner.confirm_coordinator_handoff(
        id,
        p.version.parse().unwrap(),
        p.to.as_ref().map(|c| c.instance_id.clone()),
        p.executor_ids.clone(),
        p.mode,
        confirmation,
    )
}

#[test]
fn unstarted_handoff_revokes_grants_withdraws_without_exit_and_never_wakes() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    create(&mut owner, "draft", Some("main"));
    create(&mut owner, "approved", Some("main"));
    execute(
        &mut owner,
        "approved",
        "grant-approved",
        Command::Authorize {
            authorization: "grant".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    queued(&mut owner, "queued");
    execute(
        &mut owner,
        "draft",
        "pause-task",
        Command::Pause {
            reason: "still paused".into(),
        },
    );
    let before = owner.state().unwrap().authorization;
    let confirmation = confirmation(&owner, Some("worker"));
    assert!(!confirmation.expected_preview.requires_handoff);
    assert!(confirmation.expected_preview.blockers.is_empty());
    assert!(
        confirmation
            .expected_preview
            .tasks
            .iter()
            .all(|t| t.transfer)
    );
    confirm(&mut owner, "swap", confirmation.clone()).unwrap();
    confirm(&mut owner, "swap", confirmation.clone()).unwrap();
    assert_eq!(owner.state().unwrap().authorization, before);
    tick(&mut owner, 3);
    assert!(harness.0.lock().unwrap().is_empty());
    let task = owner
        .application
        .task(&TaskId::new("queued").unwrap())
        .unwrap()
        .task;
    assert_eq!(task.coordinator().unwrap().as_str(), "worker");
    assert_eq!(
        task.runs()[0].coordinator.as_ref().unwrap().as_str(),
        "main"
    );
    assert!(task.runs()[0].withdrawal.is_some());
    assert_eq!(task.runs()[0].exit, None);
    assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
    assert!(
        owner
            .application
            .task(&TaskId::new("approved").unwrap())
            .unwrap()
            .task
            .authorizations()[0]
            .revoked
            .is_some()
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("draft").unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::Paused
    );
    assert_eq!(
        owner.state().unwrap().handoffs.last().unwrap().status,
        HandoffContextStatus::Pending
    );
    owner
        .send(
            "next-input",
            owner.state().unwrap().version,
            "只总结交接材料",
        )
        .unwrap();
    tick(&mut owner, 3);
    let prompt = harness.peer("worker").lock().unwrap().turns[0].1.clone();
    assert!(prompt.contains("主控切换上下文 swap"));
    assert!(prompt.contains("保留全部现有材料"));
    assert_eq!(
        owner.state().unwrap().handoffs.last().unwrap().status,
        HandoffContextStatus::Delivered
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    assert_eq!(
        owner.state().unwrap().handoffs.last().unwrap().status,
        HandoffContextStatus::Processed
    );
    owner.shutdown().unwrap();
}

#[test]
fn full_preview_freezes_actions_task_inventory_and_instance_metadata() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Fine,
    );
    create(&mut owner, "draft", Some("main"));
    let preview = confirmation(&owner, Some("worker"));
    let mut changed = preview.clone();
    changed.expected_preview.tasks[0].actions.clear();
    assert_eq!(
        confirm(&mut owner, "wrong-action", changed),
        Err(CollaborationError::VersionConflict)
    );
    create(&mut owner, "new", Some("main"));
    assert_eq!(
        confirm(&mut owner, "stale", preview),
        Err(CollaborationError::VersionConflict)
    );
    let good = confirmation(&owner, Some("worker"));
    confirm(&mut owner, "good", good.clone()).unwrap();
    let mut changed = good;
    changed.note = "different".into();
    assert_eq!(
        confirm(&mut owner, "good", changed),
        Err(CollaborationError::IdempotencyConflict)
    );
    assert_eq!(owner.state().unwrap().handoffs.len(), 2);
}

#[test]
fn pending_handoff_can_be_superseded_and_direct_mode_keeps_original_histories() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Fine,
    );
    create(&mut owner, "draft", Some("main"));
    let first = confirmation(&owner, Some("worker"));
    confirm(&mut owner, "first", first).unwrap();
    let second = confirmation(&owner, None);
    assert!(second.expected_preview.summary.contains("前次交接 first"));
    confirm(&mut owner, "second", second).unwrap();
    let state = owner.state().unwrap();
    assert!(state.coordinator.is_none());
    assert_eq!(state.handoffs.len(), 3);
    assert_eq!(state.handoffs[0].status, HandoffContextStatus::Superseded);
    assert_eq!(state.handoffs[1].status, HandoffContextStatus::Superseded);
    assert_eq!(state.handoffs[2].status, HandoffContextStatus::Pending);
    assert!(
        owner
            .application
            .task(&TaskId::new("draft").unwrap())
            .unwrap()
            .task
            .coordinator()
            .is_none()
    );
    let third = confirmation(&owner, Some("main"));
    assert!(!third.expected_preview.requires_handoff);
    confirm(&mut owner, "third", third).unwrap();
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("draft").unwrap())
            .unwrap()
            .task
            .coordinator_history()
            .len(),
        3
    );
}

#[test]
fn startup_intent_failed_execution_questions_and_unprocessed_input_block() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Fine,
    );
    queued(&mut owner, "queued");
    // Outbox state alone no longer blocks coordinator handoff.
    let connection = rusqlite::Connection::open(fixture.root.join("private/lab.sqlite")).unwrap();
    connection
        .execute("UPDATE outbox SET state='writing'", [])
        .unwrap();
    let unblocked = confirmation(&owner, Some("worker"));
    assert!(unblocked.expected_preview.blockers.is_empty());
    // An active coordinator turn still blocks handoff.
    owner
        .send(
            "active-turn",
            owner.state().unwrap().version,
            "keep running",
        )
        .unwrap();
    tick(&mut owner, 3);
    let blocked = confirmation(&owner, Some("worker"));
    assert!(
        blocked
            .expected_preview
            .blockers
            .iter()
            .any(|b| b.code == "active_turn")
    );
    assert_eq!(
        confirm(&mut owner, "blocked", blocked),
        Err(CollaborationError::CoordinatorLocked)
    );
    assert!(owner.state().unwrap().pending_handoff.is_none());
    drop(connection);
    owner.shutdown().unwrap();
}

#[test]
fn idle_channel_is_closed_before_rebinding_and_closure_failure_leaves_fence() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    let peer = harness.peer("main");
    let old = peer
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .bridge_token
        .clone();
    peer.lock()
        .unwrap()
        .shutdown_reports
        .push_back(ChannelShutdown {
            events: vec![],
            leader_exit: None,
            termination_error: None,
            wait_error: None,
            complete: false,
            timed_out: true,
            batch_limit_reached: false,
        });
    let preview = confirmation(&owner, Some("worker"));
    assert!(preview.expected_preview.blockers.is_empty());
    // An incomplete shutdown step continues closing asynchronously while the
    // coordinator switch commits immediately and revokes the old bridge token.
    confirm(&mut owner, "close-fails", preview.clone()).unwrap();
    assert_eq!(
        owner
            .state()
            .unwrap()
            .coordinator
            .as_ref()
            .unwrap()
            .instance_id,
        "worker"
    );
    assert!(owner.state().unwrap().pending_handoff.is_none());
    assert!(!owner.owns_bridge_token(&old));
    assert!(!peer.lock().unwrap().closed);
    tick(&mut owner, 1);
    assert!(peer.lock().unwrap().closed);
    confirm(&mut owner, "close-fails", preview).unwrap();
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().instance_id,
        "worker"
    );
    owner.shutdown().unwrap();
}

#[test]
fn a_handoff_waits_for_a_slow_old_coordinator_exit_and_completes_on_retry() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    let peer = harness.peer("main");
    let old = peer
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .bridge_token
        .clone();
    slow_exit(&peer, 2);
    let preview = confirmation(&owner, Some("worker"));
    // Still exiting: the coordinator switches immediately while the old process
    // finishes closing across normal ticks without keeping a blocking fence.
    confirm(&mut owner, "slow-close", preview.clone()).unwrap();
    assert!(owner.state().unwrap().pending_handoff.is_none());
    assert!(!owner.owns_bridge_token(&old));
    assert_eq!(shutdown_calls(&peer), 1);
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().instance_id,
        "worker"
    );
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&peer), 2);
    assert!(!peer.lock().unwrap().closed);
    tick(&mut owner, 1);
    assert_eq!(shutdown_calls(&peer), 3);
    assert!(peer.lock().unwrap().closed);
    confirm(&mut owner, "slow-close", preview).unwrap();
    assert!(owner.state().unwrap().pending_handoff.is_none());
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().instance_id,
        "worker"
    );
    assert_eq!(shutdown_calls(&peer), 3);
}

#[test]
fn persisted_application_commit_recovers_without_reapplying_handoff() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    create(&mut owner, "draft", Some("main"));
    let preview = confirmation(&owner, Some("worker"));
    let p = &preview.expected_preview;
    // Reproduce the durable fence + committed Application transaction window.
    let request = (
        Some("worker".to_owned()),
        p.executor_ids.clone(),
        p.mode,
        p.version.parse::<u64>().unwrap(),
        &preview,
    );
    owner
        .conversation
        .begin_tool("handoff-recover", &request)
        .unwrap();
    owner
        .conversation
        .decide("handoff-recover-fence", None, &preview, |state| {
            state.pending_handoff = Some(PendingHandoff {
                command_id: "recover".into(),
                confirmation: preview.clone(),
            });
            Ok(())
        })
        .unwrap();
    // Invoke the same trusted actor as the controller, then restore only the
    // Conversation checkpoint to simulate a crash after Application commit.
    confirm(&mut owner, "recover", preview.clone()).unwrap();
    let connection =
        rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    let mut state = owner.state().unwrap();
    state.coordinator = Some(Coordinator {
        instance_id: "main".into(),
        session_id: None,
    });
    state.pending_handoff = Some(PendingHandoff {
        command_id: "recover".into(),
        confirmation: preview.clone(),
    });
    state.handoffs.clear();
    connection
        .execute(
            "UPDATE lab_state SET state=?1",
            [serde_json::to_string(&state).unwrap()],
        )
        .unwrap();
    connection
        .execute(
            "DELETE FROM lab_commands WHERE id='handoff-recover-commit'",
            [],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE tool_calls SET result=NULL WHERE id='handoff-recover'",
            [],
        )
        .unwrap();
    drop(connection);
    drop(owner);
    let mut owner = fixture.owner(Harness::default());
    confirm(&mut owner, "recover", preview.clone()).unwrap();
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("draft").unwrap())
            .unwrap()
            .version,
        2
    );
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    assert!(owner.state().unwrap().pending_handoff.is_none());
    confirm(&mut owner, "recover", preview).unwrap();
    assert_eq!(owner.state().unwrap().handoffs.len(), 1);
}

#[test]
fn conversation_v1_migration_has_a_standalone_backup_and_guards_the_new_format() {
    let fixture = Fixture::new();
    let path = fixture.root.join("private/conversation-migrate.sqlite");
    drop(legacy_conversation(&path, 1, &["preserve"]));
    let upgraded = ConversationStore::open(&path, "project").unwrap();
    assert_eq!(upgraded.state().unwrap().executor_ids, vec!["preserve"]);
    drop(upgraded);
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        15
    );
    let backup: String = db
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=2",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let backup = rusqlite::Connection::open(backup).unwrap();
    assert_eq!(
        backup
            .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        1
    );
    let state: String = backup
        .query_row("SELECT state FROM lab_state", [], |r| r.get(0))
        .unwrap();
    assert!(state.contains("preserve"));
    // Only the original format gets an image; later steps start from it.
    let later: Vec<Option<String>> = db
        .prepare("SELECT backup_path FROM conversation_migrations WHERE version>2 ORDER BY version")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        later,
        [
            None, None, None, None, None, None, None, None, None, None, None, None, None
        ]
    );
    db.pragma_update(None, "user_version", 16).unwrap();
    drop(db);
    assert!(matches!(
        ConversationStore::open(&path, "project"),
        Err(CollaborationError::CorruptStore)
    ));
}

#[test]
fn failed_old_coordinator_closure_has_a_confirm_ended_path_after_restart() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    let peer = harness.peer("main");
    let session = peer
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    peer.lock()
        .unwrap()
        .shutdown_reports
        .push_back(ChannelShutdown {
            events: vec![],
            leader_exit: None,
            termination_error: None,
            wait_error: None,
            complete: false,
            timed_out: true,
            batch_limit_reached: false,
        });
    // The close budget is exhausted by this incomplete report.
    owner.set_close_budget(std::time::Duration::ZERO);
    let preview = confirmation(&owner, Some("worker"));
    assert!(confirm(&mut owner, "recovered-close", preview.clone()).is_err());
    assert!(owner.state().unwrap().pending_handoff.is_none());
    let live = owner
        .recovery_items()
        .unwrap()
        .into_iter()
        .find(|i| i.session_id == session)
        .unwrap();
    assert!(!live.can_end);
    assert!(live.can_resume && live.can_start_new);
    drop(owner);
    let mut owner = fixture.owner(Harness::default());
    assert_eq!(
        owner
            .application
            .session(&session)
            .unwrap()
            .current_attempt()
            .state,
        prismlab_application::SessionAttemptState::Closed
    );
    assert!(owner.recovery_items().unwrap().is_empty());
    confirm(&mut owner, "recovered-close", preview.clone()).unwrap();
    confirm(&mut owner, "recovered-close", preview).unwrap();
    assert!(owner.state().unwrap().pending_handoff.is_none());
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
}

#[test]
fn handoff_fence_rejects_new_worker_input_and_allows_original_receipt_replay() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    queued(&mut owner, "queued");
    // A prior completed, unrelated message receipt remains replayable.
    owner
        .conversation
        .begin_tool(
            "user-worker-completed",
            &("queued", "run-queued", "prior input"),
        )
        .unwrap();
    owner
        .conversation
        .finish_tool("user-worker-completed", &json!({"saved":true}))
        .unwrap();
    let preview = confirmation(&owner, Some("worker"));
    let db = rusqlite::Connection::open(owner.lease.database_path()).unwrap();
    db.execute_batch("CREATE TRIGGER fail_handoff BEFORE UPDATE ON tasks BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert_eq!(
        confirm(&mut owner, "fenced-input", preview.clone()),
        Err(CollaborationError::Storage)
    );
    // Simulate a durable in-flight handoff fence persisted before a crash.
    owner
        .conversation
        .decide("fenced-input-manual-fence", None, &preview, |state| {
            state.pending_handoff = Some(PendingHandoff {
                command_id: "fenced-input".into(),
                confirmation: preview.clone(),
            });
            Ok(())
        })
        .unwrap();
    assert_eq!(
        owner.send_worker("new-input", "queued", "run-queued", "do not strand"),
        Err(CollaborationError::CoordinatorLocked)
    );
    owner
        .send_worker("completed", "queued", "run-queued", "prior input")
        .unwrap();
    assert!(matches!(
        owner.conversation.message("user-worker-new-input"),
        Err(CollaborationError::NotFound)
    ));
    db.execute_batch("DROP TRIGGER fail_handoff").unwrap();
    confirm(&mut owner, "fenced-input", preview).unwrap();
    assert!(owner.state().unwrap().pending_handoff.is_none());
}

#[test]
fn delayed_worker_message_copy_after_reopen_keeps_original_run_owner_including_none() {
    use prismlab_application::{Assessment, ReopenTo, ReviewResult, Source, Verdict};
    for original in [Some("main"), None] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        configured(
            &mut owner,
            AgentRuntime::Codex,
            AgentRuntime::Claude,
            ControlMode::Automatic,
        );
        create(&mut owner, "task", original);
        let receipt = owner
            .dispatch_task(
                "initial-dispatch",
                TaskDispatchRequest {
                    task_id: "task".into(),
                    expected_version: 1,
                    revision: 1,
                    instance_id: "worker".into(),
                    reason: "authorized".into(),
                },
            )
            .unwrap();
        tick(&mut owner, 3);
        let db =
            rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
        if original.is_some() {
            db.execute_batch("CREATE TRIGGER fail_copy BEFORE INSERT ON messages WHEN NEW.id='user-worker-delayed-coordinator' BEGIN SELECT RAISE(ABORT,'fixture copy failure'); END;").unwrap();
            assert_eq!(
                owner.send_worker(
                    "delayed",
                    "task",
                    &receipt.run_id,
                    "original supplemental material"
                ),
                Err(CollaborationError::Storage)
            );
            db.execute_batch("DROP TRIGGER fail_copy").unwrap();
        } else {
            // For an original direct-user Run, fail only the response after the
            // primary is saved; there was and must remain no coordinator copy.
            db.execute_batch("CREATE TRIGGER fail_receipt BEFORE UPDATE ON tool_calls WHEN OLD.id='user-worker-delayed' BEGIN SELECT RAISE(ABORT,'fixture receipt failure'); END;").unwrap();
            assert_eq!(
                owner.send_worker(
                    "delayed",
                    "task",
                    &receipt.run_id,
                    "original supplemental material"
                ),
                Err(CollaborationError::Storage)
            );
            db.execute_batch("DROP TRIGGER fail_receipt").unwrap();
        }
        tool(
            &mut owner,
            &harness,
            "worker",
            50,
            "lab_adopt_revision",
            json!({"revision":1}),
        );
        let submission = tool(
            &mut owner,
            &harness,
            "worker",
            51,
            "lab_submit",
            json!({"adopted_revision":1,"summary":"done","artifacts":["result.md"],"checks":["checked"],"remaining_work":[]}),
        );
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 1);
        let id = TaskId::new("task").unwrap();
        owner
            .review_task(
                "accepted",
                &TaskReviewRequest {
                    task_id: "task".into(),
                    expected_version: owner.application.task(&id).unwrap().version,
                    revision: 1,
                    submission_id: submission["submission_id"].as_str().unwrap().into(),
                    outcome: ReviewResult::Accepted,
                    rationale: "checked".into(),
                    assessments: vec![Assessment {
                        criterion_index: 0,
                        verdict: Verdict::Satisfied,
                        evidence: vec![(Source::UserConfirmation, "artifact".into())],
                    }],
                },
            )
            .unwrap();
        owner
            .application
            .execute_with_coordinator(
                "user-token",
                CommandRequest {
                    id: "reopen-new-owner".into(),
                    task_id: id.clone(),
                    expected_version: Some(owner.application.task(&id).unwrap().version),
                    command: Command::Reopen {
                        destination: ReopenTo::Rework,
                        reason: "new work".into(),
                    },
                },
                Some("worker".into()),
            )
            .unwrap();
        owner
            .send_worker(
                "delayed",
                "task",
                &receipt.run_id,
                "original supplemental material",
            )
            .unwrap();
        let copy = owner
            .conversation
            .message("user-worker-delayed-coordinator");
        if let Some(original) = original {
            assert_eq!(copy.unwrap().recipient.as_deref(), Some(original));
        } else {
            assert!(matches!(copy, Err(CollaborationError::NotFound)));
        }
        owner.shutdown().unwrap();
    }
}

#[test]
#[ignore = "writes a retained failed-close handoff checkpoint for browser recovery QA; synthetic channel only"]
fn write_handoff_recovery_visual_fixture() {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/project-entry-recovery-fixture");
    std::fs::create_dir_all(&parent).unwrap();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::fs::canonicalize(parent)
        .unwrap()
        .join(format!("fixture-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    for dir in ["work", "private", "registry"] {
        std::fs::create_dir(root.join(dir)).unwrap();
    }
    let fixture = Fixture { root: root.clone() };
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "fixture-initial",
            owner.state().unwrap().version,
            "仅生成合成测试状态",
        )
        .unwrap();
    tick(&mut owner, 3);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    let state = owner.state().unwrap();
    owner
        .authorize(
            "disable-external-execution",
            state.version,
            false,
            false,
            state.authorization.max_turns,
        )
        .unwrap();
    create(&mut owner, "handoff-draft", Some("main"));
    let peer = harness.peer("main");
    let session = peer
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    peer.lock()
        .unwrap()
        .shutdown_reports
        .push_back(ChannelShutdown {
            events: vec![],
            leader_exit: None,
            termination_error: None,
            wait_error: None,
            complete: false,
            timed_out: true,
            batch_limit_reached: false,
        });
    let confirmation = confirmation(&owner, Some("worker"));
    assert!(confirm(&mut owner, "recoverable-handoff", confirmation.clone()).is_err());
    assert!(owner.state().unwrap().pending_handoff.is_some());
    let manifest = json!({"purpose":"Synthetic failed-old-coordinator closure recovery; confirm ended then retry original handoff","workspace":root.join("work"),"private_state":root.join("private"),"project_id":"project","old_session_id":session,"handoff_command_id":"recoverable-handoff","model_calls":0,"external_agent_processes":0,"personal_config_or_credentials_read":false});
    drop(owner);
    let path = root.join("QA-FIXTURE.json");
    std::fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    println!("Handoff recovery QA fixture: {}", path.display());
    std::mem::forget(fixture);
}
