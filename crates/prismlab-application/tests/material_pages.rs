mod support;

use std::collections::BTreeSet;

use prismlab_application::*;
use prismlab_domain::TaskId;
use serde::Serialize;
use serde_json::{Value, json};
use support::*;

fn draft(text: &str, origin: Option<MaterialOrigin>) -> MaterialDraft {
    MaterialDraft {
        title: "Experiment evidence".into(),
        category: "结果".into(),
        tags: vec!["experiment".into()],
        content: MaterialSource::Markdown { text: text.into() },
        change_note: "Recorded after the experiment".into(),
        origin,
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

fn output(task: &str, run: &str, revision: u32) -> MaterialOrigin {
    MaterialOrigin {
        task_id: task.into(),
        run_id: Some(run.into()),
        revision,
    }
}

fn save(
    app: &mut Application<TestPolicy>,
    command: &str,
    id: &str,
    expected: Option<u64>,
    origin: Option<MaterialOrigin>,
) {
    app.write_material(
        "user",
        command,
        id,
        expected,
        draft("Full evidence is fetched separately", origin),
        prepared("Full evidence is fetched separately"),
        1,
    )
    .unwrap();
}

fn dispatch_created(app: &mut Application<TestPolicy>) {
    authorize(app, "grant-1", 1, Target::NewRun);
    execute(
        app,
        "dispatch",
        Command::Dispatch {
            run: "run-1".into(),
            authorization: "grant-1".into(),
            retry: None,
        },
    );
}

fn other_task(app: &mut Application<TestPolicy>) -> TaskId {
    let other = TaskId::new("other-task").unwrap();
    for (id, command) in [
        ("other-create", create_command()),
        (
            "other-authorize",
            Command::Authorize {
                authorization: "other-grant".into(),
                revision: 1,
                instance: "worker".into(),
                target: Target::NewRun,
            },
        ),
        (
            "other-dispatch",
            Command::Dispatch {
                run: "run-1".into(),
                authorization: "other-grant".into(),
                retry: None,
            },
        ),
    ] {
        let version = app.task(&other).map_or(0, |view| view.version);
        app.execute(
            "user",
            CommandRequest {
                id: id.into(),
                task_id: other.clone(),
                expected_version: Some(version),
                command,
            },
        )
        .unwrap();
    }
    save(
        app,
        "other-output",
        "other-output",
        None,
        Some(output("other-task", "run-1", 1)),
    );
    other
}

#[test]
fn existing_task_and_run_id_lengths_remain_usable_without_materials() {
    let file = FileDb::new();
    let mut app = file.app();
    let task = TaskId::new("t".repeat(513)).unwrap();
    let run = "r".repeat(513);
    for (version, id, command) in [
        (0, "long-create", create_command()),
        (
            1,
            "long-authorize",
            Command::Authorize {
                authorization: "long-grant".into(),
                revision: 1,
                instance: "worker".into(),
                target: Target::NewRun,
            },
        ),
        (
            2,
            "long-dispatch",
            Command::Dispatch {
                run: run.clone(),
                authorization: "long-grant".into(),
                retry: None,
            },
        ),
    ] {
        app.execute(
            "user",
            CommandRequest {
                id: id.into(),
                task_id: task.clone(),
                expected_version: Some(version),
                command,
            },
        )
        .unwrap();
    }
    assert_eq!(app.run_material_count(&task, &run).unwrap(), 0);
    let task_page = app.task_material_page(&task, None, 1).unwrap();
    assert_eq!(task_page.runs[0].run_id, run);
    assert!(
        app.task_material_page(&task, Some(&run), 1)
            .unwrap()
            .runs
            .is_empty()
    );
    let run_page = app
        .run_material_page(&task, &run, None, 1, None, 1)
        .unwrap();
    assert_eq!(run_page.outputs_total, 0);
    assert_eq!(run_page.run_id, run);
}

fn next_run(app: &mut Application<TestPolicy>) {
    record(app, "exit-1", fact(FactKind::Exited(Exit::Succeeded)));
    authorize(app, "grant-2", 1, Target::NewRun);
    execute(
        app,
        "run-2",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-2".into(),
            retry: Some(("run-1".into(), "Repeat the experiment".into())),
        },
    );
}

fn select(app: &mut Application<TestPolicy>, command: &str, refs: Vec<MaterialRef>) {
    let version = app.task(&task_id()).unwrap().version;
    app.set_task_material_inputs("user", command, &task_id(), version, 0, refs)
        .unwrap();
}

fn revise(app: &mut Application<TestPolicy>, revision: u32, refs: Vec<MaterialRef>, adopt: bool) {
    execute(
        app,
        &format!("revise-{revision}"),
        Command::Revise {
            revision: revision - 1,
            requirements: requirements(&format!("Analysis revision {revision}")),
            reason: "New approved analysis requirements".into(),
        },
    );
    select(app, &format!("inputs-{revision}"), refs);
    let grant = format!("grant-r{revision}");
    authorize(app, &grant, revision, Target::ExistingRun("run-1".into()));
    if adopt {
        record(
            app,
            &format!("adopt-r{revision}"),
            Fact {
                revision,
                ..fact(FactKind::Adoption {
                    authorization: grant,
                })
            },
        );
    }
}

fn mcp_size(value: &impl Serialize) -> usize {
    json!({"jsonrpc":"2.0","id":"x".repeat(512),"result":{
        "content":[{"type":"text","text":serde_json::to_string(value).unwrap()}],
        "isError":false
    }})
    .to_string()
    .len()
}

#[test]
fn material_pages_keep_current_selection_and_page_exact_run_provenance() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    save(&mut app, "input-v1", "plan", None, None);
    select(
        &mut app,
        "choose",
        vec![MaterialRef {
            material_id: "plan".into(),
            version: "1".into(),
        }],
    );
    dispatch_created(&mut app);
    started(&mut app);
    save(
        &mut app,
        "result-1",
        "report",
        None,
        Some(output("task", "run-1", 1)),
    );
    next_run(&mut app);
    save(
        &mut app,
        "result-2",
        "report",
        Some(1),
        Some(output("task", "run-2", 1)),
    );
    save(
        &mut app,
        "result-3",
        "report",
        Some(2),
        Some(output("task", "run-1", 1)),
    );
    save(
        &mut app,
        "another-result",
        "table",
        None,
        Some(output("task", "run-1", 1)),
    );
    let another_task = other_task(&mut app);
    assert_eq!(app.run_material_count(&another_task, "run-1").unwrap(), 1);

    let page = app.task_material_page(&task_id(), None, 1).unwrap();
    assert_eq!(page.inputs[0].material_id, "plan");
    assert_eq!(page.inputs[0].version, "1");
    assert_eq!(page.runs_total, 2);
    assert_eq!(page.runs[0].run_id, "run-2");
    assert_eq!(page.runs[0].revision, 1);
    assert_eq!(page.runs[0].adopted_revision, 1);
    assert_eq!(page.runs[0].outputs_total, 1);
    assert_eq!(page.runs_next_after.as_deref(), Some("run-2"));
    let tail = app
        .task_material_page(&task_id(), page.runs_next_after.as_deref(), 1)
        .unwrap();
    assert_eq!(tail.runs[0].run_id, "run-1");
    assert_eq!(tail.runs[0].outputs_total, 3);
    assert_eq!(tail.runs_next_after, None);
    assert_eq!(app.run_material_count(&task_id(), "run-1").unwrap(), 3);

    let mut after = None;
    let mut seen = vec![];
    loop {
        let page = app
            .run_material_page(&task_id(), "run-1", None, 1, after.as_deref(), 1)
            .unwrap();
        assert_eq!(page.outputs_total, 3);
        assert_eq!(page.input_groups_total, 1);
        assert!(page.input_groups[0].revision_adopted);
        for item in page.outputs {
            assert!(item.has_origin);
            if item.material_id == "report" {
                assert_eq!(item.latest_version, "3");
            }
            seen.push((item.material_id, item.version));
        }
        after = page.outputs_next_after;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(
        seen,
        vec![
            ("report".into(), "1".into()),
            ("report".into(), "3".into()),
            ("table".into(), "1".into())
        ]
    );
    let other = app
        .run_material_page(&task_id(), "run-2", None, 1, None, 20)
        .unwrap();
    assert_eq!(other.outputs.len(), 1);
    assert_eq!(other.outputs[0].version, "2");
    assert_eq!(
        app.material("report", Some("1"))
            .unwrap()
            .content
            .text
            .as_deref(),
        Some("Full evidence is fetched separately")
    );
}

#[test]
fn material_group_pages_preserve_same_run_revisions_and_actual_adoption() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    started(&mut app);
    revise(&mut app, 2, vec![], true);
    revise(&mut app, 3, vec![], false);
    let mut before = None;
    let mut seen = vec![];
    loop {
        let page = app
            .run_material_page(&task_id(), "run-1", before, 1, None, 20)
            .unwrap();
        assert_eq!(page.revision, 1);
        assert_eq!(page.adopted_revision, 2);
        assert_eq!(page.input_groups_total, 3);
        let group = &page.input_groups[0];
        assert_eq!(group.revision_adopted, group.revision < 3);
        seen.push(group.revision);
        before = page.input_groups_next_before;
        if before.is_none() {
            break;
        }
    }
    assert_eq!(seen, vec![3, 2, 1]);
    assert_eq!(
        app.task_material_page(&task_id(), None, 20)
            .unwrap()
            .runs
            .len(),
        1
    );
    let empty = app
        .run_material_page(&task_id(), "run-1", Some(1), 20, None, 20)
        .unwrap();
    assert!(empty.input_groups.is_empty());
    assert_eq!(empty.input_groups_next_before, None);
    assert_eq!(empty.input_groups_total, 3);
}

