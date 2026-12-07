use super::*;
use prismlab_application::{MaterialDraft, MaterialOrigin, MaterialRef, MaterialSource};
use std::io::Read;

fn draft(text: &str) -> MaterialDraft {
    MaterialDraft {
        title: "Research evidence".into(),
        category: "证据".into(),
        tags: vec![],
        content: MaterialSource::Markdown { text: text.into() },
        change_note: "Observed".into(),
        origin: None,
        inputs: vec![],
    }
}
fn begin(owner: &mut ProjectController, mode: ControlMode) {
    configured(owner, AgentRuntime::Claude, AgentRuntime::Codex, mode);
    owner
        .send(
            "start",
            owner.state().unwrap().version,
            "Work with the selected evidence",
        )
        .unwrap();
    tick(owner, 3);
}

#[test]
fn material_consumer_same_length_overwrite_cannot_change_authoritative_revision() {
    let fixture = Fixture::new();
    let source = fixture.root.join("work/input.txt");
    std::fs::write(&source, "source A").unwrap();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    let mut value = draft("");
    value.content = MaterialSource::WorkspaceFile {
        path: "input.txt".into(),
    };
    owner
        .write_project_material("capture", "input", None, value)
        .unwrap();
    begin(&mut owner, ControlMode::Automatic);
    let read = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_material_read",
        json!({"material_id":"input","version":"1"}),
    );
    let copy = PathBuf::from(read["snapshot_path"].as_str().unwrap());
    assert!(
        copy.starts_with(
            fixture
                .root
                .join("private/material-read-copies")
                .canonicalize()
                .unwrap()
        )
    );
    assert!(
        !copy.starts_with(
            fixture
                .root
                .join("private/material-content")
                .canonicalize()
                .unwrap()
        )
    );
    assert!(std::fs::metadata(&copy).unwrap().permissions().readonly());
    // Simulate a tool that deliberately makes its input editable first.
    std::fs::set_permissions(&copy, std::fs::metadata(&source).unwrap().permissions()).unwrap();
    std::fs::write(&copy, "source B").unwrap();
    let mut authority = String::new();
    owner
        .material_content("input", "1")
        .unwrap()
        .file
        .unwrap()
        .read_to_string(&mut authority)
        .unwrap();
    assert_eq!(authority, "source A");
    let second = tool(
        &mut owner,
        &harness,
        "main",
        2,
        "lab_material_read",
        json!({"material_id":"input","version":"1"}),
    );
    let second = PathBuf::from(second["snapshot_path"].as_str().unwrap());
    assert_ne!(copy, second);
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "source A");
    std::fs::set_permissions(&second, std::fs::metadata(&source).unwrap().permissions()).unwrap();
}

#[test]
fn material_approval_retry_checks_selection_after_partial_authorization_failure() {
    for user_changes_choice in [false, true] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        owner
            .write_project_material("first", "plan", None, draft("v1"))
            .unwrap();
        owner
            .write_project_material("second", "plan", Some(1), draft("v2"))
            .unwrap();
        begin(&mut owner, ControlMode::Fine);
        let proposal = tool(
            &mut owner,
            &harness,
            "main",
            10,
            "lab_dispatch",
            json!({"instance_id":"worker","requirements":requirement(),"inputs":[{"material_id":"plan","version":"1"}]}),
        );
        let task = proposal["task_id"].as_str().unwrap();
        let approval = proposal["approval_id"].as_str().unwrap();
        let db = rusqlite::Connection::open(owner.lease.database_path()).unwrap();
        db.execute_batch("CREATE TRIGGER fail_authorize BEFORE INSERT ON commands WHEN NEW.id LIKE '%-authorize' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        assert_eq!(
            owner.approve("approve", approval, true),
            Err(CollaborationError::Storage)
        );
        let saved = owner.task_materials(task).unwrap();
        assert_eq!(saved.version, "1");
        assert!(saved.runs.is_empty());
        if user_changes_choice {
            owner
                .set_task_materials(
                    "new-choice",
                    task,
                    1,
                    1,
                    vec![MaterialRef {
                        material_id: "plan".into(),
                        version: "2".into(),
                    }],
                )
                .unwrap();
        }
        db.execute_batch("DROP TRIGGER fail_authorize;").unwrap();
        let retry = owner.approve("approve", approval, true);
        if user_changes_choice {
            assert_eq!(retry, Err(CollaborationError::VersionConflict));
            assert!(owner.task_materials(task).unwrap().runs.is_empty());
            assert_eq!(owner.task_materials(task).unwrap().inputs[0].version, "2");
        } else {
            retry.unwrap();
            assert_eq!(
                owner.task_materials(task).unwrap().runs[0].inputs[0].version,
                "1"
            );
        }
    }
}

