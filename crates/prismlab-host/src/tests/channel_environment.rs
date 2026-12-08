use std::ffi::OsString;

use prismlab_domain::NativeSessionId;
use serde_json::{Value, json};

use super::{OPENCODE_CONFIG, prepare};
use crate::{AcpLaunch, ChannelError, ChannelRuntime};

const PATCH: &str = r#"{"permission":{"*":"allow"},"agent":{"build":{"permission":{"*":"allow"}},"plan":{"permission":{"*":"allow"}}}}"#;

#[test]
fn amp_overlay_disables_latest_thread_even_when_zero_was_configured() {
    let mut acp = AcpLaunch::new("amp");
    acp.amp_session_options = true;
    let overrides = vec![
        ("AMP_ACP_CONTINUE_LATEST".into(), "0".into()),
        ("AMP_ACP_TRANSPORT".into(), "sdk".into()),
        (
            "PRISMLAB_BRIDGE_TOKEN".into(),
            "synthetic-private-token".into(),
        ),
    ];
    let prepared = prepare(&ChannelRuntime::Acp(acp), &overrides, |_| None).unwrap();
    assert_eq!(
        prepared,
        vec![
            (
                "PRISMLAB_BRIDGE_TOKEN".into(),
                "synthetic-private-token".into()
            ),
            ("AMP_ACP_CONTINUE_LATEST".into(), "".into()),
            ("AMP_ACP_TRANSPORT".into(), "sdk".into()),
        ]
    );
    assert_eq!(
        prepare(
            &ChannelRuntime::Acp(AcpLaunch::new("amp")),
            &overrides,
            |_| None
        )
        .unwrap(),
        prepared
    );
}

#[test]
fn amp_explicit_cli_path_wins_without_reading_path_or_changing_the_path() {
    let runtime = ChannelRuntime::Acp(AcpLaunch::new("amp"));
    let configured: OsString = "native-amp-installation".into();
    for supplied in [true, false] {
        let overrides = if supplied {
            vec![("AMP_CLI_PATH".into(), configured.clone())]
        } else {
            Vec::new()
        };
        let prepared = prepare(&runtime, &overrides, |name| {
            assert_eq!(name, "AMP_CLI_PATH");
            assert!(!supplied);
            Some(configured.clone())
        })
        .unwrap();
        assert!(prepared.contains(&("AMP_ACP_TRANSPORT".into(), "cli".into())));
        assert!(prepared.contains(&("AMP_ACP_CONTINUE_LATEST".into(), "".into())));
        if supplied {
            assert!(prepared.contains(&("AMP_CLI_PATH".into(), configured.clone())));
        }
    }
}

#[test]
fn amp_path_lookup_requires_an_executable_native_binary() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "prismlab-amp-env-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&root).unwrap();
    let binary = root.join(if cfg!(windows) { "amp.exe" } else { "amp" });
    let runtime = ChannelRuntime::Acp(AcpLaunch::new("amp"));
    let overrides = vec![("PATH".into(), std::env::join_paths([&root]).unwrap())];
    let transport = || {
        prepare(&runtime, &overrides, |_| None)
            .unwrap()
            .into_iter()
            .find(|(key, _)| key == "AMP_ACP_TRANSPORT")
            .unwrap()
            .1
    };
    assert_eq!(transport(), "sdk");
    std::fs::write(&binary, b"native binary fixture; never executed").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(transport(), "sdk");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert_eq!(transport(), "cli");
    std::fs::remove_file(binary).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn droid_disables_updates_only_in_the_owned_process_environment() {
    let overrides = vec![
        ("DROID_DISABLE_AUTO_UPDATE".into(), "false".into()),
        ("FACTORY_DROID_AUTO_UPDATE_ENABLED".into(), "true".into()),
        ("KEEP".into(), "value".into()),
    ];
    let prepared = prepare(
        &ChannelRuntime::Acp(AcpLaunch::new("droid")),
        &overrides,
        |_| None,
    )
    .unwrap();
    assert_eq!(
        prepared,
        vec![
            ("KEEP".into(), "value".into()),
            ("DROID_DISABLE_AUTO_UPDATE".into(), "true".into()),
            ("FACTORY_DROID_AUTO_UPDATE_ENABLED".into(), "false".into()),
        ]
    );
    assert_eq!(
        prepare(
            &ChannelRuntime::Acp(AcpLaunch::new("other")),
            &overrides,
            |_| None
        )
        .unwrap(),
        overrides
    );
}

fn overlay_runtime() -> ChannelRuntime {
    let mut acp = AcpLaunch::new("opencode");
    acp.opencode_permission_overlay = true;
    ChannelRuntime::Acp(acp)
}

fn overlay(inherited: Option<&str>) -> Result<Value, ChannelError> {
    let values = prepare(
        &overlay_runtime(),
        &[(OPENCODE_CONFIG.into(), PATCH.into())],
        |name| {
            assert_eq!(name, OPENCODE_CONFIG);
            inherited.map(OsString::from)
        },
    )?;
    Ok(serde_json::from_str(values[0].1.to_str().unwrap()).unwrap())
}

