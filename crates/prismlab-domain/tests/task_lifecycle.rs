use prismlab_domain::*;

fn requirements(goal: &str) -> TaskRequirements {
    TaskRequirements::new(
        goal,
        "src/ and tests/ in the shared Project",
        vec!["Implementation and tests".into()],
        vec![
            "Valid input works".into(),
            "Invalid input is rejected".into(),
        ],
    )
    .unwrap()
}

fn task() -> Task {
    Task::new(
        ProjectId::new("project-1").unwrap(),
        TaskId::new("task-1").unwrap(),
        Some(InstanceId::new("coordinator").unwrap()),
        requirements("Read data"),
    )
}

fn run_id(value: &str) -> RunId {
    RunId::new(value).unwrap()
}

fn grant_id(value: &str) -> AuthorizationId {
    AuthorizationId::new(value).unwrap()
}

fn submission_id(value: &str) -> SubmissionId {
    SubmissionId::new(value).unwrap()
}

fn authorize(task: &mut Task, id: &str) {
    task.authorize_execution(
        grant_id(id),
        task.current_revision().number,
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::NewRun,
    )
    .unwrap();
}

fn start(task: &mut Task) {
    authorize(task, "grant-1");
    task.dispatch(run_id("run-1"), &grant_id("grant-1"), RunReason::Initial)
        .unwrap();
    task.observe_start(&run_id("run-1")).unwrap();
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("grant-1"))
        .unwrap();
}

fn content() -> SubmissionContent {
    SubmissionContent::new(
        "Implemented the reader",
        vec!["src/reader.rs".into()],
        vec!["Reader unit tests passed".into()],
        vec![],
    )
    .unwrap()
}

fn submit(task: &mut Task) {
    task.submit(
        submission_id("submission-1"),
        &run_id("run-1"),
        RevisionNumber::first(),
        content(),
    )
    .unwrap();
}

fn decision(id: &str, outcome: ReviewOutcome) -> ReviewDecision {
    ReviewDecision {
        id: ReviewId::new(id).unwrap(),
        submission_id: submission_id("submission-1"),
        revision: RevisionNumber::first(),
        actor: DecisionActor::Coordinator(InstanceId::new("coordinator").unwrap()),
        outcome,
        rationale: "Checked every acceptance criterion".into(),
        assessments: (0..2)
            .map(|criterion_index| CriterionAssessment {
                criterion_index,
                verdict: CriterionVerdict::Satisfied,
                evidence: vec![Evidence {
                    source: EvidenceSource::ExecutorReport,
                    detail: "Submission reports the corresponding test passed".into(),
                }],
            })
            .collect(),
    }
}

fn assert_rejected(
    task: &mut Task,
    expected: TaskError,
    operation: impl FnOnce(&mut Task) -> Result<(), TaskError>,
) {
    let before = task.clone();
    assert_eq!(operation(task), Err(expected));
    assert_eq!(
        *task, before,
        "rejection must not partially modify the task"
    );
}

#[test]
fn authorization_delivery_start_submission_and_acceptance_are_different_facts() {
    let mut task = task();
    assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
    authorize(&mut task, "grant-1");
    assert_eq!(task.status(), TaskStatus::PendingExecution);
    assert!(task.runs().is_empty());
    task.dispatch(run_id("run-1"), &grant_id("grant-1"), RunReason::Initial)
        .unwrap();
    task.observe_delivery(&run_id("run-1")).unwrap();
    assert_eq!(task.status(), TaskStatus::PendingExecution);
    assert!(task.runs()[0].delivered);
    assert!(!task.runs()[0].started);
    assert!(task.runs()[0].adopted_revisions.is_empty());
    task.observe_start(&run_id("run-1")).unwrap();
    assert_eq!(task.status(), TaskStatus::Running);
    assert!(task.runs()[0].adopted_revisions.is_empty());
    assert_rejected(&mut task, TaskError::RevisionNotAdopted, |task| {
        task.submit(
            submission_id("unconfirmed"),
            &run_id("run-1"),
            RevisionNumber::first(),
            content(),
        )
    });
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("grant-1"))
        .unwrap();
    submit(&mut task);
    assert_eq!(task.status(), TaskStatus::AwaitingReview);
    assert!(task.reviews().is_empty());
    task.review(decision("review-1", ReviewOutcome::Accepted))
        .unwrap();
    assert_eq!(task.status(), TaskStatus::Completed);
    assert_eq!(task.reviews().len(), 1);
    assert_eq!(task.authorizations().len(), 1);
    assert_eq!(task.authorizations()[0].used_by, Some(run_id("run-1")));
}

#[test]
fn no_native_exit_can_complete_a_task_or_fabricate_a_submission() {
    for exit in [RunExit::Succeeded, RunExit::Failed, RunExit::Interrupted] {
        let mut task = task();
        start(&mut task);
        task.observe_exit(&run_id("run-1"), exit).unwrap();
        assert_eq!(task.status(), TaskStatus::NeedsAttention);
        assert!(task.submissions().is_empty());
        assert!(task.reviews().is_empty());
    }
}