#[test]
fn material_page_cursors_limits_missing_records_and_other_runs_are_checked() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    save(&mut app, "a", "a", None, Some(output("task", "run-1", 1)));
    save(&mut app, "b", "b", None, Some(output("task", "run-1", 1)));
    let cursor = app
        .run_material_page(&task_id(), "run-1", None, 1, None, 1)
        .unwrap()
        .outputs_next_after
        .unwrap();
    let another_task = other_task(&mut app);
    assert_eq!(
        app.run_material_page(&another_task, "run-1", None, 1, Some(&cursor), 1),
        Err(ApplicationError::InvalidInput)
    );
    next_run(&mut app);
    assert_eq!(
        app.run_material_page(&task_id(), "run-2", None, 1, Some(&cursor), 1),
        Err(ApplicationError::InvalidInput)
    );
    for cursor in ["", "wrong", "m1-0", "m1-xx", "m1-5b5d", "m1-FF"] {
        assert_eq!(
            app.run_material_page(&task_id(), "run-1", None, 1, Some(cursor), 1),
            Err(ApplicationError::InvalidInput)
        );
    }
    for bad in [0, 101, u16::MAX] {
        assert_eq!(
            app.task_material_page(&task_id(), None, bad),
            Err(ApplicationError::InvalidInput)
        );
        assert_eq!(
            app.run_material_page(&task_id(), "run-1", None, 1, None, bad),
            Err(ApplicationError::InvalidInput)
        );
    }
    for bad in [0, 21, u16::MAX] {
        assert_eq!(
            app.run_material_page(&task_id(), "run-1", None, bad, None, 1),
            Err(ApplicationError::InvalidInput)
        );
    }
    assert_eq!(
        app.run_material_page(&task_id(), "run-1", Some(0), 1, None, 1),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.task_material_page(&task_id(), Some("unknown-run"), 20),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.task_material_page(&TaskId::new("missing").unwrap(), None, 20),
        Err(ApplicationError::NotFound)
    );
    assert_eq!(
        app.run_material_page(&task_id(), "missing", None, 1, None, 1),
        Err(ApplicationError::NotFound)
    );
    assert_eq!(
        app.run_material_count(&task_id(), "missing"),
        Err(ApplicationError::NotFound)
    );
}

