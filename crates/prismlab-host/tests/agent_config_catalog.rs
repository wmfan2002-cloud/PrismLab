use prismlab_host::agent_config::{
    AgentCatalog, CapabilityAssessment, CapabilityStatus, CatalogError, CatalogEvidence,
    CatalogPlatform, ConfigWriter, ControlDriver, EvidenceKind, HotReloadState, InstallShell,
    IntegrationStatus, LabToolsStrategy, PathRule, ResumeModelPolicy, ResumeStrategy,
    VerificationStatus, builtin_catalog,
};
use serde_json::{Value, json};
use std::time::Duration;

fn document() -> Value {
    serde_json::to_value(builtin_catalog().unwrap()).unwrap()
}

fn agent<'a>(document: &'a Value, id: &str) -> &'a Value {
    document["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap()
}

fn agent_mut<'a>(document: &'a mut Value, id: &str) -> &'a mut Value {
    document["agents"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["id"] == id)
        .unwrap()
}

// The original versioned audit is independent of priority and file placement.
const VERSIONED_AGENTS: &[&str] = &[
    "claude",
    "codex",
    "opencode",
    "gemini",
    "antigravity",
    "pi",
    "stepcode",
    "omp",
    "hermes",
    "kimi",
    "droid",
    "grok-build",
    "codebuddy",
];

fn rejected(document: &Value) -> CatalogError {
    AgentCatalog::from_json(&document.to_string()).unwrap_err()
}

#[test]
fn shipped_catalog_is_valid_and_orders_all_twenty_six_agents_by_priority() {
    let catalog = builtin_catalog().unwrap();
    assert_eq!(catalog.schema_version, 1);
    let ids: Vec<_> = catalog
        .agents
        .iter()
        .map(|agent| agent.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "claude",
            "codex",
            "antigravity",
            "pi",
            "opencode",
            "grok-build",
            "cursor",
            "copilot",
            "kimi",
            "dsh",
            "mimocode",
            "minimax-code",
            "qwen",
            "codebuddy",
            "mistral",
            "omp",
            "hermes",
            "droid",
            "cline",
            "commandcode",
            "kilocode",
            "snow",
            "stepcode",
            "amp",
            "gemini",
            "devin"
        ]
    );
    assert_eq!(ids.len(), 26);
    assert_eq!(
        AgentCatalog::from_json(&document().to_string()).unwrap(),
        catalog
    );
    assert!(catalog.get("missing").is_none());
    assert_eq!(
        catalog
            .get("antigravity")
            .unwrap()
            .control
            .as_ref()
            .unwrap()
            .command,
        ["{exe}", "acp"]
    );
    assert_eq!(
        catalog.get("claude").unwrap().config_writer,
        ConfigWriter::Claude
    );
    assert_eq!(
        catalog.get("codex").unwrap().config_writer,
        ConfigWriter::Codex
    );
    assert_eq!(
        catalog.get("codebuddy").unwrap().executable_names,
        ["codebuddy", "codebuddy-code", "cbc"]
    );
    assert!(
        catalog
            .get("grok-build")
            .unwrap()
            .identity_signals
            .require_identity
    );
    assert_eq!(
        catalog.get("grok-build").unwrap().config_paths[0].alternatives,
        ["{env:GROK_HOME}", "{home}/.grok"]
    );
}

#[test]
fn catalog_preserves_integration_and_evidence_boundaries() {
    for entry in builtin_catalog().unwrap().agents {
        for capability in [
            &entry.capabilities.coordinator,
            &entry.capabilities.worker,
            &entry.capabilities.exact_resume,
            &entry.capabilities.structured_events,
            &entry.capabilities.pre_execution_approval,
            &entry.capabilities.disable_all_tools,
            &entry.capabilities.model_override,
            &entry.capabilities.lab_tool_injection,
        ] {
            assert!(!capability.evidence.is_empty());
            if VERSIONED_AGENTS.contains(&entry.id.as_str()) {
                assert!(
                    capability
                        .evidence
                        .iter()
                        .all(|evidence| evidence.version.is_some())
                );
            } else {
                assert_eq!(capability.status, CapabilityStatus::Unknown);
                assert!(!capability.verified());
            }
        }
        let native = matches!(entry.id.as_str(), "claude" | "codex");
        let tested = matches!(
            entry.id.as_str(),
            "claude" | "codex" | "opencode" | "pi" | "kimi"
        );
        // The other ACP entries resolve to an experimental launch; Step stays blocked.
        let pending = entry.control.as_ref().is_some_and(|control| {
            control.driver == ControlDriver::Acp
                || (control.driver == ControlDriver::PiRpc && control.bridge_conflicts.is_some())
        });
        let expected = if tested {
            IntegrationStatus::Integrated
        } else if pending {
            IntegrationStatus::Experimental
        } else {
            IntegrationStatus::NotIntegrated
        };
        assert_eq!(entry.integration_status, expected);
        assert_eq!(
            entry.capabilities.pre_execution_approval.status,
            if matches!(entry.id.as_str(), "opencode" | "pi") {
                CapabilityStatus::Unsupported
            } else {
                CapabilityStatus::Unknown
            }
        );
        if tested {
            assert_eq!(
                entry.capabilities.coordinator.status,
                CapabilityStatus::Supported
            );
            assert_eq!(
                entry.capabilities.worker.status,
                CapabilityStatus::Supported
            );
        } else {
            assert_eq!(
                entry.capabilities.coordinator.status,
                CapabilityStatus::Unknown
            );
            assert_eq!(entry.capabilities.worker.status, CapabilityStatus::Unknown);
        }
        if !native {
            assert_eq!(
                entry.capabilities.disable_all_tools.status,
                CapabilityStatus::Unknown
            );
        }
        assert!(entry.hot_reload_rules.iter().all(|rule| matches!(
            rule.state,
            HotReloadState::Live | HotReloadState::RequiresRestart | HotReloadState::Unknown
        )));
        for guide in entry.install_guides {
            assert_eq!(
                guide.can_copy(guide.shell),
                guide.status == VerificationStatus::Verified
            );
            if VERSIONED_AGENTS.contains(&entry.id.as_str()) {
                assert_eq!(guide.status, VerificationStatus::Verified);
            }
            if guide.shell == InstallShell::PowerShell {
                assert!(
                    guide
                        .command
                        .as_ref()
                        .is_none_or(|command| !command.contains("&&"))
                );
            }
        }
    }
}

