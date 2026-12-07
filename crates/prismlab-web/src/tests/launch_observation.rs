//! CONFIG DESIGN §6.2/§6.3 over a synthetic home, channel store and
//! executable: nothing reads the real user profile, starts an Agent or
//! contacts a provider. The argv/env checks build launch parts only.

use super::*;
use crate::{agent_config::Context, native::NativeFactory};
use prismlab_collaboration::{AgentRuntime, ChannelFactory, ControlMode, ProjectRegistration};
use prismlab_host::{
    CatalogLaunchAuthorization, NativeBridgeConfig, NativeControlMode, NativeLaunchParts,
    NativeLaunchRequest, NativeProfileConsent, NativeProfileRequest, NativeProfileSelection,
    NativeSessionMode,
    agent_config::{
        AclBackend, AgentConfigError, AgentConfigPaths, AgentConfigService, ApiAuthentication,
        ChannelInput, ChannelModel, ConfigRuntime, DiscoveredExecutable, DiscoveryEnvironment,
        ModelOrigin, NativeConfigAction, NativePreviewRequest, SecretUpdate, builtin_catalog,
    },
    direct_native_source, prepare_native_profile,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const KEY: &str = "synthetic-launch-observation-key";
const PREFIX: &str = "prismlab-launch-observation-";

struct FakeAcl;
impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    service: Arc<AgentConfigService>,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "{PREFIX}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let home = root.join("home");
        for path in [
            home.join(".codex"),
            home.join(".claude"),
            root.join("workspace"),
        ] {
            fs::create_dir_all(path).unwrap();
        }
        fs::write(home.join(".codex/config.toml"), "# user\n").unwrap();
        fs::write(home.join(".claude/settings.json"), "{}\n").unwrap();
        for name in ["agent.exe", "prismlab-bridge.exe"] {
            let path = root.join(name);
            let mut bytes = vec![0u8; 64 + 24 + 2];
            bytes[..2].copy_from_slice(b"MZ");
            bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
            bytes[64..68].copy_from_slice(b"PE\0\0");
            bytes[64 + 6..64 + 8].copy_from_slice(&1u16.to_le_bytes());
            bytes[64 + 20..64 + 22].copy_from_slice(&2u16.to_le_bytes());
            bytes[64 + 24..64 + 26].copy_from_slice(&0x20bu16.to_le_bytes());
            fs::write(&path, bytes).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let service = Arc::new(
            AgentConfigService::open_with_targets(
                AgentConfigPaths {
                    private_root: root.join("channels"),
                    claude_settings: home.join(".claude/settings.json"),
                    codex_config: home.join(".codex/config.toml"),
                    forbidden_roots: vec![root.join("workspace")],
                },
                crate::agent_config::additional_config_targets(&DiscoveryEnvironment {
                    home: Some(home.clone()),
                    ..DiscoveryEnvironment::default()
                }),
                Arc::new(FakeAcl),
            )
            .unwrap(),
        );
        Self {
            root,
            home,
            service,
        }
    }

    fn environment(&self) -> DiscoveryEnvironment {
        DiscoveryEnvironment {
            home: Some(self.home.clone()),
            ..DiscoveryEnvironment::default()
        }
    }

    fn directory(&self, environment: DiscoveryEnvironment) -> AgentDirectory {
        let channels = Context::configured(self.service.clone(), environment.clone(), None)
            .unwrap()
            .applied_channels();
        AgentDirectory::with(builtin_catalog().unwrap(), environment).with_channels(channels)
    }

    fn save(&self, id: &str, expected: u64, protocol: ApiProtocol, base_url: &str) -> u64 {
        self.service
            .put_channel(
                &format!("save-{id}-{expected}"),
                id,
                expected,
                ChannelInput {
                    name: format!("Channel {id}"),
                    preset_id: None,
                    provider_label: "Synthetic vendor".into(),
                    protocol,
                    base_url: base_url.into(),
                    auth: match protocol {
                        ApiProtocol::AnthropicMessages => ApiAuthentication::XApiKey,
                        _ => ApiAuthentication::Bearer,
                    },
                    key: SecretUpdate::Set { value: KEY.into() },
                    headers: Default::default(),
                    http_proxy: None,
                    models: vec![ChannelModel {
                        id: "channel-model".into(),
                        label: None,
                        origin: ModelOrigin::Manual,
                        observed_at: None,
                        ..Default::default()
                    }],
                    default_model: Some("channel-model".into()),
                    allow_loopback_http: false,
                },
            )
            .unwrap()
            .channel
            .version
    }

    fn write(&self, runtime: impl Into<ConfigRuntime>, command: &str, action: NativeConfigAction) {
        let runtime = runtime.into();
        let expected = self.service.applied(runtime).unwrap().version;
        let preview = self
            .service
            .preview(NativePreviewRequest {
                runtime,
                expected_version: expected,
                action,
            })
            .unwrap();
        self.service
            .confirm(command, &preview.preview_id, expected, true)
            .unwrap();
    }

    fn apply(&self, runtime: impl Into<ConfigRuntime>, command: &str, id: &str, version: u64) {
        self.write(
            runtime,
            command,
            NativeConfigAction::Apply {
                channel_id: id.into(),
                channel_version: version,
            },
        );
    }

    /// Launch parts of a cold resume of a DirectLocal session that was first
    /// created on this synthetic root, with the factory's model selection.
    fn resume_parts(&self, model: Option<String>, provider: Option<String>) -> NativeLaunchParts {
        let request = NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime: NativeRuntime::Codex,
                source: NativeProfileSource::DirectLocal,
            },
            workspace: self.root.join("workspace"),
            private_native_root: self.root.join("support"),
            direct_root: direct_native_source(NativeRuntime::Codex, &self.environment()),
            executable: self.root.join("agent.exe"),
            node_executable: None,
            runtime_version: Some("codex-cli 0.163.0".into()),
        };
        let prepared = prepare_native_profile(&request, &NativeProfileConsent::default()).unwrap();
        let launch = |session: NativeSessionMode| NativeLaunchRequest {
            reasoning_effort: None,
            reasoning_native_reset: false,
            bridge: NativeBridgeConfig {
                executable: self.root.join("prismlab-bridge.exe"),
                url: "http://127.0.0.1:3847/api/bridge/v1".into(),
                token: "synthetic-bridge-token".into(),
            },
            session,
            model: model.clone(),
            control: NativeControlMode::Automatic,
            restricted_builtin_tools: None,
            lab_session: Some("session-observed".into()),
            model_provider: provider.clone(),
        };
        let created = NativeLaunchRequest {
            model_provider: None,
            ..launch(NativeSessionMode::Create {
                native_session: None,
            })
        };
        prepared.launch_parts(&created).unwrap();
        prepared
            .launch_parts(&launch(NativeSessionMode::Resume {
                native_session: "thread-observed".into(),
            }))
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Only this fixture's own verified temporary child is removed.
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(PREFIX)
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

