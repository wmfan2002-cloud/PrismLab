mod support;

use prismlab_application::*;
use rusqlite::{Connection, OpenFlags, params};
use support::*;

fn reference(version: &str) -> MaterialRef {
    MaterialRef {
        material_id: "plan".into(),
        version: version.into(),
    }
}

fn draft(text: &str) -> MaterialDraft {
    MaterialDraft {
        title: "Experiment protocol".into(),
        category: "计划".into(),
        tags: vec!["research".into()],
        content: MaterialSource::Markdown { text: text.into() },
        change_note: "Keep the exact evidence used by each revision".into(),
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

fn save_plan(app: &mut Application<TestPolicy>, version: u64) {
    let text = format!("Protocol version {version}");
    app.write_material(
        "user",
        &format!("plan-{version}"),
        "plan",
        (version > 1).then_some(version - 1),
        draft(&text),
        prepared(&text),
        version,
    )
    .unwrap();
}

fn running() -> (FileDb, Application<TestPolicy>) {
    let file = FileDb::new();
    let mut app = file.app();
    save_plan(&mut app, 1);
    save_plan(&mut app, 2);
    create(&mut app);
    app.set_task_material_inputs("user", "choose-r1", &task_id(), 1, 0, vec![reference("1")])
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
    started(&mut app);
    app.material_inputs_delivered("task", "run-1", "turn-r1")
        .unwrap();
    app.adopt_material_inputs("worker", "task", "run-1", "consume-r1", &[reference("1")])
        .unwrap();
    (file, app)
}

fn revision_two(
    app: &mut Application<TestPolicy>,
) -> (CommandRequest, MaterialSelectionExpectation) {
    execute(
        app,
        "revise-r2",
        Command::Revise {
            revision: 1,
            requirements: requirements("Reproduce with the refined protocol"),
            reason: "User-approved refinement".into(),
        },
    );
    let view = app.task(&task_id()).unwrap();
    assert!(view.task.runs()[0].is_live());
    assert!(
        app.task_material_page(&task_id(), None, 20)
            .unwrap()
            .editable
    );
    app.set_task_material_inputs(
        "user",
        "choose-r2",
        &task_id(),
        view.version,
        0,
        vec![reference("2")],
    )
    .unwrap();
    let selected = app.material_input_selection(&task_id(), 2).unwrap();
    let request = CommandRequest {
        id: "authorize-r2".into(),
        task_id: task_id(),
        expected_version: Some(view.version),
        command: Command::Authorize {
            authorization: "grant-2".into(),
            revision: 2,
            instance: "worker".into(),
            target: Target::ExistingRun("run-1".into()),
        },
    };
    (request, selected)
}

fn adopt_requirements_two(app: &mut Application<TestPolicy>) {
    let receipt = record(
        app,
        "adopt-r2",
        Fact {
            revision: 2,
            ..fact(FactKind::Adoption {
                authorization: "grant-2".into(),
            })
        },
    );
    assert_eq!(receipt.fact, Some(FactDisposition::Applied));
}

fn output(inputs: Vec<MaterialRef>) -> MaterialDraft {
    let mut value = draft("Analysis of the refined protocol");
    value.category = "结果".into();
    value.origin = Some(MaterialOrigin {
        task_id: "task".into(),
        run_id: Some("run-1".into()),
        revision: 2,
    });
    value.inputs = inputs;
    value
}

fn table_counts(db: &Connection) -> (u64, u64, u64, u64) {
    db.query_row(
        "SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM task_steps),
         (SELECT count(*) FROM audit),(SELECT count(*) FROM outbox)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .unwrap()
}

#[test]
fn one_run_keeps_each_revision_delivery_adoption_and_output_input_provenance() {
    let (_file, mut app) = running();
    let original = app
        .material_input_group(&task_id(), "run-1", 1)
        .unwrap()
        .unwrap();
    assert_eq!(original.inputs[0].version, "1");
    assert_eq!(original.delivered_turn_id.as_deref(), Some("turn-r1"));
    assert_eq!(
        original.inputs[0].adopted_turn_id.as_deref(),
        Some("consume-r1")
    );
    let (request, selected) = revision_two(&mut app);
    assert_eq!(
        selected,
        MaterialSelectionExpectation {
            revision: 2,
            version: "1".into(),
            inputs: vec![reference("2")]
        }
    );
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 2).unwrap(),
        None
    );
    app.execute_with_material_inputs("user", request, selected.clone())
        .unwrap();
    let frozen = app
        .material_input_group(&task_id(), "run-1", 2)
        .unwrap()
        .unwrap();
    assert_eq!(frozen.selection_version.as_deref(), Some("1"));
    assert_eq!(frozen.inputs[0].version, "2");
    assert_eq!(frozen.delivered_turn_id, None);
    assert_eq!(frozen.inputs[0].adopted_turn_id, None);
    assert!(!frozen.revision_adopted);
    let task_version = app.task(&task_id()).unwrap().version;
    assert_eq!(
        app.set_task_material_inputs(
            "user",
            "late-selection",
            &task_id(),
            task_version,
            1,
            vec![reference("1")]
        ),
        Err(ApplicationError::InvalidTransition)
    );
    assert_eq!(
        app.material_input_selection(&task_id(), 2).unwrap(),
        selected
    );
    assert_eq!(
        app.adopt_revision_material_inputs(
            "worker",
            "task",
            "run-1",
            2,
            "premature",
            &[reference("2")]
        ),
        Err(ApplicationError::Forbidden)
    );

    app.revision_material_inputs_delivered("task", "run-1", 2, "turn-r2")
        .unwrap();
    let delivered = app
        .material_input_group(&task_id(), "run-1", 2)
        .unwrap()
        .unwrap();
    assert_eq!(delivered.delivered_turn_id.as_deref(), Some("turn-r2"));
    assert_eq!(
        delivered.inputs[0].delivered_turn_id.as_deref(),
        Some("turn-r2")
    );
    assert_eq!(delivered.inputs[0].adopted_turn_id, None);
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 1)
            .unwrap()
            .unwrap(),
        original
    );
    // Transport acknowledgement does not adopt the new task requirements.
    assert_eq!(
        app.adopt_revision_material_inputs(
            "worker",
            "task",
            "run-1",
            2,
            "not-yet-r2",
            &[reference("2")]
        ),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.write_material(
            "worker",
            "early-output",
            "analysis",
            None,
            output(vec![reference("2")]),
            prepared("Analysis of the refined protocol"),
            3
        ),
        Err(ApplicationError::Forbidden)
    );
    adopt_requirements_two(&mut app);
    // Requirement adoption alone also does not claim use of all input materials.
    assert_eq!(
        app.write_material(
            "worker",
            "unread-output",
            "analysis",
            None,
            output(vec![reference("2")]),
            prepared("Analysis of the refined protocol"),
            3
        ),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.adopt_revision_material_inputs(
            "intruder",
            "task",
            "run-1",
            2,
            "wrong-agent",
            &[reference("2")]
        ),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.adopt_revision_material_inputs(
            "worker",
            "task",
            "run-1",
            2,
            "wrong-version",
            &[reference("1")]
        ),
        Err(ApplicationError::Forbidden)
    );
    let consumed = app
        .adopt_revision_material_inputs(
            "worker",
            "task",
            "run-1",
            2,
            "consume-r2",
            &[reference("2")],
        )
        .unwrap();
    assert!(consumed.revision_adopted);
    assert_eq!(
        consumed.inputs[0].adopted_turn_id.as_deref(),
        Some("consume-r2")
    );
    let published = app
        .write_material(
            "worker",
            "output-r2",
            "analysis",
            None,
            output(vec![reference("2")]),
            prepared("Analysis of the refined protocol"),
            3,
        )
        .unwrap();
    assert_eq!(published.origin.as_ref().unwrap().revision, 2);
    assert_eq!(published.inputs, vec![reference("2")]);
    // A material used by r1 is not an adopted r2 input merely because the Run is shared.
    assert_eq!(
        app.write_material(
            "worker",
            "wrong-origin-input",
            "analysis",
            Some(1),
            output(vec![reference("1")]),
            prepared("Analysis of the refined protocol"),
            4
        ),
        Err(ApplicationError::Forbidden)
    );
    save_plan(&mut app, 3);
    app.revision_material_inputs_delivered("task", "run-1", 1, "late-r1-receipt")
        .unwrap();
    app.material_inputs_delivered("task", "run-1", "legacy-retry")
        .unwrap();
    let legacy = app
        .adopt_material_inputs("worker", "task", "run-1", "legacy-retry", &[reference("1")])
        .unwrap();
    assert_eq!(legacy.revision, 1);
    assert_eq!(legacy.inputs[0].version, "1");
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 1)
            .unwrap()
            .unwrap(),
        original
    );
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 2)
            .unwrap()
            .unwrap(),
        consumed
    );
    assert_eq!(app.task(&task_id()).unwrap().task.runs().len(), 1);
    assert_eq!(app.material("analysis", None).unwrap().version, "1");
}

