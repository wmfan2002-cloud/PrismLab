mod support;

use prismlab_application::*;
use prismlab_domain::{RunExit, TaskControl, TaskError, TaskId, TaskStatus};
use rusqlite::Connection;
use std::sync::atomic::Ordering;
use support::*;

fn task_request<P: Policy>(
    app: &Application<P>,
    task: &str,
    command_id: &str,
    command: Command,
) -> CommandRequest {
    let task_id = TaskId::new(task).unwrap();
    CommandRequest {
        id: command_id.into(),
        expected_version: Some(app.task(&task_id).map_or(0, |view| view.version)),
        task_id,
        command,
    }
}

fn create_named(app: &mut Application<TestPolicy>, task: &str) {
    let request = task_request(app, task, &format!("create-{task}"), create_command());
    app.execute("user", request).unwrap();
}

fn inventory<P: Policy>(app: &Application<P>, transfer: bool) -> Vec<HandoffTask> {
    app.task_page(None, 256)
        .unwrap()
        .items
        .into_iter()
        .map(|view| HandoffTask {
            task_id: view.task.id().as_str().into(),
            version: view.version,
            transfer,
        })
        .collect()
}

fn completed(app: &mut Application<TestPolicy>) -> u64 {
    let message = dispatch(app);
    started(app);
    record(
        app,
        "submit",
        fact(FactKind::Submitted(submission("submission"))),
    );
    record(app, "exit", fact(FactKind::Exited(Exit::Succeeded)));
    execute(app, "accept", review("accepted", ReviewResult::Accepted));
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::Completed
    );
    message
}

fn reopen_request<P: Policy>(app: &Application<P>, destination: ReopenTo) -> CommandRequest {
    task_request(
        app,
        "task",
        "explicit-reopen",
        Command::Reopen {
            destination,
            reason: "User requests another review or further work".into(),
        },
    )
}

#[derive(Debug, Default)]
struct CurrentCoordinatorPolicy(TestPolicy);

impl Policy for CurrentCoordinatorPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        if credential == "new-coordinator" {
            Ok(Principal {
                project: "project".into(),
                subject: credential.into(),
                role: Role::Coordinator {
                    instance: credential.into(),
                },
            })
        } else {
            self.0.authenticate(credential)
        }
    }

    fn authorize(
        &self,
        principal: &Principal,
        operation: PolicyOperation<'_>,
    ) -> Result<(), PolicyDenied> {
        self.0.authorize(principal, operation)
    }
}

#[test]
fn handoff_requires_the_complete_sorted_inventory_and_every_task_cas() {
    let file = FileDb::new();
    let mut app = file.app();
    create_named(&mut app, "a");
    create_named(&mut app, "b");
    let preview = inventory(&app, true);
    let a = app.task(&TaskId::new("a").unwrap()).unwrap();
    let b = app.task(&TaskId::new("b").unwrap()).unwrap();
    let mut reordered = preview.clone();
    reordered.reverse();
    let mut stale_last = preview.clone();
    stale_last[1].version += 1;
    let mut duplicate = preview.clone();
    duplicate[1] = duplicate[0].clone();
    for (id, bad) in [
        ("missing", preview[..1].to_vec()),
        ("order", reordered),
        ("stale", stale_last),
        ("duplicate", duplicate),
    ] {
        assert_eq!(
            app.handoff_tasks("user", id, &bad, Some("new-coordinator".into())),
            Err(ApplicationError::VersionConflict),
        );
        assert_eq!(app.task(a.task.id()).unwrap(), a);
        assert_eq!(app.task(b.task.id()).unwrap(), b);
    }
    create_named(&mut app, "c");
    assert_eq!(
        app.handoff_tasks(
            "user",
            "new-task-after-preview",
            &preview,
            Some("new-coordinator".into())
        ),
        Err(ApplicationError::VersionConflict),
    );
    let current = inventory(&app, true);
    app.handoff_tasks("user", "current", &current, Some("new-coordinator".into()))
        .unwrap();
    for task in current {
        let saved = app.task(&TaskId::new(task.task_id).unwrap()).unwrap();
        assert_eq!(saved.version, task.version + 1);
        assert_eq!(
            saved.task.coordinator().unwrap().as_str(),
            "new-coordinator"
        );
        assert_eq!(saved.task.coordinator_history().len(), 1);
    }
}

