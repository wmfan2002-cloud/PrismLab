//! A confirmed channel write over the real agent-config routes reaches every
//! opened Project (CONFIG DESIGN §6.3): a running DirectLocal instance gets the
//! pending-restart marker, an idle one starts with the new configuration, Lab
//! private roots are unaffected. Native channels are synthetic, no Agent
//! starts, and the "home" is a temporary directory injected as the launcher's
//! environment.

use super::*;
use std::path::Path;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use prismlab_collaboration::{Availability, NativeConfigChange};
use prismlab_host::{
    NativeProfileConsent, NativeProfileSelection, NativeProfileSource, NativeRuntime,
    agent_config::{
        AclBackend, AgentConfigError, AgentConfigPaths, AgentConfigService, DiscoveryEnvironment,
        builtin_catalog,
    },
};
use tower::ServiceExt;

use crate::{agent_config::Context, config_restart::TERMINAL_HINT, native::ProfileChoice};

const KEY: &str = "synthetic-only-direct-restart-key";
const HOST: &str = "127.0.0.1:3847";

#[cfg(windows)]
#[derive(Debug)]
struct FakeAcl;
#[cfg(windows)]
impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}

/// The synthetic channels, answering `reads_native_config` with the
/// production rule for the injected environment.
struct ReadsDirect {
    inner: SyntheticFactory,
    environment: DiscoveryEnvironment,
}

impl ChannelFactory for ReadsDirect {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        self.inner.availability(instance)
    }
    fn runtime_version(&self, instance: &AgentInstance) -> String {
        self.inner.runtime_version(instance)
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        self.inner.start(context)
    }
    fn reads_native_config(&self, instance: &AgentInstance, change: &NativeConfigChange) -> bool {
        crate::native::reads_user_config(&self.environment, instance, &change.target_path)
    }
}

fn profile(runtime: NativeRuntime, source: NativeProfileSource) -> Option<Value> {
    Some(
        serde_json::to_value(ProfileChoice {
            selection: NativeProfileSelection { runtime, source },
            consent: NativeProfileConsent::default(),
        })
        .unwrap(),
    )
}

async fn call(router: &Router, method: &str, suffix: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(format!("/api/v1/agent-config{suffix}"))
        .header("host", HOST)
        .header("origin", format!("http://{HOST}"))
        .header("authorization", format!("Bearer {UI_TOKEN}"))
        .header("content-type", "application/json")
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        })
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains(KEY), "secret in response");
    (status, serde_json::from_str(&text).unwrap())
}

