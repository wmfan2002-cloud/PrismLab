mod support;
use prismlab_application::*;
use prismlab_domain::TaskId;
use support::*;

fn output(task: &str, run: &str, revision: u32, text: &str) -> MaterialDraft {
    MaterialDraft {
        title: "Experiment result".into(),
        category: "结果".into(),
        tags: vec![],
        content: MaterialSource::Markdown { text: text.into() },
        change_note: "Revised after verification".into(),
        origin: Some(MaterialOrigin {
            task_id: task.into(),
            run_id: Some(run.into()),
            revision,
        }),
        inputs: vec![],
    }
}
fn prepared(text: &str) -> PreparedMaterialContent {
    PreparedMaterialContent {
        view: MaterialContentView {
            media_type: "text/markdown; charset=utf-8".into(),
            byte_length: text.len().to_string(),
            file_name: None,
            source_path: None,
            external_url: None,
            preview: "text".into(),
            text: Some(text.into()),
        },
        snapshot_file: None,
        captured_digest: None,
    }
}
fn execute_for(app: &mut Application<TestPolicy>, task: &str, id: &str, command: Command) {
    let task_id = TaskId::new(task).unwrap();
    let version = app.task(&task_id).map_or(0, |v| v.version);
    app.execute(
        "user",
        CommandRequest {
            id: id.into(),
            task_id,
            expected_version: Some(version),
            command,
        },
    )
    .unwrap();
}