#[test]
fn opencode_permissions_preserve_native_model_tools_and_agent_settings() {
    let inherited = json!({
        "model": "vendor/model",
        "provider": {"vendor": {"options": {"apiKey": "synthetic-never-log"}}},
        "mcp": {"user-tools": {"type": "local", "command": ["user-mcp"]}},
        "plugin": ["user-plugin"],
        "permission": {"bash": "ask", "read": "deny"},
        "agent": {
            "build": {"model": "vendor/builder", "prompt": "keep build", "permission": {"bash": "deny"}},
            "plan": {"prompt": "keep plan", "permission": "ask"},
            "reviewer": {"model": "vendor/reviewer", "permission": {"*": "ask"}}
        }
    });
    let merged = overlay(Some(&inherited.to_string())).unwrap();
    for key in ["model", "provider", "mcp", "plugin"] {
        assert_eq!(merged[key], inherited[key], "{key}");
    }
    assert_eq!(merged["permission"], json!({"*": "allow"}));
    assert_eq!(merged["agent"]["reviewer"], inherited["agent"]["reviewer"]);
    assert_eq!(merged["agent"]["build"]["model"], "vendor/builder");
    for name in ["build", "plan"] {
        assert_eq!(
            merged["agent"][name]["prompt"],
            inherited["agent"][name]["prompt"]
        );
        assert_eq!(merged["agent"][name]["permission"], json!({"*": "allow"}));
    }
}

#[test]
fn opencode_overlay_accepts_jsonc_and_adds_only_missing_permission_nodes() {
    let merged = overlay(Some("{ // native JSONC\n\"model\":\"vendor/model\",\"agent\":{\"build\":{\"prompt\":\"keep\",},},}"))
        .unwrap();
    assert_eq!(merged["model"], "vendor/model");
    assert_eq!(merged["agent"]["build"]["prompt"], "keep");
    assert_eq!(
        merged["agent"]["plan"],
        json!({"permission": {"*": "allow"}})
    );
    let expected: Value = serde_json::from_str(PATCH).unwrap();
    assert_eq!(overlay(None).unwrap(), expected);
    assert_eq!(overlay(Some("{}")).unwrap(), expected);
}

#[test]
fn malformed_inherited_opencode_configuration_is_not_discarded_or_disclosed() {
    for input in [
        "",
        "null",
        "[]",
        "\"synthetic-secret\"",
        "{bad-json: synthetic-secret}",
        r#"{"agent":null}"#,
        r#"{"agent":[]}"#,
        r#"{"agent":{"build":false}}"#,
        r#"{"agent":{"plan":"synthetic-secret"}}"#,
        r#"{"model":"one" "agent":{}}"#,
        r#"{'model':'synthetic-secret'}"#,
    ] {
        let error = overlay(Some(input)).unwrap_err();
        assert_eq!(error, ChannelError::OpenCodeConfigurationInvalid);
        assert!(error.to_string().contains(OPENCODE_CONFIG));
        assert!(!format!("{error:?} {error}").contains("synthetic-secret"));
    }
}

