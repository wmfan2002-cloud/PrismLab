use super::*;
use prismlab_application::{Command, MaterialDraft, MaterialRef, MaterialSource, Requirements};

fn refs(version: &str) -> Value {
    json!([{"material_id":"plan","version":version}])
}

fn running(mode: ControlMode) -> (Fixture, Harness, ProjectController, String, String) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    for version in 1..=2u64 {
        owner
            .write_project_material(
                &format!("plan-{version}"),
                "plan",
                (version > 1).then_some(version - 1),
                MaterialDraft {
                    title: "Study plan".into(),
                    category: "计划".into(),
                    tags: vec![],
                    content: MaterialSource::Markdown {
                        text: format!("plan v{version}"),
                    },
                    change_note: "Research decision".into(),
                    origin: None,
                    inputs: vec![],
                },
            )
            .unwrap();
    }
    configured(&mut owner, AgentRuntime::Claude, AgentRuntime::Codex, mode);
    owner
        .send(
            "begin",
            owner.state().unwrap().version,
            "Use the study plan",
        )
        .unwrap();
    tick(&mut owner, 3);
    let sent = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({
            "instance_id":"worker","requirements":requirement(),"inputs":refs("1"),
        }),
    );
    if mode == ControlMode::Fine {
        owner
            .approve("initial-allow", sent["approval_id"].as_str().unwrap(), true)
            .unwrap();
    }
    tick(&mut owner, 3);
    let task = sent["task_id"].as_str().unwrap().to_owned();
    let run = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .id
        .as_str()
        .to_owned();
    tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_adopt_revision",
        json!({"revision":1}),
    );
    tool(
        &mut owner,
        &harness,
        "worker",
        2,
        "lab_material_adopt",
        json!({"inputs":refs("1")}),
    );
    (fixture, harness, owner, task, run)
}

fn revise(owner: &mut ProjectController, harness: &Harness, task: &str, run: &str) -> Value {
    let mut requirements: Requirements = serde_json::from_value(requirement()).unwrap();
    requirements.goal = "Use the refined method on the same continuing task".into();
    user_task_command(
        owner,
        "revise",
        task,
        Command::Revise {
            revision: 1,
            requirements,
            reason: "User approved a refined study".into(),
        },
    );
    let task_version = owner
        .application
        .task(&TaskId::new(task).unwrap())
        .unwrap()
        .version;
    let chosen = tool(
        owner,
        harness,
        "main",
        2,
        "lab_task_materials",
        json!({
            "task_id":task,"expected_task_version":task_version.to_string(),"expected_version":"0","inputs":refs("2"),
        }),
    );
    assert_eq!(chosen["editable"], true);
    assert_eq!(chosen["version"], "1");
    json!({"task_id":task,"run_id":run,"revision":2,"expected_version":task_version.to_string(),"reason":"Continue with the selected revised evidence"})
}

fn failure(
    owner: &mut ProjectController,
    harness: &Harness,
    instance: &str,
    id: i64,
    name: &str,
    args: Value,
) {
    let response = owner.bridge(&harness.token(instance), json!({
        "jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args},
    })).unwrap().unwrap();
    assert_eq!(response["result"]["isError"], true, "{response}");
}