#[test]
fn control_is_typed_and_supports_only_reviewed_families() {
    let catalog = builtin_catalog().unwrap();
    let claude = catalog.get("claude").unwrap().control.as_ref().unwrap();
    assert_eq!(claude.driver, ControlDriver::ClaudeStreamJson);
    assert_eq!(claude.lab_tools, LabToolsStrategy::ClaudeMcpConfig);
    let codex = catalog.get("codex").unwrap().control.as_ref().unwrap();
    assert_eq!(codex.driver, ControlDriver::CodexAppServer);
    assert!(codex.model_args.is_empty());
    let pi = catalog.get("pi").unwrap().control.as_ref().unwrap();
    assert_eq!(pi.driver, ControlDriver::PiRpc);
    assert_eq!(pi.resume, ResumeStrategy::SessionIdArg);
    assert_eq!(
        catalog
            .get("opencode")
            .unwrap()
            .control
            .as_ref()
            .unwrap()
            .resume,
        ResumeStrategy::AcpLoad
    );
}

#[test]
fn kimi_real_collaboration_evidence_does_not_attest_untested_modes_or_model_override() {
    let catalog = builtin_catalog().unwrap();
    let kimi = catalog.get("kimi").unwrap();
    assert_eq!(kimi.integration_status, IntegrationStatus::Integrated);
    assert!(kimi.automatic_only);
    for capability in [
        &kimi.capabilities.coordinator,
        &kimi.capabilities.worker,
        &kimi.capabilities.exact_resume,
        &kimi.capabilities.structured_events,
        &kimi.capabilities.lab_tool_injection,
    ] {
        assert_eq!(capability.status, CapabilityStatus::Supported);
        let tests = capability
            .evidence
            .iter()
            .filter(|evidence| evidence.is_runtime_test())
            .collect::<Vec<_>>();
        assert_eq!(tests.len(), 1);
        assert_eq!(tests[0].version.as_deref(), Some("2.2.0"));
        assert_eq!(tests[0].date, "2026-11-10");
        assert!(
            tests[0]
                .reference
                .starts_with(".workflow/.team/NATIVE-2026-11-10-kimi-collaboration/ACCEPTANCE.md#")
        );
    }
    for capability in [
        &kimi.capabilities.pre_execution_approval,
        &kimi.capabilities.disable_all_tools,
        &kimi.capabilities.model_override,
    ] {
        assert_eq!(capability.status, CapabilityStatus::Unknown);
        assert!(!capability.verified());
    }
    let bypass = kimi.control.as_ref().unwrap().auto_bypass.as_ref().unwrap();
    assert!(bypass.args.is_empty());
    assert!(bypass.env.is_empty());
}

#[test]
fn handshake_budget_is_optional_bounded_and_round_trips_without_migrating_old_entries() {
    let catalog = builtin_catalog().unwrap();
    for entry in &catalog.agents {
        if let Some(control) = &entry.control {
            let configured = match entry.id.as_str() {
                "opencode" => Some(120),
                "antigravity" | "dsh" | "kilocode" => Some(90),
                "grok-build" => Some(60),
                _ => None,
            };
            assert_eq!(control.handshake_timeout_secs, configured, "{}", entry.id);
            assert_eq!(
                control.handshake_timeout().unwrap(),
                Duration::from_secs(configured.unwrap_or(30))
            );
        }
    }
    for seconds in [5, 30, 120, 300] {
        let mut value = document();
        agent_mut(&mut value, "pi")["control"]["handshake_timeout_secs"] = json!(seconds);
        let loaded = AgentCatalog::from_json(&value.to_string()).unwrap();
        let control = loaded.get("pi").unwrap().control.as_ref().unwrap();
        assert_eq!(control.handshake_timeout_secs, Some(seconds));
        assert_eq!(
            control.handshake_timeout().unwrap(),
            Duration::from_secs(seconds)
        );
        assert_eq!(
            agent(&serde_json::to_value(&loaded).unwrap(), "pi")["control"]["handshake_timeout_secs"],
            seconds
        );
    }
    for seconds in [0, 4, 301, u64::MAX] {
        let mut value = document();
        agent_mut(&mut value, "opencode")["control"]["handshake_timeout_secs"] = json!(seconds);
        assert_eq!(rejected(&value), CatalogError::InvalidControl);
    }
    for bad in [json!(-1), json!(5.5), json!("120"), json!(true)] {
        let mut value = document();
        agent_mut(&mut value, "opencode")["control"]["handshake_timeout_secs"] = bad;
        assert_eq!(rejected(&value), CatalogError::InvalidJson);
    }
    let mut old = document();
    agent_mut(&mut old, "opencode")["control"]
        .as_object_mut()
        .unwrap()
        .remove("handshake_timeout_secs");
    let old = AgentCatalog::from_json(&old.to_string()).unwrap();
    let control = old.get("opencode").unwrap().control.as_ref().unwrap();
    assert_eq!(control.handshake_timeout_secs, None);
    assert_eq!(control.handshake_timeout(), Ok(Duration::from_secs(30)));
    assert!(
        serde_json::to_value(control)
            .unwrap()
            .get("handshake_timeout_secs")
            .is_none()
    );
}

#[test]
fn malformed_json_unknown_keys_and_unknown_driver_are_rejected() {
    assert_eq!(
        AgentCatalog::from_json("{secret-input").unwrap_err(),
        CatalogError::InvalidJson
    );
    for (pointer, value) in [
        ("/extra", json!(true)),
        ("/agents/0/control/driver", json!("shell")),
        ("/agents/0/control/resume", json!("latest")),
        ("/agents/0/control/lab_tools", json!("global_settings")),
        ("/agents/0/control/unreviewed", json!(true)),
        ("/agents/0/capabilities/model_override/unknown", json!(true)),
    ] {
        let mut value_document = document();
        if pointer == "/extra" {
            value_document["extra"] = value;
        } else if pointer.ends_with("/unreviewed") {
            value_document["agents"][0]["control"]["unreviewed"] = value;
        } else if pointer.ends_with("/unknown") {
            value_document["agents"][0]["capabilities"]["model_override"]["unknown"] = value;
        } else {
            *value_document.pointer_mut(pointer).unwrap() = value;
        }
        assert_eq!(rejected(&value_document), CatalogError::InvalidJson);
    }
}

#[test]
fn unsupported_schema_and_duplicate_agent_ids_are_rejected() {
    let mut value = document();
    value["schema_version"] = json!(2);
    assert_eq!(rejected(&value), CatalogError::UnsupportedSchema);
    value["schema_version"] = json!(1);
    value["agents"][1]["id"] = json!("claude");
    assert_eq!(rejected(&value), CatalogError::DuplicateId);
    value["agents"] = json!([]);
    assert!(AgentCatalog::from_json(&value.to_string()).is_ok());
}