#[test]
fn old_revision_results_are_retained_without_satisfying_new_requirements() {
    let mut task = task();
    start(&mut task);
    submit(&mut task);
    let second = task
        .revise(
            RevisionNumber::first(),
            requirements("Read JSON and CSV"),
            "Add the approved CSV requirement",
        )
        .unwrap();
    assert_eq!(second.get(), 2);
    assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
    task.submit(
        submission_id("late-submission"),
        &run_id("run-1"),
        RevisionNumber::first(),
        content(),
    )
    .unwrap();
    assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
    assert_eq!(task.submissions().len(), 2);
    assert_rejected(&mut task, TaskError::StaleRevision, |task| {
        task.review(decision("review-1", ReviewOutcome::Accepted))
    });
    assert_eq!(task.revisions()[0].requirements.goal(), "Read data");
    assert_eq!(
        task.current_revision().requirements.goal(),
        "Read JSON and CSV"
    );
}

#[test]
fn revision_adoption_requires_its_own_authorization_and_observed_acknowledgement() {
    let mut task = task();
    start(&mut task);
    let second = task
        .revise(
            RevisionNumber::first(),
            requirements("Read CSV"),
            "Approved change",
        )
        .unwrap();
    task.authorize_execution(
        grant_id("adoption"),
        second,
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::ExistingRun(run_id("run-1")),
    )
    .unwrap();
    assert_eq!(
        task.runs()[0].adopted_revisions,
        vec![RevisionNumber::first()]
    );
    assert_rejected(&mut task, TaskError::RevisionNotAdopted, |task| {
        task.submit(submission_id("bad"), &run_id("run-1"), second, content())
    });
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("adoption"))
        .unwrap();
    assert_eq!(task.runs()[0].revision_for_progress(), second);
    assert_eq!(task.status(), TaskStatus::Running);
    task.submit(submission_id("new"), &run_id("run-1"), second, content())
        .unwrap();
    assert_eq!(task.status(), TaskStatus::AwaitingReview);
    assert_eq!(
        task.runs()[0].adopted_revisions,
        vec![RevisionNumber::first(), second]
    );
}

#[test]
fn paused_and_cancelled_tasks_retain_late_facts_without_being_reactivated() {
    for cancel in [false, true] {
        let mut task = task();
        start(&mut task);
        let (status, error) = if cancel {
            task.cancel("User cancelled").unwrap();
            (TaskStatus::Cancelled, TaskError::Cancelled)
        } else {
            task.pause("User paused").unwrap();
            (TaskStatus::Paused, TaskError::Paused)
        };
        submit(&mut task);
        task.observe_exit(&run_id("run-1"), RunExit::Succeeded)
            .unwrap();
        assert_eq!(task.status(), status);
        assert_eq!(task.submissions().len(), 1);
        assert_rejected(&mut task, error, |task| {
            task.review(decision("review-1", ReviewOutcome::Accepted))
        });
        if cancel {
            assert_rejected(&mut task, TaskError::Cancelled, Task::resume);
        } else {
            task.resume().unwrap();
            assert_eq!(task.status(), TaskStatus::AwaitingReview);
        }
    }
}

#[test]
fn retry_is_a_distinct_authorized_run_with_prior_results_preserved() {
    let mut task = task();
    start(&mut task);
    submit(&mut task);
    task.observe_exit(&run_id("run-1"), RunExit::Succeeded)
        .unwrap();
    task.review(decision("review-1", ReviewOutcome::Rework))
        .unwrap();
    assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
    assert_rejected(&mut task, TaskError::AuthorizationAlreadyUsed, |task| {
        task.dispatch(
            run_id("run-2"),
            &grant_id("grant-1"),
            RunReason::Retry {
                after: run_id("run-1"),
                reason: "Fix invalid-input handling".into(),
            },
        )
    });
    authorize(&mut task, "grant-2");
    task.dispatch(
        run_id("run-2"),
        &grant_id("grant-2"),
        RunReason::Retry {
            after: run_id("run-1"),
            reason: "Fix invalid-input handling".into(),
        },
    )
    .unwrap();
    assert_eq!(task.runs().len(), 2);
    assert_rejected(&mut task, TaskError::AuthorizationTargetMismatch, |task| {
        task.observe_revision_adoption(&run_id("run-2"), &grant_id("grant-1"))
    });
    assert_eq!(task.submissions().len(), 1);
    assert_eq!(task.reviews().len(), 1);
    task.submit(
        submission_id("late-old-run"),
        &run_id("run-1"),
        RevisionNumber::first(),
        content(),
    )
    .unwrap();
    assert_eq!(task.status(), TaskStatus::PendingExecution);
}