#[test]
fn a_late_write_failure_rolls_back_the_whole_batch_and_its_replay_journal() {
    let file = FileDb::new();
    let mut app = file.app();
    create_named(&mut app, "a");
    create_named(&mut app, "b");
    let preview = inventory(&app, true);
    let before = preview
        .iter()
        .map(|item| app.task(&TaskId::new(&item.task_id).unwrap()).unwrap())
        .collect::<Vec<_>>();
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch("CREATE TRIGGER fail_second_handoff BEFORE INSERT ON audit WHEN NEW.task_id='b' AND NEW.operation='coordinator_handoff' BEGIN SELECT RAISE(ABORT,'fixture write interruption'); END;").unwrap();
    assert_eq!(
        app.handoff_tasks("user", "atomic", &preview, Some("new-coordinator".into())),
        Err(ApplicationError::Storage),
    );
    for original in &before {
        assert_eq!(app.task(original.task.id()).unwrap(), *original);
        assert_eq!(app.audit(original.task.id()).unwrap().len(), 1);
    }
    drop(app);
    db.execute_batch("DROP TRIGGER fail_second_handoff;")
        .unwrap();
    drop(db);
    let mut app = file.app();
    app.handoff_tasks("user", "atomic", &preview, Some("new-coordinator".into()))
        .unwrap();
    let after = preview
        .iter()
        .map(|item| app.task(&TaskId::new(&item.task_id).unwrap()).unwrap())
        .collect::<Vec<_>>();
    app.handoff_tasks("user", "atomic", &preview, Some("new-coordinator".into()))
        .unwrap();
    for saved in &after {
        assert_eq!(app.task(saved.task.id()).unwrap(), *saved);
        assert_eq!(app.audit(saved.task.id()).unwrap().len(), 2);
    }
}

#[test]
fn handoff_replay_is_exact_and_survives_restart_and_later_inventory_changes() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    let preview = inventory(&app, true);
    app.handoff_tasks("user", "handoff", &preview, Some("new-coordinator".into()))
        .unwrap();
    let saved = app.task(&task_id()).unwrap();
    create_named(&mut app, "later");
    drop(app);
    let mut app = file.app();
    app.handoff_tasks("user", "handoff", &preview, Some("new-coordinator".into()))
        .unwrap();
    assert_eq!(app.task(&task_id()).unwrap(), saved);
    assert_eq!(
        app.task(&TaskId::new("later").unwrap())
            .unwrap()
            .task
            .coordinator()
            .unwrap()
            .as_str(),
        "coordinator"
    );
    assert_eq!(
        app.handoff_tasks("user", "handoff", &preview, None),
        Err(ApplicationError::IdempotencyConflict)
    );
    let mut changed = preview;
    changed[0].transfer = false;
    assert_eq!(
        app.handoff_tasks("user", "handoff", &changed, Some("new-coordinator".into())),
        Err(ApplicationError::IdempotencyConflict)
    );
}

#[test]
fn only_the_user_in_the_same_project_can_handoff_and_host_policy_still_applies() {
    let file = FileDb::new();
    let policy = TestPolicy::default();
    let denied = policy.deny.clone();
    let mut app = Application::new(file.open(), policy);
    create(&mut app);
    let preview = inventory(&app, true);
    let before = app.task(&task_id()).unwrap();
    for actor in ["coordinator", "worker", "runtime", "dispatch", "unknown"] {
        assert_eq!(
            app.handoff_tasks(actor, "handoff", &preview, Some("new-coordinator".into())),
            Err(ApplicationError::Forbidden)
        );
    }
    assert_eq!(
        app.handoff_tasks("wrong-project", "handoff", &preview, None),
        Err(ApplicationError::ProjectMismatch)
    );
    denied.store(true, Ordering::SeqCst);
    assert_eq!(
        app.handoff_tasks("user", "handoff", &preview, Some("new-coordinator".into())),
        Err(ApplicationError::PolicyDenied)
    );
    assert_eq!(app.task(&task_id()).unwrap(), before);
    denied.store(false, Ordering::SeqCst);
    app.handoff_tasks("user", "handoff", &preview, Some("new-coordinator".into()))
        .unwrap();
}

