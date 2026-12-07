use super::*;
use prismlab_application::{MaterialDraft, MaterialSource};
use std::io::Read;

fn draft(text: &str) -> MaterialDraft {
    MaterialDraft {
        title: "Experiment plan".into(),
        category: "计划".into(),
        tags: vec!["study".into()],
        content: MaterialSource::Markdown { text: text.into() },
        change_note: "Initial version".into(),
        origin: None,
        inputs: vec![],
    }
}
fn start(owner: &mut ProjectController, mode: ControlMode) {
    configured(owner, AgentRuntime::Claude, AgentRuntime::Codex, mode);
    owner
        .send(
            "begin",
            owner.state().unwrap().version,
            "Continue the study",
        )
        .unwrap();
    tick(owner, 3);
}
fn denied(
    owner: &mut ProjectController,
    harness: &Harness,
    instance: &str,
    id: i64,
    name: &str,
    args: Value,
) -> bool {
    owner.bridge(&harness.token(instance), json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap().unwrap()["result"]["isError"] == true
}

#[test]
fn materials_flow_freezes_delivers_adopts_and_preserves_output_provenance() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    owner
        .write_project_material("plan-v1", "plan", None, draft("Compare two methods"))
        .unwrap();
    start(&mut owner, ControlMode::Automatic);
    assert!(
        harness.peer("main").lock().unwrap().turns[0]
            .1
            .contains("Project materials index")
    );
    let sent = tool(
        &mut owner,
        &harness,
        "main",
        100,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement(),"inputs":[{"material_id":"plan","version":"1"}]}),
    );
    owner
        .write_project_material("plan-v2", "plan", Some(1), draft("Later plan"))
        .unwrap();
    tick(&mut owner, 4);
    let task = sent["task_id"].as_str().unwrap();
    let run = sent["run_id"].as_str().unwrap();
    let prompt = harness.peer("worker").lock().unwrap().turns[0].1.clone();
    assert!(prompt.contains("Frozen input materials"));
    assert!(prompt.contains("\"version\":\"1\""));
    let state = owner.task_materials(task).unwrap();
    assert!(state.runs[0].inputs[0].delivered_turn_id.is_some());
    assert!(state.runs[0].inputs[0].adopted_turn_id.is_none());
    let read = tool(
        &mut owner,
        &harness,
        "worker",
        101,
        "lab_material_read",
        json!({"material_id":"plan","version":"1"}),
    );
    assert_eq!(read["material"]["content"]["text"], "Compare two methods");
    assert!(
        owner.task_materials(task).unwrap().runs[0].inputs[0]
            .adopted_turn_id
            .is_none()
    );
    assert!(denied(
        &mut owner,
        &harness,
        "worker",
        102,
        "lab_material_adopt",
        json!({"inputs":[{"material_id":"plan","version":"2"}]})
    ));
    tool(
        &mut owner,
        &harness,
        "worker",
        103,
        "lab_material_adopt",
        json!({"inputs":[{"material_id":"plan","version":"1"}]}),
    );
    let mut output = serde_json::to_value(draft("Observed result")).unwrap();
    output["material_id"] = json!("analysis");
    output["inputs"] = json!([{"material_id":"plan","version":"1"}]);
    let published = tool(
        &mut owner,
        &harness,
        "worker",
        104,
        "lab_material_write",
        output,
    );
    assert_eq!(published["origin"]["task_id"], task);
    assert_eq!(published["origin"]["run_id"], run);
    let outputs = owner.task_materials(task).unwrap().runs[0].outputs.clone();
    assert_eq!(outputs[0].material_id, "analysis");
    assert_eq!(outputs[0].inputs[0].version, "1");
    let mut coordinator_edit = serde_json::to_value(draft("Coordinator correction")).unwrap();
    coordinator_edit["material_id"] = json!("analysis");
    coordinator_edit["expected_version"] = json!("1");
    coordinator_edit["inputs"] = json!([{"material_id":"analysis","version":"1"}]);
    let corrected = tool(
        &mut owner,
        &harness,
        "main",
        101,
        "lab_material_write",
        coordinator_edit,
    );
    assert_eq!(corrected["version"], "2");
    assert_eq!(corrected["author"]["role"], "coordinator");
    assert_eq!(corrected["origin"], Value::Null);
    let mut continued = serde_json::to_value(draft("Executor continuation")).unwrap();
    continued["material_id"] = json!("analysis");
    continued["expected_version"] = json!("2");
    continued["inputs"] = json!([{"material_id":"plan","version":"1"}]);
    let updated = tool(
        &mut owner,
        &harness,
        "worker",
        107,
        "lab_material_write",
        continued.clone(),
    );
    assert_eq!(updated["version"], "3");
    assert_eq!(updated["origin"]["task_id"], task);
    assert_eq!(updated["origin"]["run_id"], run);
    assert_eq!(updated["author"]["role"], "executor");
    assert_eq!(
        tool(
            &mut owner,
            &harness,
            "worker",
            107,
            "lab_material_write",
            continued
        ),
        updated
    );
    let original = owner.material("analysis", Some("1")).unwrap();
    let correction = owner.material("analysis", Some("2")).unwrap();
    assert_eq!(original.author.role, "executor");
    assert_eq!(
        original.origin.as_ref().unwrap().run_id.as_deref(),
        Some(run)
    );
    assert_eq!(correction.author.role, "coordinator");
    assert!(correction.origin.is_none());
    assert_ne!(
        owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    assert!(denied(
        &mut owner,
        &harness,
        "worker",
        105,
        "lab_task_materials",
        json!({"task_id":"unrelated"})
    ));
    let mut overwrite = serde_json::to_value(draft("replace coordinator plan")).unwrap();
    overwrite["material_id"] = json!("plan");
    overwrite["expected_version"] = json!("2");
    assert!(denied(
        &mut owner,
        &harness,
        "worker",
        106,
        "lab_material_write",
        overwrite
    ));
}