#[test]
fn completion_can_be_reopened_by_the_bound_coordinator_or_user() {
    for destination in [ReopenDestination::Review, ReopenDestination::Rework] {
        let mut task = task();
        start(&mut task);
        submit(&mut task);
        task.review(decision("review-1", ReviewOutcome::Accepted))
            .unwrap();
        assert_rejected(&mut task, TaskError::ActorNotAllowed, |task| {
            task.reopen(
                DecisionActor::Coordinator(InstanceId::new("worker").unwrap()),
                destination,
                "Disagreement",
            )
        });
        task.reopen(
            DecisionActor::User,
            destination,
            "Acceptance was incomplete",
        )
        .unwrap();
        assert_eq!(task.reviews().len(), 1);
        assert_eq!(task.reopenings().len(), 1);
        assert_eq!(
            task.reopenings()[0].previous_acceptance,
            ReviewId::new("review-1").unwrap()
        );
        assert_eq!(
            task.status(),
            match destination {
                ReopenDestination::Review => TaskStatus::AwaitingReview,
                ReopenDestination::Rework => TaskStatus::AwaitingAuthorization,
            }
        );
    }
}

#[test]
fn acceptance_requires_complete_unique_current_criterion_evidence() {
    let mut task = task();
    start(&mut task);
    submit(&mut task);
    for case in 0..5 {
        let mut review = decision("review-1", ReviewOutcome::Accepted);
        let error = match case {
            0 => {
                review.assessments.pop();
                TaskError::IncompleteAcceptance
            }
            1 => {
                review.assessments[1].criterion_index = 0;
                TaskError::DuplicateCriterion
            }
            2 => {
                review.assessments[0].criterion_index = 3;
                TaskError::UnknownCriterion
            }
            3 => {
                review.assessments[0].verdict = CriterionVerdict::Uncertain;
                TaskError::IncompleteAcceptance
            }
            _ => {
                review.assessments[0].evidence.clear();
                TaskError::MissingEvidence
            }
        };
        assert_rejected(&mut task, error, |task| task.review(review));
    }
    task.review(decision("review-1", ReviewOutcome::NeedsEvidence))
        .unwrap();
    assert_eq!(task.status(), TaskStatus::AwaitingReview);
}

#[test]
fn blocked_or_remaining_work_submission_cannot_be_accepted_without_external_evidence() {
    for (outcome, remaining_work) in [
        (SubmissionOutcome::Blocked, vec![]),
        (SubmissionOutcome::Completed, vec!["Need follow-up".into()]),
    ] {
        let mut task = task();
        start(&mut task);
        let report = SubmissionContent::new("Partial", vec![], vec![], remaining_work)
            .unwrap()
            .with_outcome(outcome);
        task.submit(
            submission_id("submission-1"),
            &run_id("run-1"),
            RevisionNumber::first(),
            report,
        )
        .unwrap();
        assert_rejected(&mut task, TaskError::IncompleteAcceptance, |task| {
            task.review(decision("review-1", ReviewOutcome::Accepted))
        });
        let mut confirmed = decision("review-1", ReviewOutcome::Accepted);
        confirmed.assessments[0].evidence[0].source = EvidenceSource::UserConfirmation;
        task.review(confirmed).unwrap();
        assert_eq!(task.status(), TaskStatus::Completed);
    }
}

#[test]
fn out_of_order_native_facts_are_retained_without_reopening_ended_execution() {
    let mut task = task();
    authorize(&mut task, "grant-1");
    task.dispatch(run_id("run-1"), &grant_id("grant-1"), RunReason::Initial)
        .unwrap();
    task.observe_exit(&run_id("run-1"), RunExit::Failed)
        .unwrap();
    assert_eq!(task.status(), TaskStatus::NeedsAttention);
    task.observe_start(&run_id("run-1")).unwrap();
    task.observe_delivery(&run_id("run-1")).unwrap();
    assert!(task.runs()[0].started);
    assert!(task.runs()[0].delivered);
    assert_eq!(task.runs()[0].exit, Some(RunExit::Failed));
    assert_eq!(task.status(), TaskStatus::NeedsAttention);
}

#[test]
fn requirement_and_submission_values_reject_missing_fields_without_rewriting_text() {
    let specification = requirements("  Deliberately formatted goal  ");
    assert_eq!(specification.goal(), "  Deliberately formatted goal  ");
    assert_eq!(
        specification.work_scope(),
        "src/ and tests/ in the shared Project"
    );
    assert_eq!(specification.deliverables(), &["Implementation and tests"]);
    assert_eq!(specification.acceptance_criteria().len(), 2);
    for (goal, scope, deliverables, criteria, expected) in [
        (
            " ",
            "scope",
            vec!["output"],
            vec!["criterion"],
            TaskError::BlankText(TextField::Goal),
        ),
        (
            "goal",
            "\n",
            vec!["output"],
            vec!["criterion"],
            TaskError::BlankText(TextField::WorkScope),
        ),
        (
            "goal",
            "scope",
            vec![],
            vec!["criterion"],
            TaskError::MissingDeliverables,
        ),
        (
            "goal",
            "scope",
            vec!["output"],
            vec![],
            TaskError::MissingCriteria,
        ),
        (
            "goal",
            "scope",
            vec![" "],
            vec!["criterion"],
            TaskError::BlankText(TextField::Deliverable),
        ),
        (
            "goal",
            "scope",
            vec!["output"],
            vec![" "],
            TaskError::BlankText(TextField::Criterion),
        ),
    ] {
        assert_eq!(
            TaskRequirements::new(
                goal,
                scope,
                deliverables.into_iter().map(str::to_owned).collect(),
                criteria.into_iter().map(str::to_owned).collect()
            ),
            Err(expected)
        );
    }
    let report = SubmissionContent::new(
        "No file needed",
        vec![],
        vec![],
        vec!["Needs user input".into()],
    )
    .unwrap();
    assert_eq!(report.summary(), "No file needed");
    assert!(report.artifacts().is_empty());
    assert!(report.checks().is_empty());
    assert_eq!(report.remaining_work(), &["Needs user input"]);
    for (summary, artifacts, checks, remaining, expected) in [
        (" ", vec![], vec![], vec![], TextField::SubmissionSummary),
        (
            "Report",
            vec![" ".into()],
            vec![],
            vec![],
            TextField::ArtifactReference,
        ),
        (
            "Report",
            vec![],
            vec![" ".into()],
            vec![],
            TextField::CheckRecord,
        ),
        (
            "Report",
            vec![],
            vec![],
            vec![" ".into()],
            TextField::RemainingWork,
        ),
    ] {
        assert_eq!(
            SubmissionContent::new(summary, artifacts, checks, remaining),
            Err(TaskError::BlankText(expected))
        );
    }
}