#[test]
fn same_run_input_groups_follow_their_exact_native_turn_and_explicit_requirement_adoption() {
    for mode in [ControlMode::Automatic, ControlMode::Fine] {
        let (_fixture, harness, mut owner, task, run) = running(mode);
        let task_id = TaskId::new(&task).unwrap();
        let old = owner
            .application
            .material_input_group(&task_id, &run, 1)
            .unwrap()
            .unwrap();
        let session = harness
            .peer("worker")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .session_id
            .clone();
        let request = revise(&mut owner, &harness, &task, &run);
        let sent = tool(
            &mut owner,
            &harness,
            "main",
            3,
            "lab_deliver_revision",
            request,
        );
        if mode == ControlMode::Fine {
            let approval = sent["approval_id"].as_str().unwrap();
            assert_eq!(
                owner.state().unwrap().approvals[approval].payload["material_inputs"]["inputs"],
                refs("2")
            );
            owner.approve("revision-allow", approval, true).unwrap();
        }
        let queued = owner
            .application
            .material_input_group(&task_id, &run, 2)
            .unwrap()
            .unwrap();
        assert_eq!(queued.selection_version.as_deref(), Some("1"));
        assert!(queued.delivered_turn_id.is_none());
        assert!(!owner.task_materials(&task).unwrap().editable);
        // Merely authorizing r2 while the r1 turn is running cannot deliver or adopt its inputs.
        failure(
            &mut owner,
            &harness,
            "worker",
            3,
            "lab_material_adopt",
            json!({"inputs":refs("2")}),
        );
        assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 4);
        let peer = harness.peer("worker");
        let peer = peer.lock().unwrap();
        assert_eq!(peer.context.as_ref().unwrap().session_id, session);
        assert_eq!(peer.turns.len(), 2);
        assert!(
            peer.turns[1]
                .1
                .contains("Frozen input materials for requirement revision r2")
        );
        assert!(peer.turns[1].1.contains("\"version\":\"2\""));
        let second_turn = peer.turns[1].0.clone();
        drop(peer);
        let delivered = owner
            .application
            .material_input_group(&task_id, &run, 2)
            .unwrap()
            .unwrap();
        assert_eq!(
            delivered.delivered_turn_id.as_deref(),
            Some(second_turn.as_str())
        );
        assert_eq!(
            delivered.inputs[0].delivered_turn_id.as_deref(),
            Some(second_turn.as_str())
        );
        assert!(!delivered.revision_adopted);
        failure(
            &mut owner,
            &harness,
            "worker",
            1,
            "lab_material_adopt",
            json!({"inputs":refs("2")}),
        );
        tool(
            &mut owner,
            &harness,
            "worker",
            2,
            "lab_adopt_revision",
            json!({"revision":2}),
        );
        let used = tool(
            &mut owner,
            &harness,
            "worker",
            3,
            "lab_material_adopt",
            json!({"inputs":refs("2")}),
        );
        assert_eq!(used["revision_adopted"], true);
        assert_eq!(used["inputs"][0]["adopted_turn_id"], second_turn);
        let output = tool(
            &mut owner,
            &harness,
            "worker",
            4,
            "lab_material_write",
            json!({
                "material_id":"r2-result","title":"Refined result","category":"结果","tags":[],
                "content":{"kind":"markdown","text":"Result from the revised evidence"},"change_note":"r2 work","origin":null,"inputs":refs("2"),
            }),
        );
        assert_eq!(output["origin"]["revision"], 2);
        let page = tool(
            &mut owner,
            &harness,
            "worker",
            5,
            "lab_task_materials",
            json!({}),
        );
        assert_eq!(page["revision"], 1);
        assert_eq!(page["adopted_revision"], 2);
        assert_eq!(page["input_groups_total"], 2);
        assert_eq!(page["input_groups_next_before"], 2);
        assert_eq!(page["outputs_total"], 1);
        assert_eq!(
            owner.application.task(&task_id).unwrap().task.runs().len(),
            1
        );
        assert_eq!(
            owner
                .application
                .material_input_group(&task_id, &run, 1)
                .unwrap()
                .unwrap(),
            old
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn fine_revision_approval_keeps_the_exact_material_choice_and_refuses_a_later_selection() {
    let (_fixture, harness, mut owner, task, run) = running(ControlMode::Fine);
    let request = revise(&mut owner, &harness, &task, &run);
    let sent = tool(
        &mut owner,
        &harness,
        "main",
        3,
        "lab_deliver_revision",
        request,
    );
    let task_id = TaskId::new(&task).unwrap();
    let version = owner.application.task(&task_id).unwrap().version;
    owner
        .set_task_materials(
            "changed-choice",
            &task,
            version,
            1,
            vec![MaterialRef {
                material_id: "plan".into(),
                version: "1".into(),
            }],
        )
        .unwrap();
    assert_eq!(
        owner.approve(
            "allow-original",
            sent["approval_id"].as_str().unwrap(),
            true
        ),
        Err(CollaborationError::VersionConflict)
    );
    assert!(
        owner
            .application
            .material_input_group(&task_id, &run, 2)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        owner
            .application
            .task(&task_id)
            .unwrap()
            .task
            .authorizations()
            .len(),
        1
    );
    assert_eq!(owner.task_materials(&task).unwrap().inputs[0].version, "1");
}

#[test]
fn revision_material_grant_recovers_the_original_group_after_outer_receipt_failure() {
    let (fixture, harness, mut owner, task, run) = running(ControlMode::Automatic);
    let request = revise(&mut owner, &harness, &task, &run);
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_revision_result BEFORE UPDATE OF result ON tool_calls WHEN NEW.request LIKE '%lab_deliver_revision%' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    failure(
        &mut owner,
        &harness,
        "main",
        3,
        "lab_deliver_revision",
        request.clone(),
    );
    let task_id = TaskId::new(&task).unwrap();
    let original = owner
        .application
        .material_input_group(&task_id, &run, 2)
        .unwrap()
        .unwrap();
    db.execute_batch("DROP TRIGGER fail_revision_result;")
        .unwrap();
    let receipt = tool(
        &mut owner,
        &harness,
        "main",
        3,
        "lab_deliver_revision",
        request,
    );
    assert_eq!(receipt["run_id"], run);
    assert_eq!(
        owner.application.task(&task_id).unwrap().task.runs().len(),
        1
    );
    assert_eq!(
        owner
            .application
            .task(&task_id)
            .unwrap()
            .task
            .authorizations()
            .len(),
        2
    );
    assert_eq!(
        owner
            .application
            .material_input_group(&task_id, &run, 2)
            .unwrap()
            .unwrap(),
        original
    );
}

#[test]
fn superseded_revision_waits_while_paused_and_only_the_current_group_reaches_the_next_turn() {
    let (_fixture, harness, mut owner, task, run) = running(ControlMode::Automatic);
    let task_id = TaskId::new(&task).unwrap();
    let old = owner
        .application
        .material_input_group(&task_id, &run, 1)
        .unwrap()
        .unwrap();
    let session = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    let request = revise(&mut owner, &harness, &task, &run);
    tool(
        &mut owner,
        &harness,
        "main",
        3,
        "lab_deliver_revision",
        request,
    );
    owner
        .write_project_material(
            "plan-3",
            "plan",
            Some(2),
            MaterialDraft {
                title: "Current study plan".into(),
                category: "计划".into(),
                tags: vec![],
                content: MaterialSource::Markdown {
                    text: "plan v3".into(),
                },
                change_note: "Replaces the pending method".into(),
                origin: None,
                inputs: vec![],
            },
        )
        .unwrap();
    user_task_command(
        &mut owner,
        "revise-again",
        &task,
        Command::Revise {
            revision: 2,
            requirements: serde_json::from_value(requirement()).unwrap(),
            reason: "User-approved method supersedes the not-yet-delivered r2".into(),
        },
    );
    let version = owner.application.task(&task_id).unwrap().version;
    owner
        .set_task_materials(
            "choose-r3",
            &task,
            version,
            0,
            vec![MaterialRef {
                material_id: "plan".into(),
                version: "3".into(),
            }],
        )
        .unwrap();
    tool(
        &mut owner,
        &harness,
        "main",
        4,
        "lab_deliver_revision",
        json!({
            "task_id":task,"run_id":run,"expected_version":version.to_string(),"revision":3,
            "reason":"Deliver only the current authorized requirement at the next boundary"
        }),
    );
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
    for revision in [2, 3] {
        let group = owner
            .application
            .material_input_group(&task_id, &run, revision)
            .unwrap()
            .unwrap();
        assert!(group.delivered_turn_id.is_none());
        assert!(group.inputs[0].delivered_turn_id.is_none());
        assert!(group.inputs[0].adopted_turn_id.is_none());
    }
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 4);
    let peer = harness.peer("worker");
    let peer = peer.lock().unwrap();
    assert_eq!(peer.context.as_ref().unwrap().session_id, session);
    assert_eq!(peer.turns.len(), 2);
    let manifest = peer.turns[1]
        .1
        .split("Frozen input materials for requirement revision r3")
        .nth(1)
        .unwrap();
    assert!(manifest.contains("\"version\":\"3\""));
    assert!(!manifest.contains("\"version\":\"2\""));
    let turn = peer.turns[1].0.clone();
    drop(peer);
    tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_adopt_revision",
        json!({"revision":3}),
    );
    failure(
        &mut owner,
        &harness,
        "worker",
        2,
        "lab_material_adopt",
        json!({"inputs":refs("2")}),
    );
    tool(
        &mut owner,
        &harness,
        "worker",
        3,
        "lab_material_adopt",
        json!({"inputs":refs("3")}),
    );
    let superseded = owner
        .application
        .material_input_group(&task_id, &run, 2)
        .unwrap()
        .unwrap();
    assert!(superseded.delivered_turn_id.is_none());
    assert!(!superseded.revision_adopted);
    assert!(superseded.inputs[0].adopted_turn_id.is_none());
    let current = owner
        .application
        .material_input_group(&task_id, &run, 3)
        .unwrap()
        .unwrap();
    assert_eq!(current.delivered_turn_id.as_deref(), Some(turn.as_str()));
    assert_eq!(
        current.inputs[0].adopted_turn_id.as_deref(),
        Some(turn.as_str())
    );
    assert!(current.revision_adopted);
    assert_eq!(
        owner
            .application
            .material_input_group(&task_id, &run, 1)
            .unwrap()
            .unwrap(),
        old
    );
    assert_eq!(
        owner.application.task(&task_id).unwrap().task.runs().len(),
        1
    );
    owner.shutdown().unwrap();
}
