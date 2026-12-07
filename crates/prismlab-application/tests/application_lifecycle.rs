mod support;
use prismlab_application::*;
use prismlab_domain::{TaskError, TaskStatus};
use std::sync::atomic::Ordering;
use support::*;

#[test]
fn lifecycle_survives_reopen_and_preserves_all_histories() {
    let file = FileDb::new();
    let mut app = file.app();
    let message = dispatch(&mut app);
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::PendingExecution
    );
    let route = app.outbox(message).unwrap().message;
    assert_eq!(
        (
            route.project.as_str(),
            route.task.as_str(),
            route.run.as_str(),
            route.revision
        ),
        ("project", "task", "run-1", 1)
    );
    assert_eq!(route.recipient, Recipient::Instance("worker".into()));
    assert_eq!(route.reply_to, Recipient::Instance("coordinator".into()));
    record(&mut app, "delivered", fact(FactKind::Delivery));
    started(&mut app);
    record(
        &mut app,
        "submission",
        fact(FactKind::Submitted(submission("submission"))),
    );
    execute(
        &mut app,
        "needs-evidence",
        review("review-1", ReviewResult::NeedsEvidence),
    );
    execute(
        &mut app,
        "accepted",
        review("review-2", ReviewResult::Accepted),
    );
    let before = app.task(&task_id()).unwrap();
    assert_eq!(before.task.status(), TaskStatus::Completed);
    assert_eq!(before.task.authorizations().len(), 1);
    assert_eq!(before.task.reviews().len(), 2);
    drop(app);
    let app = file.app();
    assert_eq!(app.task(&task_id()).unwrap(), before);
    assert_eq!(app.audit(&task_id()).unwrap().len(), 9);
    assert_eq!(
        app.inbox("submission").unwrap().disposition,
        FactDisposition::Applied
    );
}

#[test]
fn pending_submission_is_saved_before_start_and_reconciled_explicitly() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    let result = record(
        &mut app,
        "early-submission",
        fact(FactKind::Submitted(submission("submission"))),
    );
    assert_eq!(result.fact, Some(FactDisposition::Pending));
    assert!(result.outbox_ids.is_empty());
    assert!(app.task(&task_id()).unwrap().task.submissions().is_empty());
    drop(app);
    let mut app = file.app();
    assert!(
        app.inbox("early-submission")
            .unwrap()
            .problem
            .unwrap()
            .contains("RunNotStarted")
    );
    execute(
        &mut app,
        "still-pending",
        Command::ReconcileFact {
            inbox_id: "early-submission".into(),
        },
    );
    started(&mut app);
    let reconciled = execute(
        &mut app,
        "reconcile",
        Command::ReconcileFact {
            inbox_id: "early-submission".into(),
        },
    );
    assert_eq!(reconciled.fact, Some(FactDisposition::Applied));
    assert_eq!(reconciled.outbox_ids.len(), 1);
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::AwaitingReview
    );
    let again = execute(
        &mut app,
        "already-applied",
        Command::ReconcileFact {
            inbox_id: "early-submission".into(),
        },
    );
    assert_eq!(again.fact, Some(FactDisposition::Applied));
    assert!(again.outbox_ids.is_empty());
    let view = app.task(&task_id()).unwrap();
    drop(app);
    assert_eq!(file.app().task(&task_id()).unwrap(), view);
}

#[test]
fn pause_revision_and_cancel_keep_late_facts_without_promoting_them() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    started(&mut app);
    execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "user request".into(),
        },
    );
    execute(
        &mut app,
        "revise",
        Command::Revise {
            revision: 1,
            requirements: requirements("new goal"),
            reason: "approved change".into(),
        },
    );
    record(
        &mut app,
        "old-submission",
        fact(FactKind::Submitted(submission("old"))),
    );
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::Paused
    );
    execute(&mut app, "resume", Command::Resume);
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::AwaitingAuthorization
    );
    execute(
        &mut app,
        "cancel",
        Command::Cancel {
            reason: "stop".into(),
        },
    );
    record(&mut app, "exit", fact(FactKind::Exited(Exit::Interrupted)));
    record(
        &mut app,
        "late-output",
        fact(FactKind::Observation {
            category: "turn.completed".into(),
            detail: "selected final observation".into(),
        }),
    );
    let view = app.task(&task_id()).unwrap();
    assert_eq!(view.task.status(), TaskStatus::Cancelled);
    assert!(view.task.current_review_candidate().is_none());
    assert_eq!(view.task.revisions().len(), 2);
    drop(app);
    assert_eq!(file.app().task(&task_id()).unwrap(), view);
}

