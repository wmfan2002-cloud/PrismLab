use super::*;
use prismlab_runtime::process::WriteOutcome;
use serde_json::{Map, json};
use std::{
    ffi::OsString,
    fs,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::Instant,
};

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn native_discovery_guidance_distinguishes_installation_dependencies_and_unknown_state() {
    for (error, status, message) in [
        (NativeProfileError::ExecutableMissing, "missing", "官方指引"),
        (NativeProfileError::NodeMissing, "unsupported", "Node.js"),
        (
            NativeProfileError::UnsupportedExecutable,
            "unsupported",
            "安装入口",
        ),
        (
            NativeProfileError::Io(std::io::ErrorKind::PermissionDenied),
            "needs_check",
            "读取权限",
        ),
    ] {
        let result = native_executable_error(error);
        assert_eq!(result.availability, status);
        assert!(result.detail.unwrap().contains(message));
    }
}
const CLAUDE_SESSION: &str = "10000000-0000-4000-8000-000000000001";

struct Fixture {
    root: PathBuf,
    workspace: PathBuf,
    private: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-web-native-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let workspace = root.join("workspace");
        let private = root.join("private");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&private).unwrap();
        Self {
            root,
            workspace,
            private,
        }
    }

    fn launch(&self, runtime: AgentRuntime, behavior: &str) -> ChannelLaunch {
        let executable = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples")
            .join(if cfg!(windows) {
                "channel_fixture.exe"
            } else {
                "channel_fixture"
            });
        let runtime = match runtime {
            AgentRuntime::Codex => ChannelRuntime::Codex,
            AgentRuntime::Claude => ChannelRuntime::Claude {
                native_session: NativeSessionId::new(CLAUDE_SESSION).unwrap(),
            },
            AgentRuntime::Catalog(_) => unreachable!("catalog launches use the resolver"),
        };
        ChannelLaunch {
            lab_session: SessionId::new("web-session").unwrap(),
            attempt: "web-attempt".into(),
            instance: InstanceId::new("web-instance").unwrap(),
            arguments: vec![OsString::from(runtime.name()), OsString::from(behavior)],
            runtime,
            runtime_version: "synthetic-web-native-adapter".into(),
            executable,
            environment: vec![],
            cwd: self.workspace.clone(),
            private_state: self.private.clone(),
            resume_native: None,
            codex_thread_options: Map::new(),
            limits: Default::default(),
        }
    }

    fn policy(&self, launch: &ChannelLaunch) -> ExactLaunch {
        ExactLaunch {
            executable: launch.executable.clone(),
            workspace: self.workspace.clone(),
            private: self.private.clone(),
            session: "web-session".into(),
        }
    }

    fn adapter(&self, runtime: AgentRuntime, behavior: &str) -> NativeAdapter {
        let launch = self.launch(runtime, behavior);
        let policy = self.policy(&launch);
        NativeAdapter {
            channel: SessionWorker::new(SessionChannel::spawn(launch, &policy).unwrap()).unwrap(),
            summary_only: false,
            mode: ControlMode::Fine,
            acp_mode_restarts: None,
            acp_resume_contract: None,
            pending_mode_update: None,
            restart_after_idle: false,
            tool_projection: None,
            bridge_file: None,
            control_file: None,
            pi_record: None,
        }
    }

    fn context(&self) -> ChannelContext {
        ChannelContext {
            frozen_tools: None,
            project: ProjectRegistration {
                project_id: "web-project".into(),
                name: "Native adapter fixture".into(),
                workspace: self.workspace.clone(),
                private_state: self.private.clone(),
            },
            instance: AgentInstance {
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                instance_id: "web-instance".into(),
                version: 1,
                label: "Synthetic instance".into(),
                runtime: AgentRuntime::Codex,
                model: None,
                role_description: None,
                profile: None,
            },
            session_id: "web-session".into(),
            attempt_id: "web-attempt".into(),
            private_state: self.private.clone(),
            resume_native: None,
            bridge_url: "http://127.0.0.1:1/api/bridge/v1".into(),
            bridge_token: "synthetic-unused-token".into(),
            mode: ControlMode::Automatic,
            summary_only: false,
            restricted_builtin_tools: None,
            runtime_version: "synthetic-web-native-adapter".into(),
            launch: Default::default(),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-web-native-")
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

fn collect_until(
    adapter: &mut NativeAdapter,
    predicate: impl Fn(&[ChannelEvent]) -> bool,
) -> Vec<ChannelEvent> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut events = vec![];
    while !predicate(&events) {
        assert!(Instant::now() < deadline, "adapter timed out: {events:?}");
        events.extend(adapter.poll(128).unwrap());
        if !predicate(&events) {
            thread::sleep(Duration::from_millis(10));
        }
    }
    events
}

fn await_ready(adapter: &mut NativeAdapter) {
    collect_until(adapter, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::InputReady))
    });
    assert!(adapter.ready());
}

fn assert_written(events: &[ChannelEvent], expected: u64, turn: &str) {
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::WriteCompleted {
            write_id,
            turn_key: Some(key),
            outcome: WriteOutcome::Written { bytes },
        } if *write_id == expected && key == turn && *bytes > 0
    )));
}

