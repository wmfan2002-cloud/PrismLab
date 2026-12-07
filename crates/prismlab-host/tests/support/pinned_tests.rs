use super::*;
use prismlab_application::{ToolResourceKind, ToolResourceRef, ToolResourceScope};
use prismlab_host::agent_config::{
    AclBackend, AgentConfigError, AgentConfigPaths, AgentConfigService, SecretUpdate,
    resources::{ArgumentsUpdate, McpTransport, ResourceInput, SkillBundle, SkillFile},
};
use prismlab_host::{
    NativeProfileConsent, NativeProfileRequest, NativeProfileSelection, NativeProfileSource,
    NativeRuntime, prepare_native_profile,
};
use std::{collections::BTreeMap, path::Path, sync::Arc};
const SECRET: &str = "PRIVATE_PINNED_MCP_CREDENTIAL";
struct FakeAcl;
impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}

fn prepared(
    space: &Space,
) -> (
    prismlab_host::agent_config::resources::PreparedResources,
    AgentConfigService,
) {
    let store = AgentConfigService::open_with_acl(
        AgentConfigPaths {
            private_root: space.root.join("library"),
            claude_settings: space.root.join("unused/claude.json"),
            codex_config: space.root.join("unused/codex.toml"),
            forbidden_roots: vec![space.work.clone()],
        },
        Arc::new(FakeAcl),
    )
    .unwrap();
    store.put_resource("skill", "review", 0, ResourceInput::Skill { name:"Review".into(), description:"Synthetic".into(), bundle:SkillBundle { files:vec![SkillFile { path:"SKILL.md".into(), text:"---\nname: native-review\ndescription: Synthetic\n---\nCheck evidence".into() }, SkillFile { path:"refs/method.md".into(), text:"Captured version one".into() }] } }).unwrap();
    store
        .put_resource(
            "mcp",
            "docs",
            0,
            ResourceInput::Mcp {
                name: "Docs".into(),
                description: "Synthetic".into(),
                transport: McpTransport::Stdio,
                command: Some("synthetic-unused-mcp".into()),
                url: None,
                args: ArgumentsUpdate::Set {
                    value: vec![SECRET.into()],
                },
                env: BTreeMap::from([(
                    "PRIVATE_KEY".into(),
                    SecretUpdate::Set {
                        value: SECRET.into(),
                    },
                )]),
                headers: BTreeMap::new(),
                allow_private_network: false,
            },
        )
        .unwrap();
    let scope = ToolResourceScope {
        project_id: "project".into(),
        conversation_id: "conversation".into(),
    };
    let refs = vec![
        ToolResourceRef {
            resource_id: "review".into(),
            version: "1".into(),
            kind: ToolResourceKind::Skill,
        },
        ToolResourceRef {
            resource_id: "docs".into(),
            version: "1".into(),
            kind: ToolResourceKind::Mcp,
        },
    ];
    let frozen = store.freeze_resources(&scope, "grant", &refs).unwrap();
    let capture = store.captured_resources(&scope, &frozen).unwrap();
    let profile = prepare_native_profile(
        &NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime: NativeRuntime::Codex,
                source: NativeProfileSource::EnvironmentOnly,
            },
            workspace: space.work.clone(),
            private_native_root: space.private.clone(),
            direct_root: None,
            executable: space.plan("codex", "").executable,
            node_executable: None,
            runtime_version: None,
        },
        &NativeProfileConsent::default(),
    )
    .unwrap();
    let projected = profile.project_pinned_resources(&capture).unwrap();
    assert!(!format!("{projected:?}").contains(SECRET));
    assert!(
        std::fs::read_to_string(space.private.join("config.toml"))
            .unwrap()
            .contains(SECRET)
    );
    store.delete_resource("remove-skill", "review", 1).unwrap();
    store.delete_resource("remove-mcp", "docs", 1).unwrap();
    assert!(store.restore_frozen_resources(&scope, &frozen).is_ok());
    let restored = store.captured_resources(&scope, &frozen).unwrap();
    profile.project_pinned_resources(&restored).unwrap();
    (projected, store)
}
fn plan(space: &Space, behavior: &str) -> ChannelLaunch {
    let mut plan = space.plan("codex", behavior);
    plan.arguments[0] = "codex-pinned".into();
    plan
}
fn wire(space: &Space) -> Vec<serde_json::Value> {
    std::fs::read_to_string(space.work.join("pinned-wire.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn pinned_true_producer_projects_private_config_discovers_exact_skill_and_types_each_turn() {
    for (resume, behavior) in [(false, "ok"), (true, "ordinary-path")] {
        let space = Space::new();
        let (prepared, _store) = prepared(&space);
        let mut launch = plan(&space, behavior);
        if resume {
            launch.resume_native = Some(NativeSessionId::new("registered-pinned-thread").unwrap());
        }
        assert!(!format!("{:?}", launch.arguments).contains(SECRET));
        let mut channel =
            SessionChannel::spawn_with_resources(launch, &Permit(true), Some(prepared)).unwrap();
        let mut events = input_ready(&mut channel);
        for id in ["one", "two"] {
            channel
                .send_turn(id, "A text mentioning review alone is not authorization")
                .unwrap();
            events.extend(ended(&mut channel));
        }
        let report = channel.pinned_report().unwrap();
        assert_eq!(report.skill_catalog, "discovered");
        assert_eq!(report.discovered_skills, ["review"]);
        assert_eq!(report.input_written_turns, ["one", "two"]);
        assert_eq!(report.full_skill_content_loaded, None);
        shutdown(&mut channel);
        let requests = wire(&space);
        let methods = requests
            .iter()
            .filter_map(|frame| frame["method"].as_str())
            .collect::<Vec<_>>();
        assert!(
            methods
                .iter()
                .position(|method| *method == "skills/extraRoots/set")
                .unwrap()
                < methods
                    .iter()
                    .position(|method| *method == "skills/list")
                    .unwrap()
        );
        for turn in requests
            .iter()
            .filter(|frame| frame["method"] == "turn/start")
        {
            assert_eq!(turn["params"]["input"][1]["type"], "skill");
            assert_eq!(turn["params"]["input"][1]["name"], "native-review");
            assert!(
                turn["params"]["input"][1]["path"]
                    .as_str()
                    .unwrap()
                    .ends_with("SKILL.md")
            );
        }
        assert!(!format!("{events:?}").contains(SECRET));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::Unassociated { .. }))
        );
    }
}

