use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn call(project: &LiveProject, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let address = project
        .endpoint
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let router =
        crate::projects::routes(project.projects.clone()).layer(middleware::from_fn_with_state(
            Security {
                host: address.into(),
                origin: format!("http://{address}"),
                token: Arc::new(UI_TOKEN.into()),
            },
            crate::security::protect,
        ));
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", address)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {UI_TOKEN}"))
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn note(project: &LiveProject, prefix: &str, id: &str, text: &str) {
    let (status, value) = call(project, "POST", &format!("{prefix}/materials"), json!({"command_id":format!("note-{id}"),"material_id":id,"title":"Evidence source","category":"evidence","tags":[],"content":{"kind":"markdown","text":text},"change_note":"Initial","origin":null,"inputs":[]})).await;
    assert_eq!(status, StatusCode::OK, "{value}");
}
fn request(id: u32) -> Value {
    tool(
        json!(id),
        "lab_material_excerpt",
        json!({"material_id":"source","version":"1","range":{"start_line":2,"end_line":2}}),
    )
}
async fn pause(project: &LiveProject, prefix: &str) {
    let version = project
        .state
        .owned
        .lock()
        .unwrap()
        .state()
        .unwrap()
        .version
        .to_string();
    let (status, value) = call(
        project,
        "POST",
        &format!("{prefix}/control"),
        json!({"command_id":"pause-evidence","expected_version":version,"action":"pause"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
}
fn payload(value: &Value) -> Value {
    serde_json::from_str(value["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn use_production_pdf_helper(project: &LiveProject) {
    let program = bridge_binary().with_file_name(if cfg!(windows) {
        "prismlab-web.exe"
    } else {
        "prismlab-web"
    });
    assert!(
        program.is_file(),
        "build prismlab-web before PDF route tests"
    );
    *project.state.pdf_helper_override.lock().unwrap() =
        Some(crate::pdf_evidence::PdfHelper::from_executable(program));
}

async fn pdf_note(fixture: &Fixture, project: &LiveProject, prefix: &str) {
    use lopdf::{Document, Stream, dictionary};
    let mut pdf = Document::with_version("1.5");
    let pages_id = pdf.new_object_id();
    let font =
        pdf.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let resources = pdf.add_object(dictionary! {"Font"=>dictionary! {"F1"=>font}});
    let mut pages = Vec::new();
    for text in ["first physical page", "second physical page"] {
        let content = pdf.add_object(Stream::new(
            dictionary! {},
            format!("BT /F1 12 Tf 50 700 Td ({text}) Tj ET").into_bytes(),
        ));
        let page = pdf.add_object(dictionary! {"Type"=>"Page","Parent"=>pages_id,"Contents"=>content,"Resources"=>resources,"MediaBox"=>vec![0.into(),0.into(),600.into(),800.into()]});
        pages.push(page.into());
    }
    pdf.objects.insert(
        pages_id,
        dictionary! {"Type"=>"Pages","Kids"=>pages,"Count"=>2}.into(),
    );
    let catalog = pdf.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages_id});
    pdf.trailer.set("Root", catalog);
    pdf.save(fixture.root.join("workspace/source.pdf")).unwrap();
    let (status, value) = call(project, "POST", &format!("{prefix}/materials"), json!({"command_id":"capture-pdf","material_id":"paper","title":"PDF evidence","category":"evidence","tags":[],"content":{"kind":"workspace_file","path":"source.pdf"},"change_note":"Initial","origin":null,"inputs":[]})).await;
    assert_eq!(status, StatusCode::OK, "{value}");
}

fn pdf_request(id: u32, page: u32) -> Value {
    tool(
        json!(id),
        "lab_material_pdf_excerpt",
        json!({"material_id":"paper","version":"1","page":page}),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_pdf_real_bridge_prepares_exact_page_once_and_rechecks_control() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-pdf").await;
    let prefix = "/api/v1/projects/evidence-pdf";
    use_production_pdf_helper(&project);
    pdf_note(&fixture, &project, prefix).await;
    let responses = project
        .bridge(
            "main",
            vec![pdf_request(1, 2), pdf_request(1, 2), pdf_request(2, 3)],
        )
        .await;
    let first = result(&responses[0]);
    assert_eq!(first, result(&responses[1]));
    assert_eq!(first["status"], "result_prepared");
    assert_eq!(first["transport"], "unknown");
    assert_eq!(
        first["excerpt"]["text"].as_str().unwrap().trim(),
        "second physical page"
    );
    assert_eq!(
        first["excerpt"]["reference"]["location"]["kind"],
        "pdf_page_text"
    );
    assert_eq!(first["excerpt"]["reference"]["location"]["page"], 2);
    assert_eq!(first["excerpt"]["total_pages"], 2);
    assert_eq!(payload(&responses[2])["code"], "invalid_pdf_page");
    assert_eq!(responses[2]["result"]["isError"], true);
    let history = project
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .material_evidence(Default::default())
        .unwrap();
    assert_eq!(history.items.len(), 1);
    assert_eq!(
        serde_json::to_value(&history.items[0].fact.reference).unwrap(),
        first["excerpt"]["reference"]
    );
    assert!(
        !serde_json::to_string(&history)
            .unwrap()
            .contains("second physical page")
    );
    pause(&project, prefix).await;
    let denied = project.bridge("main", vec![pdf_request(1, 2)]).await;
    assert_eq!(payload(&denied[0])["code"], "invalid_transition");
    let (status, read) = call(
        &project,
        "POST",
        &format!("{prefix}/materials/paper/pdf-excerpt"),
        json!({"version":"1","page":1}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["text"].as_str().unwrap().trim(), "first physical page");
    assert_eq!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .material_evidence(Default::default())
            .unwrap()
            .items
            .len(),
        1
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_pdf_late_preparation_is_rejected_after_pause() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-pdf-late").await;
    let prefix = "/api/v1/projects/evidence-pdf-late";
    use_production_pdf_helper(&project);
    pdf_note(&fixture, &project, prefix).await;
    let context = project.factory.context("main");
    let preparation = project
        .state
        .owned
        .lock()
        .unwrap()
        .prepare_bridge(&context.bridge_token, pdf_request(1, 2))
        .unwrap();
    let prismlab_collaboration::BridgePreparation::Pdf(preparation) = preparation else {
        panic!("expected PDF host preparation");
    };
    let helper = project.state.pdf_helper().unwrap();
    let prepared = preparation
        .prepare(|owner, bytes, request| async move {
            helper
                .excerpt(
                    owner,
                    bytes,
                    request,
                    crate::pdf_evidence::PdfCancellation::default(),
                )
                .await
                .map_err(|error| error.code())
        })
        .await;
    pause(&project, prefix).await;
    let denied = project
        .state
        .owned
        .lock()
        .unwrap()
        .finish_material_tool(prepared)
        .unwrap();
    assert_eq!(payload(&denied)["code"], "invalid_transition");
    assert!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .material_evidence(Default::default())
            .unwrap()
            .items
            .is_empty()
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_real_bridge_records_once_and_checks_pause_before_cached_results() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-cache").await;
    let prefix = "/api/v1/projects/evidence-cache";
    note(&project, prefix, "source", "标题\r\n第二行🧪\r\n尾行").await;
    let responses = project.bridge("main", vec![request(1), request(1)]).await;
    let first = result(&responses[0]);
    assert_eq!(first, result(&responses[1]));
    assert_eq!(first["status"], "result_prepared");
    assert_eq!(first["transport"], "unknown");
    assert_eq!(first["excerpt"]["text"], "第二行🧪\r\n");
    let (status, history) = call(
        &project,
        "GET",
        &format!("{prefix}/materials/evidence"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history["items"].as_array().unwrap().len(), 1);
    assert_eq!(history["items"][0]["evidence_id"], first["evidence_id"]);
    assert_eq!(history["items"][0]["transport"], "unknown");
    pause(&project, prefix).await;
    let denied = project.bridge("main", vec![request(1)]).await;
    assert_eq!(denied[0]["result"]["isError"], true);
    assert_eq!(payload(&denied[0])["code"], "invalid_transition");
    let (status, read) = call(
        &project,
        "POST",
        &format!("{prefix}/materials/source/excerpt"),
        json!({"version":"1","range":{"start_line":1,"end_line":1}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["text"], "标题\r\n");
    assert_eq!(
        call(
            &project,
            "GET",
            &format!("{prefix}/materials/evidence"),
            Value::Null
        )
        .await
        .1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    project.close().await;
    let reopened = prismlab_collaboration::ConversationStore::open(
        &fixture.root.join("private/collaboration.sqlite"),
        "evidence-cache",
    )
    .unwrap();
    assert_eq!(
        reopened
            .material_evidence(Default::default())
            .unwrap()
            .items
            .len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_preparation_releases_controller_lock_and_rejects_late_paused_result() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-late").await;
    let prefix = "/api/v1/projects/evidence-late";
    note(&project, prefix, "source", "head\nsource line\n").await;
    let gate = Arc::new((std::sync::Barrier::new(2), std::sync::Barrier::new(2)));
    *project.state.evidence_gate.lock().unwrap() = Some(gate.clone());
    let endpoint = project.endpoint.clone();
    let token = project.factory.context("main").bridge_token;
    let read = tokio::spawn(async move { run_bridge(&endpoint, &token, vec![request(1)]).await });
    let entered = gate.clone();
    tokio::task::spawn_blocking(move || entered.0.wait())
        .await
        .unwrap();
    // This must finish while the preparation thread is still gated.
    let paused = tokio::time::timeout(Duration::from_secs(3), pause(&project, prefix)).await;
    gate.1.wait();
    paused.expect("pause must not wait for material IO");
    let response = read.await.unwrap();
    assert_eq!(response[0]["result"]["isError"], true);
    assert_eq!(payload(&response[0])["code"], "invalid_transition");
    assert!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .material_evidence(Default::default())
            .unwrap()
            .items
            .is_empty()
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_result_and_source_fact_roll_back_together_and_retry_exact_call() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-atomic").await;
    let prefix = "/api/v1/projects/evidence-atomic";
    note(&project, prefix, "source", "head\nsource line\n").await;
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    for (id, trigger) in [
        (
            1,
            "CREATE TRIGGER fail_evidence BEFORE INSERT ON material_evidence BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        ),
        (
            2,
            "CREATE TRIGGER fail_evidence BEFORE UPDATE OF result ON tool_calls WHEN NEW.result IS NOT NULL BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        ),
    ] {
        db.execute_batch(trigger).unwrap();
        let response = project.bridge("main", vec![request(id)]).await;
        assert_eq!(response[0]["result"]["isError"], true);
        let completed: i64 = db
            .query_row("SELECT count(*) FROM material_evidence", [], |r| r.get(0))
            .unwrap();
        assert_eq!(completed, i64::from(id - 1));
        let incomplete: i64 = db
            .query_row(
                "SELECT count(*) FROM tool_calls WHERE result IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(incomplete >= 1);
        db.execute_batch("DROP TRIGGER fail_evidence;").unwrap();
        let repaired = project.bridge("main", vec![request(id), request(id)]).await;
        assert_eq!(result(&repaired[0]), result(&repaired[1]));
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM material_evidence", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    let mut changed = request(1);
    changed["params"]["arguments"]["range"]["start_line"] = json!(1);
    let conflict = project.bridge("main", vec![changed]).await;
    assert_eq!(payload(&conflict[0])["code"], "idempotency_conflict");
    let history_path = format!("{prefix}/materials/evidence?material_id=source&version=1&limit=1");
    let (status, page) = call(&project, "GET", &history_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let after = page["next_after"].as_str().unwrap();
    let (_, next) = call(
        &project,
        "GET",
        &format!("{history_path}&after={after}"),
        Value::Null,
    )
    .await;
    assert_eq!(next["items"].as_array().unwrap().len(), 1);
    assert_ne!(
        page["items"][0]["evidence_id"],
        next["items"][0]["evidence_id"]
    );
    assert!(next["next_after"].is_null());
    for query in [
        "material_id=other&version=1",
        "material_id=source&version=2",
    ] {
        let (status, empty) = call(
            &project,
            "GET",
            &format!("{prefix}/materials/evidence?{query}"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{empty}");
        assert!(empty["items"].as_array().unwrap().is_empty());
    }
    assert_eq!(
        call(
            &project,
            "GET",
            &format!("{prefix}/materials/evidence?version=1"),
            Value::Null
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    drop(db);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_user_requires_exact_version_and_rejects_cross_owner_cursor() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-owner").await;
    let prefix = "/api/v1/projects/evidence-owner";
    note(&project, prefix, "source", &"🧪".repeat(5000)).await;
    let path = format!("{prefix}/materials/source/excerpt");
    assert_eq!(
        call(&project, "POST", &path, json!({"range":{"start_line":1}}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (status, read) = call(
        &project,
        "POST",
        &path,
        json!({"version":"1","range":{"start_line":1}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(read["next_cursor"].is_object());
    let mut cursor = read["next_cursor"].clone();
    cursor["owner"]["conversation_id"] = json!("other");
    let invalid = call(
        &project,
        "POST",
        &path,
        json!({"version":"1","range":{"start_line":1},"cursor":cursor}),
    )
    .await;
    assert_eq!(invalid.0, StatusCode::BAD_REQUEST);
    assert_eq!(invalid.1["error"]["code"], "invalid_excerpt_cursor");
    assert_eq!(
        call(
            &project,
            "GET",
            &format!("{prefix}/materials/evidence?after=01"),
            Value::Null
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &project,
            "GET",
            &format!("{prefix}/materials/evidence?limit=101"),
            Value::Null
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .material_evidence(Default::default())
            .unwrap()
            .items
            .is_empty()
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_prepared_for_ended_turn_or_another_store_is_not_published() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-ended").await;
    let prefix = "/api/v1/projects/evidence-ended";
    note(&project, prefix, "source", "head\nline\n").await;
    let context = project.factory.context("main");
    let preparation = project
        .state
        .owned
        .lock()
        .unwrap()
        .prepare_bridge(&context.bridge_token, request(1))
        .unwrap();
    let prismlab_collaboration::BridgePreparation::Material(preparation) = preparation else {
        panic!("expected IO plan")
    };
    let prepared = preparation.prepare();
    project.factory.finish("main");
    project.tick();
    let denied = project
        .state
        .owned
        .lock()
        .unwrap()
        .finish_material_tool(prepared)
        .unwrap();
    assert_eq!(denied["result"]["isError"], true);
    assert!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .material_evidence(Default::default())
            .unwrap()
            .items
            .is_empty()
    );
    let identity = project
        .state
        .owned
        .lock()
        .unwrap()
        .material_evidence_plan("source", "1")
        .unwrap()
        .identity();
    let other_fixture = Fixture::new();
    // Identical public owner IDs still cannot publish through another store.
    let other = LiveProject::start(&other_fixture, "evidence-ended").await;
    assert!(
        other
            .state
            .owned
            .lock()
            .unwrap()
            .confirm_material_read(&identity)
            .is_err()
    );
    other.close().await;
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_current_authorized_turn_can_read_at_budget_limit_but_revocation_blocks_publish() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-budget").await;
    note(
        &project,
        "/api/v1/projects/evidence-budget",
        "source",
        "head\nline\n",
    )
    .await;
    {
        let mut owner = project.state.owned.lock().unwrap();
        let state = owner.state().unwrap();
        owner
            .authorize(
                "turn-budget",
                state.version,
                true,
                true,
                state.authorization.used_turns,
            )
            .unwrap();
    }
    let accepted = project.bridge("main", vec![request(1)]).await;
    assert_eq!(result(&accepted[0])["status"], "result_prepared");
    let context = project.factory.context("main");
    let pending = project
        .state
        .owned
        .lock()
        .unwrap()
        .prepare_bridge(&context.bridge_token, request(2))
        .unwrap();
    let prismlab_collaboration::BridgePreparation::Material(pending) = pending else {
        panic!("expected text preparation")
    };
    let pending = pending.prepare();
    {
        let mut owner = project.state.owned.lock().unwrap();
        let state = owner.state().unwrap();
        owner
            .authorize(
                "revoke-evidence",
                state.version,
                true,
                false,
                state.authorization.used_turns,
            )
            .unwrap();
    }
    let denied = project
        .state
        .owned
        .lock()
        .unwrap()
        .finish_material_tool(pending)
        .unwrap();
    assert_eq!(payload(&denied)["code"], "authorization_required");
    let cached = project.bridge("main", vec![request(1)]).await;
    assert_eq!(payload(&cached[0])["code"], "authorization_required");
    assert_eq!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .material_evidence(Default::default())
            .unwrap()
            .items
            .len(),
        1
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_worker_revision_and_scoped_stop_reject_cached_and_late_results() {
    for action in ["revision", "scoped-stop"] {
        let fixture = Fixture::new();
        let project_id = format!("evidence-{action}");
        let project = LiveProject::start(&fixture, &project_id).await;
        let prefix = format!("/api/v1/projects/{project_id}");
        note(&project, &prefix, "source", "head\nline\n").await;
        let assigned = project
            .bridge(
                "main",
                vec![tool(
                    json!(100),
                    "lab_dispatch",
                    json!({"instance_id":"worker","requirements":requirement("read source")}),
                )],
            )
            .await;
        let assigned = result(&assigned[0]);
        project.tick();
        let accepted = project.bridge("worker", vec![request(1)]).await;
        let accepted = result(&accepted[0]);
        let context = project.factory.context("worker");
        let pending = project
            .state
            .owned
            .lock()
            .unwrap()
            .prepare_bridge(&context.bridge_token, request(2))
            .unwrap();
        let prismlab_collaboration::BridgePreparation::Material(pending) = pending else {
            panic!("expected worker text preparation")
        };
        let pending = pending.prepare();
        if action == "revision" {
            let base = format!(
                "{prefix}/task-records/{}",
                assigned["task_id"].as_str().unwrap()
            );
            let (status, detail) = call(&project, "GET", &base, Value::Null).await;
            assert_eq!(status, StatusCode::OK, "{detail}");
            let (status, revised) = call(&project, "POST", &format!("{base}/commands"), json!({"command_id":"revise-evidence","expected_version":detail["version"],"action":{"type":"revise","expected_revision":1,"reason":"Use a new requirement","requirements":requirement("revised request")}})).await;
            assert_eq!(status, StatusCode::OK, "{revised}");
        } else {
            let version = project
                .state
                .owned
                .lock()
                .unwrap()
                .state()
                .unwrap()
                .version
                .to_string();
            let (status, stopped) = call(&project, "POST", &format!("{prefix}/control"), json!({"command_id":"stop-reader","expected_version":version,"action":"stop","scope":{"kind":"run","task_id":assigned["task_id"],"run_id":assigned["run_id"]}})).await;
            assert_eq!(status, StatusCode::OK, "{stopped}");
            assert_eq!(
                project.state.owned.lock().unwrap().state().unwrap().control,
                LabControl::Active
            );
        }
        let denied = project
            .state
            .owned
            .lock()
            .unwrap()
            .finish_material_tool(pending)
            .unwrap();
        assert_eq!(denied["result"]["isError"], true, "{action}: {denied}");
        let cached = project
            .state
            .owned
            .lock()
            .unwrap()
            .prepare_bridge(&context.bridge_token, request(1))
            .unwrap();
        let prismlab_collaboration::BridgePreparation::Immediate(Some(cached)) = cached else {
            panic!("invalidated caller must not get new preparation")
        };
        assert_eq!(cached["result"]["isError"], true, "{action}: {cached}");
        let history = project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .material_evidence(prismlab_collaboration::MaterialEvidenceQuery {
                task_id: assigned["task_id"].as_str().map(str::to_owned),
                run_id: assigned["run_id"].as_str().map(str::to_owned),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(history.items.len(), 1);
        assert_eq!(history.items[0].fact.evidence_id, accepted["evidence_id"]);
        assert_eq!(history.items[0].fact.revision, Some(1));
        project.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_prepare_capacity_is_separate_and_permit_outlives_cancelled_waiter() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-slots").await;
    let prefix = "/api/v1/projects/evidence-slots";
    note(&project, prefix, "source", "head\nline\n").await;
    let gate = Arc::new((std::sync::Barrier::new(2), std::sync::Barrier::new(2)));
    *project.state.evidence_gate.lock().unwrap() = Some(gate.clone());
    let state = project.state.clone();
    let waiting = tokio::spawn(async move { state.prepare_evidence(|| Ok(())).await });
    let entered = gate.clone();
    tokio::task::spawn_blocking(move || entered.0.wait())
        .await
        .unwrap();
    waiting.abort();
    assert_eq!(project.state.evidence_slots.available_permits(), 1);
    let remaining = project
        .state
        .evidence_slots
        .clone()
        .try_acquire_owned()
        .unwrap();
    let busy = call(
        &project,
        "POST",
        &format!("{prefix}/materials/source/excerpt"),
        json!({"version":"1","range":{"start_line":1}}),
    )
    .await;
    assert_eq!(busy.0, StatusCode::SERVICE_UNAVAILABLE);
    pause(&project, prefix).await;
    gate.1.wait();
    drop(remaining);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_cache_retains_prepared_fact_but_new_call_rechecks_missing_file() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-file").await;
    let prefix = "/api/v1/projects/evidence-file";
    fs::write(
        fixture.root.join("workspace/source.txt"),
        "head\nfile evidence\n",
    )
    .unwrap();
    let (status,value)=call(&project,"POST",&format!("{prefix}/materials"),json!({"command_id":"file","material_id":"source","title":"Captured text","category":"evidence","tags":[],"content":{"kind":"workspace_file","path":"source.txt"},"change_note":"Initial","origin":null,"inputs":[]})).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let first = project.bridge("main", vec![request(1)]).await;
    let prepared = result(&first[0]);
    let file = project
        .state
        .owned
        .lock()
        .unwrap()
        .application
        .material_snapshot_file("source", "1")
        .unwrap()
        .unwrap();
    fs::remove_file(fixture.root.join("private/material-content").join(file)).unwrap();
    let next = project.bridge("main", vec![request(1), request(2)]).await;
    assert_eq!(prepared, result(&next[0]));
    assert_eq!(next[1]["result"]["isError"], true);
    assert_eq!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .material_evidence(Default::default())
            .unwrap()
            .items
            .len(),
        1
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_legacy_file_still_previews_but_cannot_claim_capture_integrity() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-legacy").await;
    let prefix = "/api/v1/projects/evidence-legacy";
    fs::write(
        fixture.root.join("workspace/source.txt"),
        "head\nfile evidence\n",
    )
    .unwrap();
    assert_eq!(call(&project,"POST",&format!("{prefix}/materials"),json!({"command_id":"file","material_id":"source","title":"Captured text","category":"evidence","tags":[],"content":{"kind":"workspace_file","path":"source.txt"},"change_note":"Initial","origin":null,"inputs":[]})).await.0,StatusCode::OK);
    let db = rusqlite::Connection::open(project.state.owned.lock().unwrap().lease.database_path())
        .unwrap();
    db.execute_batch("UPDATE material_versions SET record=json_remove(record,'$.captured_digest')")
        .unwrap();
    let (status, read) = call(
        &project,
        "POST",
        &format!("{prefix}/materials/source/excerpt"),
        json!({"version":"1","range":{"start_line":1}}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(read["error"]["code"], "capture_digest_unavailable");
    assert!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .material_content("source", "1")
            .unwrap()
            .file
            .is_some()
    );
    let rejected = project.bridge("main", vec![request(1)]).await;
    assert_eq!(rejected[0]["result"]["isError"], true);
    assert_eq!(payload(&rejected[0])["code"], "capture_digest_unavailable");
    drop(db);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_same_material_id_in_another_conversation_keeps_its_owner() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-scopes").await;
    let prefix = "/api/v1/projects/evidence-scopes";
    note(&project, prefix, "source", "main source").await;
    let (status, created) = call(
        &project,
        "POST",
        &format!("{prefix}/conversations"),
        json!({"command_id":"new-team","name":"Other"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let id = created["conversation_id"].as_str().unwrap();
    let scoped = format!("{prefix}/conversations/{id}");
    assert_eq!(
        call(
            &project,
            "POST",
            &format!("{scoped}/open"),
            json!({"command_id":"open-team"})
        )
        .await
        .0,
        StatusCode::OK
    );
    note(&project, &scoped, "source", "other source").await;
    let read = |prefix: &str| format!("{prefix}/materials/source/excerpt");
    let body = json!({"version":"1","range":{"start_line":1}});
    let main = call(&project, "POST", &read(prefix), body.clone()).await.1;
    let other = call(&project, "POST", &read(&scoped), body).await.1;
    assert_eq!(main["text"], "main source");
    assert_eq!(other["text"], "other source");
    assert_eq!(main["reference"]["owner"]["conversation_id"], "default");
    assert_eq!(other["reference"]["owner"]["conversation_id"], id);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn evidence_concurrent_same_call_commits_one_fact_and_final_wire_is_bounded() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "evidence-concurrent").await;
    let prefix = "/api/v1/projects/evidence-concurrent";
    note(
        &project,
        prefix,
        "source",
        &format!("head\n{}", "\"\\\u{1}".repeat(1_500)),
    )
    .await;
    let context = project.factory.context("main");
    let mut preparations = Vec::new();
    for _ in 0..2 {
        let prepared = project
            .state
            .owned
            .lock()
            .unwrap()
            .prepare_bridge(&context.bridge_token, request(1))
            .unwrap();
        let prismlab_collaboration::BridgePreparation::Material(prepared) = prepared else {
            panic!("expected pending preparation")
        };
        preparations.push(prepared.prepare());
    }
    let one = project
        .state
        .owned
        .lock()
        .unwrap()
        .finish_material_tool(preparations.remove(0))
        .unwrap();
    let two = project
        .state
        .owned
        .lock()
        .unwrap()
        .finish_material_tool(preparations.remove(0))
        .unwrap();
    assert_eq!(one, two);
    assert!(
        serde_json::to_vec(&one).unwrap().len() <= prismlab_collaboration::MAX_EXCERPT_WIRE_BYTES
    );
    let history = project
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .material_evidence(prismlab_collaboration::MaterialEvidenceQuery {
            attempt_id: Some(context.attempt_id),
            limit: Some(1),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(history.items.len(), 1);
    assert!(history.next_after.is_none());
    let missing = project
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .material_evidence(prismlab_collaboration::MaterialEvidenceQuery {
            task_id: Some("absent".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(missing.items.is_empty());
    project.close().await;
}