#[test]
fn identifiers_executables_and_npm_identity_are_bounded() {
    for bad in [
        "",
        "Upper",
        "../agent",
        "a/b",
        "x y",
        "a;exec",
        &"x".repeat(81),
    ] {
        let mut value = document();
        value["agents"][0]["id"] = json!(bad);
        assert_eq!(rejected(&value), CatalogError::InvalidEntry);
    }
    for names in [
        json!([]),
        json!(["claude", "claude"]),
        json!(["../tool"]),
        json!(["a.exe"]),
        json!(["tool --exec"]),
    ] {
        let mut value = document();
        value["agents"][0]["executable_names"] = names;
        assert_eq!(rejected(&value), CatalogError::InvalidEntry);
    }
    for names in [
        json!(["@foo/../bad"]),
        json!(["@bad scope/pkg"]),
        json!(["bad//pkg"]),
        json!(["x", "x"]),
        json!(["/absolute"]),
    ] {
        let mut value = document();
        value["agents"][0]["identity_signals"]["npm_packages"] = names;
        assert_eq!(rejected(&value), CatalogError::InvalidEntry);
    }
    let mut value = document();
    agent_mut(&mut value, "antigravity")["identity_signals"]["require_identity"] = json!(true);
    assert_eq!(rejected(&value), CatalogError::InvalidEntry);
}

#[test]
fn control_rejects_shell_strings_metacharacters_and_unreviewed_placeholders() {
    for command in [
        json!("{exe} --acp"),
        json!(["powershell", "-Command", "tool"]),
    ] {
        let mut value = document();
        value["agents"][0]["control"]["command"] = command;
        assert!(AgentCatalog::from_json(&value.to_string()).is_err());
    }
    for argument in [
        "{workspace}",
        "{env:KEY}",
        "{model",
        "model}",
        "$(do-bad)",
        "x;y",
        "x|y",
        "x&y",
        ">file",
        "<file",
        "`exec`",
        "\"quoted\"",
        "'quoted'",
        "two words",
        "line\nnext",
        "",
        "{exe}",
    ] {
        let mut value = document();
        value["agents"][0]["control"]["model_args"] = json!([argument]);
        assert_eq!(
            rejected(&value),
            CatalogError::InvalidControl,
            "{argument:?}"
        );
    }
    let mut value = document();
    value["agents"][0]["control"]["command"] = json!([]);
    assert_eq!(rejected(&value), CatalogError::InvalidControl);
    value["agents"][0]["control"]["command"] = json!(["{exe}", "{exe}"]);
    assert_eq!(rejected(&value), CatalogError::InvalidControl);
    value["agents"][0]["control"]["command"] =
        json!(["{exe}", "--session={session_id}", "--model={model}"]);
    value["agents"][0]["control"]["model_args"] = json!([]);
    assert!(AgentCatalog::from_json(&value.to_string()).is_ok());
}

#[test]
fn path_templates_reject_arbitrary_paths_traversal_and_expansion() {
    for invalid in [
        "C:/Users/person",
        "/tmp/a",
        "relative",
        "{unknown}/a",
        "{home",
        "{home}/{appdata}",
        "{env:}/x",
        "{env:1BAD}/x",
        "{env:FOO-BAR}/x",
        "{home}/../a",
        "{home}/./a",
        "{home}//x",
        "{home}/a/",
        "{home}suffix",
        "{home}/a\\b",
        "{home}/*",
        "{home}/$HOME",
        "{home}/x:y",
    ] {
        let rule = PathRule {
            platform: CatalogPlatform::Any,
            alternatives: vec![invalid.to_owned()],
        };
        assert_eq!(
            rule.validate(),
            Err(CatalogError::InvalidPathTemplate),
            "{invalid}"
        );
    }
    for valid in [
        "{home}",
        "{appdata}/npm",
        "{localappdata}/A B/bin",
        "{env:_ROOT9}/.config/app",
    ] {
        PathRule {
            platform: CatalogPlatform::Any,
            alternatives: vec![valid.to_owned()],
        }
        .validate()
        .unwrap();
    }
    assert!(
        PathRule {
            platform: CatalogPlatform::Any,
            alternatives: vec![]
        }
        .validate()
        .is_err()
    );
}

#[test]
fn capability_claims_require_versioned_reviewed_evidence() {
    let mut value = document();
    value["agents"][0]["capabilities"]["coordinator"]["evidence"] = json!([]);
    assert_eq!(rejected(&value), CatalogError::InvalidEvidence);
    value["agents"][0]["capabilities"]["coordinator"]["status"] = json!("unknown");
    assert!(AgentCatalog::from_json(&value.to_string()).is_ok());
    for (kind, version) in [
        ("source", json!("2.1.296")),
        ("documentation", json!("2.1.296")),
        ("test", Value::Null),
    ] {
        let mut value = document();
        value["agents"][0]["capabilities"]["coordinator"]["evidence"][0]["kind"] = json!(kind);
        value["agents"][0]["capabilities"]["coordinator"]["evidence"][0]["version"] = version;
        assert_eq!(rejected(&value), CatalogError::InvalidEvidence);
    }
    let mut value = document();
    value["agents"][0]["capabilities"]["coordinator"]["status"] = json!("unsupported");
    assert!(AgentCatalog::from_json(&value.to_string()).is_ok());
}