#[test]
fn material_files_keep_captured_bytes_after_source_changes_and_project_reopen() {
    let fixture = Fixture::new();
    let path = fixture.root.join("work/metrics.csv");
    std::fs::write(&path, "method,score\nbaseline,0.7\n").unwrap();
    let mut owner = fixture.owner(Harness::default());
    let mut value = draft("");
    value.content = MaterialSource::WorkspaceFile {
        path: "metrics.csv".into(),
    };
    owner
        .write_project_material("capture", "metrics", None, value.clone())
        .unwrap();
    std::fs::write(&path, "method,score\nnew,0.9\n").unwrap();
    owner
        .write_project_material("capture-v2", "metrics", Some(1), value)
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut text = String::new();
    owner
        .material_content("metrics", "1")
        .unwrap()
        .file
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert!(text.contains("baseline,0.7"));
    drop(owner);
    let owner = fixture.owner(Harness::default());
    let mut current = String::new();
    owner
        .material_content("metrics", "2")
        .unwrap()
        .file
        .unwrap()
        .read_to_string(&mut current)
        .unwrap();
    assert!(current.contains("new,0.9"));
    assert_eq!(owner.material_versions("metrics").unwrap().len(), 2);
}

#[test]
fn fine_dispatch_material_choice_is_explicit_and_conflicts_do_not_overwrite_user_choice() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    owner
        .write_project_material("m1", "plan", None, draft("first"))
        .unwrap();
    owner
        .write_project_material("m2", "plan", Some(1), draft("second"))
        .unwrap();
    start(&mut owner, ControlMode::Fine);
    let sent = tool(
        &mut owner,
        &harness,
        "main",
        201,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement(),"inputs":[{"material_id":"plan","version":"1"}]}),
    );
    let task = sent["task_id"].as_str().unwrap();
    let approval = sent["approval_id"].as_str().unwrap();
    assert_eq!(
        owner.state().unwrap().approvals[approval].payload["inputs"][0]["version"],
        "1"
    );
    owner
        .set_task_materials(
            "user-input",
            task,
            1,
            0,
            vec![prismlab_application::MaterialRef {
                material_id: "plan".into(),
                version: "2".into(),
            }],
        )
        .unwrap();
    assert_eq!(
        owner.approve("allow-old", approval, true),
        Err(CollaborationError::VersionConflict)
    );
    assert_eq!(owner.task_materials(task).unwrap().inputs[0].version, "2");
    assert!(
        owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task
            .runs()
            .is_empty()
    );
}