fn instance(runtime: AgentRuntime, source: Value, model: Option<&str>) -> AgentInstance {
    let selection_runtime = match runtime {
        AgentRuntime::Claude => "claude",
        _ => "codex",
    };
    AgentInstance {
        reasoning_effort: None,
        service_tier: None,
        fast_mode: None,
        ultracode: None,
        reasoning_native_reset: false,
        instance_id: "observed".into(),
        version: 1,
        label: "Observed".into(),
        runtime,
        model: model.map(Into::into),
        role_description: None,
        profile: Some(json!({
            "selection": {"runtime": selection_runtime, "source": source},
            "consent": {"copy_configuration": false, "copy_file_credentials": false},
        })),
    }
}

fn direct(runtime: AgentRuntime, model: Option<&str>) -> AgentInstance {
    instance(runtime, json!({"kind": "direct_local"}), model)
}

fn context(instance: AgentInstance, launch: LaunchObservation, resume: bool) -> ChannelContext {
    ChannelContext {
        frozen_tools: None,
        project: ProjectRegistration {
            project_id: "project".into(),
            name: "Project".into(),
            workspace: PathBuf::from("C:/workspace"),
            private_state: PathBuf::from("C:/private"),
        },
        instance,
        session_id: "session".into(),
        attempt_id: "attempt".into(),
        private_state: PathBuf::from("C:/private/profile"),
        resume_native: resume.then(|| "thread-observed".into()),
        bridge_url: "http://127.0.0.1:1/api/bridge/v1".into(),
        bridge_token: "synthetic".into(),
        mode: ControlMode::Automatic,
        summary_only: false,
        runtime_version: "codex-cli 0.163.0".into(),
        restricted_builtin_tools: None,
        launch,
    }
}

fn no_secret(text: &str) {
    for absent in [KEY, "https://", "example/v1", "experimental_bearer_token"] {
        assert!(!text.contains(absent), "{absent} leaked: {text}");
    }
}