#[test]
fn pinned_missing_disabled_or_partial_catalog_blocks_input_without_raw_catalog_leaks() {
    for behavior in ["missing", "disabled", "partial", "bad-ack"] {
        let space = Space::new();
        let (prepared, _) = prepared(&space);
        let mut channel = SessionChannel::spawn_with_resources(
            plan(&space, behavior),
            &Permit(true),
            Some(prepared),
        )
        .unwrap();
        let events = collect_until(&mut channel, |events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    ChannelEvent::Diagnostic {
                        code: "native_pinned_resources_unconfirmed"
                    }
                )
            })
        });
        assert!(!channel.is_ready());
        assert!(channel.send_turn("blocked", "No input").is_err());
        assert!(!format!("{events:?}").contains("PRIVATE_CATALOG_SENTINEL"));
        shutdown(&mut channel);
        assert!(
            !wire(&space)
                .iter()
                .any(|frame| frame["method"] == "turn/start" || frame["method"] == "thread/start")
        );
    }
}

#[test]
fn pinned_tampered_run_copy_is_refused_instead_of_recreated() {
    let space = Space::new();
    let (_, store) = prepared(&space);
    let scope = ToolResourceScope {
        project_id: "project".into(),
        conversation_id: "conversation".into(),
    };
    let refs = vec![
        ToolResourceRef {
            resource_id: "review".into(),
            version: "1".into(),
            kind: ToolResourceKind::Skill,
        },
        ToolResourceRef {
            resource_id: "docs".into(),
            version: "1".into(),
            kind: ToolResourceKind::Mcp,
        },
    ];
    let frozen = store.freeze_resources(&scope, "grant", &refs).unwrap();
    let capture = store.captured_resources(&scope, &frozen).unwrap();
    std::fs::write(
        space.private.join("pinned-skills/review/SKILL.md"),
        "tampered",
    )
    .unwrap();
    let profile = prepare_native_profile(
        &NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime: NativeRuntime::Codex,
                source: NativeProfileSource::EnvironmentOnly,
            },
            workspace: space.work.clone(),
            private_native_root: space.private.clone(),
            direct_root: None,
            executable: space.plan("codex", "").executable,
            node_executable: None,
            runtime_version: None,
        },
        &NativeProfileConsent::default(),
    )
    .unwrap();
    assert!(profile.project_pinned_resources(&capture).is_err());
    assert_eq!(
        std::fs::read_to_string(space.private.join("pinned-skills/review/SKILL.md")).unwrap(),
        "tampered"
    );
}