#[test]
fn launch_policy_requires_every_owned_identity_and_path_to_match() {
    let fixture = Fixture::new();
    let launch = fixture.launch(AgentRuntime::Codex, "");
    let policy = fixture.policy(&launch);
    assert_eq!(policy.authorize_channel(&launch), Ok(()));
    for index in 0..4 {
        let mut changed = launch.clone();
        match index {
            0 => changed.executable = fixture.root.join("different-executable"),
            1 => changed.cwd = fixture.root.join("different-workspace"),
            2 => changed.private_state = fixture.root.join("different-private"),
            _ => changed.lab_session = SessionId::new("different-session").unwrap(),
        }
        assert_eq!(
            policy.authorize_channel(&changed),
            Err(ChannelLaunchDenied),
            "changed capability field {index} must be refused before spawn"
        );
    }
}

#[test]
fn factory_checks_profile_authority_and_fine_mode_before_native_preparation() {
    let fixture = Fixture::new();
    let mut context = fixture.context();
    let mut factory = NativeFactory {
        bridge_executable: fixture.root.join("bridge-not-launched"),
        agents: Arc::new(AgentDirectory::load(None, |_| None)),
    };
    assert!(matches!(
        factory.start(&context),
        Err(E::AuthorizationRequired)
    ));
    context.instance.profile = Some(json!({"unrecognized":true}));
    assert!(matches!(factory.start(&context), Err(E::InvalidInput)));
    context.instance.profile = Some(
        serde_json::to_value(ProfileChoice {
            selection: NativeProfileSelection {
                runtime: NativeRuntime::Codex,
                source: NativeProfileSource::EnvironmentOnly,
            },
            consent: NativeProfileConsent::default(),
        })
        .unwrap(),
    );
    context.mode = ControlMode::Fine;
    assert!(matches!(
        factory.start(&context),
        Err(E::ExecutorUnavailable)
    ));
    context.summary_only = true;
    assert!(matches!(
        factory.start(&context),
        Err(E::UnsupportedConfiguration)
    ));
    context.summary_only = false;
    // Opening a Project does not start a coordinator its mode would refuse.
    let capabilities = NativeCapabilities::for_runtime(NativeRuntime::Codex);
    assert_eq!(
        factory.supports_mode(&context.instance, ControlMode::Fine),
        capabilities.fine
    );
    assert_eq!(
        factory.supports_mode(&context.instance, ControlMode::Automatic),
        capabilities.automatic
    );
    // Every current source runs on a Lab private root: a write to the
    // runtime's own configuration never asks those processes to restart.
    let change = NativeConfigChange {
        runtime: AgentRuntime::Codex,
        target_path: fixture.root.join("config.toml"),
        categories: vec!["model".into()],
        applied_version: 1,
    };
    for source in [
        NativeProfileSource::EnvironmentOnly,
        NativeProfileSource::PrivateLogin,
        NativeProfileSource::CopyLocal {
            source_root: fixture.root.clone(),
            global_config_file: None,
            include_tools: false,
            copy_file_credentials: false,
        },
    ] {
        let mut instance = context.instance.clone();
        instance.profile = Some(
            serde_json::to_value(ProfileChoice {
                selection: NativeProfileSelection {
                    runtime: NativeRuntime::Codex,
                    source,
                },
                consent: NativeProfileConsent::default(),
            })
            .unwrap(),
        );
        assert!(!factory.reads_native_config(&instance, &change));
    }
    let mut unconfigured = context.instance.clone();
    unconfigured.profile = None;
    assert!(!factory.reads_native_config(&unconfigured, &change));
    assert!(fs::read_dir(&fixture.private).unwrap().next().is_none());
    assert!(matches!(
        profile_request(
            &context.project,
            &context.instance,
            NativeProfileSelection {
                runtime: NativeRuntime::Claude,
                source: NativeProfileSource::EnvironmentOnly,
            },
            &DiscoveryEnvironment::default(),
        ),
        Err(E::InvalidInput)
    ));
    assert_eq!(runtime(&AgentRuntime::Claude), Some(NativeRuntime::Claude));
    assert_eq!(runtime(&AgentRuntime::Catalog("kimi".into())), None);
}

