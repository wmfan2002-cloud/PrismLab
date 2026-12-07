//! Production HTTP routing with synthetic, in-memory native channels only.
use super::*;
use prismlab_collaboration::{
    AgentInstance, Availability, ChannelContext, ChannelFactory, CollaborationError, NativeChannel,
};
use prismlab_host::{ChannelEvent, ChannelPermissionDecision, ChannelShutdown, ChannelTurnOutcome};
use prismlab_runtime::process::{ProcessExit, WriteOutcome};
use std::collections::{BTreeMap, VecDeque};

const PROJECT: &str = "/api/v1/projects/test-project";

#[derive(Clone, Default)]
pub(super) struct SyntheticFactory(Arc<Mutex<BTreeMap<String, Arc<Mutex<Peer>>>>>);

struct Peer {
    context: ChannelContext,
    events: VecDeque<ChannelEvent>,
    turns: Vec<String>,
    closed: bool,
}

impl SyntheticFactory {
    fn peer(&self, instance: &str) -> Arc<Mutex<Peer>> {
        self.0
            .lock()
            .unwrap()
            .values()
            .find(|peer| {
                let peer = peer.lock().unwrap();
                !peer.closed && peer.context.instance.instance_id == instance
            })
            .cloned()
            .expect("the synthetic instance has actually started")
    }

    pub(super) fn finish(&self, instance: &str, outcome: ChannelTurnOutcome) {
        let peer = self.peer(instance);
        let mut peer = peer.lock().unwrap();
        let turn_key = peer.turns.last().unwrap().clone();
        peer.events.push_back(ChannelEvent::TurnEnded {
            turn_key,
            outcome,
            usage: None,
        });
    }
}

impl ChannelFactory for SyntheticFactory {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: Some("HTTP fixture; no native executable".into()),
        }
    }

    fn runtime_version(&self, _: &AgentInstance) -> String {
        "synthetic-execution-http".into()
    }

    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        let peer = Arc::new(Mutex::new(Peer {
            context: context.clone(),
            events: VecDeque::from([
                ChannelEvent::InputReady,
                ChannelEvent::Ready {
                    native_session: NativeSessionId::new(format!("native-{}", context.session_id))
                        .unwrap(),
                    resumed: false,
                },
            ]),
            turns: vec![],
            closed: false,
        }));
        self.0
            .lock()
            .unwrap()
            .insert(context.attempt_id.clone(), peer.clone());
        Ok(Box::new(SyntheticChannel(peer)))
    }
}

struct SyntheticChannel(Arc<Mutex<Peer>>);

impl NativeChannel for SyntheticChannel {
    fn ready(&self) -> bool {
        !self.0.lock().unwrap().closed
    }

    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        peer.turns.push(id.into());
        let write_id = peer.turns.len() as u64;
        peer.events.extend([
            ChannelEvent::WriteCompleted {
                write_id,
                turn_key: Some(id.into()),
                outcome: WriteOutcome::Written { bytes: text.len() },
            },
            ChannelEvent::InputAccepted {
                turn_key: id.into(),
                native_turn: None,
            },
            ChannelEvent::TurnStarted {
                turn_key: id.into(),
                native_turn: None,
            },
        ]);
        Ok(write_id)
    }

    fn interrupt(&mut self, id: &str) -> Result<u64, CollaborationError> {
        self.0
            .lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::TurnEnded {
                turn_key: id.into(),
                outcome: ChannelTurnOutcome::Interrupted,
                usage: None,
            });
        Ok(1000)
    }

    fn permission(
        &mut self,
        _: &str,
        _: ChannelPermissionDecision,
    ) -> Result<u64, CollaborationError> {
        Ok(1001)
    }

    fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        let count = limit.min(peer.events.len());
        Ok(peer.events.drain(..count).collect())
    }

    fn shutdown(&mut self) -> Result<ChannelShutdown, CollaborationError> {
        self.0.lock().unwrap().closed = true;
        let exit = ProcessExit {
            success: true,
            code: Some(0),
        };
        Ok(ChannelShutdown {
            events: vec![ChannelEvent::ProcessExited(exit)],
            leader_exit: Some(exit),
            termination_error: None,
            wait_error: None,
            complete: true,
            timed_out: false,
            batch_limit_reached: false,
        })
    }
}

async fn ok(server: &LocalServer, method: &str, path: &str, body: Value) -> Value {
    let (status, value) = request(server, method, path, body).await;
    assert_eq!(status, StatusCode::OK, "{method} {path}: {value}");
    value
}