#[test]
fn existing_run_adoption_and_old_arrival_order_survive_restart() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    record(&mut app, "started", fact(FactKind::Started));
    execute(
        &mut app,
        "revise",
        Command::Revise {
            revision: 1,
            requirements: requirements("revised"),
            reason: "approved".into(),
        },
    );
    authorize(&mut app, "grant-2", 2, Target::ExistingRun("run-1".into()));
    let updated = Fact {
        revision: 2,
        ..fact(FactKind::Adoption {
            authorization: "grant-2".into(),
        })
    };
    record(&mut app, "adopt-new", updated);
    record(
        &mut app,
        "adopt-old",
        fact(FactKind::Adoption {
            authorization: "grant-1".into(),
        }),
    );
    record(
        &mut app,
        "new-output",
        Fact {
            revision: 2,
            ..fact(FactKind::Submitted(submission("new")))
        },
    );
    let view = app.task(&task_id()).unwrap();
    assert_eq!(view.task.status(), TaskStatus::AwaitingReview);
    assert_eq!(
        view.task.runs()[0]
            .adopted_revisions
            .iter()
            .map(|r| r.get())
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
    drop(app);
    assert_eq!(file.app().task(&task_id()).unwrap(), view);
}

#[test]
fn accepted_reopened_and_reworked_tasks_keep_prior_acceptance_and_attempts() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    started(&mut app);
    record(
        &mut app,
        "submission",
        fact(FactKind::Submitted(submission("submission"))),
    );
    execute(
        &mut app,
        "accept",
        review("review-1", ReviewResult::Accepted),
    );
    execute(
        &mut app,
        "reopen-review",
        Command::Reopen {
            destination: ReopenTo::Review,
            reason: "check again".into(),
        },
    );
    execute(
        &mut app,
        "accept-again",
        review("review-2", ReviewResult::Accepted),
    );
    execute(
        &mut app,
        "reopen-rework",
        Command::Reopen {
            destination: ReopenTo::Rework,
            reason: "needs new work".into(),
        },
    );
    record(&mut app, "exit", fact(FactKind::Exited(Exit::Succeeded)));
    record(
        &mut app,
        "late",
        fact(FactKind::Submitted(submission("late"))),
    );
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::AwaitingAuthorization
    );
    authorize(&mut app, "grant-2", 1, Target::NewRun);
    execute(
        &mut app,
        "retry",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-2".into(),
            retry: Some(("run-1".into(), "explicit retry".into())),
        },
    );
    let view = app.task(&task_id()).unwrap();
    assert_eq!(view.task.runs().len(), 2);
    assert_eq!(view.task.reopenings().len(), 2);
    assert!(view.task.current_acceptance().is_none());
    drop(app);
    assert_eq!(file.app().task(&task_id()).unwrap(), view);
}

#[test]
fn rework_review_and_all_evidence_variants_are_validated_through_domain() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    started(&mut app);
    record(
        &mut app,
        "submission",
        fact(FactKind::Submitted(submission("submission"))),
    );
    let mut evidence = match review("review-1", ReviewResult::NeedsEvidence) {
        Command::Review(r) => r,
        _ => unreachable!(),
    };
    evidence.assessments[0].verdict = Verdict::Uncertain;
    evidence.assessments[0].evidence = vec![
        (Source::ExecutorReport, "reported".into()),
        (Source::UserConfirmation, "confirmed".into()),
    ];
    execute(&mut app, "uncertain", Command::Review(evidence.clone()));
    evidence.id = "review-2".into();
    evidence.outcome = ReviewResult::Rework;
    evidence.assessments[0].verdict = Verdict::NotSatisfied;
    execute(&mut app, "rework", Command::Review(evidence));
    assert!(app.task(&task_id()).unwrap().task.runs()[0].review_closed);
}

#[test]
fn credentials_roles_and_required_policy_cannot_be_bypassed() {
    let file = FileDb::new();
    let policy = TestPolicy::default();
    let denied = policy.deny.clone();
    let mut app = Application::new(file.open(), policy);
    assert_eq!(
        app.execute("unknown", request("create", 0, create_command())),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.execute("wrong-project", request("create", 0, create_command())),
        Err(ApplicationError::ProjectMismatch)
    );
    assert_eq!(
        app.execute("worker", request("create", 0, create_command())),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.execute(
            "worker",
            request(
                "self-assign",
                0,
                Command::Create {
                    coordinator: Some("worker".into()),
                    requirements: requirements("self assigned")
                }
            )
        ),
        Err(ApplicationError::Forbidden)
    );
    denied.store(true, Ordering::SeqCst);
    assert_eq!(
        app.execute("user", request("create", 0, create_command())),
        Err(ApplicationError::PolicyDenied)
    );
    denied.store(false, Ordering::SeqCst);
    app.execute("coordinator", request("create", 0, create_command()))
        .unwrap();
    let v = app.task(&task_id()).unwrap().version;
    assert_eq!(
        app.execute(
            "worker",
            request(
                "pause",
                v,
                Command::Pause {
                    reason: "unauthorized".into()
                }
            )
        ),
        Err(ApplicationError::Forbidden)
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
    let mut request = CommandRequest {
        id: "fact".into(),
        task_id: task_id(),
        expected_version: None,
        command: Command::RecordFact(fact(FactKind::Started)),
    };
    assert_eq!(
        app.execute("worker", request.clone()),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.execute("runtime-2", request.clone()),
        Err(ApplicationError::Forbidden)
    );
    denied.store(true, Ordering::SeqCst);
    app.execute("runtime", request.clone()).unwrap(); // Recorded fact is not an execution-policy request.
    request.id = "adoption".into();
    request.command = Command::RecordFact(fact(FactKind::Adoption {
        authorization: "grant-1".into(),
    }));
    app.execute("worker", request).unwrap();
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::Running
    );
}