#[test]
fn changed_selection_rejects_the_old_authorization_snapshot_without_partial_effects() {
    let (file, mut app) = running();
    let (request, old) = revision_two(&mut app);
    let before = app.task(&task_id()).unwrap();
    app.set_task_material_inputs(
        "user",
        "choose-different-r2",
        &task_id(),
        before.version,
        1,
        vec![reference("1")],
    )
    .unwrap();
    let current = app.material_input_selection(&task_id(), 2).unwrap();
    let db = Connection::open(&file.0).unwrap();
    let counts = table_counts(&db);
    for expected in [
        old.clone(),
        MaterialSelectionExpectation {
            version: current.version.clone(),
            ..old.clone()
        },
    ] {
        assert_eq!(
            app.execute_with_material_inputs("user", request.clone(), expected),
            Err(ApplicationError::VersionConflict)
        );
        assert_eq!(app.task(&task_id()).unwrap(), before);
        assert_eq!(
            app.material_input_group(&task_id(), "run-1", 2).unwrap(),
            None
        );
        assert_eq!(table_counts(&db), counts);
        assert_eq!(app.command_result("user", &request).unwrap(), None);
    }
    let receipt = app
        .execute_with_material_inputs("user", request.clone(), current.clone())
        .unwrap();
    assert_eq!(receipt.version, before.version + 1);
    let group = app
        .material_input_group(&task_id(), "run-1", 2)
        .unwrap()
        .unwrap();
    assert_eq!(group.selection_version.as_deref(), Some("2"));
    assert_eq!(group.inputs[0].version, "1");
    assert_eq!(
        app.execute_with_material_inputs("user", request, current)
            .unwrap(),
        receipt
    );
}