#[test]
fn empty_material_pages_and_missing_selected_versions_keep_their_meaning() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    let page = app.task_material_page(&task_id(), None, 20).unwrap();
    assert_eq!(page.version, "0");
    assert!(page.inputs.is_empty() && page.runs.is_empty());
    assert_eq!(page.runs_total, 0);
    assert_eq!(page.runs_next_after, None);
    assert!(page.editable);
    assert_eq!(page.edit_blocker, None);
    save(&mut app, "input", "input", None, None);
    select(
        &mut app,
        "select",
        vec![MaterialRef {
            material_id: "input".into(),
            version: "1".into(),
        }],
    );
    let db = rusqlite::Connection::open(&file.0).unwrap();
    db.execute(
        "DELETE FROM material_versions WHERE material_id='input' AND version=1",
        [],
    )
    .unwrap();
    assert_eq!(
        app.task_material_page(&task_id(), None, 20),
        Err(ApplicationError::CorruptStore)
    );
}

#[test]
fn large_metadata_and_many_revisions_page_without_body_or_nested_mcp_overflow() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    let body = "BODY_CANARY_NOT_AN_INDEX".repeat(2000);
    let mut refs = vec![];
    for number in 0..100 {
        let id = format!("{}{:03}", "\"".repeat(509), number);
        let mut value = draft(&body, None);
        value.title = format!("A{}", "\u{1}".repeat(199));
        value.category = format!("C{}", "\u{1}".repeat(79));
        value.tags = (0..32)
            .map(|n| format!("{n:02}{}", "t".repeat(158)))
            .collect();
        value.change_note = "n".repeat(4096);
        app.write_material(
            "user",
            &format!("input-{number}"),
            &id,
            None,
            value,
            prepared(&body),
            1,
        )
        .unwrap();
        refs.push(MaterialRef {
            material_id: id,
            version: "1".into(),
        });
    }
    select(&mut app, "initial-inputs", refs.clone());
    dispatch_created(&mut app);
    started(&mut app);
    revise(&mut app, 2, refs.clone(), true);
    revise(&mut app, 3, refs.clone(), false);
    let output_id = format!("z{}", "\"".repeat(511));
    for version in 1..=100 {
        let mut value = draft(&body, Some(output("task", "run-1", 2)));
        value.title = format!("O{}", "\u{1}".repeat(199));
        value.category = format!("C{}", "\u{1}".repeat(79));
        value.tags = (0..32)
            .map(|n| format!("{n:02}{}", "t".repeat(158)))
            .collect();
        value.change_note = "n".repeat(4096);
        value.inputs = refs.clone();
        app.write_material(
            "user",
            &format!("output-{version}"),
            &output_id,
            (version > 1).then_some(version - 1),
            value,
            prepared(&body),
            version,
        )
        .unwrap();
    }
    // Exercise the page boundary with legal, maximally escaped identifier
    // fields, including host receipt IDs larger than normally generated ones.
    let db = rusqlite::Connection::open(&file.0).unwrap();
    let records = db.prepare("SELECT revision,record FROM run_material_input_groups WHERE task_id='task' AND run_id='run-1'").unwrap().query_map([], |row| Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?))).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    for (revision, record) in records {
        let mut group: MaterialInputGroup = serde_json::from_str(&record).unwrap();
        group.delivered_turn_id = Some("\"".repeat(512));
        for input in &mut group.inputs {
            input.delivered_turn_id = group.delivered_turn_id.clone();
            input.adopted_turn_id = group.delivered_turn_id.clone();
        }
        db.execute("UPDATE run_material_input_groups SET record=?1 WHERE task_id='task' AND run_id='run-1' AND revision=?2", rusqlite::params![serde_json::to_string(&group).unwrap(), revision]).unwrap();
    }
    let task_page = app.task_material_page(&task_id(), None, 100).unwrap();
    assert_eq!(task_page.inputs.len(), 100);
    assert!(mcp_size(&task_page) < 1024 * 1024);
    let mut after = None;
    let mut versions = BTreeSet::new();
    let mut pages = 0;
    loop {
        let page = app
            .run_material_page(&task_id(), "run-1", None, 20, after.as_deref(), 100)
            .unwrap();
        assert_eq!(page.input_groups.len(), 1);
        assert_eq!(page.input_groups_total, 3);
        assert_eq!(page.input_groups_next_before, Some(3));
        assert_eq!(page.outputs_total, 100);
        assert!(mcp_size(&page) < 1024 * 1024);
        let value = serde_json::to_value(&page).unwrap();
        assert!(!value.to_string().contains("BODY_CANARY_NOT_AN_INDEX"));
        for item in value["outputs"].as_array().unwrap() {
            for omitted in ["tags", "change_note", "inputs", "author", "origin"] {
                assert!(item.get(omitted).is_none());
            }
            assert_eq!(item["content"].as_object().unwrap().len(), 2);
        }
        for output in &page.outputs {
            assert!(versions.insert(output.version.parse::<u64>().unwrap()));
        }
        pages += 1;
        after = page.outputs_next_after;
        if after.is_none() {
            break;
        }
    }
    assert!(pages >= 2);
    assert_eq!(versions, (1..=100).collect());
    let older = app
        .run_material_page(&task_id(), "run-1", Some(3), 20, None, 1)
        .unwrap();
    assert_eq!(older.input_groups[0].revision, 2);
    assert_eq!(older.input_groups_next_before, Some(2));
    assert_eq!(
        app.material(&output_id, Some("1"))
            .unwrap()
            .content
            .text
            .as_deref(),
        Some(body.as_str())
    );
    assert_eq!(
        serde_json::to_value(&task_page.inputs[0])
            .unwrap()
            .get("text"),
        None::<&Value>
    );
}