#[test]
fn prepared_started_input_and_write_evidence_each_block_unstarted_handoff() {
    for boundary in [
        "prepared",
        "started",
        "delivered",
        "pending_fact",
        "input_admitted",
        "writing",
        "written",
        "uncertain",
    ] {
        let file = FileDb::new();
        let mut app = file.app();
        let message = dispatch(&mut app);
        match boundary {
            "prepared" => {
                app.execute_session(
                    "dispatch",
                    SessionCommandRequest {
                        id: "prepare".into(),
                        session_id: "session".into(),
                        expected_version: Some(0),
                        command: SessionCommand::Prepare(SessionIntent {
                            project: "project".into(),
                            instance: "worker".into(),
                            runtime: "fixture".into(),
                            runtime_version: "1.0-test".into(),
                            private_state_dir: file.0.with_extension("native-state"),
                            creation_attempt: "attempt".into(),
                            run_binding: Some(SessionRunBinding {
                                task: "task".into(),
                                run: "run-1".into(),
                                revision: 1,
                            }),
                        }),
                    },
                )
                .unwrap();
            }
            "started" => {
                record(&mut app, "started", fact(FactKind::Started));
            }
            "delivered" => {
                record(&mut app, "delivered", fact(FactKind::Delivery));
            }
            "pending_fact" => {
                let received = record(
                    &mut app,
                    "pending-submission",
                    fact(FactKind::Submitted(submission("too-early"))),
                );
                assert_eq!(received.fact, Some(FactDisposition::Pending));
            }
            "input_admitted" => {
                app.admit_run_turn(&task_id(), "run-1", "turn").unwrap();
            }
            "writing" | "written" | "uncertain" => {
                let claim = app
                    .claim_message("dispatch", message, "claim".into(), 10, 100)
                    .unwrap();
                let ticket = app.begin_delivery("dispatch", &claim, 11).unwrap();
                if boundary == "written" {
                    app.finish_write(&ticket, WriteReceipt::Written { bytes: 42 })
                        .unwrap();
                } else if boundary == "uncertain" {
                    app.finish_write(&ticket, WriteReceipt::Indeterminate { bytes_confirmed: 1 })
                        .unwrap();
                }
            }
            _ => unreachable!(),
        }
        assert!(
            !app.run_never_started(&task_id(), "run-1").unwrap(),
            "{boundary}"
        );
        let preview = inventory(&app, true);
        let before = app.task(&task_id()).unwrap();
        assert_eq!(
            app.handoff_tasks("user", "handoff", &preview, Some("new-coordinator".into())),
            Err(ApplicationError::InvalidTransition),
            "{boundary}"
        );
        assert_eq!(app.task(&task_id()).unwrap(), before);
        drop(app);
        assert!(
            !file.app().run_never_started(&task_id(), "run-1").unwrap(),
            "{boundary}"
        );
    }
}