#[test]
fn confirmed_catalog_sources_attribute_the_applied_channel_and_detect_drift() {
    let fixture = Fixture::new();
    let version = fixture.save(
        "catalog",
        0,
        ApiProtocol::OpenaiChat,
        "https://vendor.example/v1",
    );
    for config_runtime in [
        ConfigRuntime::OpenCode,
        ConfigRuntime::Pi,
        ConfigRuntime::Kimi,
        ConfigRuntime::Qwen,
    ] {
        let id = config_runtime.id();
        fixture.apply(config_runtime, &format!("apply-{id}"), "catalog", version);
        let agents = fixture.directory(fixture.environment());
        let catalog = builtin_catalog().unwrap();
        let executable = DiscoveredExecutable {
            discovered_path: fixture.root.join("agent.exe"),
            executable: fixture.root.join("agent.exe"),
            node_executable: None,
            package_name: None,
            package_version: None,
        };
        let mut selected = direct(AgentRuntime::Catalog(id.into()), Some("instance-model"));
        selected.profile = Some(
            serde_json::to_value(
                CatalogLaunchAuthorization::new(catalog.get(id).unwrap(), &executable).unwrap(),
            )
            .unwrap(),
        );
        let launch = observe(&agents, &selected, true);
        assert_eq!(launch.source_kind, "catalog");
        assert_eq!(launch.attribution, ChannelAttribution::LabChannel, "{id}");
        assert_eq!(launch.channel_id.as_deref(), Some("catalog"));
        assert_eq!(launch.requested_model.as_deref(), Some("instance-model"));
        assert_eq!(launch.requested_provider, None);
        no_secret(&serde_json::to_string(&launch).unwrap());
        // Same runtime with a different native home is outside this applied channel.
        let mut other_environment = fixture.environment();
        other_environment.home = Some(fixture.root.join("other-home"));
        let other = fixture.directory(other_environment);
        assert_eq!(
            observe(&other, &selected, false).attribution,
            ChannelAttribution::NoLabChannel
        );
    }
    let target = crate::agent_config::additional_config_targets(&fixture.environment())
        [&ConfigRuntime::OpenCode]
        .clone();
    let mut document: Value = serde_json::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
    document["model"] = json!("externally-changed");
    fs::write(target, serde_json::to_string(&document).unwrap()).unwrap();
    let catalog = builtin_catalog().unwrap();
    let executable = DiscoveredExecutable {
        discovered_path: fixture.root.join("agent.exe"),
        executable: fixture.root.join("agent.exe"),
        node_executable: None,
        package_name: None,
        package_version: None,
    };
    let mut selected = direct(AgentRuntime::Catalog("opencode".into()), None);
    selected.profile = Some(
        serde_json::to_value(
            CatalogLaunchAuthorization::new(catalog.get("opencode").unwrap(), &executable).unwrap(),
        )
        .unwrap(),
    );
    assert_eq!(
        observe(&fixture.directory(fixture.environment()), &selected, false).attribution,
        ChannelAttribution::Drifted
    );
}