#[test]
fn fresh_task_getters_and_control_commands_preserve_every_transition() {
    let mut task = task();
    assert_eq!(task.id(), &TaskId::new("task-1").unwrap());
    assert_eq!(task.project_id(), &ProjectId::new("project-1").unwrap());
    assert_eq!(
        task.coordinator(),
        Some(&InstanceId::new("coordinator").unwrap())
    );
    assert_eq!(task.control(), TaskControl::Active);
    assert!(task.control_history().is_empty());
    assert_rejected(&mut task, TaskError::NotPaused, Task::resume);
    assert_rejected(
        &mut task,
        TaskError::BlankText(TextField::ControlReason),
        |task| task.pause(" "),
    );
    assert_rejected(
        &mut task,
        TaskError::BlankText(TextField::ControlReason),
        |task| task.cancel(" "),
    );
    assert_rejected(&mut task, TaskError::NotCompleted, |task| {
        task.reopen(DecisionActor::User, ReopenDestination::Review, "reason")
    });
    task.pause("Inspect state").unwrap();
    assert_rejected(&mut task, TaskError::AlreadyPaused, |task| {
        task.pause("again")
    });
    assert_rejected(&mut task, TaskError::Paused, |task| {
        task.authorize_execution(
            grant_id("paused"),
            RevisionNumber::first(),
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::NewRun,
        )
    });
    assert_rejected(&mut task, TaskError::Paused, |task| {
        task.dispatch(run_id("paused"), &grant_id("unused"), RunReason::Initial)
    });
    let revised = task
        .revise(
            RevisionNumber::first(),
            requirements("Updated while paused"),
            "Approved revision",
        )
        .unwrap();
    assert_eq!(revised.get(), 2);
    assert_eq!(task.status(), TaskStatus::Paused);
    task.resume().unwrap();
    assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
    task.pause("pause before cancel").unwrap();
    task.cancel("No longer needed").unwrap();
    assert_rejected(&mut task, TaskError::Cancelled, |task| task.pause("again"));
    assert_rejected(&mut task, TaskError::Cancelled, |task| task.cancel("again"));
    let before = task.clone();
    assert_eq!(
        task.revise(revised, requirements("Forbidden revision"), "reason"),
        Err(TaskError::Cancelled)
    );
    assert_eq!(task, before);
    assert_eq!(
        task.control_history()
            .iter()
            .map(|record| record.action)
            .collect::<Vec<_>>(),
        vec![
            ControlAction::Pause,
            ControlAction::Resume,
            ControlAction::Pause,
            ControlAction::Cancel
        ]
    );
}

