mod support;
use prismlab_application::*;
use support::*;

fn draft(text: &str) -> MaterialDraft {
    MaterialDraft {
        title: "Research question".into(),
        category: "目标".into(),
        tags: vec!["research".into()],
        content: MaterialSource::Markdown { text: text.into() },
        change_note: "Initial evidence".into(),
        origin: None,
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
fn save(
    app: &mut Application<TestPolicy>,
    command: &str,
    id: &str,
    expected: Option<u64>,
    text: &str,
) -> MaterialView {
    app.write_material(
        "user",
        command,
        id,
        expected,
        draft(text),
        prepared(text),
        123,
    )
    .unwrap()
}
fn reference(id: &str, version: &str) -> MaterialRef {
    MaterialRef {
        material_id: id.into(),
        version: version.into(),
    }
}

#[test]
fn material_revisions_are_immutable_and_idempotent_across_reopen() {
    let file = FileDb::new();
    let mut app = file.app();
    let first = save(
        &mut app,
        "create-material",
        "question",
        None,
        "Original question",
    );
    assert_eq!(
        save(
            &mut app,
            "create-material",
            "question",
            None,
            "Original question"
        ),
        first
    );
    save(
        &mut app,
        "revise-material",
        "question",
        Some(1),
        "More precise question",
    );
    assert_eq!(
        app.material("question", Some("1"))
            .unwrap()
            .content
            .text
            .as_deref(),
        Some("Original question")
    );
    assert_eq!(
        app.material("question", Some("1")).unwrap().latest_version,
        "2"
    );
    assert_eq!(
        app.write_material(
            "user",
            "stale",
            "question",
            Some(1),
            draft("wrong"),
            prepared("wrong"),
            124
        ),
        Err(ApplicationError::VersionConflict)
    );
    assert_eq!(
        app.write_material(
            "user",
            "create-material",
            "question",
            None,
            draft("changed retry"),
            prepared("changed retry"),
            124
        ),
        Err(ApplicationError::IdempotencyConflict)
    );
    drop(app);
    let app = file.app();
    assert_eq!(app.material_versions("question").unwrap().len(), 2);
    assert_eq!(
        app.material("question", None)
            .unwrap()
            .content
            .text
            .as_deref(),
        Some("More precise question")
    );
    assert_eq!(app.materials().unwrap()[0].content.text, None);
}

#[test]
fn material_mutation_authentication_and_origin_are_enforced() {
    let file = FileDb::new();
    let mut app = file.app();
    for credential in ["anonymous", "dispatch", "runtime", "worker"] {
        assert_eq!(
            app.write_material(
                credential,
                "no",
                "question",
                None,
                draft("text"),
                prepared("text"),
                1
            ),
            Err(ApplicationError::Forbidden)
        );
    }
    assert_eq!(
        app.write_material(
            "wrong-project",
            "no",
            "question",
            None,
            draft("text"),
            prepared("text"),
            1
        ),
        Err(ApplicationError::ProjectMismatch)
    );
    create(&mut app);
    let mut value = draft("bad task");
    value.origin = Some(MaterialOrigin {
        task_id: "unknown".into(),
        run_id: None,
        revision: 1,
    });
    assert_eq!(
        app.write_material(
            "user",
            "no",
            "question",
            None,
            value,
            prepared("bad task"),
            1
        ),
        Err(ApplicationError::NotFound)
    );
    let mut value = draft("bad revision");
    value.origin = Some(MaterialOrigin {
        task_id: "task".into(),
        run_id: None,
        revision: 2,
    });
    assert_eq!(
        app.write_material(
            "user",
            "no",
            "question",
            None,
            value,
            prepared("bad revision"),
            1
        ),
        Err(ApplicationError::InvalidInput)
    );
    assert!(app.materials().unwrap().is_empty());
}

#[test]
fn material_validation_rejects_bad_refs_and_allows_freeform_categories() {
    assert_eq!(material_selection_version("0"), Ok(0));
    assert_eq!(material_selection_version("1"), Ok(1));
    for invalid in ["01", "-1", "", "1.0", "18446744073709551615"] {
        assert_eq!(
            material_selection_version(invalid),
            Err(ApplicationError::InvalidInput)
        );
    }
    let mut d = draft("");
    d.category = "古生物样本观察".into();
    assert!(d.validate().is_ok());
    d.inputs = vec![reference("x", "1"), reference("x", "1")];
    assert_eq!(d.validate(), Err(ApplicationError::InvalidInput));
    d.inputs = vec![reference("x", "0")];
    assert_eq!(d.validate(), Err(ApplicationError::InvalidInput));
    d.inputs.clear();
    d.tags = vec!["same".into(), "same".into()];
    assert_eq!(d.validate(), Err(ApplicationError::InvalidInput));
    d.tags.clear();
    d.content = MaterialSource::Markdown {
        text: "x".repeat(65537),
    };
    assert_eq!(d.validate(), Err(ApplicationError::InvalidInput));
    for url in [
        "file:///private",
        "javascript:bad",
        "https://user:secret@example.com",
    ] {
        d.content = MaterialSource::ExternalLink { url: url.into() };
        assert_eq!(d.validate(), Err(ApplicationError::InvalidInput));
    }
    d.content = MaterialSource::ExternalLink {
        url: "https://example.com/paper".into(),
    };
    assert!(d.validate().is_ok());
}

#[test]
fn run_inputs_freeze_on_dispatch_and_delivery_is_not_adoption() {
    let file = FileDb::new();
    let mut app = file.app();
    save(&mut app, "m1", "report", None, "report v1");
    create(&mut app);
    let chosen = app
        .set_task_material_inputs(
            "user",
            "choose",
            &task_id(),
            1,
            0,
            vec![reference("report", "1")],
        )
        .unwrap();
    assert_eq!(chosen.version, "1");
    authorize(&mut app, "grant-1", 1, Target::NewRun);
    assert!(!app.task_materials(&task_id()).unwrap().editable);
    execute(
        &mut app,
        "dispatch",
        Command::Dispatch {
            run: "run-1".into(),
            authorization: "grant-1".into(),
            retry: None,
        },
    );
    save(&mut app, "m2", "report", Some(1), "report v2");
    let before = app.task_materials(&task_id()).unwrap();
    assert_eq!(before.runs[0].inputs[0].version, "1");
    assert_eq!(before.runs[0].inputs[0].delivered_turn_id, None);
    assert_eq!(
        app.adopt_material_inputs(
            "worker",
            "task",
            "run-1",
            "turn",
            &[reference("report", "1")]
        ),
        Err(ApplicationError::Forbidden)
    );
    app.material_inputs_delivered("task", "run-1", "turn")
        .unwrap();
    let delivered = app.task_materials(&task_id()).unwrap();
    assert_eq!(
        delivered.runs[0].inputs[0].delivered_turn_id.as_deref(),
        Some("turn")
    );
    assert_eq!(delivered.runs[0].inputs[0].adopted_turn_id, None);
    assert_eq!(
        app.adopt_material_inputs(
            "intruder",
            "task",
            "run-1",
            "turn",
            &[reference("report", "1")]
        ),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.adopt_material_inputs(
            "worker",
            "task",
            "run-1",
            "turn",
            &[reference("report", "2")]
        ),
        Err(ApplicationError::Forbidden)
    );
    let used = app
        .adopt_material_inputs(
            "worker",
            "task",
            "run-1",
            "turn",
            &[reference("report", "1")],
        )
        .unwrap();
    assert_eq!(used.inputs[0].adopted_turn_id.as_deref(), Some("turn"));
    app.material_inputs_delivered("task", "run-1", "later")
        .unwrap();
    assert_eq!(
        app.task_materials(&task_id()).unwrap().runs[0].inputs[0]
            .delivered_turn_id
            .as_deref(),
        Some("turn")
    );
}

#[test]
fn executor_outputs_bind_own_run_and_only_adopted_input_versions() {
    let file = FileDb::new();
    let mut app = file.app();
    save(&mut app, "input", "report", None, "source");
    create(&mut app);
    app.set_task_material_inputs(
        "coordinator",
        "choose",
        &task_id(),
        1,
        0,
        vec![reference("report", "1")],
    )
    .unwrap();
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
    let mut output = draft("analysis");
    output.origin = Some(MaterialOrigin {
        task_id: "task".into(),
        run_id: Some("run-1".into()),
        revision: 1,
    });
    output.inputs = vec![reference("report", "1")];
    assert_eq!(
        app.write_material(
            "worker",
            "out",
            "analysis",
            None,
            output.clone(),
            prepared("analysis"),
            2
        ),
        Err(ApplicationError::Forbidden)
    );
    app.material_inputs_delivered("task", "run-1", "turn")
        .unwrap();
    app.adopt_material_inputs("worker", "task", "run-1", "turn", &output.inputs)
        .unwrap();
    app.write_material(
        "worker",
        "out",
        "analysis",
        None,
        output.clone(),
        prepared("analysis"),
        2,
    )
    .unwrap();
    assert_eq!(
        app.task_materials(&task_id()).unwrap().runs[0].outputs[0].inputs,
        output.inputs
    );
    assert_eq!(
        app.write_material(
            "intruder",
            "steal",
            "analysis",
            Some(1),
            output,
            prepared("analysis"),
            3
        ),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.task(&task_id()).unwrap().task.status(),
        prismlab_domain::TaskStatus::PendingExecution
    );
}

#[test]
fn input_selection_conflicts_do_not_change_task_requirements_or_active_runs() {
    let file = FileDb::new();
    let mut app = file.app();
    save(&mut app, "input", "report", None, "source");
    create(&mut app);
    assert_eq!(
        app.set_task_material_inputs("worker", "bad", &task_id(), 1, 0, vec![]),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.set_task_material_inputs("user", "stale-task", &task_id(), 2, 0, vec![]),
        Err(ApplicationError::VersionConflict)
    );
    assert_eq!(
        app.set_task_material_inputs(
            "user",
            "missing",
            &task_id(),
            1,
            0,
            vec![reference("missing", "1")]
        ),
        Err(ApplicationError::NotFound)
    );
    app.set_task_material_inputs(
        "user",
        "choose",
        &task_id(),
        1,
        0,
        vec![reference("report", "1")],
    )
    .unwrap();
    assert_eq!(app.task(&task_id()).unwrap().version, 1);
    assert_eq!(
        app.set_task_material_inputs("user", "stale-inputs", &task_id(), 1, 0, vec![]),
        Err(ApplicationError::VersionConflict)
    );
    authorize(&mut app, "grant-1", 1, Target::NewRun);
    assert_eq!(
        app.set_task_material_inputs("user", "late", &task_id(), 2, 1, vec![]),
        Err(ApplicationError::InvalidTransition)
    );
}

#[test]
fn material_storage_failure_rolls_back_metadata_and_command() {
    let file = FileDb::new();
    let mut app = file.app();
    let db = rusqlite::Connection::open(&file.0).unwrap();
    db.execute_batch("CREATE TRIGGER fail_material BEFORE INSERT ON material_versions BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert_eq!(
        app.write_material(
            "user",
            "create",
            "record",
            None,
            draft("text"),
            prepared("text"),
            1
        ),
        Err(ApplicationError::Storage)
    );
    assert!(app.materials().unwrap().is_empty());
    db.execute_batch("DROP TRIGGER fail_material;").unwrap();
    save(&mut app, "create", "record", None, "text");
    assert_eq!(app.material("record", None).unwrap().version, "1");
}

#[test]
fn schema_six_upgrade_backs_up_and_preserves_existing_task_contract() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    drop(app);
    let db = rusqlite::Connection::open(&file.0).unwrap();
    db.execute_batch(REMOVE_PENDING_RUN_ADMISSIONS).unwrap();
    db.execute_batch("DROP TABLE fine_rule_grants; DROP TABLE task_fine_rules; DROP TABLE run_material_input_groups; DROP TABLE run_material_inputs; DROP TABLE task_material_inputs; DROP TABLE material_commands; DROP TABLE material_versions; DROP TABLE materials; DELETE FROM schema_migrations WHERE version>=7; PRAGMA user_version=6;").unwrap();
    drop(db);
    let db = file.open();
    let backup = db.migration_backup_path().unwrap().to_path_buf();
    assert!(backup.is_file());
    let app = Application::new(db, TestPolicy::default());
    assert_eq!(app.task(&task_id()).unwrap().task.runs().len(), 1);
    assert!(
        app.task_materials(&task_id()).unwrap().runs[0]
            .inputs
            .is_empty()
    );
    let source = rusqlite::Connection::open(&backup).unwrap();
    let old: i64 = source
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(old, 6);
    drop(source);
    std::fs::remove_file(backup).unwrap();
}