#[test]
fn pinned_extra_skill_files_or_reserved_mcp_servers_are_refused() {
    for kind in ["extra-file", "extra-directory", "extra-server"] {
        let space = Space::new();
        let (_, store) = prepared(&space);
        let scope = ToolResourceScope {
            project_id: "project".into(),
            conversation_id: "conversation".into(),
        };
        let refs = vec![
            ToolResourceRef {
                resource_id: "review".into(),
                version: "1".into(),
                kind: ToolResourceKind::Skill,
            },
            ToolResourceRef {
                resource_id: "docs".into(),
                version: "1".into(),
                kind: ToolResourceKind::Mcp,
            },
        ];
        let frozen = store.freeze_resources(&scope, "grant", &refs).unwrap();
        let capture = store.captured_resources(&scope, &frozen).unwrap();
        match kind {
            "extra-file" => std::fs::write(
                space.private.join("pinned-skills/review/extra.md"),
                "unapproved",
            )
            .unwrap(),
            "extra-directory" => {
                std::fs::create_dir(space.private.join("pinned-skills/unapproved")).unwrap()
            }
            _ => {
                let path = space.private.join("config.toml");
                let mut config = std::fs::read_to_string(&path).unwrap();
                config.push_str(
                    "\n[mcp_servers.prismlab_resource_unapproved]\ncommand = 'unapproved'\n",
                );
                std::fs::write(path, config).unwrap();
            }
        }
        let profile = prepare_native_profile(
            &NativeProfileRequest {
                selection: NativeProfileSelection {
                    runtime: NativeRuntime::Codex,
                    source: NativeProfileSource::EnvironmentOnly,
                },
                workspace: space.work.clone(),
                private_native_root: space.private.clone(),
                direct_root: None,
                executable: space.plan("codex", "").executable,
                node_executable: None,
                runtime_version: None,
            },
            &NativeProfileConsent::default(),
        )
        .unwrap();
        assert!(
            profile.project_pinned_resources(&capture).is_err(),
            "{kind}"
        );
    }
}

#[test]
fn pinned_private_login_derivative_preserves_credentials_and_captured_source_configuration() {
    let space = Space::new();
    let profile = prepare_native_profile(
        &NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime: NativeRuntime::Codex,
                source: NativeProfileSource::PrivateLogin,
            },
            workspace: space.work.clone(),
            private_native_root: space.private.clone(),
            direct_root: None,
            executable: space.plan("codex", "").executable,
            node_executable: None,
            runtime_version: None,
        },
        &NativeProfileConsent::default(),
    )
    .unwrap();
    let auth = r#"{"synthetic":"PRIVATE_LOGIN_SENTINEL"}"#;
    std::fs::write(space.private.join("auth.json"), auth).unwrap();
    std::fs::write(
        space.private.join("config.toml"),
        "model = 'original-model'\n",
    )
    .unwrap();
    let destination = space.root.join("pinned-home");
    let derived = profile.for_pinned_run(&destination).unwrap();
    assert_eq!(
        std::fs::read_to_string(destination.join("auth.json")).unwrap(),
        auth
    );
    assert!(
        std::fs::read_to_string(destination.join("config.toml"))
            .unwrap()
            .contains("original-model")
    );
    assert!(
        std::fs::read_to_string(destination.join("config.toml"))
            .unwrap()
            .contains("cli_auth_credentials_store = \"file\"")
    );
    std::fs::write(
        space.private.join("config.toml"),
        "model = 'future-model'\n",
    )
    .unwrap();
    assert_eq!(
        profile
            .for_pinned_run(&destination)
            .unwrap()
            .private_native_root(),
        derived.private_native_root()
    );
    assert!(
        !std::fs::read_to_string(destination.join("config.toml"))
            .unwrap()
            .contains("future-model")
    );
    assert!(!format!("{derived:?}").contains("PRIVATE_LOGIN_SENTINEL"));
}

#[test]
fn pinned_stop_with_catalog_ack_pending_never_creates_a_thread_or_input() {
    let space = Space::new();
    let (prepared, _) = prepared(&space);
    let mut channel = SessionChannel::spawn_with_resources(
        plan(&space, "stop-pending"),
        &Permit(true),
        Some(prepared),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        channel.poll(128, Duration::from_millis(10));
        if std::fs::read_to_string(space.work.join("pinned-wire.jsonl")).is_ok_and(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .any(|frame| frame["method"] == "skills/list")
        }) {
            break;
        }
        assert!(Instant::now() < deadline);
    }
    shutdown(&mut channel);
    assert!(
        !wire(&space)
            .iter()
            .any(|frame| frame["method"] == "thread/start" || frame["method"] == "turn/start")
    );
    assert!(
        channel
            .pinned_report()
            .unwrap()
            .input_written_turns
            .is_empty()
    );
}