#[test]
fn authorization_and_dispatch_validate_before_consuming_any_grant() {
    let mut task = task();
    let revision = RevisionNumber::first();
    assert_rejected(&mut task, TaskError::UnknownAuthorization, |task| {
        task.dispatch(run_id("run-1"), &grant_id("missing"), RunReason::Initial)
    });
    assert_rejected(&mut task, TaskError::StaleRevision, |task| {
        task.authorize_execution(
            grant_id("wrong"),
            revision.next().unwrap(),
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::NewRun,
        )
    });
    authorize(&mut task, "grant-1");
    assert_rejected(&mut task, TaskError::DuplicateAuthorization, |task| {
        task.authorize_execution(
            grant_id("grant-1"),
            revision,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::NewRun,
        )
    });
    assert_rejected(&mut task, TaskError::AuthorizationPending, |task| {
        task.authorize_execution(
            grant_id("grant-2"),
            revision,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::NewRun,
        )
    });
    assert_rejected(&mut task, TaskError::InvalidRetry, |task| {
        task.dispatch(
            run_id("run-1"),
            &grant_id("grant-1"),
            RunReason::Retry {
                after: run_id("missing"),
                reason: "Not a retry".into(),
            },
        )
    });
    task.dispatch(run_id("run-1"), &grant_id("grant-1"), RunReason::Initial)
        .unwrap();
    assert_rejected(&mut task, TaskError::DuplicateRun, |task| {
        task.dispatch(run_id("run-1"), &grant_id("grant-1"), RunReason::Initial)
    });
    assert_rejected(&mut task, TaskError::RunInProgress, |task| {
        task.authorize_execution(
            grant_id("grant-2"),
            revision,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::NewRun,
        )
    });
    task.observe_exit(&run_id("run-1"), RunExit::Failed)
        .unwrap();
    authorize(&mut task, "grant-2");
    assert_rejected(&mut task, TaskError::InvalidRetry, |task| {
        task.dispatch(run_id("run-2"), &grant_id("grant-2"), RunReason::Initial)
    });
    assert_rejected(&mut task, TaskError::InvalidRetry, |task| {
        task.dispatch(
            run_id("run-2"),
            &grant_id("grant-2"),
            RunReason::Retry {
                after: run_id("other"),
                reason: "reason".into(),
            },
        )
    });
    assert_rejected(
        &mut task,
        TaskError::BlankText(TextField::RetryReason),
        |task| {
            task.dispatch(
                run_id("run-2"),
                &grant_id("grant-2"),
                RunReason::Retry {
                    after: run_id("run-1"),
                    reason: " ".into(),
                },
            )
        },
    );
    let new_revision = task
        .revise(revision, requirements("Changed before retry"), "reason")
        .unwrap();
    assert_rejected(&mut task, TaskError::StaleRevision, |task| {
        task.dispatch(
            run_id("run-2"),
            &grant_id("grant-2"),
            RunReason::Retry {
                after: run_id("run-1"),
                reason: "retry".into(),
            },
        )
    });
    assert_eq!(task.current_revision().number, new_revision);
}

#[test]
fn observations_are_idempotent_and_conflicting_exit_is_rejected_atomically() {
    let mut task = task();
    for operation in [Task::observe_start, Task::observe_delivery] {
        assert_rejected(&mut task, TaskError::UnknownRun, |task| {
            operation(task, &run_id("missing"))
        });
    }
    assert_rejected(&mut task, TaskError::UnknownRun, |task| {
        task.observe_exit(&run_id("missing"), RunExit::Failed)
    });
    assert_rejected(&mut task, TaskError::UnknownRun, |task| {
        task.submit(
            submission_id("missing"),
            &run_id("missing"),
            RevisionNumber::first(),
            content(),
        )
    });
    authorize(&mut task, "grant-1");
    task.dispatch(run_id("run-1"), &grant_id("grant-1"), RunReason::Initial)
        .unwrap();
    assert_rejected(&mut task, TaskError::RunNotStarted, |task| {
        task.submit(
            submission_id("too-early"),
            &run_id("run-1"),
            RevisionNumber::first(),
            content(),
        )
    });
    task.observe_delivery(&run_id("run-1")).unwrap();
    task.observe_start(&run_id("run-1")).unwrap();
    task.observe_exit(&run_id("run-1"), RunExit::Interrupted)
        .unwrap();
    let once = task.clone();
    task.observe_delivery(&run_id("run-1")).unwrap();
    task.observe_start(&run_id("run-1")).unwrap();
    task.observe_exit(&run_id("run-1"), RunExit::Interrupted)
        .unwrap();
    assert_eq!(task, once);
    assert_rejected(&mut task, TaskError::ConflictingObservation, |task| {
        task.observe_exit(&run_id("run-1"), RunExit::Succeeded)
    });
}

#[test]
fn submission_and_review_rejections_do_not_erase_existing_work() {
    let mut task = task();
    start(&mut task);
    submit(&mut task);
    assert_rejected(&mut task, TaskError::DuplicateSubmission, |task| {
        task.submit(
            submission_id("submission-1"),
            &run_id("run-1"),
            RevisionNumber::first(),
            content(),
        )
    });
    let mut review = decision("review-1", ReviewOutcome::Accepted);
    review.actor = DecisionActor::Coordinator(InstanceId::new("worker").unwrap());
    assert_rejected(&mut task, TaskError::ActorNotAllowed, |task| {
        task.review(review)
    });
    let mut review = decision("review-1", ReviewOutcome::Accepted);
    review.submission_id = submission_id("unknown");
    assert_rejected(&mut task, TaskError::UnknownSubmission, |task| {
        task.review(review)
    });
    let mut review = decision("review-1", ReviewOutcome::Accepted);
    review.rationale = " ".into();
    assert_rejected(
        &mut task,
        TaskError::BlankText(TextField::ReviewRationale),
        |task| task.review(review),
    );
    let mut review = decision("review-1", ReviewOutcome::Accepted);
    review.assessments[0].evidence[0].detail = " ".into();
    assert_rejected(
        &mut task,
        TaskError::BlankText(TextField::Evidence),
        |task| task.review(review),
    );
    task.review(decision("review-1", ReviewOutcome::NeedsEvidence))
        .unwrap();
    assert_rejected(&mut task, TaskError::DuplicateReview, |task| {
        task.review(decision("review-1", ReviewOutcome::Accepted))
    });
    task.submit(
        submission_id("replacement"),
        &run_id("run-1"),
        RevisionNumber::first(),
        content(),
    )
    .unwrap();
    assert_rejected(&mut task, TaskError::SubmissionNotCurrent, |task| {
        task.review(decision("review-2", ReviewOutcome::Accepted))
    });
    task.observe_exit(&run_id("run-1"), RunExit::Succeeded)
        .unwrap();
    assert_rejected(&mut task, TaskError::ReviewRequired, |task| {
        task.authorize_execution(
            grant_id("again"),
            RevisionNumber::first(),
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::NewRun,
        )
    });
}

