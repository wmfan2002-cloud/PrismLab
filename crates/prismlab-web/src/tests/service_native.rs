use super::*;
use crate::server::AppState;
use prismlab_collaboration::{
    AgentInstance, AgentRuntime, Availability, ChannelContext, ChannelFactory, CollaborationError,
    ControlMode, NativeChannel,
};
use prismlab_domain::{NativeSessionId, ProjectId};
use prismlab_host::{
    ChannelEvent, ChannelPermissionDecision, ChannelShutdown, ChannelTurnOutcome, WorkspaceLease,
};
use prismlab_runtime::process::{ProcessExit, WriteOutcome};
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[test]
fn descendant_binding_report_uses_stable_codes_only() {
    use prismlab_runtime::process::DescendantBindingError;
    let report = |status| serde_json::to_value(DescendantBinding::report(status)).unwrap();
    assert_eq!(
        report(DescendantBindingStatus::Bound),
        json!({"status":"bound","code":null})
    );
    assert_eq!(
        report(DescendantBindingStatus::NotRequested),
        json!({"status":"not_requested","code":null})
    );
    assert_eq!(
        report(DescendantBindingStatus::Unavailable(
            DescendantBindingError::AssignProcess(std::io::ErrorKind::PermissionDenied)
        )),
        json!({"status":"unavailable","code":"job_assign_failed"})
    );
    assert_eq!(
        report(DescendantBindingStatus::Unavailable(
            DescendantBindingError::Unsupported
        )),
        json!({"status":"unavailable","code":"descendant_binding_unsupported"})
    );
}