async fn configure(server: &LocalServer, prefix: &str, mode: &str) {
    for id in ["main", "worker", "backup"] {
        ok(
            server,
            "PUT",
            &format!("{prefix}/instances/{id}"),
            json!({
                "command_id":format!("instance-{id}"),"expected_version":"0",
                "label":id,"runtime":"claude","model":null,
            }),
        )
        .await;
        ok(
            server,
            "PUT",
            &format!("{prefix}/instances/{id}/profile"),
            json!({
                "command_id":format!("profile-{id}"),"expected_version":"1",
                "selection":{"runtime":"claude","source":{"kind":"environment_only"}},
                "consent":{"copy_configuration":false,"copy_file_credentials":false},
            }),
        )
        .await;
    }
    let state = ok(server, "GET", prefix, Value::Null).await;
    let state = ok(
        server,
        "POST",
        &format!("{prefix}/coordinator"),
        json!({
            "command_id":"select","expected_version":state["version"],"instance_id":"main",
            "executor_ids":["worker","backup"],"mode":mode,
        }),
    )
    .await;
    ok(
        server,
        "POST",
        &format!("{prefix}/authorize"),
        json!({
            "command_id":"authorize","expected_version":state["version"],
            "allow_native_config":true,"allow_model_calls":true,"max_turns":20,
        }),
    )
    .await;
}

fn definition(name: &str) -> Value {
    json!({"name":name,"primary_instance_id":"worker","fallback_instance_ids":["backup"],"allow_pre_start_fallback":true})
}

async fn rule(server: &LocalServer, prefix: &str, name: &str) -> Value {
    ok(
        server,
        "PUT",
        &format!("{prefix}/dispatch-rules/evidence"),
        json!({
            "command_id":"rule","expected_version":"0","definition":definition(name),
        }),
    )
    .await
}

async fn create_governed(server: &LocalServer, prefix: &str, task: &str, retries: u32) -> Value {
    let created = ok(
        server,
        "POST",
        &format!("{prefix}/task-records"),
        json!({
            "command_id":format!("create-{task}"),"task_id":task,"requirements":requirements(task),
        }),
    )
    .await;
    let body = json!({
        "command_id":format!("policy-{task}"),"expected_version":created["committed_version"],
        "expected_policy_version":"0","policy":{
            "rule_ref":{"rule_id":"evidence","version":"1"},
            "authorized_retry_limit":retries,"per_run_max_turns":2,
        },
    });
    let path = format!("{prefix}/task-records/{task}/execution-policy");
    let policy = ok(server, "POST", &path, body.clone()).await;
    assert_eq!(ok(server, "POST", &path, body).await, policy);
    policy
}

async fn preview(server: &LocalServer, task: &str, instance: Option<&str>) -> Value {
    let value = ok(
        server,
        "POST",
        &format!("{PROJECT}/task-records/{task}/dispatch-preview"),
        json!({"revision":1,"instance_id":instance}),
    )
    .await;
    assert_eq!(value["status"], "selected", "{value}");
    value
}

fn dispatch_input(command: &str, preview: &Value) -> Value {
    json!({"command_id":command,"expected_version":preview["expected_version"],"revision":1,
        "reason":"Approve exactly this run","expected_selection":preview["selection"]})
}

fn tick(server: &LocalServer) {
    let mut owner = server.state.owned.lock().unwrap();
    for _ in 0..5 {
        owner.tick().unwrap();
    }
}