#[test]
fn failed_group_capture_rolls_back_authorization_cas_journals_and_outbox_then_retries() {
    let (file, mut app) = running();
    let (request, selected) = revision_two(&mut app);
    let before = app.task(&task_id()).unwrap();
    let old_group = app
        .material_input_group(&task_id(), "run-1", 1)
        .unwrap()
        .unwrap();
    let db = Connection::open(&file.0).unwrap();
    let counts = table_counts(&db);
    db.execute_batch("CREATE TRIGGER fail_group BEFORE INSERT ON run_material_input_groups WHEN NEW.revision=2 BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert_eq!(
        app.execute_with_material_inputs("user", request.clone(), selected.clone()),
        Err(ApplicationError::Storage)
    );
    assert_eq!(app.task(&task_id()).unwrap(), before);
    assert_eq!(table_counts(&db), counts);
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 2).unwrap(),
        None
    );
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 1)
            .unwrap()
            .unwrap(),
        old_group
    );
    assert_eq!(app.command_result("user", &request).unwrap(), None);
    db.execute_batch("DROP TRIGGER fail_group;").unwrap();
    let receipt = app
        .execute_with_material_inputs("user", request.clone(), selected.clone())
        .unwrap();
    assert_eq!(receipt.version, before.version + 1);
    assert_eq!(receipt.outbox_ids.len(), 1);
    let after = app.task(&task_id()).unwrap();
    assert_eq!(
        after.task.authorizations().len(),
        before.task.authorizations().len() + 1
    );
    assert_eq!(after.task.runs().len(), 1);
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 2)
            .unwrap()
            .unwrap()
            .inputs[0]
            .version,
        "2"
    );
    let committed_counts = table_counts(&db);
    assert_eq!(
        committed_counts,
        (counts.0 + 1, counts.1 + 1, counts.2 + 1, counts.3 + 1)
    );
    assert_eq!(
        app.execute_with_material_inputs("user", request, selected)
            .unwrap(),
        receipt
    );
    assert_eq!(table_counts(&db), committed_counts);
    assert_eq!(app.task(&task_id()).unwrap(), after);
}