/// Preview, then confirm; returns the receipt and the exact confirmation body.
async fn confirm(router: &Router, action: &str, command: &str, request: Value) -> (Value, Value) {
    let (status, preview) = call(router, "POST", "/agents/claude/preview", request).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let body = json!({"command_id":command,"expected_version":preview["expected_version"],
        "preview_id":preview["preview_id"],"confirm_native_write":true});
    let (status, receipt) = call(
        router,
        "POST",
        &format!("/agents/claude/{action}"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    (receipt, body)
}

fn ids(summary: &Value, list: &str) -> Vec<(String, Option<String>)> {
    summary[list]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            assert_eq!(item["project_id"], "direct-project");
            assert_eq!(item["project_name"], "Direct project");
            (
                item["instance_id"].as_str().unwrap().to_owned(),
                item["effect"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_confirmed_channel_write_marks_running_direct_instances_and_lists_every_instance() {
    channel_write_scenario(false, false, false, false).await;
}

#[cfg(windows)]
#[tokio::test]
async fn native_reliability_recovered_write_reaches_projects_without_an_http_confirm() {
    channel_write_scenario(true, false, false, false).await;
}

#[cfg(windows)]
#[tokio::test]
async fn native_reliability_recovered_receipt_survives_reopen_before_projects_attach() {
    channel_write_scenario(true, true, false, false).await;
}

#[tokio::test]
async fn native_reliability_notification_order_never_rolls_the_restart_marker_back() {
    channel_write_scenario(false, false, true, false).await;
}

#[tokio::test]
async fn native_reliability_entire_notification_drain_excludes_later_drains() {
    channel_write_scenario(false, false, false, true).await;
}

async fn channel_write_scenario(
    recover: bool,
    attach_late: bool,
    failed_notice: bool,
    serialized_notice: bool,
) {
    let fixture = Fixture::new();
    let home = fixture.root.join("home");
    fs::create_dir_all(home.join(".claude")).unwrap();
    fs::write(home.join(".claude").join("settings.json"), "{}\n").unwrap();
    let environment = DiscoveryEnvironment {
        home: Some(home.clone()),
        ..DiscoveryEnvironment::default()
    };
    let bridge = "http://127.0.0.1:9/api/bridge/v1".to_owned();
    let token = Arc::new(UI_TOKEN.to_owned());
    let mut owner = ProjectController::open(
        WorkspaceLease::acquire(
            &fixture.root.join("workspace"),
            &fixture.root.join("private"),
            ProjectId::new("direct-project").unwrap(),
        )
        .unwrap(),
        "Direct project".into(),
        token.to_string(),
        Box::new(ReadsDirect {
            inner: SyntheticFactory::default(),
            environment: environment.clone(),
        }),
        bridge.clone(),
    )
    .unwrap();
    for (id, runtime, profile) in [
        (
            "main",
            AgentRuntime::Claude,
            profile(NativeRuntime::Claude, NativeProfileSource::DirectLocal),
        ),
        (
            "idle",
            AgentRuntime::Claude,
            profile(NativeRuntime::Claude, NativeProfileSource::DirectLocal),
        ),
        (
            "isolated",
            AgentRuntime::Claude,
            profile(NativeRuntime::Claude, NativeProfileSource::EnvironmentOnly),
        ),
        ("unset", AgentRuntime::Claude, None),
        (
            "codex",
            AgentRuntime::Codex,
            profile(NativeRuntime::Codex, NativeProfileSource::DirectLocal),
        ),
    ] {
        owner
            .put_instance(
                &format!("instance-{id}"),
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: id.into(),
                    version: 0,
                    label: format!("{id} label"),
                    runtime,
                    model: None,
                    role_description: None,
                    profile,
                },
            )
            .unwrap();
    }
    owner
        .select_coordinator(
            "select",
            owner.state().unwrap().version,
            "main",
            vec![],
            ControlMode::Automatic,
        )
        .unwrap();
    owner
        .authorize("authorize", owner.state().unwrap().version, true, true, 20)
        .unwrap();
    let state = AppState::new(owner, token.clone());
    let agents = Arc::new(crate::agents::AgentDirectory::with(
        builtin_catalog().unwrap(),
        environment.clone(),
    ));
    let projects = Projects::new(state.clone(), token.clone(), bridge, agents).unwrap();
    {
        let mut owner = state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner.send("user-message", version, "Hello.").unwrap();
        for _ in 0..3 {
            owner.tick().unwrap();
        }
    }
    struct NoticeAcl {
        state: AppState,
        clear_poison: std::sync::atomic::AtomicBool,
    }
    impl AclBackend for NoticeAcl {
        fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
            Ok(())
        }
        fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
            if self
                .clear_poison
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.state.owned.clear_poison();
            }
            Ok(())
        }
    }
    let notice_acl = Arc::new(NoticeAcl {
        state: state.clone(),
        clear_poison: Default::default(),
    });
    let service = Arc::new(
        AgentConfigService::open_with_acl(
            AgentConfigPaths {
                private_root: fixture.root.join("channels"),
                claude_settings: home.join(".claude").join("settings.json"),
                codex_config: home.join(".codex").join("config.toml"),
                forbidden_roots: vec![fixture.root.join("workspace")],
            },
            notice_acl.clone(),
        )
        .unwrap(),
    );
    let router = crate::agent_config::routes(
        Context::configured(service.clone(), environment.clone(), None)
            .unwrap()
            .with_projects(projects.clone()),
    )
    .layer(middleware::from_fn_with_state(
        Security {
            host: HOST.into(),
            origin: format!("http://{HOST}"),
            token: token.clone(),
        },
        crate::security::protect,
    ));
    let marker = || state.owned.lock().unwrap().state().unwrap().restart_markers;
    assert!(marker().is_empty());

    let (status, saved) = call(
        &router,
        "PUT",
        "/channels/vendor",
        json!({"command_id":"save","expected_version":"0","name":"合成渠道","preset_id":null,
            "provider_label":"合成提供方","protocol":"anthropic-messages",
            "base_url":"https://provider.invalid/anthropic","auth":"x-api-key",
            "key":{"op":"set","value":KEY},
            "models":[{"id":"vendor-model","label":null,"origin":"manual","observed_at":null}],
            "default_model":"vendor-model","allow_loopback_http":false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    if serialized_notice {
        use prismlab_host::agent_config::{NativeConfigAction, NativePreviewRequest};
        let preview = service
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Claude,
                expected_version: 0,
                action: NativeConfigAction::Apply {
                    channel_id: "vendor".into(),
                    channel_version: 1,
                },
            })
            .unwrap();
        service
            .confirm("serialized-notice", &preview.preview_id, 0, true)
            .unwrap();
        assert!(marker().is_empty());
        let context = Context::configured(service.clone(), environment.clone(), None).unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = std::sync::Mutex::new(release_rx);
        context.observe_notification_snapshot(Arc::new(move || {
            entered_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv().unwrap();
        }));
        let first = context.clone();
        let opened = projects.clone();
        let worker = std::thread::spawn(move || first.with_projects(opened));
        // Pause D1 after it read v1 but before publishing it. A nonblocking
        // acquisition proves D2 cannot overtake this in-flight snapshot; no
        // scheduling timeout or sleep is used to infer exclusion.
        let entered = entered_rx.recv_timeout(std::time::Duration::from_secs(3));
        let excluded = context.notification_busy();
        release_tx.send(()).unwrap();
        worker.join().unwrap();
        entered.unwrap();
        assert!(
            excluded,
            "the shared Configured gate must cover snapshot through publication and ack"
        );
        assert!(
            !context.notification_busy(),
            "the gate must be released after drain completion"
        );
        assert_eq!(marker()["main"].applied_version, Some(1));
        assert!(service.pending_notifications().unwrap().is_empty());
        return;
    }
    #[cfg(windows)]
    if recover {
        use prismlab_host::agent_config::{NativeConfigAction, NativePreviewRequest};
        use std::os::windows::fs::OpenOptionsExt;
        struct BlockFinish {
            journal: std::path::PathBuf,
            held: std::sync::Mutex<Option<fs::File>>,
        }
        impl AclBackend for BlockFinish {
            fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
                Ok(())
            }
            fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
                *self.held.lock().unwrap() = Some(
                    fs::OpenOptions::new()
                        .read(true)
                        .share_mode(3)
                        .open(&self.journal)
                        .unwrap(),
                );
                Ok(())
            }
        }
        let paths = AgentConfigPaths {
            private_root: fixture.root.join("channels"),
            claude_settings: home.join(".claude/settings.json"),
            codex_config: home.join(".codex/config.toml"),
            forbidden_roots: vec![fixture.root.join("workspace")],
        };
        let acl = Arc::new(BlockFinish {
            journal: paths.private_root.join("applied.json"),
            held: Default::default(),
        });
        let writer = AgentConfigService::open_with_acl(paths.clone(), acl.clone()).unwrap();
        let preview = writer
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Claude,
                expected_version: 0,
                action: NativeConfigAction::Apply {
                    channel_id: "vendor".into(),
                    channel_version: 1,
                },
            })
            .unwrap();
        assert_eq!(
            writer
                .confirm("apply-vendor", &preview.preview_id, 0, true)
                .unwrap_err(),
            AgentConfigError::StorageUnavailable
        );
        let native = fs::read(&paths.claude_settings).unwrap();
        acl.held.lock().unwrap().take();
        drop(writer);
        assert!(marker().is_empty());
        // Production background initialization, with Projects attached while
        // startup is in flight. No GET or repeat confirm drives this notice.
        let recovery =
            Context::initializing_with_acl(paths.clone(), environment.clone(), Arc::new(FakeAcl));
        let _recovered = if attach_late {
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while recovery
                    .applied_channels()
                    .state(NativeRuntime::Claude)
                    .is_none()
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert!(
                !service
                    .applied(NativeRuntime::Claude)
                    .unwrap()
                    .pending_write
            );
            assert!(
                marker().is_empty(),
                "no Projects means no premature acknowledgement"
            );
            drop(recovery);
            // Another service startup must still find the undelivered receipt,
            // even though its native pending journal was already completed.
            Context::configured(
                Arc::new(
                    AgentConfigService::open_with_acl(paths.clone(), Arc::new(FakeAcl)).unwrap(),
                ),
                environment.clone(),
                None,
            )
            .unwrap()
            .with_projects(projects.clone())
        } else {
            recovery.with_projects(projects.clone())
        };
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while marker().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("recovered receipt must reach the restart consumer at startup");
        let first = marker()["main"].clone();
        assert!(first.native_config && first.applied_version == Some(1));
        assert_eq!(fs::read(&paths.claude_settings).unwrap(), native);
        // The marker commits before the outbox acknowledgement. Wait for that
        // bookkeeping instead of racing its lock with a raw host API call.
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                match service.pending_notifications() {
                    Ok(receipts) if receipts.is_empty() => break,
                    Ok(_) | Err(AgentConfigError::Busy) => tokio::task::yield_now().await,
                    Err(error) => panic!("unexpected notification error: {error:?}"),
                }
            }
        })
        .await
        .expect("restart notice must be durably acknowledged");
        let replay = service
            .confirm("apply-vendor", &preview.preview_id, 0, true)
            .unwrap();
        assert_eq!(replay.applied_version, 1);
        assert_eq!(marker()["main"], first);
        return;
    }
    #[cfg(not(windows))]
    let _ = (recover, attach_late);
    let apply = json!({"action":"apply","expected_version":"0","channel_id":"vendor","channel_version":"1"});
    if failed_notice {
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _owner = state.owned.lock().unwrap();
            panic!("synthetic unavailable Project during v1 notice");
        }));
        assert!(poisoned.is_err());
        let (first, first_body) = confirm(&router, "apply", "apply-vendor", apply).await;
        assert_eq!(
            first["restart"]["unavailable_projects"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(service.pending_notifications().unwrap().len(), 1);
        // v1 is still unavailable at the second request's pre-drain. The
        // approved v2 write's ACL callback makes the Project available again.
        notice_acl
            .clear_poison
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let (second, second_body) = confirm(
            &router,
            "restore",
            "restore-after-failed-notice",
            json!({"action":"restore", "expected_version":"1"}),
        )
        .await;
        assert_eq!(second["applied_version"], "2");
        assert!(service.pending_notifications().unwrap().is_empty());
        assert_eq!(
            marker()["main"].applied_version,
            Some(2),
            "draining v1 must not undo v2's restart marker"
        );
        let latest = marker()["main"].clone();
        for (action, body) in [("apply", first_body), ("restore", second_body)] {
            assert_eq!(
                call(&router, "POST", &format!("/agents/claude/{action}"), body)
                    .await
                    .0,
                StatusCode::OK
            );
            assert_eq!(
                marker()["main"],
                latest,
                "receipt replay must not republish an older notice"
            );
        }
        return;
    }
    let (applied, body) = confirm(&router, "apply", "apply-vendor", apply).await;
    let restart = &applied["restart"];
    let expected_affected = [
        ("idle".to_owned(), Some("next_start".to_owned())),
        ("main".to_owned(), Some("restart_required".to_owned())),
    ];
    assert_eq!(ids(restart, "affected"), expected_affected);
    assert_eq!(
        ids(restart, "unaffected"),
        [("isolated".to_owned(), None), ("unset".to_owned(), None)]
    );
    assert_eq!(restart["unavailable_projects"], json!([]));
    assert_eq!(restart["terminal_hint"], TERMINAL_HINT);
    assert_eq!(restart["affected"][1]["instance_label"], "main label");
    // The summary carries names only: no path or configuration value.
    let summary = restart.to_string();
    for private in [
        json!(home.to_string_lossy())
            .to_string()
            .trim_matches('"')
            .to_owned(),
        "home".into(),
        "vendor-model".into(),
        "provider.invalid".into(),
    ] {
        assert!(!summary.contains(&private), "{summary}");
    }
    let markers = marker();
    assert_eq!(markers.keys().collect::<Vec<_>>(), ["main"]);
    let first = markers["main"].clone();
    assert!(first.native_config && first.applied_version == Some(1));
    assert!(first.categories.contains("auth") && first.categories.contains("model"));

    // Replaying the same command repeats the receipt and summary; the Project
    // notice for that applied version is a no-op.
    let (status, replay) = call(&router, "POST", "/agents/claude/apply", body).await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(replay, applied);
    assert_eq!(marker()["main"], first);

    // A confirmed write that changes no field does not prompt.
    let (unchanged, _) = confirm(
        &router,
        "apply",
        "apply-unchanged",
        json!({"action":"apply","expected_version":"1","channel_id":"vendor","channel_version":"1"}),
    )
    .await;
    assert_eq!(unchanged["change"], Value::Null);
    assert_eq!(unchanged["restart"], Value::Null);
    assert_eq!(marker()["main"], first);

    // Restoring changes the fields back: a new applied version prompts again.
    let (restored, _) = confirm(
        &router,
        "restore",
        "restore",
        json!({"action":"restore","expected_version":"2"}),
    )
    .await;
    assert_eq!(restored["status"], "restored");
    assert_eq!(ids(&restored["restart"], "affected"), expected_affected);
    let after = marker()["main"].clone();
    assert!(after.revision > first.revision);
    assert_eq!(after.applied_version, Some(3));

    // Releasing writes nothing and does not prompt; the pending prompt stays.
    let (reapplied, _) = confirm(
        &router,
        "apply",
        "reapply",
        json!({"action":"apply","expected_version":"3","channel_id":"vendor","channel_version":"1"}),
    )
    .await;
    assert_eq!(
        reapplied["restart"]["affected"][1]["effect"],
        "restart_required"
    );
    let reapplied = marker()["main"].clone();
    let (status, released) = call(
        &router,
        "POST",
        "/agents/claude/release",
        json!({"command_id":"release","expected_version":"4","confirm_release":true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{released}");
    assert!(released.get("restart").is_none());
    assert_eq!(marker()["main"], reapplied);
    projects.shutdown().unwrap();
}