#[test]
fn a_codex_cold_resume_on_an_applied_channel_names_its_provider_and_approved_model() {
    let fixture = Fixture::new();
    let version = fixture.save(
        "research",
        0,
        ApiProtocol::OpenaiResponses,
        "https://vendor.example/v1",
    );
    fixture.apply(NativeRuntime::Codex, "apply", "research", version);
    let agents = Arc::new(fixture.directory(fixture.environment()));
    let codex = direct(AgentRuntime::Codex, None);
    let resumed = observe(&agents, &codex, true);
    assert_eq!(resumed.source_kind, "direct_local");
    assert_eq!(resumed.attribution, ChannelAttribution::LabChannel);
    assert_eq!(
        (resumed.channel_id.as_deref(), resumed.channel_version),
        (Some("research"), Some(1))
    );
    assert_eq!(resumed.channel_label.as_deref(), Some("Channel research"));
    assert_eq!(resumed.provider_label.as_deref(), Some("Synthetic vendor"));
    assert_eq!(resumed.protocol.as_deref(), Some("openai-responses"));
    assert_eq!(resumed.base_host.as_deref(), Some("vendor.example"));
    assert_eq!(resumed.channel_model.as_deref(), Some("channel-model"));
    assert_eq!(resumed.requested_model.as_deref(), Some("channel-model"));
    assert_eq!(resumed.requested_provider.as_deref(), Some("prismlab"));
    no_secret(&format!(
        "{resumed:?} {}",
        serde_json::to_string(&resumed).unwrap()
    ));
    // The factory reports the same facts it acts on.
    let factory = NativeFactory {
        bridge_executable: fixture.root.join("prismlab-bridge.exe"),
        agents: agents.clone(),
    };
    assert_eq!(factory.launch_observation(&codex, true), resumed);
    let (model, provider) = launch_model(
        NativeRuntime::Codex,
        &context(codex.clone(), resumed.clone(), true),
    );
    assert_eq!(
        (model.as_deref(), provider.as_deref()),
        (Some("channel-model"), Some("prismlab"))
    );
    // The resume request names them as typed thread overrides only.
    let parts = fixture.resume_parts(model, provider);
    assert_eq!(parts.codex_thread_options["modelProvider"], "prismlab");
    assert_eq!(parts.codex_thread_options["model"], "channel-model");
    // A DirectLocal cold resume is unattended like a new thread (2026-10-25).
    assert_eq!(parts.codex_thread_options["approvalPolicy"], "never");
    assert_eq!(parts.codex_thread_options["sandbox"], "danger-full-access");
    let argv: Vec<_> = parts
        .args
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect();
    no_secret(&format!("{argv:?} {:?}", parts.env));
    assert!(!argv.iter().any(|value| value.contains("model_provider")));
    assert!(!format!("{argv:?}").contains("vendor.example"));
    // The instance's (or a frozen task's) own model is the approved one.
    let pinned = direct(AgentRuntime::Codex, Some("instance-model"));
    let resumed = observe(&agents, &pinned, true);
    assert_eq!(resumed.requested_model.as_deref(), Some("instance-model"));
    assert_eq!(resumed.channel_model.as_deref(), Some("channel-model"));
    // A new thread loads the current configuration: nothing extra is named.
    let created = observe(&agents, &codex, false);
    assert_eq!(created.attribution, ChannelAttribution::LabChannel);
    assert_eq!(
        (
            created.requested_model.clone(),
            created.requested_provider.clone()
        ),
        (None, None)
    );
    assert_eq!(
        launch_model(
            NativeRuntime::Codex,
            &context(codex.clone(), created, false)
        ),
        (None, None)
    );
    // A context without the facts (or not resuming) keeps the old behavior.
    assert_eq!(
        launch_model(
            NativeRuntime::Codex,
            &context(pinned.clone(), LaunchObservation::default(), true)
        ),
        (Some("instance-model".into()), None)
    );
}