#[test]
fn queued_and_claimed_runs_are_withdrawn_without_inventing_exit_or_reviving_old_grants() {
    let file = FileDb::new();
    let mut app = file.app();
    create_named(&mut app, "authorization-only");
    let pending = task_request(
        &app,
        "authorization-only",
        "unused",
        Command::Authorize {
            authorization: "unused".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    app.execute("user", pending).unwrap();
    let message = dispatch(&mut app);
    let old_message = app.outbox(message).unwrap().message;
    let claim = app
        .claim_message("dispatch", message, "claim".into(), 10, 100)
        .unwrap();
    assert!(app.run_never_started(&task_id(), "run-1").unwrap());
    execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "User pause remains effective".into(),
        },
    );
    let preview = inventory(&app, true);
    app.handoff_tasks("user", "handoff", &preview, Some("new-coordinator".into()))
        .unwrap();
    let saved = app.task(&task_id()).unwrap();
    assert_eq!(saved.task.control(), TaskControl::Paused);
    let run = &saved.task.runs()[0];
    assert!(!run.is_live());
    assert!(!run.started && !run.delivered && run.exit.is_none());
    assert_eq!(run.withdrawal.as_ref().unwrap().command_id, "handoff");
    assert_eq!(run.coordinator.as_ref().unwrap().as_str(), "coordinator");
    assert_eq!(
        app.task(&TaskId::new("authorization-only").unwrap())
            .unwrap()
            .task
            .authorizations()[0]
            .revoked
            .as_ref()
            .unwrap()
            .command_id,
        "handoff"
    );
    assert!(saved.task.authorizations()[0].used_by.is_some());
    assert_eq!(app.outbox(message).unwrap().message, old_message);
    assert_eq!(
        app.begin_delivery("dispatch", &claim, 11).unwrap_err(),
        ApplicationError::DeliveryBlocked
    );
    execute(&mut app, "resume", Command::Resume);
    let bad = task_request(
        &app,
        "authorization-only",
        "reuse-old",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "unused".into(),
            retry: None,
        },
    );
    assert_eq!(
        app.execute("user", bad),
        Err(ApplicationError::Domain(
            TaskError::AuthorizationAlreadyUsed
        ))
    );
    assert_eq!(
        app.begin_delivery("dispatch", &claim, 12).unwrap_err(),
        ApplicationError::DeliveryBlocked
    );
    authorize(&mut app, "fresh-grant", 1, Target::NewRun);
    let next = execute(
        &mut app,
        "new-dispatch",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "fresh-grant".into(),
            retry: Some(("run-1".into(), "new explicit authorization".into())),
        },
    );
    assert_eq!(
        app.outbox(next.outbox_ids[0]).unwrap().message.reply_to,
        Recipient::Instance("new-coordinator".into())
    );
    let saved = app.task(&task_id()).unwrap();
    drop(app);
    assert_eq!(file.app().task(&task_id()).unwrap(), saved);
}

#[test]
fn nontransferred_completed_history_keeps_its_exit_coordinator_and_version() {
    let file = FileDb::new();
    let mut app = file.app();
    completed(&mut app);
    create_named(&mut app, "unstarted");
    let original = app.task(&task_id()).unwrap();
    let mut preview = inventory(&app, true);
    preview
        .iter_mut()
        .find(|item| item.task_id == "task")
        .unwrap()
        .transfer = false;
    app.handoff_tasks("user", "handoff", &preview, Some("new-coordinator".into()))
        .unwrap();
    assert_eq!(app.task(&task_id()).unwrap(), original);
    assert_eq!(original.task.runs()[0].exit, Some(RunExit::Succeeded));
    assert!(original.task.runs()[0].withdrawal.is_none());
    assert_eq!(
        app.task(&TaskId::new("unstarted").unwrap())
            .unwrap()
            .task
            .coordinator()
            .unwrap()
            .as_str(),
        "new-coordinator"
    );
}