#[test]
fn accepted_tasks_keep_late_output_but_require_explicit_reopen_for_new_work() {
    let mut task = task();
    start(&mut task);
    submit(&mut task);
    task.review(decision("accepted", ReviewOutcome::Accepted))
        .unwrap();
    task.submit(
        submission_id("late"),
        &run_id("run-1"),
        RevisionNumber::first(),
        content(),
    )
    .unwrap();
    task.observe_exit(&run_id("run-1"), RunExit::Succeeded)
        .unwrap();
    assert_eq!(task.status(), TaskStatus::Completed);
    assert_eq!(task.submissions().len(), 2);
    assert_rejected(&mut task, TaskError::Completed, |task| task.pause("reason"));
    assert_rejected(&mut task, TaskError::Completed, |task| {
        task.cancel("reason")
    });
    assert_rejected(&mut task, TaskError::Completed, |task| {
        task.authorize_execution(
            grant_id("again"),
            RevisionNumber::first(),
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::NewRun,
        )
    });
    assert_rejected(&mut task, TaskError::Completed, |task| {
        task.dispatch(run_id("new"), &grant_id("grant-1"), RunReason::Initial)
    });
    assert_rejected(&mut task, TaskError::Completed, |task| {
        task.review(decision("again", ReviewOutcome::Accepted))
    });
    let before = task.clone();
    assert_eq!(
        task.revise(RevisionNumber::first(), requirements("new"), "reason"),
        Err(TaskError::Completed)
    );
    assert_eq!(task, before);
    assert_rejected(
        &mut task,
        TaskError::BlankText(TextField::ReopenReason),
        |task| task.reopen(DecisionActor::User, ReopenDestination::Review, " "),
    );
    task.reopen(
        DecisionActor::Coordinator(InstanceId::new("coordinator").unwrap()),
        ReopenDestination::Review,
        "Check once more",
    )
    .unwrap();
    task.review(decision("accepted-again", ReviewOutcome::Accepted))
        .unwrap();
    assert_eq!(task.reviews().len(), 2);
}

#[test]
fn coordinator_is_optional_and_executor_cannot_impersonate_a_coordinator() {
    let mut task = Task::new(
        ProjectId::new("p").unwrap(),
        TaskId::new("t").unwrap(),
        None,
        requirements("Direct user task"),
    );
    assert!(task.coordinator().is_none());
    start(&mut task);
    submit(&mut task);
    assert_rejected(&mut task, TaskError::ActorNotAllowed, |task| {
        task.review(decision("wrong-role", ReviewOutcome::Accepted))
    });
    let mut user_review = decision("user-review", ReviewOutcome::Accepted);
    user_review.actor = DecisionActor::User;
    user_review.assessments[0].evidence[0].source = EvidenceSource::UserConfirmation;
    user_review.assessments[1].evidence[0].source = EvidenceSource::LabObservation;
    task.review(user_review).unwrap();
    assert_eq!(task.status(), TaskStatus::Completed);
}

#[test]
fn live_revision_authorization_cannot_be_repurposed_or_given_to_another_instance() {
    let mut task = task();
    start(&mut task);
    let initial = RevisionNumber::first();
    assert_rejected(&mut task, TaskError::RevisionAlreadyAdopted, |task| {
        task.authorize_execution(
            grant_id("same"),
            initial,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::ExistingRun(run_id("run-1")),
        )
    });
    let before = task.clone();
    assert_eq!(
        task.revise(initial.next().unwrap(), requirements("new"), "reason"),
        Err(TaskError::StaleRevision)
    );
    assert_eq!(task, before);
    assert_eq!(
        task.revise(initial, requirements("new"), " "),
        Err(TaskError::BlankText(TextField::RevisionReason))
    );
    assert_eq!(task, before);
    let second = task
        .revise(initial, requirements("CSV"), "Approved change")
        .unwrap();
    assert_rejected(&mut task, TaskError::UnknownRun, |task| {
        task.authorize_execution(
            grant_id("bad"),
            second,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::ExistingRun(run_id("missing")),
        )
    });
    assert_rejected(&mut task, TaskError::InstanceMismatch, |task| {
        task.authorize_execution(
            grant_id("bad"),
            second,
            InstanceId::new("other-worker").unwrap(),
            ExecutionTarget::ExistingRun(run_id("run-1")),
        )
    });
    task.authorize_execution(
        grant_id("adopt-2"),
        second,
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::ExistingRun(run_id("run-1")),
    )
    .unwrap();
    assert_rejected(&mut task, TaskError::AuthorizationTargetMismatch, |task| {
        task.dispatch(run_id("run-2"), &grant_id("adopt-2"), RunReason::Initial)
    });
    assert_rejected(&mut task, TaskError::UnknownRun, |task| {
        task.observe_revision_adoption(&run_id("missing"), &grant_id("adopt-2"))
    });
    assert_rejected(&mut task, TaskError::UnknownAuthorization, |task| {
        task.observe_revision_adoption(&run_id("run-1"), &grant_id("missing"))
    });
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("grant-1"))
        .unwrap();
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("adopt-2"))
        .unwrap();
    let once = task.clone();
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("adopt-2"))
        .unwrap();
    assert_eq!(task, once);
    let third = task
        .revise(second, requirements("More CSV"), "Approved change")
        .unwrap();
    task.observe_exit(&run_id("run-1"), RunExit::Interrupted)
        .unwrap();
    assert_rejected(&mut task, TaskError::RunEnded, |task| {
        task.authorize_execution(
            grant_id("ended"),
            third,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::ExistingRun(run_id("run-1")),
        )
    });
}