/// Catalog instances in the Web factory: availability explains each state,
/// and every refusal happens before a process or private directory exists.
/// The "Agent" is a copy of `channel_fixture` that is never started here.
#[test]
fn catalog_instances_report_availability_and_refuse_unsafe_starts_before_any_process() {
    use prismlab_host::agent_config::{
        AgentCatalog, CapabilityStatus, DiscoveryEnvironment, builtin_catalog,
    };
    use serde_json::Value;
    let fixture = Fixture::new();
    let bin = fixture.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let program = fixture.launch(AgentRuntime::Codex, "unused").executable;
    fs::copy(
        &program,
        bin.join(format!("opencode{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    let mut catalog = builtin_catalog().unwrap();
    // Synthetic evidence variants distinguish one role from the complete
    // two-role verification contract without changing launch authorization.
    let mut single_role = catalog.get("opencode").unwrap().clone();
    single_role.id = "single-role-acp".into();
    single_role.capabilities.coordinator = catalog
        .get("claude")
        .unwrap()
        .capabilities
        .coordinator
        .clone();
    single_role.capabilities.worker = catalog.get("gemini").unwrap().capabilities.worker.clone();
    let mut verified = single_role.clone();
    verified.id = "verified-acp".into();
    verified.capabilities.worker = catalog.get("claude").unwrap().capabilities.worker.clone();
    let mut unverified_pi = catalog.get("pi").unwrap().clone();
    unverified_pi.id = "unverified-pi".into();
    unverified_pi.executable_names = vec!["unverified-pi".into()];
    let pi_control = unverified_pi.control.as_mut().unwrap();
    pi_control.lab_tools = prismlab_host::agent_config::LabToolsStrategy::None;
    pi_control.bridge_conflicts = None;
    catalog.agents.push(single_role);
    catalog.agents.push(verified);
    catalog.agents.push(unverified_pi);
    let catalog = AgentCatalog::from_json(&serde_json::to_string(&catalog).unwrap()).unwrap();
    let agents = AgentDirectory::with(
        catalog,
        DiscoveryEnvironment {
            path: vec![bin],
            home: Some(fixture.root.join("home")),
            ..DiscoveryEnvironment::default()
        },
    );
    let entry = agents.entry("opencode").unwrap().clone();
    assert_eq!(
        agents
            .entry("verified-acp")
            .unwrap()
            .capabilities
            .coordinator
            .status,
        CapabilityStatus::Supported
    );
    let found = find_catalog_executables(&entry, &agents.environment()).unwrap();
    let confirmed =
        serde_json::to_value(CatalogLaunchAuthorization::new(&entry, &found[0]).unwrap()).unwrap();
    let mut factory = NativeFactory {
        bridge_executable: fixture.root.join("bridge-not-launched"),
        agents: Arc::new(agents),
    };
    let instance = |runtime: &str, profile: Option<Value>| AgentInstance {
        runtime: AgentRuntime::parse(runtime).unwrap(),
        profile,
        ..fixture.context().instance
    };
    let state = |instance: &AgentInstance| {
        let availability = factory.availability(instance);
        (availability.availability, availability.detail.unwrap())
    };
    // Unlisted, blocked and undiscovered Agents.
    let gone = instance("deleted-custom", None);
    assert_eq!(state(&gone).0, "unsupported");
    assert!(state(&gone).1.contains("不会改用其他运行时"));
    assert!(!factory.supports_mode(&gone, ControlMode::Automatic));
    assert!(!factory.can_coordinate(&gone) && !factory.exact_resume(&gone));
    assert_eq!(
        state(&instance("unverified-pi", None)),
        (
            "unsupported",
            CatalogLaunchError::PiExtensionUnverified.reason().into()
        )
    );
    assert_eq!(state(&instance("kimi", None)).0, "missing");
    // Confirmation states of a discovered Agent.
    let unconfirmed = instance("opencode", None);
    assert_eq!(state(&unconfirmed).0, "requires_authorization");
    assert!(state(&unconfirmed).1.contains("尚未启动任何程序"));
    let unreadable = instance("opencode", Some(json!({"unrecognized": true})));
    assert!(state(&unreadable).1.contains("无法识别"));
    let mut stale = confirmed.clone();
    stale["command"] = json!(["{exe}", "acp", "--extra"]);
    let stale = instance("opencode", Some(stale));
    assert_eq!(
        state(&stale).1,
        CatalogLaunchError::AuthorizationStale.reason()
    );
    let mut moved = confirmed.clone();
    moved["executable"] = json!(fixture.root.join("moved.exe"));
    let moved = instance("opencode", Some(moved));
    assert!(state(&moved).1.contains("不在当前发现结果中"));
    let ready = instance("opencode", Some(confirmed.clone()));
    assert_eq!(state(&ready).0, "available");
    assert!(!state(&ready).1.contains("未实测"));
    let mut recorded = confirmed.clone();
    recorded["agent"] = json!("single-role-acp");
    let single_role = instance("single-role-acp", Some(recorded));
    assert_eq!(state(&single_role).0, "available");
    assert!(state(&single_role).1.contains("此 Agent 未实测"));
    let mut recorded = confirmed.clone();
    recorded["agent"] = json!("verified-acp");
    let verified = instance("verified-acp", Some(recorded));
    assert_eq!(state(&verified).0, "available");
    assert!(!state(&verified).1.contains("未实测"));
    // Mode and role facts come from the catalog, never from Claude/Codex.
    assert!(factory.supports_mode(&ready, ControlMode::Automatic));
    assert!(factory.supports_mode(&ready, ControlMode::Fine));
    assert!(!factory.supports_summary_only(&ready));
    assert!(factory.can_coordinate(&ready) && factory.exact_resume(&ready));
    // Every refusal precedes the private directory and any process.
    let start = |factory: &mut NativeFactory,
                 instance: &AgentInstance,
                 edit: &dyn Fn(&mut ChannelContext)| {
        let mut context = fixture.context();
        context.instance = instance.clone();
        edit(&mut context);
        factory.start(&context).err()
    };
    let none = &|_: &mut ChannelContext| {};
    assert!(matches!(
        start(&mut factory, &gone, none),
        Some(E::UnsupportedConfiguration)
    ));
    assert!(matches!(
        start(&mut factory, &ready, &|context| context.summary_only = true),
        Some(E::UnsupportedConfiguration)
    ));
    assert!(matches!(
        start(&mut factory, &unconfirmed, none),
        Some(E::AuthorizationRequired)
    ));
    assert!(matches!(
        start(&mut factory, &unreadable, none),
        Some(E::InvalidInput)
    ));
    assert!(matches!(
        start(&mut factory, &stale, none),
        Some(E::AuthorizationRequired)
    ));
    assert!(matches!(
        start(&mut factory, &moved, none),
        Some(E::AuthorizationRequired)
    ));
    assert!(matches!(
        start(
            &mut factory,
            &instance("kimi", Some(confirmed.clone())),
            none
        ),
        Some(E::ExecutorUnavailable)
    ));
    assert!(fs::read_dir(&fixture.private).unwrap().next().is_none());
    // Protocol model IDs are confirmed during the native handshake (covered
    // by catalog_http); malformed IDs still fail before any process starts.
    let with_model = |model: &str| AgentInstance {
        model: Some(model.into()),
        ..ready.clone()
    };
    assert!(matches!(
        start(&mut factory, &with_model("bad model"), none),
        Some(E::InvalidInput)
    ));
    assert!(matches!(
        start(&mut factory, &ready, &|context| context.resume_native =
            Some(" ".into())),
        Some(E::InvalidInput)
    ));
    assert!(matches!(
        catalog_error(CatalogLaunchError::ModelInvalid),
        E::InvalidInput
    ));
    assert!(matches!(
        catalog_error(CatalogLaunchError::AuthorizationStale),
        E::AuthorizationRequired
    ));
    assert!(matches!(
        catalog_error(CatalogLaunchError::ModelUnsupported),
        E::UnsupportedConfiguration
    ));
    // A catalog runtime has no Claude/Codex profile source.
    assert_eq!(catalog_authorization(&unreadable), None);
    assert_eq!(
        catalog_authorization(&ready).map(|authorization| authorization.agent),
        Some("opencode".into())
    );
}

#[test]
fn a_timed_out_policy_lookup_is_retryable_not_an_unsupported_capability() {
    assert_eq!(
        launch_error(NativeProfileError::ControlPolicyCheckTimedOut),
        E::Busy
    );
    for error in [
        NativeProfileError::ControlPolicyNotSupported,
        NativeProfileError::ControlVersionNotVerified,
        NativeProfileError::ControlNotSupported,
    ] {
        assert_eq!(launch_error(error), E::UnsupportedConfiguration);
    }
}

#[test]
fn inherited_opencode_configuration_failure_keeps_its_actionable_reason() {
    assert_eq!(
        catalog_channel_error(ChannelError::OpenCodeConfigurationInvalid),
        E::OpenCodeConfigurationInvalid
    );
    assert_eq!(
        catalog_channel_error(ChannelError::BridgeNameConflict),
        E::BridgeNameConflict
    );
    assert_eq!(
        catalog_channel_error(ChannelError::InvalidLaunch),
        E::InvalidInput
    );
}

#[test]
fn new_claude_identity_is_a_distinct_uuid_with_version_and_variant() {
    let first = uuid().unwrap();
    let second = uuid().unwrap();
    assert_ne!(first, second);
    for id in [first, second] {
        let parts: Vec<_> = id.split('-').collect();
        assert_eq!(
            parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(
            parts
                .iter()
                .flat_map(|part| part.chars())
                .all(|ch| ch.is_ascii_hexdigit())
        );
        assert!(parts[2].starts_with('4'));
        assert!(parts[3].starts_with('8'));
        assert!(NativeSessionId::new(id).is_ok());
    }
}

#[test]
fn adapter_forwards_native_permissions_receipts_and_cleanup_for_both_protocols() {
    for (runtime, decision) in [
        (AgentRuntime::Codex, ChannelPermissionDecision::Deny),
        (AgentRuntime::Claude, ChannelPermissionDecision::AllowOnce),
    ] {
        let fixture = Fixture::new();
        let mut adapter = fixture.adapter(runtime, "permission");
        let bridge_file = fixture.private.join("owned-mcp-config.json");
        fs::write(&bridge_file, b"synthetic-private-bridge-config").unwrap();
        adapter.bridge_file = Some(bridge_file.clone());
        let control_file = fixture.private.join("owned-controlled-settings.json");
        fs::write(&control_file, b"synthetic-private-controlled-settings").unwrap();
        adapter.control_file = Some(control_file.clone());
        assert!(!adapter.ready());
        assert_eq!(
            adapter.send_turn("early", "not ready"),
            Err(E::InvalidTransition)
        );
        await_ready(&mut adapter);
        let input_write = adapter.send_turn("turn", "synthetic input").unwrap();
        assert_eq!(
            adapter.send_turn("overlap", "not authorized to overlap"),
            Err(E::InvalidTransition)
        );
        let mut events = collect_until(&mut adapter, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
        });
        let request = events
            .iter()
            .find_map(|event| match event {
                ChannelEvent::PermissionRequested { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            adapter.permission("unknown", decision),
            Err(E::InvalidTransition)
        );
        let permission_write = adapter.permission(&request, decision).unwrap();
        assert_ne!(permission_write, input_write);
        assert_eq!(
            adapter.permission(&request, decision),
            Err(E::InvalidTransition)
        );
        events.extend(collect_until(&mut adapter, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
                && events.iter().any(|event| matches!(event,
                    ChannelEvent::WriteCompleted { write_id, .. } if *write_id == permission_write
                ))
        }));
        assert_written(&events, input_write, "turn");
        assert_written(&events, permission_write, "turn");
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::AssistantText { turn_key, text, .. }
                if turn_key == "turn" && text == "After permission"
        )));
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::TurnEnded { turn_key, outcome:ChannelTurnOutcome::Completed, .. }
                if turn_key == "turn"
        )));
        assert!(bridge_file.is_file(), "live channel retains its MCP config");
        assert!(
            control_file.is_file(),
            "live channel retains its controlled settings"
        );
        assert!(adapter.shutdown().unwrap().complete);
        assert!(!bridge_file.exists());
        assert!(adapter.bridge_file.is_none());
        assert!(!control_file.exists());
        assert!(adapter.control_file.is_none());
        assert!(adapter.shutdown().unwrap().complete);
    }
}