#[test]
fn task_output_keeps_stable_identity_across_adopted_revision_and_rework_run() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    started(&mut app);
    app.write_material(
        "worker",
        "output-1",
        "result",
        None,
        output("task", "run-1", 1, "r1"),
        prepared("r1"),
        1,
    )
    .unwrap();
    execute(
        &mut app,
        "revise",
        Command::Revise {
            revision: 1,
            requirements: requirements("Refined analysis"),
            reason: "user-approved new requirements".into(),
        },
    );
    authorize(&mut app, "grant-2", 2, Target::ExistingRun("run-1".into()));
    assert_eq!(
        app.write_material(
            "worker",
            "too-early",
            "result",
            Some(1),
            output("task", "run-1", 2, "r2"),
            prepared("r2"),
            2
        ),
        Err(ApplicationError::Forbidden)
    );
    record(
        &mut app,
        "adopt-2",
        Fact {
            revision: 2,
            ..fact(FactKind::Adoption {
                authorization: "grant-2".into(),
            })
        },
    );
    app.write_material(
        "worker",
        "output-2",
        "result",
        Some(1),
        output("task", "run-1", 2, "r2"),
        prepared("r2"),
        2,
    )
    .unwrap();
    let mut coordinator_edit = output("task", "run-1", 2, "coordinator correction");
    coordinator_edit.origin = None;
    coordinator_edit.inputs = vec![MaterialRef {
        material_id: "result".into(),
        version: "2".into(),
    }];
    app.write_material(
        "coordinator",
        "coordinator-edit",
        "result",
        Some(2),
        coordinator_edit,
        prepared("coordinator correction"),
        3,
    )
    .unwrap();
    record(
        &mut app,
        "submit-2",
        Fact {
            revision: 2,
            ..fact(FactKind::Submitted(submission("submission-2")))
        },
    );
    execute(
        &mut app,
        "rework",
        Command::Review(Review {
            id: "review-2".into(),
            submission_id: "submission-2".into(),
            revision: 2,
            outcome: ReviewResult::Rework,
            rationale: "Repeat with an additional check".into(),
            assessments: vec![Assessment {
                criterion_index: 0,
                verdict: Verdict::NotSatisfied,
                evidence: vec![(
                    Source::UserConfirmation,
                    "An additional check is needed".into(),
                )],
            }],
        }),
    );
    record(&mut app, "exit", fact(FactKind::Exited(Exit::Succeeded)));
    authorize(&mut app, "grant-3", 2, Target::NewRun);
    execute(
        &mut app,
        "retry",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-3".into(),
            retry: Some(("run-1".into(), "Rework with preserved evidence".into())),
        },
    );
    for (id, kind) in [
        ("run-2-started", FactKind::Started),
        (
            "run-2-adopted",
            FactKind::Adoption {
                authorization: "grant-3".into(),
            },
        ),
    ] {
        app.execute(
            "runtime-2",
            CommandRequest {
                id: id.into(),
                task_id: task_id(),
                expected_version: None,
                command: Command::RecordFact(Fact {
                    run_id: "run-2".into(),
                    revision: 2,
                    instance_id: "worker".into(),
                    kind,
                }),
            },
        )
        .unwrap();
    }
    drop(app);
    let mut app = file.app();
    app.write_material(
        "worker",
        "output-4",
        "result",
        Some(3),
        output("task", "run-2", 2, "run2"),
        prepared("run2"),
        4,
    )
    .unwrap();
    let old = app.material("result", Some("1")).unwrap();
    let middle = app.material("result", Some("2")).unwrap();
    let coordinator = app.material("result", Some("3")).unwrap();
    let latest = app.material("result", None).unwrap();
    assert_eq!(old.origin.unwrap().revision, 1);
    assert_eq!(old.author.role, "executor");
    assert_eq!(old.content.text.as_deref(), Some("r1"));
    assert_eq!(middle.origin.unwrap().run_id.as_deref(), Some("run-1"));
    assert_eq!(coordinator.author.role, "coordinator");
    assert_eq!(
        coordinator.author.instance_id.as_deref(),
        Some("coordinator")
    );
    assert!(coordinator.origin.is_none());
    assert_eq!(
        coordinator.content.text.as_deref(),
        Some("coordinator correction")
    );
    assert_eq!(coordinator.inputs[0].version, "2");
    assert_eq!(latest.version, "4");
    assert_eq!(latest.author.role, "executor");
    assert_eq!(latest.origin.unwrap().run_id.as_deref(), Some("run-2"));

    execute_for(&mut app, "other", "other-create", create_command());
    execute_for(
        &mut app,
        "other",
        "other-authorize",
        Command::Authorize {
            authorization: "other-grant".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    execute_for(
        &mut app,
        "other",
        "other-dispatch",
        Command::Dispatch {
            run: "other-run".into(),
            authorization: "other-grant".into(),
            retry: None,
        },
    );
    app.write_material(
        "user",
        "foreign",
        "foreign-result",
        None,
        output("other", "other-run", 1, "foreign"),
        prepared("foreign"),
        1,
    )
    .unwrap();
    assert_eq!(
        app.write_material(
            "worker",
            "cross-task",
            "foreign-result",
            Some(1),
            output("task", "run-2", 2, "wrong"),
            prepared("wrong"),
            4
        ),
        Err(ApplicationError::Forbidden)
    );
}

#[test]
fn later_task_origin_and_input_links_do_not_grant_executor_ownership() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    started(&mut app);
    app.write_material(
        "worker",
        "own-result",
        "own-result",
        None,
        output("task", "run-1", 1, "owned evidence"),
        prepared("owned evidence"),
        1,
    )
    .unwrap();
    execute_for(&mut app, "other", "other-create", create_command());
    execute_for(
        &mut app,
        "other",
        "other-authorize",
        Command::Authorize {
            authorization: "other-grant".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    execute_for(
        &mut app,
        "other",
        "other-dispatch",
        Command::Dispatch {
            run: "other-run".into(),
            authorization: "other-grant".into(),
            retry: None,
        },
    );
    for (id, origin) in [
        ("project-record", None),
        (
            "task-record",
            Some(MaterialOrigin {
                task_id: "task".into(),
                run_id: None,
                revision: 1,
            }),
        ),
        (
            "other-task-result",
            Some(MaterialOrigin {
                task_id: "other".into(),
                run_id: Some("other-run".into()),
                revision: 1,
            }),
        ),
    ] {
        let mut first = output("task", "run-1", 1, "initial record");
        first.origin = origin.clone();
        first.inputs = vec![MaterialRef {
            material_id: "own-result".into(),
            version: "1".into(),
        }];
        app.write_material(
            "coordinator",
            &format!("create-{id}"),
            id,
            None,
            first.clone(),
            prepared("initial record"),
            1,
        )
        .unwrap();
        let mut revised = first;
        revised.origin = Some(MaterialOrigin {
            task_id: "task".into(),
            run_id: Some("run-1".into()),
            revision: 1,
        });
        app.write_material(
            "coordinator",
            &format!("revise-{id}"),
            id,
            Some(1),
            revised,
            prepared("initial record"),
            2,
        )
        .unwrap();
        assert_eq!(
            app.write_material(
                "worker",
                &format!("overwrite-{id}"),
                id,
                Some(2),
                output("task", "run-1", 1, "attempted overwrite"),
                prepared("attempted overwrite"),
                3
            ),
            Err(ApplicationError::Forbidden),
            "{id}"
        );
        let original = app.material(id, Some("1")).unwrap();
        assert_eq!(original.origin, origin);
        assert_eq!(original.author.role, "coordinator");
        assert_eq!(app.material(id, None).unwrap().version, "2");
    }
}
