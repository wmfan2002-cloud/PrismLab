use prismlab_domain::*;

fn task() -> Task {
    Task::new(
        ProjectId::new("project").unwrap(),
        TaskId::new("task").unwrap(),
        Some(InstanceId::new("coordinator").unwrap()),
        TaskRequirements::new(
            "Check evidence",
            "shared project",
            vec!["result".into()],
            vec!["check passes".into()],
        )
        .unwrap(),
    )
}

fn authorization(id: &str) -> AuthorizationId {
    AuthorizationId::new(id).unwrap()
}
fn run(id: &str) -> RunId {
    RunId::new(id).unwrap()
}

fn grant(task: &mut Task, id: &str) {
    task.authorize_execution(
        authorization(id),
        task.current_revision().number,
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::NewRun,
    )
    .unwrap();
}

fn revoke(task: &mut Task, id: &str, command: &str, reason: &str) -> Result<(), TaskError> {
    task.revoke_unused_authorization(
        &authorization(id),
        command.into(),
        DecisionActor::User,
        reason.into(),
    )
}

#[test]
fn unused_authorization_is_withdrawn_without_revising_requirements_or_removing_history() {
    let mut task = task();
    let original = task.current_revision().clone();
    grant(&mut task, "first");
    revoke(
        &mut task,
        "first",
        "withdraw",
        "Preview needs to be refreshed",
    )
    .unwrap();
    assert_eq!(task.current_revision(), &original);
    assert_eq!(task.status(), TaskStatus::AwaitingAuthorization);
    assert_eq!(task.authorizations().len(), 1);
    assert_eq!(
        task.authorizations()[0].revoked,
        Some(WithdrawalRecord {
            command_id: "withdraw".into(),
            reason: "Preview needs to be refreshed".into(),
        })
    );
    grant(&mut task, "replacement");
    task.dispatch(
        run("run"),
        &authorization("replacement"),
        RunReason::Initial,
    )
    .unwrap();
    assert_eq!(task.authorizations().len(), 2);
    assert_eq!(task.runs().len(), 1);
}

#[test]
fn exact_withdrawal_replays_and_different_reasons_do_not_rewrite_it() {
    let mut task = task();
    grant(&mut task, "grant");
    revoke(&mut task, "grant", "withdraw", "Changed selection").unwrap();
    let before = task.clone();
    revoke(&mut task, "grant", "withdraw", "Changed selection").unwrap();
    assert_eq!(task, before);
    assert_eq!(
        revoke(&mut task, "grant", "withdraw", "Different reason"),
        Err(TaskError::AuthorizationAlreadyUsed)
    );
    assert_eq!(task, before);
}

#[test]
fn dispatched_grants_are_not_revoked_even_before_start_or_after_exit() {
    let mut task = task();
    grant(&mut task, "grant");
    task.dispatch(run("run"), &authorization("grant"), RunReason::Initial)
        .unwrap();
    for ended in [false, true] {
        if ended {
            task.observe_exit(&run("run"), RunExit::Failed).unwrap();
        }
        let before = task.clone();
        assert_eq!(
            revoke(
                &mut task,
                "grant",
                "withdraw",
                "Cannot withdraw a dispatched grant"
            ),
            Err(TaskError::AuthorizationAlreadyUsed)
        );
        assert_eq!(task, before);
    }
}

#[test]
fn only_user_or_bound_coordinator_can_withdraw_and_paused_state_is_preserved() {
    let mut task = task();
    grant(&mut task, "grant");
    task.pause("Inspect the new choice").unwrap();
    let before = task.clone();
    assert_eq!(
        task.revoke_unused_authorization(
            &authorization("grant"),
            "withdraw".into(),
            DecisionActor::Coordinator(InstanceId::new("other-team").unwrap()),
            "Different owner".into()
        ),
        Err(TaskError::ActorNotAllowed)
    );
    assert_eq!(task, before);
    task.revoke_unused_authorization(
        &authorization("grant"),
        "withdraw".into(),
        DecisionActor::Coordinator(InstanceId::new("coordinator").unwrap()),
        "Refresh selection".into(),
    )
    .unwrap();
    assert_eq!(task.control(), TaskControl::Paused);
    assert_eq!(task.status(), TaskStatus::Paused);
}

#[test]
fn same_run_revision_grants_and_blank_or_unknown_requests_are_rejected() {
    let mut task = task();
    grant(&mut task, "grant");
    let before = task.clone();
    assert_eq!(
        revoke(&mut task, "grant", "", "reason"),
        Err(TaskError::BlankText(TextField::Evidence))
    );
    assert_eq!(
        revoke(&mut task, "grant", "withdraw", " "),
        Err(TaskError::BlankText(TextField::ControlReason))
    );
    assert_eq!(
        revoke(&mut task, "missing", "withdraw", "reason"),
        Err(TaskError::UnknownAuthorization)
    );
    assert_eq!(task, before);
    task.dispatch(run("run"), &authorization("grant"), RunReason::Initial)
        .unwrap();
    task.revise(
        task.current_revision().number,
        task.current_revision().requirements.clone(),
        "Clarify a detail",
    )
    .unwrap();
    task.authorize_execution(
        authorization("revision"),
        RevisionNumber::new(2).unwrap(),
        InstanceId::new("worker").unwrap(),
        ExecutionTarget::ExistingRun(run("run")),
    )
    .unwrap();
    let before = task.clone();
    assert_eq!(
        revoke(&mut task, "revision", "withdraw", "Not a new-run grant"),
        Err(TaskError::AuthorizationTargetMismatch)
    );
    assert_eq!(task, before);
}