#[test]
fn explicit_review_reopen_binds_current_coordinator_without_rewriting_the_old_run() {
    let file = FileDb::new();
    let mut app = file.app();
    let original_message = completed(&mut app);
    let old_run = app.task(&task_id()).unwrap().task.runs()[0].clone();
    let old_route = app.outbox(original_message).unwrap().message;
    let reopen = reopen_request(&app, ReopenTo::Review);
    let result = app
        .execute_with_coordinator("user", reopen.clone(), Some("new-coordinator".into()))
        .unwrap();
    let after = app.task(&task_id()).unwrap();
    assert_eq!(after.task.status(), TaskStatus::AwaitingReview);
    assert_eq!(
        after.task.coordinator().unwrap().as_str(),
        "new-coordinator"
    );
    assert_eq!(after.task.runs()[0], old_run);
    assert_eq!(app.outbox(original_message).unwrap().message, old_route);
    assert_eq!(
        after.task.coordinator_history()[0].command_id,
        "explicit-reopen"
    );
    assert_eq!(
        app.execute_with_coordinator(
            "user",
            reopen.clone(),
            Some("later-current-instance".into())
        )
        .unwrap(),
        result
    );
    assert_eq!(app.task(&task_id()).unwrap(), after);
    let mut conflict = reopen;
    conflict.command = Command::Reopen {
        destination: ReopenTo::Review,
        reason: "different user request".into(),
    };
    assert_eq!(
        app.execute_with_coordinator("user", conflict, Some("new-coordinator".into())),
        Err(ApplicationError::IdempotencyConflict)
    );
    drop(app);
    let mut app = Application::new(file.open(), CurrentCoordinatorPolicy::default());
    assert_eq!(app.task(&task_id()).unwrap(), after);
    let decision = task_request(
        &app,
        "task",
        "review-again",
        review("review-again", ReviewResult::Accepted),
    );
    assert_eq!(
        app.execute("coordinator", decision.clone()),
        Err(ApplicationError::Forbidden)
    );
    app.execute("new-coordinator", decision).unwrap();
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::Completed
    );
}

#[test]
fn rework_reopen_routes_new_run_feedback_to_current_and_late_old_facts_to_original() {
    for current in [Some("new-coordinator".to_owned()), None] {
        let file = FileDb::new();
        let mut app = file.app();
        let old_message = completed(&mut app);
        let old = app.task(&task_id()).unwrap().task.runs()[0].clone();
        let old_route = app.outbox(old_message).unwrap().message;
        let reopen = reopen_request(&app, ReopenTo::Rework);
        app.execute_with_coordinator("user", reopen, current.clone())
            .unwrap();
        assert_eq!(
            app.task(&task_id()).unwrap().task.status(),
            TaskStatus::AwaitingAuthorization
        );
        authorize(&mut app, "grant-2", 1, Target::NewRun);
        let dispatch = execute(
            &mut app,
            "dispatch-2",
            Command::Dispatch {
                run: "run-2".into(),
                authorization: "grant-2".into(),
                retry: Some(("run-1".into(), "user reopened for more work".into())),
            },
        );
        let expected = current.map(Recipient::Instance).unwrap_or(Recipient::User);
        assert_eq!(
            app.outbox(dispatch.outbox_ids[0]).unwrap().message.reply_to,
            expected
        );
        let fresh = app
            .execute(
                "runtime-2",
                CommandRequest {
                    id: "new-progress".into(),
                    task_id: task_id(),
                    expected_version: None,
                    command: Command::RecordFact(Fact {
                        run_id: "run-2".into(),
                        revision: 1,
                        instance_id: "worker".into(),
                        kind: FactKind::Observation {
                            category: "progress".into(),
                            detail: "new attempt".into(),
                        },
                    }),
                },
            )
            .unwrap();
        assert_eq!(fresh.fact, Some(FactDisposition::Applied));
        let fresh_message = app.outbox(fresh.outbox_ids[0]).unwrap().message;
        assert_eq!(fresh_message.recipient, expected);
        assert_eq!(fresh_message.reply_to, expected);
        let late = record(
            &mut app,
            "late-old-progress",
            fact(FactKind::Observation {
                category: "progress".into(),
                detail: "late old attempt observation".into(),
            }),
        );
        assert_eq!(late.fact, Some(FactDisposition::Applied));
        let late_message = app.outbox(late.outbox_ids[0]).unwrap().message;
        assert_eq!(
            late_message.recipient,
            Recipient::Instance("coordinator".into())
        );
        assert_eq!(
            late_message.reply_to,
            Recipient::Instance("coordinator".into())
        );
        assert_eq!(app.outbox(old_message).unwrap().message, old_route);
        let saved = app.task(&task_id()).unwrap();
        assert_eq!(saved.task.runs()[0].exit, old.exit);
        assert_eq!(saved.task.runs()[0].coordinator, old.coordinator);
        assert!(saved.task.runs()[0].withdrawal.is_none());
        drop(app);
        assert_eq!(file.app().task(&task_id()).unwrap(), saved);
    }
}