#[test]
fn same_id_same_effective_content_returns_original_result_after_later_changes() {
    let file = FileDb::new();
    let mut app = file.app();
    let request = request("create", 0, create_command());
    let first = app.execute("user", request.clone()).unwrap();
    execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "hold".into(),
        },
    );
    assert_eq!(app.execute("user", request.clone()).unwrap(), first);
    let mut conflict = request.clone();
    conflict.command = Command::Create {
        coordinator: None,
        requirements: requirements("different"),
    };
    assert_eq!(
        app.execute("user", conflict),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(
        app.execute("coordinator", request),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(app.audit(&task_id()).unwrap().len(), 2);
}

#[test]
fn committed_command_result_is_recovered_without_a_new_mutation() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    let pause = request(
        "pause",
        1,
        Command::Pause {
            reason: "hold".into(),
        },
    );
    assert_eq!(app.command_result("user", &pause), Ok(None));
    assert_eq!(app.task(&task_id()).unwrap().version, 1);
    let first = app.execute("user", pause.clone()).unwrap();
    execute(&mut app, "resume", Command::Resume);
    let before = app.task(&task_id()).unwrap();
    let audit = app.audit(&task_id()).unwrap().len();
    drop(app);
    // A reopened owner sees the original receipt even though CAS moved on.
    let mut app = file.app();
    assert_eq!(app.command_result("user", &pause), Ok(Some(first)));
    assert_eq!(app.task(&task_id()).unwrap(), before);
    assert_eq!(app.audit(&task_id()).unwrap().len(), audit);
    let mut changed = pause.clone();
    changed.command = Command::Pause {
        reason: "different".into(),
    };
    assert_eq!(
        app.command_result("user", &changed),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(
        app.command_result("coordinator", &pause),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(
        app.command_result("unknown", &pause),
        Err(ApplicationError::Forbidden)
    );
    let mut invalid = pause;
    invalid.id = "not a valid id".into();
    assert_eq!(
        app.command_result("user", &invalid),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(app.task(&task_id()).unwrap(), before);
}

#[test]
fn stale_cas_and_domain_rejection_leave_no_audit_or_partial_task() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    let mut second = file.app();
    let stale = second.task(&task_id()).unwrap();
    execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "hold".into(),
        },
    );
    assert_eq!(
        second.execute(
            "user",
            request(
                "stale",
                stale.version,
                Command::Cancel {
                    reason: "stale".into()
                }
            )
        ),
        Err(ApplicationError::VersionConflict)
    );
    let before = app.task(&task_id()).unwrap();
    assert_eq!(
        app.execute(
            "user",
            request(
                "blocked",
                before.version,
                Command::Authorize {
                    authorization: "bad".into(),
                    revision: 1,
                    instance: "worker".into(),
                    target: Target::NewRun
                }
            )
        ),
        Err(ApplicationError::Domain(TaskError::Paused))
    );
    assert_eq!(app.task(&task_id()).unwrap(), before);
    assert_eq!(app.audit(&task_id()).unwrap().len(), 2);
}

#[test]
fn conflicting_exit_unknown_run_and_bad_binding_are_retained_for_reconciliation() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    record(&mut app, "exit", fact(FactKind::Exited(Exit::Failed)));
    assert_eq!(
        record(
            &mut app,
            "different-exit",
            fact(FactKind::Exited(Exit::Succeeded))
        )
        .fact,
        Some(FactDisposition::Pending)
    );
    assert_eq!(
        record(
            &mut app,
            "wrong-revision",
            Fact {
                revision: 2,
                ..fact(FactKind::Started)
            }
        )
        .fact,
        Some(FactDisposition::Pending)
    );
    assert_eq!(
        record(
            &mut app,
            "unknown-grant",
            fact(FactKind::Adoption {
                authorization: "absent".into()
            })
        )
        .fact,
        Some(FactDisposition::Pending)
    );
    assert_eq!(
        record(
            &mut app,
            "blank-observation",
            fact(FactKind::Observation {
                category: "".into(),
                detail: "".into()
            })
        )
        .fact,
        Some(FactDisposition::Pending)
    );
    let unknown = CommandRequest {
        id: "unknown-run".into(),
        task_id: task_id(),
        expected_version: None,
        command: Command::RecordFact(Fact {
            run_id: "run-2".into(),
            ..fact(FactKind::Started)
        }),
    };
    assert_eq!(
        app.execute("runtime-2", unknown).unwrap().fact,
        Some(FactDisposition::Pending)
    );
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::NeedsAttention
    );
    record(&mut app, "late-start", fact(FactKind::Started));
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        TaskStatus::NeedsAttention
    );
}