/// CONFIG DESIGN §6.2: the engine reads the handshake's model selection
/// through the adapter when it confirms the session.
#[test]
fn adapter_reports_what_the_codex_handshake_selected() {
    let fixture = Fixture::new();
    let mut launch = fixture.launch(AgentRuntime::Codex, "model-echo");
    launch
        .codex_thread_options
        .insert("modelProvider".into(), json!("prismlab"));
    let policy = fixture.policy(&launch);
    let mut adapter = NativeAdapter {
        channel: SessionWorker::new(SessionChannel::spawn(launch, &policy).unwrap()).unwrap(),
        summary_only: false,
        mode: ControlMode::Fine,
        acp_mode_restarts: None,
        acp_resume_contract: None,
        pending_mode_update: None,
        restart_after_idle: false,
        tool_projection: None,
        bridge_file: None,
        control_file: None,
        pi_record: None,
    };
    assert_eq!(NativeChannel::native_model(&adapter), None);
    await_ready(&mut adapter);
    assert_eq!(
        NativeChannel::native_model(&adapter),
        Some(NativeModelReport {
            reasoning_effort: None,
            model: Some("fixture-default-model".into()),
            provider: Some("prismlab".into()),
        })
    );
    assert!(adapter.shutdown().unwrap().complete);
}

