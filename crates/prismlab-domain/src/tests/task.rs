use super::*;

#[test]
fn exhausted_revision_does_not_partially_replace_requirements() {
    let requirements = TaskRequirements::new(
        "Goal",
        "Scope",
        vec!["Output".into()],
        vec!["Criterion".into()],
    )
    .unwrap();
    let mut task = Task::new(
        ProjectId::new("p").unwrap(),
        TaskId::new("t").unwrap(),
        None,
        requirements.clone(),
    );
    // Reach the numeric boundary without manufacturing billions of public revisions.
    let last = RevisionNumber::new(u32::MAX).unwrap();
    task.revisions[0].number = last;
    let before = task.clone();
    assert_eq!(
        task.revise(last, requirements, "Another revision"),
        Err(TaskError::RevisionExhausted)
    );
    assert_eq!(task, before);
}

#[test]
fn every_error_has_a_nonempty_payload_free_display() {
    for error in [
        TaskError::BlankText(TextField::Goal),
        TaskError::MissingDeliverables,
        TaskError::MissingCriteria,
        TaskError::StaleRevision,
        TaskError::RevisionExhausted,
        TaskError::Paused,
        TaskError::Cancelled,
        TaskError::Completed,
        TaskError::AlreadyPaused,
        TaskError::NotPaused,
        TaskError::DuplicateAuthorization,
        TaskError::AuthorizationPending,
        TaskError::UnknownAuthorization,
        TaskError::AuthorizationAlreadyUsed,
        TaskError::AuthorizationTargetMismatch,
        TaskError::InstanceMismatch,
        TaskError::DuplicateRun,
        TaskError::UnknownRun,
        TaskError::RunInProgress,
        TaskError::RunNotStarted,
        TaskError::RunEnded,
        TaskError::RunClosedForReview,
        TaskError::InvalidRetry,
        TaskError::ConflictingObservation,
        TaskError::RevisionAlreadyAdopted,
        TaskError::RevisionNotAdopted,
        TaskError::DuplicateSubmission,
        TaskError::UnknownSubmission,
        TaskError::SubmissionNotCurrent,
        TaskError::ReviewRequired,
        TaskError::DuplicateReview,
        TaskError::ActorNotAllowed,
        TaskError::UnknownCriterion,
        TaskError::DuplicateCriterion,
        TaskError::MissingEvidence,
        TaskError::IncompleteAcceptance,
        TaskError::NotCompleted,
    ] {
        assert!(!error.to_string().trim().is_empty());
        assert!(error.source().is_none());
    }
}