async fn bridge_tool(
    server: &LocalServer,
    factory: &SyntheticFactory,
    name: &str,
    args: Value,
) -> Value {
    let token = factory
        .peer("main")
        .lock()
        .unwrap()
        .context
        .bridge_token
        .clone();
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/bridge/v1")
                .header("host", server.address.to_string())
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":name,"arguments":args}})
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let value: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(value["result"]["isError"], false, "{value}");
    serde_json::from_str(value["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn execution_policy_http_rules_and_policy_versions_are_isolated_and_cas_checked() {
    let fixture = Fixture::new();
    let server =
        LocalServer::bind_with_channels(fixture.config(), Box::new(SyntheticFactory::default()))
            .await
            .unwrap();
    configure(&server, PROJECT, "automatic").await;
    rule(&server, PROJECT, "Default evidence").await;
    let mut scopes = vec![(PROJECT.to_owned(), "Default evidence".to_owned(), 0)];
    for (name, retries) in [("Team A", 1), ("Team B", 3)] {
        let team = ok(
            &server,
            "POST",
            &format!("{PROJECT}/conversations"),
            json!({"command_id":format!("team-{retries}"),"name":name}),
        )
        .await;
        let prefix = format!(
            "{PROJECT}/conversations/{}",
            team["conversation_id"].as_str().unwrap()
        );
        ok(
            &server,
            "POST",
            &format!("{prefix}/open"),
            json!({"command_id":"open"}),
        )
        .await;
        configure(&server, &prefix, "automatic").await;
        rule(&server, &prefix, name).await;
        scopes.push((prefix, name.into(), retries));
    }
    for (prefix, name, retries) in &scopes {
        let written = create_governed(&server, prefix, "same-task", *retries).await;
        assert_eq!(written["policy"]["version"], "1");
        assert_eq!(written["committed_version"], "2");
        let state = ok(
            &server,
            "GET",
            &format!("{prefix}/task-records/same-task/execution-policy"),
            Value::Null,
        )
        .await;
        assert_eq!(state["policy"]["authorized_retry_limit"], *retries);
        assert_eq!(state["used_retries"], 0);
        assert_eq!(state["remaining_retries"], *retries);
        assert_eq!(written["task"]["execution_policy"], state);
        assert_eq!(written["task"]["governed_authorizations"], json!([]));
        assert_eq!(
            ok(
                &server,
                "GET",
                &format!("{prefix}/dispatch-rules"),
                Value::Null
            )
            .await["items"][0]["definition"]["name"],
            *name
        );
        let body =
            json!({"command_id":"rule","expected_version":"0","definition":definition(name)});
        assert_eq!(
            ok(
                &server,
                "PUT",
                &format!("{prefix}/dispatch-rules/evidence"),
                body.clone()
            )
            .await["version"],
            "1"
        );
        let mut different = body;
        different["definition"]["name"] = json!("Different command content");
        assert_eq!(
            request(
                &server,
                "PUT",
                &format!("{prefix}/dispatch-rules/evidence"),
                different
            )
            .await
            .1["error"]["code"],
            "idempotency_conflict"
        );
        assert_eq!(request(&server, "PUT", &format!("{prefix}/dispatch-rules/evidence"), json!({"command_id":"stale-rule","expected_version":"0","definition":definition(name)})).await.1["error"]["code"], "version_conflict");
        let updated = ok(&server, "PUT", &format!("{prefix}/dispatch-rules/evidence"), json!({"command_id":"update-rule","expected_version":"1","definition":definition("Later rule")})).await;
        assert_eq!(updated["version"], "2");
        assert_eq!(
            ok(
                &server,
                "GET",
                &format!("{prefix}/task-records/same-task/execution-policy"),
                Value::Null
            )
            .await["policy"]["rule_ref"]["version"],
            "1"
        );
        let stale = json!({"command_id":"stale-policy","expected_version":"2","expected_policy_version":"0","policy":{"rule_ref":null,"authorized_retry_limit":0,"per_run_max_turns":null}});
        assert_eq!(
            request(
                &server,
                "POST",
                &format!("{prefix}/task-records/same-task/execution-policy"),
                stale
            )
            .await
            .1["error"]["code"],
            "version_conflict"
        );
    }
    assert_eq!(
        ok(
            &server,
            "GET",
            "/api/v1/tasks/same-task/execution-policy",
            Value::Null
        )
        .await["policy"]["authorized_retry_limit"],
        0
    );
}

#[tokio::test]
async fn execution_policy_http_exact_dispatch_retries_checks_and_budget_match_real_runs() {
    let fixture = Fixture::new();
    let factory = SyntheticFactory::default();
    let server = LocalServer::bind_with_channels(fixture.config(), Box::new(factory.clone()))
        .await
        .unwrap();
    configure(&server, PROJECT, "automatic").await;
    rule(&server, PROJECT, "Evidence").await;
    create_governed(&server, PROJECT, "governed", 0).await;
    let path = format!("{PROJECT}/task-records/governed");
    let first = preview(&server, "governed", None).await;
    assert_eq!(first["selection"]["instance"]["version"], "2");
    assert_eq!(first["selection"]["per_run_max_turns"], 2);
    assert_eq!(first["selection"]["project_max_turns_at_dispatch"], 20);
    let plain = json!({"command_id":"legacy-cannot-bypass","expected_version":"2","revision":1,"instance_id":"worker","reason":"No governance payload"});
    assert_eq!(
        request(&server, "POST", &format!("{path}/dispatch"), plain)
            .await
            .1["error"]["code"],
        "execution_policy_required"
    );
    let mut wrong = dispatch_input("wrong-selection", &first);
    wrong["expected_selection"]["instance"]["version"] = json!("999");
    assert_eq!(
        request(&server, "POST", &format!("{path}/dispatch-by-rule"), wrong)
            .await
            .1["error"]["code"],
        "configuration_changed"
    );
    let body = dispatch_input("first", &first);
    let dispatched = ok(
        &server,
        "POST",
        &format!("{path}/dispatch-by-rule"),
        body.clone(),
    )
    .await;
    assert_eq!(
        ok(&server, "POST", &format!("{path}/dispatch-by-rule"), body).await,
        dispatched
    );
    let run = dispatched["run_id"].as_str().unwrap();
    assert_eq!(
        dispatched["task"]["runs"][0]["reason"],
        json!({"kind":"initial"})
    );
    assert_eq!(
        dispatched["task"]["runs"][0]["dispatch_selection"],
        first["selection"]
    );
    assert_eq!(
        dispatched["task"]["governed_authorizations"][0]["consumed_by"],
        run
    );
    tick(&server);
    let running = ok(&server, "GET", &path, Value::Null).await;
    assert_eq!(running["runs"][0]["admitted_turns"], 1);
    assert_eq!(running["runs"][0]["authorized_turn_limit"], 2);
    assert_eq!(running["runs"][0]["execution_snapshot"], Value::Null);
    let checks = format!("{path}/runs/{run}/side-effect-checks");
    let check_body = |version: &Value, command: &str| json!({"command_id":command,"expected_version":version,"check_id":"effects-1","observed_terminal_state":"failed","conclusion":"safe_to_retry","evidence":["Checked the synthetic output and confirmed the writer stopped"]});
    assert_eq!(
        request(
            &server,
            "POST",
            &checks,
            check_body(&running["version"], "premature")
        )
        .await
        .1["error"]["code"],
        "side_effect_check_required"
    );
    factory.finish("worker", ChannelTurnOutcome::Failed);
    tick(&server);
    let ended = ok(&server, "GET", &path, Value::Null).await;
    assert_eq!(ended["runs"][0]["exit"], "failed");
    let blocked = ok(
        &server,
        "POST",
        &format!("{path}/dispatch-preview"),
        json!({"revision":1}),
    )
    .await;
    assert_eq!(blocked["status"], "needs_check");
    let body = check_body(&ended["version"], "record-check");
    let checked = ok(&server, "POST", &checks, body.clone()).await;
    assert_eq!(ok(&server, "POST", &checks, body).await, checked);
    assert_eq!(checked["check"]["checker"]["role"], "User");
    assert_eq!(checked["check"]["observed_state"]["terminal"], "failed");
    assert_eq!(
        ok(&server, "GET", &checks, Value::Null).await["items"],
        json!([checked["check"].clone()])
    );
    assert_eq!(
        checked["task"]["runs"][0]["side_effect_checks"][0],
        checked["check"]
    );
    let retry_preview = preview(&server, "governed", Some("backup")).await;
    assert_eq!(retry_preview["selection"]["rule_ref"], Value::Null);
    let mut retry_body = dispatch_input("manual-retry", &retry_preview);
    retry_body["side_effect_check_id"] = json!("effects-1");
    let retried = ok(
        &server,
        "POST",
        &format!("{path}/dispatch-by-rule"),
        retry_body.clone(),
    )
    .await;
    assert_ne!(retried["run_id"], run);
    assert_eq!(retried["task"]["runs"][1]["reason"]["kind"], "retry");
    assert_eq!(retried["task"]["runs"][1]["reason"]["after"], run);
    assert_eq!(retried["task"]["runs"][1]["instance_id"], "backup");
    assert_eq!(retried["task"]["execution_policy"]["used_retries"], 1);
    assert_eq!(retried["task"]["execution_policy"]["remaining_retries"], 0);
    assert_eq!(
        retried["task"]["execution_policy"]["policy"]["rule_ref"],
        json!({"rule_id":"evidence","version":"1"})
    );
    assert_eq!(
        ok(
            &server,
            "POST",
            &format!("{path}/dispatch-by-rule"),
            retry_body
        )
        .await,
        retried
    );
    let grant = retried["task"]["governed_authorizations"][1]["authorization_id"]
        .as_str()
        .unwrap();
    assert_eq!(request(&server, "POST", &format!("{path}/authorizations/{grant}/revoke"), json!({"command_id":"revoke-consumed","expected_version":retried["task"]["version"],"reason":"Cannot revoke a consumed grant"})).await.0, StatusCode::CONFLICT);
    server.projects.shutdown().unwrap();
}

#[tokio::test]
async fn execution_policy_http_fine_approval_requires_the_proposed_exact_selection() {
    let fixture = Fixture::new();
    let factory = SyntheticFactory::default();
    let server = LocalServer::bind_with_channels(fixture.config(), Box::new(factory.clone()))
        .await
        .unwrap();
    configure(&server, PROJECT, "fine").await;
    rule(&server, PROJECT, "Fine evidence").await;
    let state = ok(&server, "GET", PROJECT, Value::Null).await;
    ok(&server, "POST", &format!("{PROJECT}/messages"), json!({"command_id":"start-main","expected_version":state["version"],"text":"Propose one task under the approved rule"})).await;
    tick(&server);
    let proposed = bridge_tool(&server, &factory, "lab_dispatch_rule_task", json!({"rule_ref":{"rule_id":"evidence","version":"1"},"requirements":requirements("Fine governed task")})).await;
    let task = proposed["task_id"].as_str().unwrap();
    let approval = proposed["approval_id"].as_str().unwrap();
    let path = format!("{PROJECT}/approvals/{approval}");
    let snapshot = ok(&server, "GET", PROJECT, Value::Null).await;
    let card = &snapshot["pending_approvals"][0];
    assert_eq!(card["allow_available"], true, "{snapshot}");
    assert_eq!(card["dispatch_preview"]["status"], "selected");
    let selected = card["proposed_selection"].clone();
    assert_eq!(selected["mode"], "fine");
    let paused = ok(
        &server,
        "POST",
        &format!("{PROJECT}/control"),
        json!({
            "command_id":"pause-approval","expected_version":snapshot["version"],"action":"pause",
        }),
    )
    .await;
    assert_eq!(paused["pending_approvals"][0]["allow_available"], false);
    assert_eq!(
        paused["pending_approvals"][0]["dispatch_preview"]["status"],
        "common_blocked"
    );
    ok(
        &server,
        "POST",
        &format!("{PROJECT}/control"),
        json!({
            "command_id":"resume-approval","expected_version":paused["version"],"action":"resume",
        }),
    )
    .await;
    let original = json!({"command_id":"old-approval","decision":"allow"});
    assert_eq!(
        request(&server, "POST", &path, original).await.1["error"]["code"],
        "configuration_confirmation_required"
    );
    let mut wrong = selected.clone();
    wrong["instance"]["version"] = json!("999");
    assert_eq!(
        request(
            &server,
            "POST",
            &path,
            json!({"command_id":"wrong-approval","decision":"allow","expected_selection":wrong})
        )
        .await
        .1["error"]["code"],
        "configuration_changed"
    );
    assert_eq!(
        ok(
            &server,
            "GET",
            &format!("{PROJECT}/task-records/{task}"),
            Value::Null
        )
        .await["runs"],
        json!([])
    );
    let body =
        json!({"command_id":"exact-approval","decision":"allow","expected_selection":selected});
    ok(&server, "POST", &path, body.clone()).await;
    ok(&server, "POST", &path, body).await;
    tick(&server);
    let detail = ok(
        &server,
        "GET",
        &format!("{PROJECT}/task-records/{task}"),
        Value::Null,
    )
    .await;
    assert_eq!(detail["runs"].as_array().unwrap().len(), 1);
    assert_eq!(detail["runs"][0]["dispatch_selection"], selected);
    assert_eq!(
        detail["execution_policy"]["policy"]["authorized_retry_limit"],
        0
    );
    assert_eq!(detail["runs"][0]["admitted_turns"], 1);
    assert_eq!(
        detail["runs"][0]["fine_rule_grants"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    server.projects.shutdown().unwrap();
}

#[tokio::test]
async fn execution_policy_http_revoke_preserves_an_unconsumed_frozen_authorization() {
    let fixture = Fixture::new();
    let server =
        LocalServer::bind_with_channels(fixture.config(), Box::new(SyntheticFactory::default()))
            .await
            .unwrap();
    configure(&server, PROJECT, "automatic").await;
    rule(&server, PROJECT, "Evidence").await;
    create_governed(&server, PROJECT, "frozen", 0).await;
    let path = format!("{PROJECT}/task-records/frozen");
    let selection = preview(&server, "frozen", None).await;
    let db = rusqlite::Connection::open(fixture.root.join("private/lab.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_governed_dispatch BEFORE INSERT ON commands WHEN NEW.id='user-governed-dispatch-freeze-dispatch' BEGIN SELECT RAISE(ABORT,'synthetic dispatch failure'); END;").unwrap();
    let body = dispatch_input("freeze", &selection);
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{path}/dispatch-by-rule"),
            body.clone()
        )
        .await
        .0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    db.execute_batch("DROP TRIGGER fail_governed_dispatch")
        .unwrap();
    drop(db);
    let frozen = ok(&server, "GET", &path, Value::Null).await;
    assert_eq!(frozen["runs"], json!([]));
    let grant = &frozen["governed_authorizations"][0];
    assert_eq!(grant["selection"], selection["selection"]);
    assert_eq!(grant["consumed_by"], Value::Null);
    assert_eq!(grant["revoked"], Value::Null);
    let authorization = grant["authorization_id"].as_str().unwrap();
    let revoke_path = format!("{path}/authorizations/{authorization}/revoke");
    let revoke = json!({"command_id":"withdraw-frozen","expected_version":frozen["version"],"reason":"Storage failed; withdraw before choosing a new run"});
    let revoked = ok(&server, "POST", &revoke_path, revoke.clone()).await;
    assert_eq!(ok(&server, "POST", &revoke_path, revoke).await, revoked);
    assert_eq!(
        revoked["task"]["governed_authorizations"][0]["revoked"]["command_id"],
        "withdraw-frozen"
    );
    assert_eq!(
        revoked["task"]["current_revision"],
        frozen["current_revision"]
    );
    assert_eq!(
        request(&server, "POST", &format!("{path}/dispatch-by-rule"), body)
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(preview(&server, "frozen", None).await["status"], "selected");
}

#[tokio::test]
async fn execution_policy_http_old_no_policy_dispatch_and_live_revision_stay_usable() {
    let fixture = Fixture::new();
    let factory = SyntheticFactory::default();
    let server = LocalServer::bind_with_channels(fixture.config(), Box::new(factory.clone()))
        .await
        .unwrap();
    configure(&server, PROJECT, "automatic").await;
    let created = create_task(&server, "legacy", "Existing direct task").await;
    assert_eq!(
        created["task"]["execution_policy"],
        json!({"policy":null,"used_retries":0,"remaining_retries":0})
    );
    let dispatched = ok(&server, "POST", "/api/v1/tasks/legacy/dispatch", json!({"command_id":"direct","expected_version":"1","revision":1,"instance_id":"worker","reason":"Keep the original contract"})).await;
    assert_eq!(
        dispatched["task"]["runs"][0]["dispatch_selection"],
        Value::Null
    );
    assert_eq!(dispatched["task"]["governed_authorizations"], json!([]));
    tick(&server);
    let detail = ok(&server, "GET", "/api/v1/tasks/legacy", Value::Null).await;
    let revised = ok(&server, "POST", "/api/v1/tasks/legacy/commands", json!({"command_id":"revise","expected_version":detail["version"],"action":{"type":"revise","expected_revision":1,"reason":"Supplement current work","requirements":requirements("Revised direct task")}})).await;
    let delivered = ok(&server, "POST", "/api/v1/tasks/legacy/revision-delivery", json!({"command_id":"continue","expected_version":revised["committed_version"],"revision":2,"run_id":dispatched["run_id"],"reason":"Same run, new revision"})).await;
    assert_eq!(delivered["task"]["runs"].as_array().unwrap().len(), 1);
    assert_eq!(
        delivered["task"]["runs"][0]["pending_revision_authorizations"],
        json!([2])
    );
    assert_eq!(delivered["task"]["execution_policy"]["used_retries"], 0);
    server.projects.shutdown().unwrap();
}

#[tokio::test]
async fn execution_policy_http_governed_live_revision_uses_the_original_same_run_entry() {
    let fixture = Fixture::new();
    let server =
        LocalServer::bind_with_channels(fixture.config(), Box::new(SyntheticFactory::default()))
            .await
            .unwrap();
    configure(&server, PROJECT, "automatic").await;
    rule(&server, PROJECT, "Evidence").await;
    create_governed(&server, PROJECT, "live-governed", 0).await;
    let path = format!("{PROJECT}/task-records/live-governed");
    let selected = preview(&server, "live-governed", None).await;
    let dispatched = ok(
        &server,
        "POST",
        &format!("{path}/dispatch-by-rule"),
        dispatch_input("live", &selected),
    )
    .await;
    tick(&server);
    let current = ok(&server, "GET", &path, Value::Null).await;
    let revised = ok(
        &server,
        "POST",
        &format!("{path}/commands"),
        json!({
            "command_id":"revise-live","expected_version":current["version"],"action":{
                "type":"revise","expected_revision":1,"reason":"Add detail within this run",
                "requirements":requirements("Supplemented governed task"),
            },
        }),
    )
    .await;
    let delivered = ok(
        &server,
        "POST",
        &format!("{path}/revision-delivery"),
        json!({
            "command_id":"deliver-live","expected_version":revised["committed_version"],
            "revision":2,"run_id":dispatched["run_id"],"reason":"Use the original live run",
        }),
    )
    .await;
    assert_eq!(delivered["run_id"], dispatched["run_id"]);
    assert_eq!(delivered["task"]["runs"].as_array().unwrap().len(), 1);
    assert_eq!(
        delivered["task"]["runs"][0]["dispatch_selection"],
        selected["selection"]
    );
    assert_eq!(
        delivered["task"]["runs"][0]["pending_revision_authorizations"],
        json!([2])
    );
    assert_eq!(delivered["task"]["execution_policy"]["used_retries"], 0);
    assert_eq!(
        delivered["task"]["governed_authorizations"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    server.projects.shutdown().unwrap();
}

#[tokio::test]
async fn execution_policy_http_rejects_forged_authority_facts_and_nondecimal_versions() {
    let fixture = Fixture::new();
    let server =
        LocalServer::bind_with_channels(fixture.config(), Box::new(SyntheticFactory::default()))
            .await
            .unwrap();
    configure(&server, PROJECT, "automatic").await;
    rule(&server, PROJECT, "Evidence").await;
    create_governed(&server, PROJECT, "guarded", 0).await;
    let path = format!("{PROJECT}/task-records/guarded");
    let selected = preview(&server, "guarded", None).await;
    for version in [
        json!(1),
        json!("01"),
        json!("+1"),
        json!("18446744073709551616"),
    ] {
        let mut body = dispatch_input("invalid-version", &selected);
        body["expected_version"] = version.clone();
        assert_eq!(
            request(&server, "POST", &format!("{path}/dispatch-by-rule"), body)
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(request(&server, "PUT", &format!("{PROJECT}/dispatch-rules/new"), json!({"command_id":"bad-rule-version","expected_version":version,"definition":definition("Bad")})).await.0, StatusCode::BAD_REQUEST);
    }
    for (suffix, mut body, field, value) in [
        (
            "/dispatch-preview",
            json!({"revision":1}),
            "actor",
            json!("User"),
        ),
        (
            "/dispatch-by-rule",
            dispatch_input("forged", &selected),
            "human_confirmed",
            json!(true),
        ),
        (
            "/execution-policy",
            json!({"command_id":"forged-policy","expected_version":"2","expected_policy_version":"1","policy":{"rule_ref":null,"authorized_retry_limit":1,"per_run_max_turns":1}}),
            "actor",
            json!({"role":"User"}),
        ),
        (
            "/runs/foreign/side-effect-checks",
            json!({"command_id":"forged-check","expected_version":"2","check_id":"check","observed_terminal_state":"failed","conclusion":"safe_to_retry","evidence":["claimed"]}),
            "checker",
            json!({"role":"User"}),
        ),
    ] {
        body[field] = value;
        assert_eq!(
            request(&server, "POST", &format!("{path}{suffix}"), body)
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{path}/dispatch-preview"),
            json!({"revision":0})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{path}/runs/foreign/side-effect-checks"),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let mut bad_selection = dispatch_input("selection-version", &selected);
    bad_selection["expected_selection"]["policy_version"] = json!("01");
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{path}/dispatch-by-rule"),
            bad_selection
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ok(&server, "GET", &path, Value::Null).await["runs"],
        json!([])
    );
}