#[test]
fn adapter_interrupt_keeps_its_write_id_and_records_the_stopped_turn_interrupted() {
    for runtime in [AgentRuntime::Codex, AgentRuntime::Claude] {
        let fixture = Fixture::new();
        let mut adapter = fixture.adapter(runtime.clone(), "hold");
        await_ready(&mut adapter);
        let input_write = adapter.send_turn("held", "synthetic input").unwrap();
        collect_until(&mut adapter, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnStarted { .. }))
        });
        assert_eq!(adapter.interrupt("other"), Err(E::InvalidTransition));
        let interrupt_write = adapter.interrupt("held").unwrap();
        assert_ne!(input_write, interrupt_write);
        let events = collect_until(&mut adapter, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
                && events.iter().any(|event| matches!(event,
                    ChannelEvent::WriteCompleted { write_id, .. } if *write_id == interrupt_write
                ))
        });
        assert_written(&events, interrupt_write, "held");
        // Codex reports `interrupted`; Claude ends with an error result, which
        // after this stop request is an interruption too (F5).
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::TurnEnded { turn_key, outcome: ChannelTurnOutcome::Interrupted, .. }
                if turn_key == "held"
        )));
        assert!(adapter.shutdown().unwrap().complete);
    }
}

/// Pi in the Web factory: Automatic only, a conflicting or unknown MCP
/// configuration refuses the launch without leaving an extension, a started
/// channel registers its record and removes its extension at shutdown, and a
/// resume needs the registered, existing record. The "Agent" is a copy of
/// `channel_fixture`; the discovery home is the fixture's own directory.
#[test]
fn pi_starts_register_records_and_refusals_leave_no_private_files() {
    use prismlab_host::agent_config::{DiscoveryEnvironment, builtin_catalog};
    let fixture = Fixture::new();
    let bin = fixture.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let program = fixture.launch(AgentRuntime::Codex, "unused").executable;
    fs::copy(
        &program,
        bin.join(format!("pi{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    let environment = DiscoveryEnvironment {
        path: vec![bin],
        home: Some(fixture.root.join("home")),
        ..DiscoveryEnvironment::default()
    };
    let agents = AgentDirectory::with(builtin_catalog().unwrap(), environment.clone());
    let entry = agents.entry("pi").unwrap().clone();
    let found = find_catalog_executables(&entry, &agents.environment()).unwrap();
    let confirmed =
        serde_json::to_value(CatalogLaunchAuthorization::new(&entry, &found[0]).unwrap()).unwrap();
    let mut factory = NativeFactory {
        bridge_executable: fixture.root.join("bridge-not-launched"),
        agents: Arc::new(agents),
    };
    let mut context = fixture.context();
    context.instance.runtime = AgentRuntime::parse("pi").unwrap();
    context.instance.profile = Some(confirmed);
    assert_eq!(
        factory.availability(&context.instance).availability,
        "available"
    );
    assert!(factory.can_coordinate(&context.instance) && factory.exact_resume(&context.instance));
    assert!(factory.supports_mode(&context.instance, ControlMode::Automatic));
    assert!(factory.supports_mode(&context.instance, ControlMode::Fine));
    assert!(!factory.supports_summary_only(&context.instance));
    let leftovers = |fixture: &Fixture| {
        fs::read_dir(&fixture.private)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with("pi-extension-")
                    })
                    .count()
            })
            .unwrap_or(0)
    };
    // Summary-only is refused, not downgraded; Fine uses Pi's native behavior.
    let mut refused = context.clone();
    refused.summary_only = true;
    assert!(matches!(
        factory.start(&refused).err(),
        Some(E::UnsupportedConfiguration)
    ));
    // A prismlab server in Pi's mcp.json overrides the Lab bridge.
    let agent_dir = fixture.root.join("home").join(".pi").join("agent");
    fs::create_dir_all(&agent_dir).unwrap();
    fs::write(
        agent_dir.join("mcp.json"),
        br#"{"mcpServers":{"prismlab":{"command":"x"}}}"#,
    )
    .unwrap();
    assert!(matches!(
        factory.start(&context).err(),
        Some(E::BridgeNameConflict)
    ));
    assert_eq!(leftovers(&fixture), 0);
    fs::write(agent_dir.join("mcp.json"), br#"{"mcpServers":{}}"#).unwrap();
    // An agent directory that is set but not absolute is not guessed around.
    let mut relative = environment.clone();
    relative
        .variables
        .insert("PI_CODING_AGENT_DIR".into(), "relative/agent".into());
    let mut unknown = NativeFactory {
        bridge_executable: fixture.root.join("bridge-not-launched"),
        agents: Arc::new(AgentDirectory::with(builtin_catalog().unwrap(), relative)),
    };
    assert!(matches!(
        unknown.start(&context).err(),
        Some(E::UnsupportedConfiguration)
    ));
    assert_eq!(leftovers(&fixture), 0);
    // A started channel registers the reported record privately.
    let mut channel = factory.start(&context).unwrap();
    assert_eq!(
        channel.tool_projection(),
        Some(prismlab_host::LaunchToolProjection {
            lab_bridge: Some(prismlab_host::LabBridgeProjection::Configured),
            external_mcp: None,
            skills: None,
        })
    );
    assert_eq!(leftovers(&fixture), 1);
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut native = None;
    while native.is_none() {
        assert!(Instant::now() < deadline, "not ready");
        for event in channel.poll(64).unwrap() {
            if let ChannelEvent::Ready { native_session, .. } = event {
                native = Some(native_session);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    let native = native.unwrap();
    let lab = SessionId::new(context.session_id.clone()).unwrap();
    let record = load_pi_session_record(&fixture.private, &lab, &native).unwrap();
    assert!(record.ends_with(format!("{}.jsonl", native.as_str())));
    assert!(channel.shutdown().unwrap().complete);
    assert_eq!(leftovers(&fixture), 0);
    // Before the first prompt, v2 proves that no history would be lost.
    let mut resume = context.clone();
    resume.resume_native = Some(native.as_str().into());
    let mut empty = factory.start(&resume).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut empty_ready = None;
    while empty_ready.is_none() {
        assert!(Instant::now() < deadline, "empty session not ready");
        for event in empty.poll(64).unwrap() {
            if let ChannelEvent::Ready {
                native_session,
                resumed,
            } = event
            {
                empty_ready = Some((native_session, resumed));
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(empty_ready, Some((native.clone(), false)));
    assert!(empty.shutdown().unwrap().complete);
    assert_eq!(leftovers(&fixture), 0);
    // An unregistered UUID is not an empty-session proof.
    resume.resume_native = Some("20000000-0000-4000-8000-000000000000".into());
    assert!(matches!(
        factory.start(&resume).err(),
        Some(E::UnsupportedConfiguration)
    ));
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, b"{}\n").unwrap();
    resume.resume_native = Some(native.as_str().into());
    let mut channel = factory.start(&resume).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut resumed = None;
    while resumed.is_none() {
        assert!(Instant::now() < deadline, "not resumed");
        for event in channel.poll(64).unwrap() {
            if let ChannelEvent::Ready { resumed: flag, .. } = event {
                resumed = Some(flag);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(resumed, Some(true));
    assert!(channel.shutdown().unwrap().complete);
    assert_eq!(leftovers(&fixture), 0);
    // A registration that cannot be written is reported, not hidden.
    fs::remove_dir_all(fixture.private.join("pi-sessions")).unwrap();
    fs::write(fixture.private.join("pi-sessions"), b"").unwrap();
    let mut channel = factory.start(&context).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut events = Vec::new();
    while !events
        .iter()
        .any(|event| matches!(event, ChannelEvent::Ready { .. }))
    {
        assert!(Instant::now() < deadline, "not ready: {events:?}");
        events.extend(channel.poll(64).unwrap());
        thread::sleep(Duration::from_millis(10));
    }
    let diagnostic = events.iter().position(|event| {
        matches!(
            event,
            ChannelEvent::Diagnostic {
                code: "pi_session_record_unregistered"
            }
        )
    });
    let ready = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::Ready { .. }));
    assert!(diagnostic.is_some() && diagnostic < ready);
    // The non-blocking catalogue request may finish after Ready; it is not a
    // prompt and does not cross the session-record write barrier.
    let execution_commands = || {
        fs::read_to_string(fixture.workspace.join("pi-commands.log"))
            .unwrap()
            .lines()
            .filter(|line| *line != "get_commands")
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let commands_before = execution_commands();
    assert_eq!(
        channel.send_turn("blocked", "must not be sent"),
        Err(E::Storage)
    );
    assert_eq!(execution_commands(), commands_before);
    assert!(channel.shutdown().unwrap().complete);
    assert_eq!(leftovers(&fixture), 0);
    assert!(matches!(
        catalog_error(CatalogLaunchError::PrivateStateUnavailable),
        E::Storage
    ));
}

#[path = "native_pi.rs"]
mod pi_recovery;

fn direct_profile(runtime: NativeRuntime) -> serde_json::Value {
    serde_json::to_value(ProfileChoice {
        selection: NativeProfileSelection {
            runtime,
            source: NativeProfileSource::DirectLocal,
        },
        consent: NativeProfileConsent::default(),
    })
    .unwrap()
}

/// DirectLocal in the Web factory: it reads exactly the user configuration the
/// launcher's (here synthetic) environment names, opens Automatic only, and
/// refuses a restricted start before anything is prepared. The synthetic home
/// is never created and no executable is discovered or started.
#[test]
fn direct_local_reads_the_named_user_configuration_and_opens_automatic_only() {
    use prismlab_host::agent_config::builtin_catalog;
    let fixture = Fixture::new();
    let home = fixture.root.join("home");
    let environment = DiscoveryEnvironment {
        home: Some(home.clone()),
        ..DiscoveryEnvironment::default()
    };
    let mut factory = NativeFactory {
        bridge_executable: fixture.root.join("bridge-not-launched"),
        agents: Arc::new(AgentDirectory::with(
            builtin_catalog().unwrap(),
            environment.clone(),
        )),
    };
    let mut context = fixture.context();
    context.instance.runtime = AgentRuntime::Claude;
    context.instance.profile = Some(direct_profile(NativeRuntime::Claude));
    let claude = &context.instance;
    let change = |runtime: AgentRuntime, target_path: PathBuf| NativeConfigChange {
        runtime,
        target_path,
        categories: vec!["model".into()],
        applied_version: 3,
    };
    let settings = home.join(".claude").join("settings.json");
    assert!(factory.reads_native_config(claude, &change(AgentRuntime::Claude, settings.clone())));
    assert!(!factory.reads_native_config(
        claude,
        &change(
            AgentRuntime::Claude,
            fixture.root.join("elsewhere").join("settings.json")
        )
    ));
    let mut codex = claude.clone();
    codex.runtime = AgentRuntime::Codex;
    codex.profile = Some(direct_profile(NativeRuntime::Codex));
    let config = home.join(".codex").join("config.toml");
    assert!(reads_user_config(&environment, &codex, &config));
    assert!(!reads_user_config(&environment, &codex, &settings));
    // A profile naming another runtime than the instance never matches.
    let mut mismatched = claude.clone();
    mismatched.profile = Some(direct_profile(NativeRuntime::Codex));
    assert!(!reads_user_config(&environment, &mismatched, &config));
    // An explicit home variable names the root; the default home then does not.
    let mut explicit = environment.clone();
    let custom = fixture.root.join("custom-claude");
    explicit
        .variables
        .insert("CLAUDE_CONFIG_DIR".into(), custom.clone());
    assert!(reads_user_config(
        &explicit,
        claude,
        &custom.join("settings.json")
    ));
    assert!(!reads_user_config(&explicit, claude, &settings));
    assert!(!reads_user_config(
        &DiscoveryEnvironment::default(),
        claude,
        &settings
    ));
    // Isolated sources and a profile for the wrong runtime are never reached.
    let mut isolated = claude.clone();
    isolated.profile = Some(
        serde_json::to_value(ProfileChoice {
            selection: NativeProfileSelection {
                runtime: NativeRuntime::Claude,
                source: NativeProfileSource::PrivateLogin,
            },
            consent: NativeProfileConsent::default(),
        })
        .unwrap(),
    );
    assert!(!reads_user_config(&environment, &isolated, &settings));
    let mut catalog = claude.clone();
    catalog.runtime = AgentRuntime::Catalog("kimi".into());
    assert!(!reads_user_config(&environment, &catalog, &settings));

    // Modes: DirectLocal keeps native approval rules for Fine; Claude also
    // supports tool-free `/btw` fork, whereas Codex does not.
    assert!(factory.supports_mode(claude, ControlMode::Automatic));
    assert!(factory.supports_mode(claude, ControlMode::Fine));
    assert!(factory.supports_summary_only(claude));
    assert!(factory.supports_mode(&codex, ControlMode::Fine));
    assert!(!factory.supports_summary_only(&codex));
    assert!(factory.supports_summary_only(&isolated));
    assert!(factory.supports_mode(&isolated, ControlMode::Fine));

    // Availability names the terminal-history condition, or why it cannot run.
    let available = factory.profile_availability(NativeRuntime::Claude, claude);
    assert_eq!(available.availability, "available");
    assert!(available.detail.unwrap().contains(DIRECT_HISTORY_HINT));
    let unresolvable = NativeFactory {
        bridge_executable: fixture.root.join("bridge-not-launched"),
        agents: Arc::new(AgentDirectory::load(None, |_| None)),
    };
    assert_eq!(
        unresolvable
            .profile_availability(NativeRuntime::Claude, claude)
            .availability,
        "unsupported"
    );
    let mut unconfigured = claude.clone();
    unconfigured.profile = None;
    let required = factory.profile_availability(NativeRuntime::Claude, &unconfigured);
    assert_eq!(required.availability, "requires_authorization");
    assert!(required.detail.unwrap().contains("直接沿用本机配置"));
    assert_eq!(
        factory
            .profile_availability(NativeRuntime::Claude, &isolated)
            .availability,
        "available"
    );

    // Fine and summary-only are supported for Claude DirectLocal (reaching
    // executable discovery, where no synthetic executable is installed);
    // Codex DirectLocal refuses summary-only before discovery or preparation.
    context.mode = ControlMode::Fine;
    assert!(matches!(
        factory.start(&context),
        Err(E::ExecutorUnavailable)
    ));
    context.mode = ControlMode::Automatic;
    context.summary_only = true;
    assert!(matches!(
        factory.start(&context),
        Err(E::ExecutorUnavailable)
    ));
    let mut codex_summary = context.clone();
    codex_summary.instance = codex;
    assert!(matches!(
        factory.start(&codex_summary),
        Err(E::UnsupportedConfiguration)
    ));
    assert!(fs::read_dir(&fixture.private).unwrap().next().is_none());
    assert!(!home.exists());
    // A session bound to another root is a configuration refusal, retried
    // policy lookups stay busy, every other refusal is a capability limit.
    assert_eq!(
        launch_error(NativeProfileError::DirectRootChanged),
        E::ConfigurationChanged
    );
    assert_eq!(
        launch_error(NativeProfileError::DirectControlNotVerified),
        E::UnsupportedConfiguration
    );
}

#[test]
fn catalog_config_notifications_follow_the_confirmed_runtime_and_exact_native_target() {
    use prismlab_host::agent_config::{ConfigRuntime, builtin_catalog};
    let fixture = Fixture::new();
    // Bound workspace ancestor discovery (e.g. Droid's `.git` walk) and
    // executable ancestor discovery (CodeBuddy's 3-level `customization.json`
    // walk) inside this isolated temp fixture so host `$HOME/.git` or
    // `$HOME/.factory/settings.json` cannot leak into project override checks.
    fs::create_dir(fixture.workspace.join(".git")).unwrap();
    let bin_dir = fixture.root.join("bin/a/b");
    fs::create_dir_all(&bin_dir).unwrap();
    let environment = DiscoveryEnvironment {
        home: Some(fixture.root.join("home")),
        ..DiscoveryEnvironment::default()
    };
    let catalog = builtin_catalog().unwrap();
    let targets = crate::agent_config::additional_config_targets(&environment);
    for (config_runtime, target) in &targets {
        let id = config_runtime.id();
        let entry = catalog.get(id).unwrap();
        let executable = DiscoveredExecutable {
            discovered_path: bin_dir.join("unexecuted.exe"),
            executable: bin_dir.join("unexecuted.exe"),
            node_executable: None,
            package_name: None,
            package_version: None,
        };
        let workspace_aware = matches!(
            config_runtime,
            ConfigRuntime::Codebuddy | ConfigRuntime::Copilot | ConfigRuntime::Droid
        );
        let mut instance = fixture.context().instance;
        instance.runtime = AgentRuntime::Catalog(id.into());
        instance.profile = None;
        assert!(!reads_user_config(&environment, &instance, target));
        assert!(!reads_user_config_in(
            &environment,
            &instance,
            target,
            Some(fixture.workspace.as_path())
        ));
        instance.profile = Some(
            serde_json::to_value(CatalogLaunchAuthorization::new(entry, &executable).unwrap())
                .unwrap(),
        );
        // Workspace-aware runtimes conservatively refuse attribution without a
        // workspace to inspect for project overrides, and match when given one.
        assert_eq!(
            reads_user_config(&environment, &instance, target),
            !workspace_aware
        );
        assert!(reads_user_config_in(
            &environment,
            &instance,
            target,
            Some(fixture.workspace.as_path())
        ));
        assert!(!reads_user_config_in(
            &environment,
            &instance,
            &target.with_file_name("other-file.json"),
            Some(fixture.workspace.as_path())
        ));
        assert!(!reads_user_config_in(
            &DiscoveryEnvironment::default(),
            &instance,
            target,
            Some(fixture.workspace.as_path())
        ));
        instance.profile.as_mut().unwrap()["agent"] = json!("other-agent");
        assert!(!reads_user_config_in(
            &environment,
            &instance,
            target,
            Some(fixture.workspace.as_path())
        ));
        instance.profile.as_mut().unwrap()["agent"] = json!(id);
        if *config_runtime == ConfigRuntime::Pi {
            let mut explicit = environment.clone();
            explicit
                .variables
                .insert("PI_CODING_AGENT_DIR".into(), fixture.root.join("custom-pi"));
            assert!(!reads_user_config(&explicit, &instance, target));
            assert!(reads_user_config(
                &explicit,
                &instance,
                &fixture.root.join("custom-pi/settings.json")
            ));
        }
    }
}