#[test]
fn test_evidence_requires_version_and_date_at_every_catalog_entry_point() {
    let mut pointers = vec![
        ("claude", "/evidence/0".to_owned()),
        ("claude", "/control/evidence/0".to_owned()),
        ("claude", "/hot_reload_rules/0/evidence/0".to_owned()),
        ("gemini", "/notices/0/evidence/0".to_owned()),
        ("codebuddy", "/control/resume_check/evidence/0".to_owned()),
        ("pi", "/control/bridge_conflicts/evidence/0".to_owned()),
    ];
    for field in [
        "coordinator",
        "worker",
        "exact_resume",
        "structured_events",
        "pre_execution_approval",
        "disable_all_tools",
        "model_override",
        "lab_tool_injection",
    ] {
        pointers.push(("claude", format!("/capabilities/{field}/evidence/0")));
    }
    for (id, pointer) in pointers {
        let mut valid = document();
        *agent_mut(&mut valid, id).pointer_mut(&pointer).unwrap() = json!({
            "kind":"test", "version":"1.2.3", "date":"2026-10-24",
            "ref":"Synthetic metadata validation record; not a shipped attestation"
        });
        assert!(
            AgentCatalog::from_json(&valid.to_string()).is_ok(),
            "{pointer}"
        );
        for (field, invalid) in [
            ("version", Value::Null),
            ("version", json!("")),
            ("version", json!(" ")),
            ("date", json!("")),
            ("date", json!("2026-13-24")),
            ("ref", json!("")),
        ] {
            let mut value = valid.clone();
            agent_mut(&mut value, id).pointer_mut(&pointer).unwrap()[field] = invalid;
            assert_eq!(
                rejected(&value),
                CatalogError::InvalidEvidence,
                "{pointer}/{field}"
            );
        }
        let mut value = valid.clone();
        agent_mut(&mut value, id)
            .pointer_mut(&pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("version");
        assert_eq!(
            rejected(&value),
            CatalogError::InvalidEvidence,
            "{pointer}/version"
        );
        let mut value = valid;
        agent_mut(&mut value, id)
            .pointer_mut(&pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("date");
        assert_eq!(
            rejected(&value),
            CatalogError::InvalidJson,
            "{pointer}/date"
        );
    }
}

#[test]
fn runtime_test_helpers_require_complete_test_metadata_not_a_support_claim() {
    let valid = CatalogEvidence {
        kind: EvidenceKind::Test,
        version: Some("1.2.3".into()),
        date: "2026-10-24".into(),
        reference: "Synthetic helper input; not a shipped attestation".into(),
    };
    assert!(valid.is_runtime_test());
    for kind in [
        EvidenceKind::Help,
        EvidenceKind::Initialize,
        EvidenceKind::Source,
        EvidenceKind::Documentation,
    ] {
        let evidence = CatalogEvidence {
            kind,
            ..valid.clone()
        };
        assert!(!evidence.is_runtime_test());
        let assessment = CapabilityAssessment {
            status: CapabilityStatus::Supported,
            evidence: vec![evidence],
        };
        assert!(!assessment.verified());
    }
    type Edit = fn(&mut CatalogEvidence);
    let invalid: [Edit; 7] = [
        |item| item.version = None,
        |item| item.version = Some(String::new()),
        |item| item.version = Some("bad\nversion".into()),
        |item| item.date.clear(),
        |item| item.date = "2026-00-24".into(),
        |item| item.reference.clear(),
        |item| item.reference = "bad\nref".into(),
    ];
    for edit in invalid {
        let mut evidence = valid.clone();
        edit(&mut evidence);
        assert!(!evidence.is_runtime_test());
    }
    for status in [
        CapabilityStatus::Supported,
        CapabilityStatus::Unsupported,
        CapabilityStatus::Unknown,
    ] {
        let mut assessment = CapabilityAssessment {
            status,
            evidence: vec![],
        };
        assert!(!assessment.verified());
        assessment.evidence.push(valid.clone());
        assert!(assessment.verified());
    }
}

#[test]
fn current_antigravity_uses_native_acp_and_keeps_unverified_capabilities_explicit() {
    let catalog = builtin_catalog().unwrap();
    let entry = catalog.get("antigravity").unwrap();
    assert_eq!(entry.executable_names, ["agy", "antigravity"]);
    assert_eq!(entry.integration_status, IntegrationStatus::Experimental);
    assert_eq!(entry.config_writer, ConfigWriter::None);
    let control = entry.control.as_ref().unwrap();
    assert_eq!(control.driver, ControlDriver::Acp);
    assert_eq!(control.resume, ResumeStrategy::AcpLoad);
    assert_eq!(control.lab_tools, LabToolsStrategy::AcpSessionMcp);
    assert!(control.model_args.is_empty() && control.model_resume.is_none());
    assert_eq!(
        control.auto_bypass.as_ref().unwrap().args,
        ["--dangerously-skip-permissions"]
    );
    let capabilities = serde_json::to_value(&entry.capabilities).unwrap();
    for capability in capabilities.as_object().unwrap().values() {
        assert_eq!(capability["status"], "unknown");
        assert!(
            capability["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .all(|evidence| evidence["kind"] != "test")
        );
    }
    assert!(
        entry
            .notices
            .iter()
            .any(|notice| notice.message.contains("原生登录"))
    );
    assert!(
        entry
            .notices
            .iter()
            .any(|notice| notice.message.contains("deny"))
    );
    for guide in entry
        .install_guides
        .iter()
        .filter(|guide| guide.shell != InstallShell::Cmd)
    {
        assert_eq!(guide.checked_at, "2026-11-23");
        assert_eq!(guide.source_url, "https://antigravity.google/download/");
        assert!(
            guide
                .prerequisites
                .iter()
                .any(|text| text.contains("agy acp --login"))
        );
        assert!(guide.prerequisites.iter().any(|text| text.contains("旧版")));
    }
}

#[test]
fn each_native_writer_is_attached_to_its_own_agent_identity() {
    let catalog = builtin_catalog().unwrap();
    let expected = [
        ("claude", ConfigWriter::Claude),
        ("codex", ConfigWriter::Codex),
        ("opencode", ConfigWriter::OpenCode),
        ("pi", ConfigWriter::Pi),
        ("kimi", ConfigWriter::Kimi),
        ("qwen", ConfigWriter::Qwen),
        ("codebuddy", ConfigWriter::Codebuddy),
        ("copilot", ConfigWriter::Copilot),
        ("droid", ConfigWriter::Droid),
        ("grok-build", ConfigWriter::GrokBuild),
        ("dsh", ConfigWriter::Dsh),
    ];
    for (id, writer) in expected {
        assert_eq!(catalog.get(id).unwrap().config_writer, writer, "{id}");
    }
    assert_eq!(
        catalog
            .agents
            .iter()
            .filter(|entry| entry.config_writer != ConfigWriter::None)
            .count(),
        11
    );
    assert_eq!(
        catalog.get("cursor").unwrap().config_writer,
        ConfigWriter::None
    );
}

#[test]
fn amp_bridge_identity_setup_and_community_source_are_explicit_and_bounded() {
    let catalog = builtin_catalog().unwrap();
    let entry = catalog.get("amp").unwrap();
    assert_eq!(entry.executable_names, ["amp-acp"]);
    assert_eq!(entry.integration_status, IntegrationStatus::Experimental);
    assert!(
        entry
            .install_guides
            .iter()
            .all(|guide| serde_json::to_value(guide).unwrap()["source_kind"] == "community")
    );
    for change in [
        json!({"resume":"acp_load"}),
        json!({"command":["{exe}","--remote"]}),
        json!({"model_args":["--model","{model}"]}),
        json!({"lab_tools":"none"}),
    ] {
        let mut document = serde_json::to_value(&catalog).unwrap();
        let amp = document["agents"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|item| item["id"] == "amp")
            .unwrap();
        for (key, value) in change.as_object().unwrap() {
            amp["control"][key] = value.clone();
        }
        assert!(AgentCatalog::from_json(&document.to_string()).is_err());
    }
}

#[test]
fn shipped_capability_evidence_separates_runtime_tests_from_upstream_declarations() {
    let catalog = builtin_catalog().unwrap();
    for entry in &catalog.agents {
        let capability = &entry.capabilities;
        let tested = matches!(
            entry.id.as_str(),
            "claude" | "codex" | "opencode" | "pi" | "kimi"
        );
        assert_eq!(capability.coordinator.verified(), tested, "{}", entry.id);
        assert_eq!(capability.worker.verified(), tested, "{}", entry.id);
        assert_eq!(capability.exact_resume.verified(), tested, "{}", entry.id);
        assert_eq!(
            capability.structured_events.verified(),
            tested,
            "{}",
            entry.id
        );
        assert_eq!(
            capability.pre_execution_approval.verified(),
            entry.id == "opencode",
            "{}",
            entry.id
        );
        assert_eq!(
            capability.disable_all_tools.verified(),
            entry.id == "claude",
            "{}",
            entry.id
        );
        assert_eq!(
            capability.model_override.verified(),
            entry.id == "codex",
            "{}",
            entry.id
        );
        assert_eq!(
            capability.lab_tool_injection.verified(),
            tested,
            "{}",
            entry.id
        );
        assert_eq!(
            capability.exact_resume.status,
            if entry.id == "antigravity" || !VERSIONED_AGENTS.contains(&entry.id.as_str()) {
                CapabilityStatus::Unknown
            } else {
                CapabilityStatus::Supported
            },
            "{}",
            entry.id
        );
        assert_eq!(
            capability.structured_events.status,
            if entry.id == "antigravity" || !VERSIONED_AGENTS.contains(&entry.id.as_str()) {
                CapabilityStatus::Unknown
            } else {
                CapabilityStatus::Supported
            },
            "{}",
            entry.id
        );
    }
    let codex = &catalog.get("codex").unwrap().capabilities;
    assert!(
        codex
            .exact_resume
            .evidence
            .iter()
            .any(|item| item.kind == EvidenceKind::Help)
    );
    assert!(
        codex
            .model_override
            .evidence
            .iter()
            .any(|item| item.kind == EvidenceKind::Help)
    );
    let serialized = serde_json::to_string(&catalog).unwrap();
    assert!(!serialized.contains("驱动待合入"));
    assert!(!serialized.contains("pi-rpc 尚未实现"));
}

#[test]
fn r4_evidence_keeps_versions_negative_results_and_unverified_paths_distinct() {
    let catalog = builtin_catalog().unwrap();
    for (id, version) in [
        ("claude", "2.1.296"),
        ("codex", "0.163.0"),
        ("opencode", "1.19.3"),
        ("pi", "1.3.0"),
    ] {
        let entry = catalog.get(id).unwrap();
        for capability in [
            &entry.capabilities.coordinator,
            &entry.capabilities.worker,
            &entry.capabilities.exact_resume,
            &entry.capabilities.structured_events,
            &entry.capabilities.lab_tool_injection,
        ] {
            let evidence: Vec<_> = capability
                .evidence
                .iter()
                .filter(|item| item.is_runtime_test())
                .collect();
            assert!(!evidence.is_empty(), "{id}");
            assert!(evidence.iter().all(|item| {
                item.version.as_deref() == Some(version)
                    && item
                        .reference
                        .starts_with("docs/verification/RUNTIME_EVIDENCE.md#")
            }));
        }
    }
    let opencode = &catalog.get("opencode").unwrap().capabilities;
    assert_eq!(
        opencode.pre_execution_approval.status,
        CapabilityStatus::Unsupported
    );
    assert!(opencode.pre_execution_approval.verified());
    assert!(!opencode.model_override.verified());
    let pi = &catalog.get("pi").unwrap().capabilities;
    assert_eq!(
        pi.pre_execution_approval.status,
        CapabilityStatus::Unsupported
    );
    assert!(!pi.pre_execution_approval.verified());
    assert!(!pi.disable_all_tools.verified());
    // The cold-restart check independently attests the same Codex conversation;
    // it does not expand pre-execution approval or summary-only support.
    let codex = &catalog.get("codex").unwrap().capabilities;
    assert!(codex.model_override.verified());
    assert!(codex.exact_resume.verified());
    assert!(!codex.pre_execution_approval.verified());
    assert!(!codex.disable_all_tools.verified());
}

#[test]
fn evidence_dates_text_and_reload_rules_are_validated() {
    for (field, invalid) in [
        ("date", "2026-00-21"),
        ("date", "2026-10-00"),
        ("date", "2026-13-21"),
        ("date", "not-date"),
        ("version", ""),
        ("ref", ""),
        ("ref", "hidden\ncontent"),
    ] {
        let mut value = document();
        value["agents"][0]["evidence"][0][field] = json!(invalid);
        assert_eq!(rejected(&value), CatalogError::InvalidEvidence);
    }
    for invalid in [
        json!([]),
        json!([{"fields":[], "state":"unknown", "evidence":[]}]),
    ] {
        let mut value = document();
        value["agents"][0]["hot_reload_rules"] = invalid;
        assert_eq!(rejected(&value), CatalogError::InvalidEvidence);
    }
}

#[test]
fn install_guides_cannot_expose_unverified_commands() {
    let mut catalog = builtin_catalog().unwrap();
    let guide = &mut catalog.agents[0].install_guides[0];
    guide.status = VerificationStatus::Unverified;
    assert!(!guide.can_copy(guide.shell));
    assert_eq!(catalog.validate(), Err(CatalogError::InvalidInstallGuide));
    catalog.agents[0].install_guides[0].command = None;
    catalog.validate().unwrap();
    for (field, value) in [
        ("source_url", json!("http://example.com")),
        ("source_url", json!("https://user:secret@example.com")),
        ("checked_at", json!("")),
        ("method", json!("")),
        ("prerequisites", json!([""])),
        ("command", Value::Null),
    ] {
        let mut document = document();
        document["agents"][0]["install_guides"][0][field] = value;
        assert_eq!(rejected(&document), CatalogError::InvalidInstallGuide);
    }
}

#[test]
fn install_shell_is_required_and_only_three_exact_wire_values_are_accepted() {
    for (shell, wire) in [
        (InstallShell::PowerShell, "powershell"),
        (InstallShell::Cmd, "cmd"),
        (InstallShell::PosixSh, "posix_sh"),
    ] {
        assert_eq!(serde_json::to_value(shell).unwrap(), json!(wire));
        assert_eq!(
            serde_json::from_value::<InstallShell>(json!(wire)).unwrap(),
            shell
        );
    }
    let mut missing = document();
    missing["agents"][0]["install_guides"][0]
        .as_object_mut()
        .unwrap()
        .remove("shell");
    assert_eq!(rejected(&missing), CatalogError::InvalidJson);
    for shell in [
        json!("bash"),
        json!("power_shell"),
        json!("PowerShell"),
        json!(""),
        Value::Null,
        json!(["cmd"]),
    ] {
        let mut value = document();
        value["agents"][0]["install_guides"][0]["shell"] = shell;
        assert_eq!(rejected(&value), CatalogError::InvalidJson);
    }
}

#[test]
fn every_shipped_guide_is_shell_labelled_and_copying_requires_an_exact_shell_match() {
    let catalog = builtin_catalog().unwrap();
    let mut counts = [0, 0, 0];
    for guide in catalog
        .agents
        .iter()
        .flat_map(|entry| &entry.install_guides)
    {
        counts[match guide.shell {
            InstallShell::PowerShell => 0,
            InstallShell::Cmd => 1,
            InstallShell::PosixSh => 2,
        }] += 1;
        for shell in [
            InstallShell::PowerShell,
            InstallShell::Cmd,
            InstallShell::PosixSh,
        ] {
            assert_eq!(
                guide.can_copy(shell),
                shell == guide.shell && guide.status == VerificationStatus::Verified
            );
        }
        // These expectations lock the shipped data, not platform/shell rules:
        // Windows can also have POSIX shells; the UI applies both filters.
        match guide.platform {
            CatalogPlatform::Windows => assert!(matches!(
                guide.shell,
                InstallShell::PowerShell | InstallShell::Cmd
            )),
            CatalogPlatform::Macos | CatalogPlatform::Linux => {
                assert_eq!(guide.shell, InstallShell::PosixSh)
            }
            CatalogPlatform::Any => panic!("expected an explicit platform in the shipped guide"),
        }
        let mut unverified = guide.clone();
        unverified.status = VerificationStatus::Unverified;
        assert!(!unverified.can_copy(guide.shell));
        let mut absent = guide.clone();
        absent.command = None;
        assert!(!absent.can_copy(guide.shell));
    }
    assert_eq!(counts, [27, 2, 54]);
}

#[test]
fn official_windows_cmd_install_commands_never_copy_as_powershell() {
    let catalog = builtin_catalog().unwrap();
    for (id, url) in [
        ("claude", "https://claude.ai/install.cmd"),
        ("antigravity", "https://antigravity.google/cli/install.cmd"),
    ] {
        let guides = &catalog.get(id).unwrap().install_guides;
        let cmd: Vec<_> = guides
            .iter()
            .filter(|guide| guide.shell == InstallShell::Cmd)
            .collect();
        assert_eq!(cmd.len(), 1);
        let cmd = cmd[0];
        assert_eq!(cmd.platform, CatalogPlatform::Windows);
        assert_eq!(
            cmd.command.as_deref(),
            Some(
                format!("curl -fsSL {url} -o install.cmd && install.cmd && del install.cmd")
                    .as_str()
            )
        );
        assert_eq!(cmd.status, VerificationStatus::Verified);
        assert!(cmd.executes_remote_script);
        assert!(
            cmd.prerequisites
                .iter()
                .any(|item| item.contains("PowerShell 5.1"))
        );
        assert!(cmd.can_copy(InstallShell::Cmd));
        assert!(!cmd.can_copy(InstallShell::PowerShell));
        assert!(guides.iter().any(|guide| {
            guide.shell == InstallShell::PowerShell
                && guide
                    .command
                    .as_ref()
                    .is_some_and(|command| command.starts_with("irm "))
        }));
    }
    // Shell filtering is independent of platform, not an inferred mapping.
    let mut guide = catalog.get("claude").unwrap().install_guides[0].clone();
    guide.platform = CatalogPlatform::Linux;
    assert!(guide.can_copy(InstallShell::PowerShell));
    assert!(!guide.can_copy(InstallShell::PosixSh));
}

#[test]
fn npm_identities_are_locked_to_reviewed_product_packages_not_similar_names() {
    let catalog = builtin_catalog().unwrap();
    for (id, expected) in [
        ("claude", vec!["@anthropic-ai/claude-code"]),
        ("codex", vec!["@openai/codex"]),
        ("opencode", vec!["opencode-ai"]),
        ("gemini", vec!["@google/gemini-cli"]),
        ("antigravity", vec![]),
        (
            "pi",
            vec![
                "@earendil-works/pi-coding-agent",
                "@mariozechner/pi-coding-agent",
            ],
        ),
        ("omp", vec!["@oh-my-pi/pi-coding-agent"]),
        ("hermes", vec![]),
        ("kimi", vec!["@moonshot-ai/kimi-code"]),
        ("droid", vec!["droid"]),
        ("grok-build", vec![]),
        ("codebuddy", vec!["@tencent-ai/codebuddy-code"]),
    ] {
        assert_eq!(
            catalog.get(id).unwrap().identity_signals.npm_packages,
            expected,
            "{id}"
        );
    }
    for (id, code) in [
        ("hermes", "third_party_npm_hermes_agent"),
        ("droid", "droid_unscoped_npm_package"),
        ("omp", "omp_bun_package_install"),
    ] {
        let notices = &catalog.get(id).unwrap().notices;
        assert!(notices.iter().any(|notice| notice.code == code
            && !notice.message.is_empty()
            && !notice.evidence.is_empty()));
    }
    let omp = catalog.get("omp").unwrap();
    assert!(
        omp.install_guides
            .iter()
            .all(|guide| !guide.command.as_ref().unwrap().starts_with("npm"))
    );
    for platform in [
        CatalogPlatform::Windows,
        CatalogPlatform::Macos,
        CatalogPlatform::Linux,
    ] {
        assert!(
            omp.install_guides
                .iter()
                .any(|guide| guide.platform == platform
                    && guide.command.as_deref()
                        == Some("bun install -g @oh-my-pi/pi-coding-agent"))
        );
    }
}

#[test]
fn gemini_replacement_notice_is_nonblocking_and_does_not_redefine_capabilities() {
    let catalog = builtin_catalog().unwrap();
    let gemini = catalog.get("gemini").unwrap();
    let notice = gemini
        .notices
        .iter()
        .find(|notice| notice.code == "gemini_antigravity_replacement")
        .unwrap();
    assert!(notice.message.contains("未付费与 Google One 用户"));
    assert!(notice.message.contains("2026-06-18"));
    assert!(
        notice
            .evidence
            .iter()
            .any(|item| item.reference.contains("INSTALL_GUIDES.md#4"))
    );
    let capabilities = &gemini.capabilities;
    assert_eq!(
        [
            capabilities.coordinator.status,
            capabilities.worker.status,
            capabilities.exact_resume.status,
            capabilities.structured_events.status,
            capabilities.pre_execution_approval.status,
            capabilities.disable_all_tools.status,
            capabilities.model_override.status,
            capabilities.lab_tool_injection.status,
        ],
        [
            CapabilityStatus::Unknown,
            CapabilityStatus::Unknown,
            CapabilityStatus::Supported,
            CapabilityStatus::Supported,
            CapabilityStatus::Unknown,
            CapabilityStatus::Unknown,
            CapabilityStatus::Supported,
            CapabilityStatus::Unknown
        ]
    );
    assert_eq!(gemini.integration_status, IntegrationStatus::Experimental);
    assert_eq!(gemini.control.as_ref().unwrap().driver, ControlDriver::Acp);
    assert!(gemini.install_guides.iter().all(|guide| {
        guide
            .prerequisites
            .iter()
            .all(|item| !item.contains("替代"))
    }));

    // Older custom documents omit this informational field. Their control and
    // capabilities remain readable and unchanged rather than being migrated.
    let mut old = document();
    for entry in old["agents"].as_array_mut().unwrap() {
        entry.as_object_mut().unwrap().remove("notices");
    }
    let old = AgentCatalog::from_json(&old.to_string()).unwrap();
    assert!(old.agents.iter().all(|entry| entry.notices.is_empty()));
    assert_eq!(old.get("gemini").unwrap().capabilities, *capabilities);
}

#[test]
fn notices_validate_text_codes_evidence_and_unknown_fields() {
    for (field, invalid, expected) in [
        ("code", json!(""), CatalogError::InvalidEntry),
        ("code", json!("unsafe code"), CatalogError::InvalidEntry),
        ("message", json!(""), CatalogError::InvalidEntry),
        ("message", json!("line\nbreak"), CatalogError::InvalidEntry),
        ("evidence", json!([]), CatalogError::InvalidEvidence),
    ] {
        let mut value = document();
        agent_mut(&mut value, "gemini")["notices"][0][field] = invalid;
        assert_eq!(rejected(&value), expected);
    }
    let mut value = document();
    agent_mut(&mut value, "gemini")["notices"][0]["evidence"][0]["date"] = json!("not-a-date");
    assert_eq!(rejected(&value), CatalogError::InvalidEvidence);
    value = document();
    agent_mut(&mut value, "gemini")["notices"][0]["blocking"] = json!(true);
    assert_eq!(rejected(&value), CatalogError::InvalidJson);
    value = document();
    let notice = agent(&value, "gemini")["notices"][0].clone();
    agent_mut(&mut value, "gemini")["notices"] = json!(vec![notice; 65]);
    assert_eq!(rejected(&value), CatalogError::InvalidEntry);
}

#[test]
fn catalog_error_views_contain_only_fixed_messages() {
    for error in [
        CatalogError::InvalidJson,
        CatalogError::UnsupportedSchema,
        CatalogError::InvalidEntry,
        CatalogError::DuplicateId,
        CatalogError::InvalidControl,
        CatalogError::InvalidPathTemplate,
        CatalogError::InvalidEvidence,
        CatalogError::InvalidInstallGuide,
    ] {
        assert!(!error.to_string().is_empty());
        assert!(!format!("{error:?} {error}").contains("secret-input"));
    }
}

#[test]
fn restoration_and_lab_tool_strategies_belong_to_their_driver_family() {
    let catalog = builtin_catalog().unwrap();
    for id in ["claude", "codex"] {
        assert_eq!(
            catalog.get(id).unwrap().control.as_ref().unwrap().resume,
            ResumeStrategy::DriverNative
        );
    }
    let codebuddy = catalog.get("codebuddy").unwrap().control.as_ref().unwrap();
    let check = codebuddy.resume_check.as_ref().unwrap();
    assert_eq!(
        check.path,
        ["projects", "{workspace_key}", "{session_id}.jsonl"]
    );
    assert!(
        catalog
            .agents
            .iter()
            .filter(|agent| agent.id != "codebuddy")
            .all(|agent| agent
                .control
                .as_ref()
                .is_none_or(|control| control.resume_check.is_none()))
    );
    // (agent ID, field, value): each pairs a strategy with another family.
    for (agent, field, value) in [
        ("claude", "resume", "acp_load"),
        ("claude", "resume", "acp_resume"),
        ("claude", "resume", "session_id_arg"),
        ("claude", "lab_tools", "acp_session_mcp"),
        ("codex", "lab_tools", "claude_mcp_config"),
        ("opencode", "resume", "driver_native"),
        ("opencode", "lab_tools", "codex_config_override"),
        ("opencode", "lab_tools", "pi_extension"),
        ("pi", "resume", "acp_load"),
        ("pi", "lab_tools", "acp_session_mcp"),
    ] {
        let mut value_document = document();
        agent_mut(&mut value_document, agent)["control"][field] = json!(value);
        assert_eq!(
            rejected(&value_document),
            CatalogError::InvalidControl,
            "{agent} {field} {value}"
        );
    }
    for (agent, field) in [
        ("claude", "resume"),
        ("opencode", "resume"),
        ("opencode", "lab_tools"),
        ("pi", "lab_tools"),
    ] {
        let mut value_document = document();
        agent_mut(&mut value_document, agent)["control"][field] = json!("none");
        if field == "lab_tools" {
            // Conflict files only accompany the Pi extension strategy.
            if let Some(control) = agent_mut(&mut value_document, agent)["control"].as_object_mut()
            {
                control.remove("bridge_conflicts");
            }
        }
        assert!(AgentCatalog::from_json(&value_document.to_string()).is_ok());
    }
    let pi = catalog
        .agents
        .iter()
        .position(|agent| agent.id == "pi")
        .unwrap();
    let check = catalog.agents[pi]
        .control
        .as_ref()
        .unwrap()
        .bridge_conflicts
        .as_ref()
        .unwrap();
    assert_eq!(check.project, [".pi", "mcp.json"]);
    assert!(
        catalog
            .agents
            .iter()
            .filter(|agent| agent.id != "pi")
            .all(|agent| agent
                .control
                .as_ref()
                .is_none_or(|control| control.bridge_conflicts.is_none()))
    );
    let mut value_document = document();
    value_document["agents"][pi]["control"]["lab_tools"] = json!("none");
    assert_eq!(rejected(&value_document), CatalogError::InvalidControl);
    for (pointer, value) in [
        ("/control/bridge_conflicts/project", json!([])),
        ("/control/bridge_conflicts/project", json!([".."])),
        ("/control/bridge_conflicts/project", json!(["a/b"])),
        ("/control/bridge_conflicts/project", json!(["{session_id}"])),
        (
            "/control/bridge_conflicts/user/alternatives",
            json!(["/etc"]),
        ),
        ("/control/bridge_conflicts/evidence", json!([])),
    ] {
        let mut value_document = document();
        *value_document["agents"][pi].pointer_mut(pointer).unwrap() = value.clone();
        assert!(
            AgentCatalog::from_json(&value_document.to_string()).is_err(),
            "{pointer} {value}"
        );
    }
    let mut value_document = document();
    agent_mut(&mut value_document, "opencode")["control"]["bridge_conflicts"] =
        value_document["agents"][pi]["control"]["bridge_conflicts"].clone();
    assert_eq!(rejected(&value_document), CatalogError::InvalidControl);
    let index = catalog
        .agents
        .iter()
        .position(|agent| agent.id == "codebuddy")
        .unwrap();
    for (pointer, value) in [
        ("/control/resume", json!("none")),
        ("/control/resume_check/path", json!([])),
        ("/control/resume_check/path", json!([".."])),
        ("/control/resume_check/path", json!(["a/b"])),
        ("/control/resume_check/path", json!(["{cwd}"])),
        ("/control/resume_check/root/alternatives", json!(["/etc"])),
        ("/control/resume_check/evidence", json!([])),
    ] {
        let mut value_document = document();
        *value_document["agents"][index]
            .pointer_mut(pointer)
            .unwrap() = value.clone();
        assert!(
            AgentCatalog::from_json(&value_document.to_string()).is_err(),
            "{pointer} {value}"
        );
    }
    let mut value_document = document();
    agent_mut(&mut value_document, "opencode")["control"]["resume_check"] =
        value_document["agents"][index]["control"]["resume_check"].clone();
    assert!(AgentCatalog::from_json(&value_document.to_string()).is_ok());
}

#[test]
fn dsh_permission_adapter_is_bounded_to_its_reviewed_native_contract() {
    let entry = builtin_catalog().unwrap().get("dsh").unwrap().clone();
    let base = json!({"schema_version":1,"agents":[entry]});
    assert_eq!(base["agents"][0]["control"]["resume"], "acp_resume");
    for (field, value) in [
        ("driver", json!("pi_rpc")),
        ("command", json!(["{exe}", "--profile", "other"])),
        ("resume", json!("acp_load")),
        ("lab_tools", json!("none")),
        ("model_args", json!(["--model", "{model}"])),
    ] {
        let mut changed = base.clone();
        changed["agents"][0]["control"][field] = value;
        assert_eq!(rejected(&changed), CatalogError::InvalidControl, "{field}");
    }
    for (field, value) in [
        ("adapter", json!("arbitrary_plugin")),
        ("args", json!(["--other"])),
        ("env", json!([{"name":"DSH_HOME","value":"other"}])),
    ] {
        let mut changed = base.clone();
        changed["agents"][0]["control"]["auto_bypass"][field] = value;
        assert!(
            AgentCatalog::from_json(&changed.to_string()).is_err(),
            "{field}"
        );
    }
}

#[test]
fn preserving_a_model_is_explicit_and_only_for_cli_models_with_acp_load() {
    let mut entry = builtin_catalog().unwrap().get("gemini").unwrap().clone();
    entry.control.as_mut().unwrap().model_resume = Some(ResumeModelPolicy::Preserve);
    let base = json!({"schema_version":1,"agents":[entry]});
    assert_eq!(base["agents"][0]["control"]["model_resume"], "preserve");
    for (field, value) in [
        ("driver", json!("pi_rpc")),
        ("resume", json!("none")),
        ("resume", json!("acp_resume")),
        ("model_args", json!([])),
        ("model_resume", json!("replace")),
    ] {
        let mut changed = base.clone();
        changed["agents"][0]["control"][field] = value;
        assert!(
            AgentCatalog::from_json(&changed.to_string()).is_err(),
            "{field}"
        );
    }
    assert!(serde_json::to_value(builtin_catalog().unwrap().get("opencode").unwrap()).unwrap()["control"].get("model_resume").is_none());
}

/// 2026-10-25 user decision: Automatic mode runs natively without approval
/// prompts. Each control entry records its bypass, or why none is known.
#[test]
fn automatic_bypass_is_literal_bounded_evidenced_and_only_where_a_driver_reads_it() {
    let catalog = builtin_catalog().unwrap();
    for entry in &catalog.agents {
        let Some(control) = &entry.control else {
            continue;
        };
        let bypass = control.auto_bypass.as_ref().unwrap();
        assert!(!bypass.evidence.is_empty(), "{}", entry.id);
        match control.driver {
            ControlDriver::CodexAppServer | ControlDriver::PiRpc => {
                assert!(
                    bypass.args.is_empty() && bypass.env.is_empty(),
                    "{}",
                    entry.id
                );
            }
            _ => {}
        }
    }
    let grok = catalog.get("grok-build").unwrap().control.as_ref().unwrap();
    let grok_bypass = grok.auto_bypass.as_ref().unwrap();
    assert_eq!(grok_bypass.args_at, Some(4));
    assert_eq!(grok_bypass.insertion(grok.command.len()), 4);
    let gemini = catalog.get("gemini").unwrap().control.as_ref().unwrap();
    assert_eq!(
        gemini
            .auto_bypass
            .as_ref()
            .unwrap()
            .insertion(gemini.command.len()),
        gemini.command.len()
    );
    // Round trip keeps the omitted position omitted.
    let wire = document();
    assert!(
        agent(&wire, "gemini")["control"]["auto_bypass"]
            .get("args_at")
            .is_none()
    );
    assert_eq!(
        agent(&wire, "grok-build")["control"]["auto_bypass"]["args_at"],
        4
    );
    // An entry may omit the field entirely (older custom files).
    let mut old = document();
    agent_mut(&mut old, "opencode")["control"]
        .as_object_mut()
        .unwrap()
        .remove("auto_bypass");
    let old = AgentCatalog::from_json(&old.to_string()).unwrap();
    assert!(
        old.get("opencode")
            .unwrap()
            .control
            .as_ref()
            .unwrap()
            .auto_bypass
            .is_none()
    );
    // (agent ID, field, value) that a bypass may not contain.
    let long = "x".repeat(4097);
    for (agent, field, value) in [
        ("gemini", "args", json!(["{model}"])),
        ("gemini", "args", json!(["--approval-mode yolo"])),
        ("gemini", "args", json!(["$(yolo)"])),
        ("gemini", "args", json!([""])),
        ("gemini", "args_at", json!(0)),
        ("gemini", "args_at", json!(3)),
        ("opencode", "args_at", json!(1)),
        (
            "opencode",
            "env",
            json!([{"name":"lower_case","value":"1"}]),
        ),
        ("opencode", "env", json!([{"name":"1ST","value":"1"}])),
        (
            "opencode",
            "env",
            json!([{"name":"PRISMLAB_BRIDGE_TOKEN","value":"1"}]),
        ),
        ("opencode", "env", json!([{"name":"A","value":""}])),
        (
            "opencode",
            "env",
            json!([{"name":"A","value":"line\nbreak"}]),
        ),
        ("opencode", "env", json!([{"name":"A","value":long}])),
        (
            "opencode",
            "env",
            json!([{"name":"A","value":"1"},{"name":"A","value":"2"}]),
        ),
        // Codex sets typed thread options and Pi has no approval entry.
        (
            "codex",
            "args",
            json!(["--dangerously-bypass-approvals-and-sandbox"]),
        ),
        ("codex", "env", json!([{"name":"CODEX_YOLO","value":"1"}])),
        ("pi", "args", json!(["--yolo"])),
    ] {
        let mut value_document = document();
        agent_mut(&mut value_document, agent)["control"]["auto_bypass"][field] = value.clone();
        assert_eq!(
            rejected(&value_document),
            CatalogError::InvalidControl,
            "{agent} {field} {value}"
        );
    }
    let mut unproven = document();
    agent_mut(&mut unproven, "gemini")["control"]["auto_bypass"]["evidence"] = json!([]);
    assert_eq!(rejected(&unproven), CatalogError::InvalidEvidence);
    let mut unknown = document();
    agent_mut(&mut unknown, "opencode")["control"]["auto_bypass"]["shell"] = json!("yolo");
    assert_eq!(rejected(&unknown), CatalogError::InvalidJson);
}