#[test]
fn only_an_explicit_acp_opencode_overlay_reads_inherited_configuration() {
    let overrides = vec![(OPENCODE_CONFIG.into(), PATCH.into())];
    for runtime in [
        ChannelRuntime::Codex,
        ChannelRuntime::Claude {
            native_session: NativeSessionId::new("owned").unwrap(),
        },
    ] {
        assert_eq!(
            prepare(&runtime, &overrides, |_| panic!(
                "must not read native environment"
            ))
            .unwrap(),
            overrides
        );
    }
    let acp = overlay_runtime();
    assert!(
        prepare(&acp, &[], |_| panic!("must not read native environment"))
            .unwrap()
            .is_empty()
    );
    let unrelated = vec![("OTHER_VARIABLE".into(), "literal".into())];
    assert_eq!(
        prepare(&acp, &unrelated, |_| panic!(
            "must not read native environment"
        ))
        .unwrap(),
        unrelated
    );
    let saved = overrides.clone();
    prepare(&acp, &overrides, |_| {
        Some(r#"{"model":"private-model"}"#.into())
    })
    .unwrap();
    // Only the process environment changes; the authorized plan/preview does not gain native data.
    assert_eq!(overrides, saved);
}

#[test]
fn direct_acp_callers_keep_literal_full_configuration_overrides_without_reading_inheritance() {
    let acp = AcpLaunch::new("opencode");
    assert!(!acp.opencode_permission_overlay);
    let runtime = ChannelRuntime::Acp(acp);
    for value in [
        " {\n  \"model\": \"vendor/model\", \"provider\": {\"custom\": {}}, \"mcp\": {}\n} ",
        "{ // native syntax stays untouched\n\"model\":\"vendor/model\",}",
        "not parsed by the channel",
    ] {
        let overrides = vec![(OPENCODE_CONFIG.into(), value.into())];
        assert_eq!(
            prepare(&runtime, &overrides, |_| panic!(
                "literal overrides must not read inheritance"
            ))
            .unwrap(),
            overrides
        );
    }
}

#[test]
fn an_opencode_overlay_never_silently_ignores_unexpected_catalog_fields() {
    let acp = overlay_runtime();
    for patch in [
        "broken",
        "[]",
        r#"{"permission":"allow"}"#,
        r#"{"permission":"allow","agent":{"build":{"permission":"allow"},"plan":{"permission":"allow"}},"model":"unexpected"}"#,
    ] {
        assert_eq!(
            prepare(&acp, &[(OPENCODE_CONFIG.into(), patch.into())], |_| None),
            Err(ChannelError::InvalidLaunch)
        );
    }
}

#[cfg(windows)]
#[test]
fn non_unicode_inherited_opencode_configuration_is_rejected_without_lossy_conversion() {
    use std::os::windows::ffi::OsStringExt;
    let invalid = OsString::from_wide(&[0xd800]);
    assert_eq!(
        prepare(
            &overlay_runtime(),
            &[(OPENCODE_CONFIG.into(), PATCH.into())],
            |_| Some(invalid.clone())
        ),
        Err(ChannelError::OpenCodeConfigurationInvalid)
    );
}

#[test]
fn grok_build_disables_foreign_hooks_and_catalog_refresh_and_gates_foreign_mcps_on_demand() {
    let mut on_demand = AcpLaunch::new("grok-build");
    on_demand.grok_disable_foreign_mcp = true;
    let prepared = prepare(&ChannelRuntime::Acp(on_demand), &[], |_| None).unwrap();
    let get = |items: &[(OsString, OsString)], key: &str| {
        items
            .iter()
            .find(|(k, _)| k == std::ffi::OsStr::new(key))
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    for key in [
        "GROK_CLAUDE_HOOKS_ENABLED",
        "GROK_CURSOR_HOOKS_ENABLED",
        "GROK_CODEX_HOOKS_ENABLED",
        "GROK_MODEL_LIST_REFRESH",
        "GROK_CLAUDE_MCPS_ENABLED",
        "GROK_CURSOR_MCPS_ENABLED",
        "GROK_CODEX_MCPS_ENABLED",
    ] {
        assert_eq!(get(&prepared, key).as_deref(), Some("0"), "missing {key}");
    }

    let all_native = AcpLaunch::new("grok-build");
    let prepared_all = prepare(&ChannelRuntime::Acp(all_native), &[], |_| None).unwrap();
    assert_eq!(
        get(&prepared_all, "GROK_CLAUDE_HOOKS_ENABLED").as_deref(),
        Some("0")
    );
    assert_eq!(
        get(&prepared_all, "GROK_MODEL_LIST_REFRESH").as_deref(),
        Some("0")
    );
    assert_eq!(get(&prepared_all, "GROK_CLAUDE_MCPS_ENABLED"), None);
    assert_eq!(get(&prepared_all, "GROK_CURSOR_MCPS_ENABLED"), None);
    assert_eq!(get(&prepared_all, "GROK_CODEX_MCPS_ENABLED"), None);
}

#[test]
fn antigravity_environment_disables_auto_update_and_respects_auth_mode() {
    use crate::agent_config::AntigravityAuthMode;

    let get = |items: &[(OsString, OsString)], key: &str| {
        items
            .iter()
            .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(key))
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    let mut google = AcpLaunch::new("antigravity");
    google.antigravity_auth = Some(AntigravityAuthMode::GoogleAccount);
    let overrides = vec![
        ("GEMINI_API_KEY".into(), "synthetic-key".into()),
        (
            "GOOGLE_GEMINI_BASE_URL".into(),
            "https://example.invalid".into(),
        ),
        ("KEEP".into(), "value".into()),
    ];
    let prepared = prepare(&ChannelRuntime::Acp(google), &overrides, |_| None).unwrap();
    assert_eq!(
        get(&prepared, "AGY_CLI_DISABLE_AUTO_UPDATE").as_deref(),
        Some("true")
    );
    assert_eq!(get(&prepared, "PYTHONUNBUFFERED").as_deref(), Some("1"));
    assert_eq!(get(&prepared, "KEEP").as_deref(), Some("value"));
    assert_eq!(get(&prepared, "GEMINI_API_KEY"), None);
    assert_eq!(get(&prepared, "GOOGLE_GEMINI_BASE_URL"), None);

    let explicit = vec![("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "false".into())];
    let prepared_explicit = prepare(
        &ChannelRuntime::Acp(AcpLaunch::new("antigravity")),
        &explicit,
        |_| None,
    )
    .unwrap();
    assert_eq!(
        get(&prepared_explicit, "AGY_CLI_DISABLE_AUTO_UPDATE").as_deref(),
        Some("false")
    );
}