#[test]
fn genuine_v7_migration_keeps_initial_input_receipts_and_a_restorable_v7_backup() {
    let (file, app) = running();
    let task_before = app.task(&task_id()).unwrap();
    let group_before = app
        .material_input_group(&task_id(), "run-1", 1)
        .unwrap()
        .unwrap();
    let legacy = RunMaterials {
        run_id: "run-1".into(),
        revision: 1,
        inputs: group_before.inputs.clone(),
        outputs: vec![],
    };
    drop(app);
    let db = Connection::open(&file.0).unwrap();
    db.execute(
        "UPDATE run_material_inputs SET record=?1 WHERE task_id='task' AND run_id='run-1'",
        [serde_json::to_string(&legacy).unwrap()],
    )
    .unwrap();
    db.execute_batch(REMOVE_PENDING_RUN_ADMISSIONS).unwrap();
    db.execute_batch("DROP TABLE fine_rule_grants; DROP TABLE task_fine_rules; DROP TABLE run_material_input_groups; DELETE FROM schema_migrations WHERE version>=8; PRAGMA user_version=7;").unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        7
    );
    drop(db);

    let database = file.open();
    let backup = database.migration_backup_path().unwrap().to_path_buf();
    assert!(backup.is_file());
    let mut app = Application::new(database, TestPolicy::default());
    assert_eq!(app.task(&task_id()).unwrap(), task_before);
    let restored = app
        .material_input_group(&task_id(), "run-1", 1)
        .unwrap()
        .unwrap();
    assert_eq!(restored.inputs, group_before.inputs);
    assert_eq!(restored.selection_version, None);
    assert_eq!(restored.delivered_turn_id, group_before.delivered_turn_id);
    assert!(restored.revision_adopted);
    assert_eq!(
        app.frozen_material_inputs(&task_id(), "run-1").unwrap(),
        group_before.inputs
    );
    assert_eq!(
        app.material("plan", Some("1"))
            .unwrap()
            .content
            .text
            .as_deref(),
        Some("Protocol version 1")
    );
    assert_eq!(app.material("plan", None).unwrap().version, "2");

    let old = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        old.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        7
    );
    let old_has_group: bool = old.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='run_material_input_groups')", [], |row| row.get(0)).unwrap();
    assert!(!old_has_group);
    let stored: String = old
        .query_row(
            "SELECT record FROM run_material_inputs WHERE task_id=?1 AND run_id=?2",
            params!["task", "run-1"],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<RunMaterials>(&stored).unwrap(),
        legacy
    );
    drop(old);
    // The upgraded project can add a second group to the original Run.
    let (request, selected) = revision_two(&mut app);
    app.execute_with_material_inputs("user", request, selected)
        .unwrap();
    app.revision_material_inputs_delivered("task", "run-1", 2, "turn-r2-after-upgrade")
        .unwrap();
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 1)
            .unwrap()
            .unwrap(),
        restored
    );
    assert_eq!(
        app.material_input_group(&task_id(), "run-1", 2)
            .unwrap()
            .unwrap()
            .inputs[0]
            .version,
        "2"
    );
    assert_eq!(app.task(&task_id()).unwrap().task.runs().len(), 1);
    drop(app);
    std::fs::remove_file(backup).unwrap();
}