#[test]
fn unmanaged_saved_restored_and_drifted_configurations_are_not_attributed() {
    let fixture = Fixture::new();
    let agents = fixture.directory(fixture.environment());
    let codex = direct(AgentRuntime::Codex, None);
    let explicit = |agents: &AgentDirectory| {
        let launch = observe(agents, &codex, true);
        let chosen = launch_model(
            NativeRuntime::Codex,
            &context(codex.clone(), launch.clone(), true),
        );
        (launch, chosen)
    };
    let (launch, chosen) = explicit(&agents);
    assert_eq!(launch.attribution, ChannelAttribution::NoLabChannel);
    assert_eq!(chosen, (None, None));
    let parts = fixture.resume_parts(chosen.0, chosen.1);
    assert!(!parts.codex_thread_options.contains_key("modelProvider"));
    let first = fixture.save(
        "research",
        0,
        ApiProtocol::OpenaiResponses,
        "https://vendor.example/v1",
    );
    fixture.apply(NativeRuntime::Codex, "apply-first", "research", first);
    assert_eq!(
        explicit(&agents).0.attribution,
        ChannelAttribution::LabChannel
    );
    // Saved again but not re-applied: the file still has the older version.
    let second = fixture.save(
        "research",
        first,
        ApiProtocol::OpenaiResponses,
        "https://second.example/v1",
    );
    let (launch, chosen) = explicit(&agents);
    assert_eq!(launch.attribution, ChannelAttribution::ChannelChanged);
    assert_eq!(launch.channel_id, None, "nothing is attributed");
    assert_eq!(chosen, (None, None));
    fixture.write(NativeRuntime::Codex, "restore", NativeConfigAction::Restore);
    assert_eq!(
        explicit(&agents).0.attribution,
        ChannelAttribution::NoLabChannel
    );
    fixture.apply(NativeRuntime::Codex, "apply-second", "research", second);
    let launch = explicit(&agents).0;
    assert_eq!(launch.attribution, ChannelAttribution::LabChannel);
    assert_eq!(launch.base_host.as_deref(), Some("second.example"));
    // An owned field edited outside Lab is drift: launched as it is.
    let path = fixture.home.join(".codex/config.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("second.example", "edited.example")).unwrap();
    let (launch, chosen) = explicit(&agents);
    assert_eq!(launch.attribution, ChannelAttribution::Drifted);
    assert_eq!(
        (launch.channel_label, launch.base_host, launch.channel_model),
        (None, None, None)
    );
    assert_eq!(chosen, (None, None));
}

#[test]
fn other_sources_runtimes_roots_and_an_unready_store_attribute_no_channel() {
    let fixture = Fixture::new();
    let version = fixture.save(
        "research",
        0,
        ApiProtocol::OpenaiResponses,
        "https://vendor.example/v1",
    );
    fixture.apply(NativeRuntime::Codex, "apply-codex", "research", version);
    let agents = fixture.directory(fixture.environment());
    let copy = instance(
        AgentRuntime::Codex,
        json!({"kind": "copy_local", "source_root": fixture.home.join(".codex"), "include_tools": false, "copy_file_credentials": false}),
        Some("instance-model"),
    );
    let launch = observe(&agents, &copy, true);
    assert_eq!(
        (launch.source_kind.as_str(), launch.attribution),
        ("copy_local", ChannelAttribution::PrivateProfile)
    );
    assert_eq!(launch.requested_model.as_deref(), Some("instance-model"));
    assert_eq!(
        launch_model(NativeRuntime::Codex, &context(copy, launch, true)),
        (Some("instance-model".into()), None)
    );
    for (source, kind) in [
        ("private_login", "private_login"),
        ("environment_only", "environment_only"),
    ] {
        let launch = observe(
            &agents,
            &instance(AgentRuntime::Codex, json!({"kind": source}), None),
            true,
        );
        assert_eq!(launch.source_kind, kind);
        assert_eq!(launch.attribution, ChannelAttribution::PrivateProfile);
    }
    let mut unconfirmed = direct(AgentRuntime::Codex, Some("m"));
    unconfirmed.profile = None;
    let launch = observe(&agents, &unconfirmed, true);
    assert_eq!(
        (launch.source_kind.as_str(), launch.attribution),
        ("unknown", ChannelAttribution::Unknown)
    );
    let catalog = AgentInstance {
        runtime: AgentRuntime::Catalog("opencode".into()),
        profile: None,
        ..direct(AgentRuntime::Codex, Some("m"))
    };
    let launch = observe(&agents, &catalog, true);
    assert_eq!(
        (launch.source_kind.as_str(), launch.attribution),
        ("catalog", ChannelAttribution::Unknown)
    );
    assert_eq!(launch.requested_model.as_deref(), Some("m"));
    // A profile confirmed for the other runtime is not attributed.
    let mut mismatch = direct(AgentRuntime::Codex, None);
    mismatch.profile.as_mut().unwrap()["selection"]["runtime"] = json!("claude");
    assert_eq!(
        observe(&agents, &mismatch, true).attribution,
        ChannelAttribution::Unknown
    );
    // This Lab's environment names another Codex root: the written file is
    // not the one this instance reads.
    let mut elsewhere = fixture.environment();
    elsewhere
        .variables
        .insert("CODEX_HOME".into(), fixture.root.join("other-codex"));
    let moved = fixture.directory(elsewhere);
    assert_eq!(
        observe(&moved, &direct(AgentRuntime::Codex, None), true).attribution,
        ChannelAttribution::NoLabChannel
    );
    // Channel management not enabled for this Lab.
    let disabled = AgentDirectory::with(builtin_catalog().unwrap(), fixture.environment());
    assert_eq!(
        observe(&disabled, &direct(AgentRuntime::Codex, None), true).attribution,
        ChannelAttribution::Unavailable
    );
    // Claude: the channel is attributed, but no provider is ever named.
    let version = fixture.save(
        "messages",
        0,
        ApiProtocol::AnthropicMessages,
        "https://vendor.example/anthropic",
    );
    fixture.apply(NativeRuntime::Claude, "apply-claude", "messages", version);
    let claude = direct(AgentRuntime::Claude, Some("claude-instance"));
    let launch = observe(&agents, &claude, true);
    assert_eq!(launch.attribution, ChannelAttribution::LabChannel);
    assert_eq!(launch.protocol.as_deref(), Some("anthropic-messages"));
    assert_eq!(launch.channel_model.as_deref(), Some("channel-model"));
    assert_eq!(launch.requested_model.as_deref(), Some("claude-instance"));
    assert_eq!(launch.requested_provider, None);
    no_secret(&serde_json::to_string(&launch).unwrap());
    assert_eq!(
        launch_model(NativeRuntime::Claude, &context(claude, launch, true)),
        (Some("claude-instance".into()), None)
    );
}