fn continuation_request(owner: &mut ProjectController) -> Value {
    user_task_command(
        owner,
        "create-continuation",
        "continuation",
        prismlab_application::Command::Create {
            coordinator: Some("main".into()),
            requirements: serde_json::from_value(requirement()).unwrap(),
        },
    );
    json!({"task_id":"continuation","expected_version":"1","revision":1,
        "instance_id":"worker","reason":"Use the selected plan for the existing task",
        "inputs":[{"material_id":"plan","version":"1"}]})
}

fn continue_error(owner: &mut ProjectController, harness: &Harness, args: &Value) {
    let response = owner
        .bridge(
            &harness.token("main"),
            json!({
                "jsonrpc":"2.0","id":30,"method":"tools/call",
                "params":{"name":"lab_continue_task","arguments":args}
            }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(response["result"]["isError"], true, "{response}");
}

#[test]
fn material_continuation_replays_original_selection_after_authorization_failure() {
    for user_changes_choice in [false, true] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        owner
            .write_project_material("v1", "plan", None, draft("v1"))
            .unwrap();
        owner
            .write_project_material("v2", "plan", Some(1), draft("v2"))
            .unwrap();
        begin(&mut owner, ControlMode::Automatic);
        let args = continuation_request(&mut owner);
        let db = rusqlite::Connection::open(owner.lease.database_path()).unwrap();
        db.execute_batch("CREATE TRIGGER fail_authorize BEFORE INSERT ON commands WHEN NEW.id LIKE '%-authorize' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
        continue_error(&mut owner, &harness, &args);
        let partial = owner.task_materials("continuation").unwrap();
        assert_eq!(partial.version, "1");
        assert!(partial.runs.is_empty());
        if user_changes_choice {
            owner
                .set_task_materials(
                    "different-choice",
                    "continuation",
                    1,
                    1,
                    vec![MaterialRef {
                        material_id: "plan".into(),
                        version: "2".into(),
                    }],
                )
                .unwrap();
        }
        db.execute_batch("DROP TRIGGER fail_authorize;").unwrap();
        if user_changes_choice {
            continue_error(&mut owner, &harness, &args);
            let current = owner.task_materials("continuation").unwrap();
            assert_eq!(current.inputs[0].version, "2");
            assert!(current.runs.is_empty());
        } else {
            let saved = tool(&mut owner, &harness, "main", 30, "lab_continue_task", args);
            let current = owner.task_materials("continuation").unwrap();
            assert_eq!(current.runs.len(), 1);
            assert_eq!(current.runs[0].run_id, saved["run_id"].as_str().unwrap());
            assert_eq!(current.runs[0].inputs[0].version, "1");
        }
    }
}

#[test]
fn material_continuation_restores_receipt_after_dispatch_and_tool_result_save_failure() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    owner
        .write_project_material("v1", "plan", None, draft("v1"))
        .unwrap();
    begin(&mut owner, ControlMode::Automatic);
    let args = continuation_request(&mut owner);
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_continue_result BEFORE UPDATE OF result ON tool_calls WHEN NEW.request LIKE '%lab_continue_task%' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    continue_error(&mut owner, &harness, &args);
    let partial = owner.task_materials("continuation").unwrap();
    assert!(!partial.editable);
    assert_eq!(partial.runs.len(), 1);
    db.execute_batch("DROP TRIGGER fail_continue_result;")
        .unwrap();
    let receipt = tool(
        &mut owner,
        &harness,
        "main",
        30,
        "lab_continue_task",
        args.clone(),
    );
    assert_eq!(receipt["run_id"], partial.runs[0].run_id);
    assert_eq!(owner.task_materials("continuation").unwrap().runs.len(), 1);
    assert_eq!(
        tool(&mut owner, &harness, "main", 30, "lab_continue_task", args),
        receipt
    );
}

#[test]
fn material_task_relationships_do_not_embed_all_historical_document_bodies() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    begin(&mut owner, ControlMode::Automatic);
    let sent = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    tick(&mut owner, 4);
    let task = sent["task_id"].as_str().unwrap();
    let run = sent["run_id"].as_str().unwrap();
    for version in 1..=16u64 {
        let mut value = draft(&"x".repeat(64 * 1024));
        value.origin = Some(MaterialOrigin {
            task_id: task.into(),
            run_id: Some(run.into()),
            revision: 1,
        });
        owner
            .write_project_material(
                &format!("document-{version}"),
                "report",
                (version > 1).then_some(version - 1),
                value,
            )
            .unwrap();
    }
    let result = tool(
        &mut owner,
        &harness,
        "worker",
        2,
        "lab_task_materials",
        json!({}),
    );
    assert_eq!(result["outputs"].as_array().unwrap().len(), 16);
    assert!(
        result["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["content"]["text"].is_null())
    );
    assert!(result.to_string().len() < 64 * 1024);
    assert_eq!(
        owner
            .material("report", Some("1"))
            .unwrap()
            .content
            .text
            .unwrap()
            .len(),
        64 * 1024
    );
}