#[derive(Clone)]
struct Factory {
    fail: Arc<AtomicBool>,
    starts: Arc<AtomicUsize>,
    bridge_token: Arc<Mutex<String>>,
    finish: Arc<AtomicBool>,
}
struct Channel {
    fail: Arc<AtomicBool>,
    finish: Arc<AtomicBool>,
    events: VecDeque<ChannelEvent>,
    turn: Option<String>,
    tail_sent: bool,
}
impl ChannelFactory for Factory {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: None,
        }
    }
    fn runtime_version(&self, _: &AgentInstance) -> String {
        "synthetic-lifecycle".into()
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        *self.bridge_token.lock().unwrap() = context.bridge_token.clone();
        Ok(Box::new(Channel {
            fail: self.fail.clone(),
            finish: self.finish.clone(),
            events: VecDeque::from([
                ChannelEvent::InputReady,
                ChannelEvent::Ready {
                    native_session: NativeSessionId::new(format!("native-{}", context.session_id))
                        .unwrap(),
                    resumed: false,
                },
            ]),
            turn: None,
            tail_sent: false,
        }))
    }
}
impl NativeChannel for Channel {
    fn ready(&self) -> bool {
        true
    }
    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, CollaborationError> {
        self.turn = Some(id.into());
        self.events.extend([
            ChannelEvent::WriteCompleted {
                write_id: 1,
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
        Ok(1)
    }
    fn interrupt(&mut self, _: &str) -> Result<u64, CollaborationError> {
        Ok(2)
    }
    fn permission(
        &mut self,
        _: &str,
        _: ChannelPermissionDecision,
    ) -> Result<u64, CollaborationError> {
        Ok(3)
    }
    fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, CollaborationError> {
        let n = limit.min(self.events.len());
        Ok(self.events.drain(..n).collect())
    }
    fn shutdown(&mut self) -> Result<ChannelShutdown, CollaborationError> {
        let failed = self.fail.load(Ordering::SeqCst);
        let mut events = vec![];
        if !self.tail_sent {
            self.tail_sent = true;
            events.push(ChannelEvent::AssistantText {
                turn_key: self.turn.clone().unwrap(),
                message_id: "tail".into(),
                text: "retained native tail".into(),
                delta: false,
            });
            if self.finish.load(Ordering::SeqCst) {
                events.push(ChannelEvent::TurnEnded {
                    turn_key: self.turn.clone().unwrap(),
                    outcome: ChannelTurnOutcome::Completed,
                    usage: None,
                });
            }
        }
        let exit = ProcessExit {
            success: false,
            code: Some(7),
        };
        if !failed {
            events.push(ChannelEvent::ProcessExited(exit));
        }
        Ok(ChannelShutdown {
            events,
            leader_exit: (!failed).then_some(exit),
            termination_error: failed.then_some(std::io::ErrorKind::PermissionDenied),
            wait_error: None,
            complete: !failed,
            timed_out: false,
            batch_limit_reached: false,
        })
    }
}
struct Fixture {
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(fresh_id("prismlab-service-native-").unwrap());
        fs::create_dir(&root).unwrap();
        for path in ["workspace", "private"] {
            fs::create_dir(root.join(path)).unwrap();
        }
        Self { root }
    }
    fn context(&self, fail: bool) -> (Context, Factory) {
        let factory = Factory {
            fail: Arc::new(AtomicBool::new(fail)),
            starts: Arc::new(AtomicUsize::new(0)),
            bridge_token: Arc::new(Mutex::new(String::new())),
            finish: Arc::new(AtomicBool::new(true)),
        };
        let lease = WorkspaceLease::acquire(
            &self.root.join("workspace"),
            &self.root.join("private"),
            ProjectId::new("main-project").unwrap(),
        )
        .unwrap();
        let token = Arc::new("synthetic-service-token".to_owned());
        let mut owner = ProjectController::open(
            lease,
            "Main".into(),
            token.to_string(),
            Box::new(factory.clone()),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();
        owner
            .put_instance(
                "instance",
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "main".into(),
                    version: 0,
                    label: "Main".into(),
                    runtime: AgentRuntime::Claude,
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        owner
            .put_instance(
                "worker-instance",
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "worker".into(),
                    version: 0,
                    label: "Worker".into(),
                    runtime: AgentRuntime::Claude,
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        owner
            .select_coordinator(
                "select",
                owner.state().unwrap().version,
                "main",
                vec!["worker".into()],
                ControlMode::Automatic,
            )
            .unwrap();
        owner
            .authorize("authorize", owner.state().unwrap().version, true, true, 20)
            .unwrap();
        let service = Service::new(&owner, "service-test".into()).unwrap();
        let state = AppState::new(owner, token.clone());
        let projects = Projects::new(
            state.clone(),
            token,
            "http://127.0.0.1:1/api/bridge/v1".into(),
            Arc::new(crate::agents::AgentDirectory::load(None, |_| None)),
        )
        .unwrap();
        {
            let mut owner = state.owned.lock().unwrap();
            let version = owner.state().unwrap().version;
            owner.send("first", version, "authorized input").unwrap();
            for _ in 0..3 {
                owner.tick().unwrap();
            }
        }
        (Context { service, projects }, factory)
    }

    fn reopen(&self, factory: Factory) -> Context {
        let token = Arc::new("synthetic-service-token".to_owned());
        let lease = WorkspaceLease::acquire(
            &self.root.join("workspace"),
            &self.root.join("private"),
            ProjectId::new("main-project").unwrap(),
        )
        .unwrap();
        let owner = ProjectController::open(
            lease,
            "Main".into(),
            token.to_string(),
            Box::new(factory),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();
        let service = Service::new(&owner, "service-reopened".into()).unwrap();
        let projects = Projects::new(
            AppState::new(owner, token.clone()),
            token,
            "http://127.0.0.1:1/api/bridge/v1".into(),
            Arc::new(crate::agents::AgentDirectory::load(None, |_| None)),
        )
        .unwrap();
        Context { service, projects }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(root), Ok(temp)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(temp.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-service-native-")
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}
async fn wait(context: &Context) -> Snapshot {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let state = context.service.snapshot().unwrap();
            if state.phase != Phase::Stopping {
                return state;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}
async fn request(context: &Context) -> ShutdownRequest {
    let Json(snapshot) = preview(State(context.clone())).await.unwrap();
    ShutdownRequest {
        command_id: "shutdown".into(),
        service_id: snapshot.service_id,
        expected_version: snapshot.version,
        project_ids: snapshot
            .projects
            .into_iter()
            .map(|p| p.project_id)
            .collect(),
    }
}

#[tokio::test]
async fn unconfirmed_native_closure_keeps_pause_tail_and_requires_explicit_acknowledgement() {
    let fixture = Fixture::new();
    let (context, factory) = fixture.context(true);
    let request = request(&context).await;
    assert_eq!(
        begin(State(context.clone()), Ok(Json(request.clone())))
            .await
            .unwrap()
            .0,
        StatusCode::ACCEPTED
    );
    let state = wait(&context).await;
    assert!(state.phase == Phase::NeedsAttention);
    let result = &state.shutdown.as_ref().unwrap().projects[0];
    assert!(result.paused);
    assert_eq!(result.closure, "unconfirmed");
    assert_eq!(
        result.error_code.as_deref(),
        Some("native_shutdown_unconfirmed")
    );
    let project = context.projects.project("main-project").unwrap();
    {
        let owner = project.owned.lock().unwrap();
        assert!(owner.state().unwrap().control == LabControl::Paused);
        assert!(
            owner
                .conversation
                .messages(None, None, 256)
                .unwrap()
                .items
                .iter()
                .any(|m| m.text == "retained native tail")
        );
    }
    let rejected = finish(
        State(context.clone()),
        RoutePath("shutdown".into()),
        Ok(Json(FinishRequest {
            service_id: "service-test".into(),
            acknowledge_unconfirmed: false,
        })),
    )
    .await
    .err()
    .unwrap();
    assert_eq!(rejected.code, "unconfirmed_shutdown");
    assert_eq!(factory.starts.load(Ordering::SeqCst), 1);
    let (_, Json(done)) = finish(
        State(context.clone()),
        RoutePath("shutdown".into()),
        Ok(Json(FinishRequest {
            service_id: "service-test".into(),
            acknowledge_unconfirmed: true,
        })),
    )
    .await
    .unwrap();
    assert!(done.phase == Phase::Exiting);
    assert!(context.service.unconfirmed().unwrap());
    assert!(done.shutdown.unwrap().acknowledge_unconfirmed);
    factory.fail.store(false, Ordering::SeqCst);
    project.owned.lock().unwrap().shutdown().unwrap();
}

#[tokio::test]
async fn retry_only_reconciles_failed_closure_without_starting_another_native_attempt() {
    let fixture = Fixture::new();
    let (context, factory) = fixture.context(true);
    let request = request(&context).await;
    assert_eq!(
        begin(State(context.clone()), Ok(Json(request.clone())))
            .await
            .unwrap()
            .0,
        StatusCode::ACCEPTED
    );
    assert!(wait(&context).await.phase == Phase::NeedsAttention);
    factory.fail.store(false, Ordering::SeqCst);
    assert_eq!(
        retry(
            State(context.clone()),
            RoutePath(request.command_id),
            Ok(Json(RetryRequest {
                service_id: request.service_id
            }))
        )
        .await
        .unwrap()
        .0,
        StatusCode::ACCEPTED
    );
    let state = wait(&context).await;
    assert!(state.phase == Phase::ReadyToExit);
    assert_eq!(state.shutdown.unwrap().attempts, 2);
    let (_, Json(replayed)) = retry(
        State(context.clone()),
        RoutePath("shutdown".into()),
        Ok(Json(RetryRequest {
            service_id: "service-test".into(),
        })),
    )
    .await
    .unwrap();
    assert_eq!(replayed.shutdown.unwrap().attempts, 2);
    assert_eq!(
        retry(
            State(context.clone()),
            RoutePath("shutdown".into()),
            Ok(Json(RetryRequest {
                service_id: "older-service".into()
            }))
        )
        .await
        .err()
        .unwrap()
        .code,
        "service_mismatch"
    );
    assert_eq!(
        retry(
            State(context.clone()),
            RoutePath("other-command".into()),
            Ok(Json(RetryRequest {
                service_id: "service-test".into()
            }))
        )
        .await
        .err()
        .unwrap()
        .code,
        "not_found"
    );
    assert!(!context.service.unconfirmed().unwrap());
    assert_eq!(factory.starts.load(Ordering::SeqCst), 1);
    let owner = context.projects.project("main-project").unwrap();
    let owner = owner.owned.lock().unwrap();
    assert_eq!(
        owner.application.session_page(None, 256).unwrap().items[0]
            .attempts
            .len(),
        1
    );
}

#[tokio::test]
async fn shutdown_record_failure_is_visible_and_never_unfreezes_the_service() {
    let fixture = Fixture::new();
    let (context, factory) = fixture.context(false);
    let request = request(&context).await;
    let log = fixture.root.join("private/web-lifecycle.jsonl");
    fs::remove_file(&log).unwrap();
    fs::create_dir(&log).unwrap();
    assert_eq!(
        begin(State(context.clone()), Ok(Json(request.clone())))
            .await
            .err()
            .unwrap()
            .code,
        "storage_error"
    );
    assert!(wait(&context).await.phase == Phase::NeedsAttention);
    assert!(
        !context
            .projects
            .project("main-project")
            .unwrap()
            .owned
            .lock()
            .unwrap()
            .can_stop()
    );
    fs::remove_dir(&log).unwrap();
    assert_eq!(
        begin(State(context.clone()), Ok(Json(request)))
            .await
            .unwrap()
            .0,
        StatusCode::ACCEPTED
    );
    assert!(wait(&context).await.phase == Phase::ReadyToExit);
    assert_eq!(factory.starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cold_open_checks_durable_unknown_sessions_even_without_live_channels() {
    for (clean, unknown_result) in [(false, true), (true, false), (true, true)] {
        let fixture = Fixture::new();
        let (context, factory) = fixture.context(false);
        if clean {
            factory.finish.store(!unknown_result, Ordering::SeqCst);
            let project = context.projects.project("main-project").unwrap();
            let mut owner = project.owned.lock().unwrap();
            owner.shutdown().unwrap();
        }
        drop(context);
        let context = fixture.reopen(factory.clone());
        {
            let project = context.projects.project("main-project").unwrap();
            let owner = project.owned.lock().unwrap();
            assert!(!owner.can_stop());
            // Cold reopen silently converges prior-owner attempts/turns
            // (`converge_after_restart`), closing open attempts and turning
            // unfinished turns into `Interrupted` without forcing a pause or
            // reconciliation gate.
            assert!(!owner.shutdown_reconciliation_pending().unwrap());
            assert!(owner.conversation.active_turns().unwrap().is_empty());
            assert!(owner.recovery_items().unwrap().is_empty());
            assert_eq!(owner.state().unwrap().control, LabControl::Active);
            assert_eq!(
                owner.application.session_page(None, 256).unwrap().items[0]
                    .current_attempt()
                    .state,
                prismlab_application::SessionAttemptState::Closed
            );
            let interrupted_notice = owner
                .conversation
                .messages(None, None, 256)
                .unwrap()
                .items
                .iter()
                .any(|m| m.text.contains("服务已重启"));
            assert_eq!(interrupted_notice, unknown_result);
        }
        let request = request(&context).await;
        assert_eq!(
            begin(State(context.clone()), Ok(Json(request)))
                .await
                .unwrap()
                .0,
            StatusCode::ACCEPTED
        );
        let result = wait(&context).await;
        let project_shutdown = &result.shutdown.as_ref().unwrap().projects[0];
        assert!(project_shutdown.paused);
        assert!(!project_shutdown.result_reconciliation_required);
        assert!(result.phase == Phase::ReadyToExit);
        assert_eq!(project_shutdown.closure, "confirmed");
        assert_eq!(project_shutdown.error_code, None);
        assert_eq!(factory.starts.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn queued_bridge_dispatch_is_fenced_before_shutdown_acceptance_releases_admission() {
    use tower::ServiceExt;
    let fixture = Fixture::new();
    let (context, factory) = fixture.context(false);
    let request = request(&context).await;
    let gate = context.service.gate.clone().write_owned().await;
    let beginning = context.clone();
    let starting = tokio::spawn(async move { begin(State(beginning), Ok(Json(request))).await });
    tokio::task::yield_now().await;
    let router = crate::projects::routes(context.projects.clone()).layer(
        axum::middleware::from_fn_with_state(context.clone(), admission),
    );
    let request=axum::http::Request::builder().method("POST").uri("/api/bridge/v1")
        .header("authorization",format!("Bearer {}",factory.bridge_token.lock().unwrap()))
        .header("content-type","application/json")
        .body(axum::body::Body::from(json!({"jsonrpc":"2.0","id":123,"method":"tools/call","params":{"name":"lab_dispatch","arguments":{"instance_id":"worker","requirements":{"goal":"new scope after stop consent","work_scope":"test","deliverables":["result"],"acceptance_criteria":["result exists"]}}}}).to_string())).unwrap();
    let incoming = tokio::spawn(async move { router.oneshot(request).await.unwrap() });
    tokio::task::yield_now().await;
    drop(gate);
    assert_eq!(starting.await.unwrap().unwrap().0, StatusCode::ACCEPTED);
    let response = incoming.await.unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["result"]["isError"], true, "{body}");
    let _ = wait(&context).await;
    assert!(
        context
            .projects
            .project("main-project")
            .unwrap()
            .owned
            .lock()
            .unwrap()
            .application
            .task_page(None, 256)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(factory.starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn external_stop_still_pauses_and_closes_all_projects_when_lifecycle_record_fails() {
    use tower::ServiceExt;
    let fixture = Fixture::new();
    let (context, _) = fixture.context(false);
    let workspace = fixture.root.join("second-workspace");
    fs::create_dir(&workspace).unwrap();
    let router = crate::projects::routes(context.projects.clone());
    let response = router
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/api/v1/projects")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(
                    json!({"command_id":"register-second","workspace":workspace,"name":"Second"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    let project: Value = serde_json::from_slice(&bytes).unwrap();
    let response = router
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/projects/{}/open",
                    project["project_id"].as_str().unwrap()
                ))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(
                    json!({"command_id":"open-second"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    fs::create_dir(fixture.root.join("private/web-last-shutdown.json")).unwrap();
    assert!(Service::force_shutdown(context.clone()).await.is_err());
    assert_eq!(context.projects.opened().unwrap().len(), 2);
    for project in context.projects.opened().unwrap() {
        let owner = project.owned.lock().unwrap();
        assert!(owner.state().unwrap().control == LabControl::Paused);
        assert!(!owner.can_stop());
    }
    let snapshot = context.service.snapshot().unwrap();
    assert!(snapshot.phase == Phase::NeedsAttention);
    assert!(snapshot.shutdown.unwrap().projects.iter().all(|p| p.paused
        && p.closure == "confirmed"
        && p.error_code.as_deref() == Some("lifecycle_record_failed")));
}