#[test]
fn late_adoption_is_an_observation_not_a_new_execution_command() {
    for cancelled in [false, true] {
        let mut task = task();
        start(&mut task);
        let second = task
            .revise(RevisionNumber::first(), requirements("Second"), "reason")
            .unwrap();
        task.authorize_execution(
            grant_id("adopt-2"),
            second,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::ExistingRun(run_id("run-1")),
        )
        .unwrap();
        let third = task
            .revise(second, requirements("Third"), "reason")
            .unwrap();
        task.authorize_execution(
            grant_id("adopt-3"),
            third,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::ExistingRun(run_id("run-1")),
        )
        .unwrap();
        if cancelled {
            task.cancel("Stop").unwrap();
        } else {
            task.pause("Pause").unwrap();
        }
        task.observe_revision_adoption(&run_id("run-1"), &grant_id("adopt-3"))
            .unwrap();
        task.observe_revision_adoption(&run_id("run-1"), &grant_id("adopt-2"))
            .unwrap();
        task.observe_exit(&run_id("run-1"), RunExit::Interrupted)
            .unwrap();
        task.submit(submission_id("late-2"), &run_id("run-1"), second, content())
            .unwrap();
        assert_eq!(
            task.runs()[0].adopted_revisions,
            vec![RevisionNumber::first(), third, second]
        );
        assert_eq!(
            task.status(),
            if cancelled {
                TaskStatus::Cancelled
            } else {
                TaskStatus::Paused
            }
        );
        assert_eq!(task.submissions().len(), 1);
    }
}

#[test]
fn rework_decision_is_not_overwritten_by_a_late_exit_or_submission() {
    for reopen in [false, true] {
        let mut task = task();
        start(&mut task);
        submit(&mut task);
        if reopen {
            task.review(decision("review-1", ReviewOutcome::Accepted))
                .unwrap();
            task.reopen(
                DecisionActor::User,
                ReopenDestination::Rework,
                "Missing a required case",
            )
            .unwrap();
        } else {
            task.review(decision("review-1", ReviewOutcome::Rework))
                .unwrap();
        }
        task.observe_exit(&run_id("run-1"), RunExit::Succeeded)
            .unwrap();
        assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
        task.submit(
            submission_id("late"),
            &run_id("run-1"),
            RevisionNumber::first(),
            content(),
        )
        .unwrap();
        assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
        authorize(&mut task, "grant-2");
        task.submit(
            submission_id("later"),
            &run_id("run-1"),
            RevisionNumber::first(),
            content(),
        )
        .unwrap();
        assert_eq!(task.status(), TaskStatus::PendingExecution);
        assert_eq!(task.submissions().len(), 3);
    }
}

#[test]
fn adoption_before_start_does_not_fabricate_initial_revision_execution() {
    let mut task = task();
    authorize(&mut task, "grant-1");
    task.dispatch(run_id("run-1"), &grant_id("grant-1"), RunReason::Initial)
        .unwrap();
    let second = task
        .revise(
            RevisionNumber::first(),
            requirements("Second"),
            "Approved before start",
        )
        .unwrap();
    task.authorize_execution(
        grant_id("adopt"),
        second,
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::ExistingRun(run_id("run-1")),
    )
    .unwrap();
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("adopt"))
        .unwrap();
    assert_eq!(task.status(), TaskStatus::PendingExecution);
    task.observe_start(&run_id("run-1")).unwrap();
    assert_eq!(task.runs()[0].adopted_revisions, vec![second]);
    assert_eq!(task.runs()[0].dispatched_revision, RevisionNumber::first());
    assert_eq!(task.status(), TaskStatus::Running);
}

#[test]
fn reworked_attempt_cannot_receive_new_execution_authorization() {
    let mut task = task();
    start(&mut task);
    submit(&mut task);
    task.review(decision("review-1", ReviewOutcome::Rework))
        .unwrap();
    let second = task
        .revise(
            RevisionNumber::first(),
            requirements("Updated rework"),
            "reason",
        )
        .unwrap();
    assert_rejected(&mut task, TaskError::RunClosedForReview, |task| {
        task.authorize_execution(
            grant_id("wrong"),
            second,
            InstanceId::new("worker").unwrap(),
            ExecutionTarget::ExistingRun(run_id("run-1")),
        )
    });
}