#[test]
fn removing_the_coordinator_leaves_direct_user_tasks_usable() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    let preview = inventory(&app, true);
    app.handoff_tasks("user", "direct-user", &preview, None)
        .unwrap();
    assert!(app.task(&task_id()).unwrap().task.coordinator().is_none());
    authorize(&mut app, "grant", 1, Target::NewRun);
    let dispatched = execute(
        &mut app,
        "dispatch",
        Command::Dispatch {
            run: "run-1".into(),
            authorization: "grant".into(),
            retry: None,
        },
    );
    assert_eq!(
        app.outbox(dispatched.outbox_ids[0])
            .unwrap()
            .message
            .reply_to,
        Recipient::User
    );
    let feedback = record(
        &mut app,
        "direct-feedback",
        fact(FactKind::Observation {
            category: "progress".into(),
            detail: "direct user task".into(),
        }),
    );
    assert_eq!(
        app.outbox(feedback.outbox_ids[0])
            .unwrap()
            .message
            .recipient,
        Recipient::User
    );
}

#[test]
fn public_execute_paths_reject_internal_handoff_and_bound_reopen_steps() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    let before = app.task(&task_id()).unwrap();
    for command in [
        Command::Handoff {
            command_id: "forged".into(),
            coordinator: Some("intruder".into()),
            reason: "forged internal step".into(),
        },
        Command::ReopenBound {
            destination: ReopenTo::Rework,
            reason: "forged internal step".into(),
            command_id: "forged".into(),
            coordinator: Some("intruder".into()),
        },
    ] {
        let request = task_request(&app, "task", "forged", command);
        assert_eq!(
            app.execute("user", request.clone()),
            Err(ApplicationError::Forbidden)
        );
        assert_eq!(
            app.execute_with_coordinator("user", request.clone(), None),
            Err(ApplicationError::Forbidden)
        );
        assert_eq!(
            app.execute_configured("user", request, None),
            Err(ApplicationError::Forbidden)
        );
        assert_eq!(app.task(&task_id()).unwrap(), before);
    }
}

#[test]
fn explicit_bound_reopen_is_user_only_and_rolls_back_binding_if_persistence_fails() {
    let file = FileDb::new();
    let mut app = file.app();
    completed(&mut app);
    let before = app.task(&task_id()).unwrap();
    let reopen = reopen_request(&app, ReopenTo::Rework);
    assert_eq!(
        app.execute_with_coordinator(
            "coordinator",
            reopen.clone(),
            Some("new-coordinator".into())
        ),
        Err(ApplicationError::Forbidden)
    );
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch("CREATE TRIGGER fail_reopen BEFORE INSERT ON audit WHEN NEW.operation='reopen' BEGIN SELECT RAISE(ABORT,'fixture write interruption'); END;").unwrap();
    assert_eq!(
        app.execute_with_coordinator("user", reopen.clone(), Some("new-coordinator".into())),
        Err(ApplicationError::Storage)
    );
    assert_eq!(app.task(&task_id()).unwrap(), before);
    drop(app);
    db.execute_batch("DROP TRIGGER fail_reopen;").unwrap();
    drop(db);
    let mut app = file.app();
    app.execute_with_coordinator("user", reopen, Some("new-coordinator".into()))
        .unwrap();
    let after = app.task(&task_id()).unwrap();
    assert_eq!(
        after.task.coordinator().unwrap().as_str(),
        "new-coordinator"
    );
    assert_eq!(after.task.reopenings().len(), 1);
    assert_eq!(after.task.coordinator_history().len(), 1);
}