#[test]
fn current_review_material_is_unambiguous_across_completion_and_reopen() {
    let mut completed = task();
    assert!(completed.current_review_candidate().is_none());
    assert!(completed.current_acceptance().is_none());
    start(&mut completed);
    submit(&mut completed);
    assert_eq!(
        completed.current_review_candidate().unwrap().id,
        submission_id("submission-1")
    );
    completed
        .review(decision("accepted", ReviewOutcome::Accepted))
        .unwrap();
    assert_eq!(
        completed.current_acceptance().unwrap().id,
        ReviewId::new("accepted").unwrap()
    );

    let mut late_before_reopen = completed.clone();
    late_before_reopen
        .submit(
            submission_id("submission-2"),
            &run_id("run-1"),
            RevisionNumber::first(),
            content(),
        )
        .unwrap();
    late_before_reopen
        .reopen(
            DecisionActor::User,
            ReopenDestination::Review,
            "Check evidence",
        )
        .unwrap();

    let mut late_after_reopen = completed;
    late_after_reopen
        .reopen(
            DecisionActor::User,
            ReopenDestination::Review,
            "Check evidence",
        )
        .unwrap();
    late_after_reopen
        .submit(
            submission_id("submission-2"),
            &run_id("run-1"),
            RevisionNumber::first(),
            content(),
        )
        .unwrap();

    assert_eq!(late_before_reopen.status(), late_after_reopen.status());
    assert_eq!(
        late_before_reopen.submissions(),
        late_after_reopen.submissions()
    );
    assert_eq!(late_before_reopen.reviews(), late_after_reopen.reviews());
    assert_eq!(
        late_before_reopen.reopenings(),
        late_after_reopen.reopenings()
    );
    assert!(late_before_reopen.current_acceptance().is_none());
    assert!(late_after_reopen.current_acceptance().is_none());
    assert_eq!(
        late_before_reopen.current_review_candidate().unwrap().id,
        submission_id("submission-1")
    );
    assert_eq!(
        late_after_reopen.current_review_candidate().unwrap().id,
        submission_id("submission-2")
    );
}

#[test]
fn adoption_and_exit_receipt_orders_have_the_same_result() {
    for exit in [RunExit::Succeeded, RunExit::Failed, RunExit::Interrupted] {
        for control in [
            TaskControl::Active,
            TaskControl::Paused,
            TaskControl::Cancelled,
        ] {
            let mut base = task();
            start(&mut base);
            let second = base
                .revise(RevisionNumber::first(), requirements("Second"), "reason")
                .unwrap();
            base.authorize_execution(
                grant_id("adopt"),
                second,
                InstanceId::new("worker").unwrap(),
                ExecutionTarget::ExistingRun(run_id("run-1")),
            )
            .unwrap();
            match control {
                TaskControl::Active => {}
                TaskControl::Paused => base.pause("Pause").unwrap(),
                TaskControl::Cancelled => base.cancel("Cancel").unwrap(),
            }
            let mut adoption_first = base.clone();
            adoption_first
                .observe_revision_adoption(&run_id("run-1"), &grant_id("adopt"))
                .unwrap();
            adoption_first.observe_exit(&run_id("run-1"), exit).unwrap();
            let mut exit_first = base;
            exit_first.observe_exit(&run_id("run-1"), exit).unwrap();
            exit_first
                .observe_revision_adoption(&run_id("run-1"), &grant_id("adopt"))
                .unwrap();
            assert_eq!(adoption_first, exit_first);
            assert_eq!(
                exit_first.status(),
                match control {
                    TaskControl::Active => TaskStatus::NeedsAttention,
                    TaskControl::Paused => TaskStatus::Paused,
                    TaskControl::Cancelled => TaskStatus::Cancelled,
                }
            );
        }
    }
}

#[test]
fn initial_adoption_evidence_can_arrive_after_start_and_a_later_revision() {
    let mut task = task();
    authorize(&mut task, "grant-1");
    task.dispatch(run_id("run-1"), &grant_id("grant-1"), RunReason::Initial)
        .unwrap();
    let second = task
        .revise(RevisionNumber::first(), requirements("Second"), "reason")
        .unwrap();
    task.authorize_execution(
        grant_id("adopt"),
        second,
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::ExistingRun(run_id("run-1")),
    )
    .unwrap();
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("adopt"))
        .unwrap();
    task.observe_start(&run_id("run-1")).unwrap();
    assert_eq!(task.runs()[0].adopted_revisions, vec![second]);
    task.observe_revision_adoption(&run_id("run-1"), &grant_id("grant-1"))
        .unwrap();
    assert_eq!(
        task.runs()[0].adopted_revisions,
        vec![second, RevisionNumber::first()]
    );
    task.submit(
        submission_id("old-real-result"),
        &run_id("run-1"),
        RevisionNumber::first(),
        content(),
    )
    .unwrap();
    assert_eq!(task.submissions().len(), 1);
    assert!(task.current_review_candidate().is_none());
    assert_eq!(task.status(), TaskStatus::Running);
}
