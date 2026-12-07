use super::*;
use crate::agent_config::{
    AgentCatalog, AutoBypass, CapabilityAssessment, CatalogEvidence, CatalogPlatform, EvidenceKind,
    IntegrationStatus, PathRule, ResumeCheck, builtin_catalog,
};
use crate::{CLAUDE_AUTOMATIC_BYPASS, CODEX_AUTOMATIC_BYPASS};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const TOKEN: &str = "bridge-capability-token-0001";

struct Space {
    root: PathBuf,
    bin: PathBuf,
    work: PathBuf,
    private: PathBuf,
}

impl Space {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-catalog-launch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let space = Self {
            bin: root.join("bin"),
            work: root.join("workspace"),
            private: root.join("private"),
            root,
        };
        for directory in [&space.bin, &space.work, &space.private] {
            fs::create_dir_all(directory).unwrap();
        }
        space
    }

    fn environment(&self) -> DiscoveryEnvironment {
        DiscoveryEnvironment {
            path: vec![self.bin.clone()],
            home: Some(self.root.join("home")),
            ..DiscoveryEnvironment::default()
        }
    }

    /// Minimal valid PE image on Windows (empty file on Unix): discovery only
    /// inspects the file headers, nothing ever executes it here.
    fn program(&self, name: &str) -> PathBuf {
        let path = self
            .bin
            .join(format!("{name}{}", if cfg!(windows) { ".exe" } else { "" }));
        if cfg!(windows) {
            fs::write(&path, synthetic_pe()).unwrap();
        } else {
            fs::write(&path, b"").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    fn bridge(&self) -> NativeBridgeConfig {
        NativeBridgeConfig {
            executable: self.root.join("prismlab-bridge"),
            url: "http://127.0.0.1:9/api/bridge/v1".into(),
            token: TOKEN.into(),
        }
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        assert_eq!(self.root.parent(), Some(std::env::temp_dir().as_path()));
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn synthetic_pe() -> Vec<u8> {
    let mut bytes = vec![0u8; 90];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..68].copy_from_slice(b"PE\0\0");
    bytes[70..72].copy_from_slice(&1u16.to_le_bytes());
    bytes[84..86].copy_from_slice(&2u16.to_le_bytes());
    bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
    bytes
}

fn builtin(id: &str) -> AgentEntry {
    builtin_catalog().unwrap().get(id).unwrap().clone()
}

/// A valid custom-style ACP entry derived from a built-in one.
fn custom(edit: impl FnOnce(&mut AgentControl)) -> AgentEntry {
    let mut entry = builtin("opencode");
    entry.id = "my-acp".into();
    edit(entry.control.as_mut().unwrap());
    entry
}

/// Synthetic unverified pi-rpc entry (no extension or conflict evidence).
fn unverified_pi_entry() -> AgentEntry {
    let mut entry = builtin("pi");
    entry.id = "unverified-pi".into();
    entry.integration_status = IntegrationStatus::NotIntegrated;
    let control = entry.control.as_mut().unwrap();
    control.lab_tools = LabToolsStrategy::None;
    control.bridge_conflicts = None;
    entry
}

/// Synthetic ACP entry with CLI model arguments and `model_resume = preserve`.
fn preserved_model_acp_entry() -> AgentEntry {
    let mut entry = builtin("gemini");
    entry.id = "fast-agent".into();
    entry.display_name = "fast-agent".into();
    entry.executable_names = vec!["fast-agent".into()];
    let control = entry.control.as_mut().unwrap();
    control.command = vec!["{exe}".into(), "acp".into(), "-x".into()];
    control.model_args = vec!["--model".into(), "{model}".into()];
    control.model_resume = Some(ResumeModelPolicy::Preserve);
    control.resume = ResumeStrategy::AcpLoad;
    control.lab_tools = LabToolsStrategy::AcpSessionMcp;
    control.auto_bypass.as_mut().unwrap().args = vec!["--no-permissions".into()];
    entry
}

fn authorization(entry: &AgentEntry, executable: &Path) -> CatalogLaunchAuthorization {
    CatalogLaunchAuthorization::new(
        entry,
        &DiscoveredExecutable {
            discovered_path: executable.into(),
            executable: fs::canonicalize(executable).unwrap(),
            node_executable: None,
            package_name: None,
            package_version: None,
        },
    )
    .unwrap()
}

struct Launch<'a> {
    space: &'a Space,
    entry: &'a AgentEntry,
    authorization: &'a CatalogLaunchAuthorization,
    environment: DiscoveryEnvironment,
    model: Option<&'a str>,
    resume: Option<&'a str>,
    bridge: NativeBridgeConfig,
}

impl<'a> Launch<'a> {
    fn new(
        space: &'a Space,
        entry: &'a AgentEntry,
        authorization: &'a CatalogLaunchAuthorization,
    ) -> Self {
        Self {
            space,
            entry,
            authorization,
            environment: space.environment(),
            model: None,
            resume: None,
            bridge: space.bridge(),
        }
    }

    fn resolve(&self) -> Result<ChannelLaunch, CatalogLaunchError> {
        resolve_catalog_launch(&self.request())
    }

    fn error(&self) -> Option<CatalogLaunchError> {
        self.resolve().err()
    }

    fn request(&self) -> CatalogLaunchRequest<'_> {
        CatalogLaunchRequest {
            entry: self.entry,
            authorization: self.authorization,
            environment: &self.environment,
            lab_session: SessionId::new("lab-session").unwrap(),
            attempt: "attempt-1".into(),
            instance: InstanceId::new("instance-1").unwrap(),
            runtime_version: "synthetic".into(),
            cwd: self.space.work.clone(),
            private_state: self.space.private.clone(),
            model: self.model,
            antigravity_auth: None,
            resume_native: self.resume.map(|id| NativeSessionId::new(id).unwrap()),
            bridge: &self.bridge,
            pi: None,
        }
    }

    fn policy(&self) -> CatalogLaunchPolicy {
        CatalogLaunchPolicy::new(
            self.authorization.clone(),
            self.space.work.clone(),
            self.space.private.clone(),
            "lab-session".into(),
            self.bridge.executable.clone(),
        )
    }
}

fn texts(arguments: &[OsString]) -> Vec<String> {
    arguments
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

fn acp(launch: &ChannelLaunch) -> &AcpLaunch {
    match &launch.runtime {
        ChannelRuntime::Acp(acp) => acp,
        other => panic!("unexpected runtime {other:?}"),
    }
}

#[test]
fn copilot_snow_and_cline_use_the_scoped_shell_bridge_in_both_modes() {
    for id in ["copilot", "snow", "cline"] {
        let space = Space::new();
        let entry = builtin(id);
        assert_eq!(
            entry.control.as_ref().unwrap().lab_tools,
            LabToolsStrategy::ShellCli
        );
        let program = space.program(&entry.executable_names[0]);
        let auth = authorization(&entry, &program);
        let request = Launch::new(&space, &entry, &auth);
        for automatic in [false, true] {
            let launch = resolve_catalog_launch_for_mode(&request.request(), automatic).unwrap();
            assert!(acp(&launch).lab_shell_cli);
            assert!(acp(&launch).mcp_servers.is_empty());
            assert!(
                launch
                    .environment
                    .contains(&(BRIDGE_TOKEN.into(), TOKEN.into()))
            );
            assert!(launch.environment.contains(&(
                BRIDGE_CLI.into(),
                request.bridge.executable.clone().into_os_string()
            )));
            assert!(!texts(&launch.arguments).join(" ").contains(TOKEN));
            let policy = CatalogLaunchPolicy::new_for_mode(
                auth.clone(),
                space.work.clone(),
                space.private.clone(),
                "lab-session".into(),
                request.bridge.executable.clone(),
                automatic,
            );
            assert_eq!(policy.authorize_channel(&launch), Ok(()));
            let mut changed = launch.clone();
            if let ChannelRuntime::Acp(acp) = &mut changed.runtime {
                acp.lab_shell_cli = false;
            }
            assert_eq!(policy.authorize_channel(&changed), Err(ChannelLaunchDenied));
            let mut changed = launch;
            changed
                .environment
                .push(("PRISMLAB_UNREVIEWED".into(), "1".into()));
            assert_eq!(policy.authorize_channel(&changed), Err(ChannelLaunchDenied));
        }
    }
}

#[test]
fn minimax_and_commandcode_bind_registered_load_and_session_mcp() {
    // builtin_catalog runs strict deserialization and every catalog validate()
    // rule, including evidence; source-only updates do not attest live success.
    let catalog = builtin_catalog().unwrap();
    catalog.validate().unwrap();
    for id in ["minimax-code", "commandcode"] {
        let space = Space::new();
        let entry = catalog.get(id).unwrap();
        let control = entry.control.as_ref().unwrap();
        assert_eq!(control.resume, ResumeStrategy::AcpLoad);
        assert_eq!(control.lab_tools, LabToolsStrategy::AcpSessionMcp);
        let program = space.program(&entry.executable_names[0]);
        let auth = authorization(entry, &program);
        let mut request = Launch::new(&space, entry, &auth);
        request.resume = Some("registered-session");
        let launch = request.resolve().unwrap();
        assert_eq!(
            launch.resume_native.as_ref().unwrap().as_str(),
            "registered-session"
        );
        assert_eq!(acp(&launch).resume_method, AcpResumeMethod::Load);
        assert_eq!(acp(&launch).mcp_servers.len(), 1);
        assert_eq!(acp(&launch).mcp_servers[0].name, "prismlab");
        assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    }
}

#[test]
fn amp_fine_mode_keeps_bridge_credentials_out_of_serialized_cli_configuration() {
    let space = Space::new();
    let entry = builtin("amp");
    let program = space.program("amp-acp");
    let auth = authorization(&entry, &program);
    let request = Launch::new(&space, &entry, &auth);
    let launch = resolve_catalog_launch_for_mode(&request.request(), false).unwrap();
    assert!(!acp(&launch).amp_session_options);
    assert_eq!(acp(&launch).mcp_servers.len(), 1);
    assert!(acp(&launch).mcp_servers[0].env.is_empty());
    assert_eq!(
        launch.environment,
        vec![
            (BRIDGE_URL.into(), request.bridge.url.clone().into()),
            (BRIDGE_TOKEN.into(), TOKEN.into()),
        ]
    );
    let policy = CatalogLaunchPolicy::new_for_mode(
        auth.clone(),
        space.work.clone(),
        space.private.clone(),
        "lab-session".into(),
        request.bridge.executable.clone(),
        false,
    );
    assert_eq!(policy.authorize_channel(&launch), Ok(()));
    let mut changed = launch;
    if let ChannelRuntime::Acp(acp) = &mut changed.runtime {
        acp.mcp_servers[0]
            .env
            .push((BRIDGE_TOKEN.into(), TOKEN.into()));
    }
    assert_eq!(policy.authorize_channel(&changed), Err(ChannelLaunchDenied));
}

#[test]
fn amp_bridge_binds_setup_and_keeps_capabilities_out_of_serialized_mcp_arguments() {
    let space = Space::new();
    let entry = builtin("amp");
    space.program("amp");
    assert!(find_catalog_executables(&entry, &space.environment()).is_err());
    let program = space.program("amp-acp");
    let auth = authorization(&entry, &program);
    let request = Launch::new(&space, &entry, &auth);
    let launch = request.resolve().unwrap();
    assert!(launch.arguments.is_empty());
    assert!(acp(&launch).amp_session_options);
    assert_eq!(acp(&launch).mcp_servers.len(), 1);
    assert!(acp(&launch).mcp_servers[0].env.is_empty());
    assert_eq!(launch.environment[1], (BRIDGE_TOKEN.into(), TOKEN.into()));
    assert!(!format!("{:?}", acp(&launch).mcp_servers).contains(TOKEN));
    assert!(request.policy().authorize_channel(&launch).is_ok());
    let mut changed = launch.clone();
    if let ChannelRuntime::Acp(acp) = &mut changed.runtime {
        acp.amp_session_options = false;
    }
    assert!(request.policy().authorize_channel(&changed).is_err());
    changed = launch.clone();
    if let ChannelRuntime::Acp(acp) = &mut changed.runtime {
        acp.mcp_servers.clear();
    }
    assert!(request.policy().authorize_channel(&changed).is_err());
    changed = launch.clone();
    changed
        .environment
        .push(("AMP_ACP_CONTINUE_LATEST".into(), "1".into()));
    assert!(request.policy().authorize_channel(&changed).is_err());
    let mut resumed = Launch::new(&space, &entry, &auth);
    resumed.resume = Some("registered-bridge-id");
    assert_eq!(resumed.error(), Some(CatalogLaunchError::ResumeUnsupported));
    let mut changed_entry = entry.clone();
    changed_entry
        .control
        .as_mut()
        .unwrap()
        .auto_bypass
        .as_mut()
        .unwrap()
        .adapter = None;
    assert!(!auth.matches(&changed_entry));
    assert!(catalog_can_coordinate(&entry));
    assert!(!catalog_exact_resume(&entry));
}

#[test]
fn launch_support_is_computed_from_each_shipped_recipe() {
    let catalog = builtin_catalog().unwrap();
    for entry in &catalog.agents {
        let support = catalog_launch_support(entry);
        let expected = match entry.id.as_str() {
            "claude" | "codex" => CatalogLaunchSupport::Dedicated,
            "opencode" | "pi" | "kimi" => CatalogLaunchSupport::Launchable { verified: true },
            "stepcode" => CatalogLaunchSupport::Blocked(CatalogLaunchError::PiExtensionUnverified),
            "devin" => CatalogLaunchSupport::Blocked(CatalogLaunchError::ControlMissing),
            _ => CatalogLaunchSupport::Launchable { verified: false },
        };
        assert_eq!(support, expected, "{}", entry.id);
        // The recorded status agrees with the computed one.
        let status = match support {
            CatalogLaunchSupport::Dedicated
            | CatalogLaunchSupport::Launchable { verified: true } => IntegrationStatus::Integrated,
            CatalogLaunchSupport::Launchable { verified: false } => IntegrationStatus::Experimental,
            CatalogLaunchSupport::Blocked(_) => IntegrationStatus::NotIntegrated,
        };
        assert_eq!(entry.integration_status, status, "{}", entry.id);
    }
    let view = serde_json::to_value(catalog_launch_support(&unverified_pi_entry())).unwrap();
    assert_eq!(view["state"], "blocked");
    assert_eq!(view["code"], "catalog_pi_extension_unverified");
    assert!(
        view["reason"]
            .as_str()
            .unwrap()
            .contains("Step Code 目前只有 CLI 帮助")
    );
    let view = serde_json::to_value(catalog_launch_support(&builtin("gemini"))).unwrap();
    assert_eq!(view["state"], "launchable");
    assert_eq!(view["verified"], false);
    assert!(
        view["reason"]
            .as_str()
            .unwrap()
            .contains("尚未通过真实 Agent 协作验证")
    );
    assert_eq!(
        serde_json::to_value(CatalogLaunchSupport::Dedicated).unwrap()["state"],
        "dedicated"
    );
    let verified = serde_json::to_value(catalog_launch_support(&builtin("kimi"))).unwrap();
    assert_eq!(verified["verified"], true);
    assert!(CatalogLaunchSupport::Launchable { verified: true }.launchable());
    assert!(!CatalogLaunchSupport::Dedicated.launchable());
}

#[test]
fn launch_verification_requires_supported_runtime_tests_for_both_roles() {
    for id in ["opencode", "pi", "kimi"] {
        let baseline = catalog_capabilities(&builtin(id));
        for coordinator_test in [false, true] {
            for worker_test in [false, true] {
                let assessment = |tested| CapabilityAssessment {
                    status: CapabilityStatus::Supported,
                    evidence: vec![CatalogEvidence {
                        kind: if tested {
                            EvidenceKind::Test
                        } else {
                            EvidenceKind::Help
                        },
                        version: Some("1.2.3".into()),
                        date: "2026-10-24".into(),
                        reference: "Synthetic attestation metadata for verification tests".into(),
                    }],
                };
                let mut entry = builtin(id);
                entry.capabilities.coordinator = assessment(coordinator_test);
                entry.capabilities.worker = assessment(worker_test);
                assert_eq!(
                    catalog_launch_support(&entry),
                    CatalogLaunchSupport::Launchable {
                        verified: coordinator_test && worker_test
                    },
                    "{id} coordinator={coordinator_test} worker={worker_test}"
                );
                let modes = catalog_capabilities(&entry);
                assert_eq!(modes.automatic, baseline.automatic);
                assert_eq!(modes.fine, baseline.fine);
                assert_eq!(modes.summary_only, baseline.summary_only);
                if coordinator_test && worker_test {
                    for coordinator in [false, true] {
                        for status in [CapabilityStatus::Unknown, CapabilityStatus::Unsupported] {
                            let mut changed = entry.clone();
                            let role = if coordinator {
                                &mut changed.capabilities.coordinator
                            } else {
                                &mut changed.capabilities.worker
                            };
                            role.status = status;
                            assert_eq!(
                                catalog_launch_support(&changed),
                                CatalogLaunchSupport::Launchable { verified: false }
                            );
                        }
                        let mut changed = entry.clone();
                        let role = if coordinator {
                            &mut changed.capabilities.coordinator
                        } else {
                            &mut changed.capabilities.worker
                        };
                        role.evidence[0].version = None;
                        assert_eq!(
                            catalog_launch_support(&changed),
                            CatalogLaunchSupport::Launchable { verified: false }
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn catalog_launch_rejects_out_of_range_handshake_budgets_before_authorizing() {
    for id in ["opencode", "pi"] {
        for seconds in [0, 4, 301, u64::MAX] {
            let mut entry = builtin(id);
            entry.control.as_mut().unwrap().handshake_timeout_secs = Some(seconds);
            assert_eq!(
                catalog_launch_support(&entry),
                CatalogLaunchSupport::Blocked(CatalogLaunchError::ControlInvalid)
            );
            assert_eq!(
                CatalogLaunchAuthorization::new(&entry, &discovered(Path::new("/unused"))),
                Err(CatalogLaunchError::ControlInvalid)
            );
        }
    }
}

#[test]
fn custom_recipes_outside_the_acp_rules_are_blocked_with_a_stable_reason() {
    type Edit = fn(&mut AgentControl);
    let cases: [(Edit, CatalogLaunchError); 6] = [
        (
            |control| control.command.push("--session={session_id}".into()),
            CatalogLaunchError::ControlInvalid,
        ),
        (
            |control| control.command.push("--model={model}".into()),
            CatalogLaunchError::ControlInvalid,
        ),
        (
            |control| control.model_args = vec!["--model".into()],
            CatalogLaunchError::ControlInvalid,
        ),
        (
            |control| control.model_args = vec!["{model}{model}".into()],
            CatalogLaunchError::ControlInvalid,
        ),
        (
            |control| control.driver = ControlDriver::ClaudeStreamJson,
            CatalogLaunchError::DriverDedicated,
        ),
        (
            |control| control.driver = ControlDriver::PiRpc,
            CatalogLaunchError::PiExtensionUnverified,
        ),
    ];
    for (edit, error) in cases {
        let entry = custom(edit);
        assert_eq!(
            catalog_launch_support(&entry),
            CatalogLaunchSupport::Blocked(error)
        );
        assert!(!catalog_capabilities(&entry).automatic);
        assert!(!catalog_can_coordinate(&entry));
        assert!(!catalog_exact_resume(&entry));
        assert!(CatalogLaunchAuthorization::new(&entry, &discovered(Path::new("/x"))).is_err());
    }
    let mut long = custom(|_| {});
    long.id = "a".repeat(65);
    assert_eq!(
        catalog_launch_support(&long),
        CatalogLaunchSupport::Blocked(CatalogLaunchError::AgentIdInvalid)
    );
    long.id = "a".repeat(64);
    assert!(catalog_launch_support(&long).launchable());
    // A dedicated recipe under another identity is not a Claude/Codex adapter.
    let mut fake = builtin("claude");
    fake.id = "claude-like".into();
    assert_eq!(
        catalog_launch_support(&fake),
        CatalogLaunchSupport::Blocked(CatalogLaunchError::DriverDedicated)
    );
    for error in [
        CatalogLaunchError::ControlMissing,
        CatalogLaunchError::AuthorizationStale,
        CatalogLaunchError::ExecutableMissing,
        CatalogLaunchError::ExecutableUnverified,
        CatalogLaunchError::PowerShellShimOnly,
        CatalogLaunchError::NodeMissing,
        CatalogLaunchError::ExecutableUnavailable,
        CatalogLaunchError::ExecutableUnsupported,
        CatalogLaunchError::ModelUnsupported,
        CatalogLaunchError::ModelInvalid,
        CatalogLaunchError::ResumeUnsupported,
        CatalogLaunchError::ResumeRecordUnavailable,
        CatalogLaunchError::ResumeRecordMissing,
        CatalogLaunchError::LabToolsUnavailable,
        CatalogLaunchError::BridgeConfigUnavailable,
        CatalogLaunchError::PrivateStateUnavailable,
        CatalogLaunchError::InvalidLaunch,
        CatalogLaunchError::AgentIdInvalid,
        CatalogLaunchError::PiExtensionUnverified,
    ] {
        assert!(error.code().starts_with("catalog_"));
        assert_eq!(error.to_string(), error.reason());
        assert!(!error.reason().is_empty());
    }
}

fn discovered(path: &Path) -> DiscoveredExecutable {
    DiscoveredExecutable {
        discovered_path: path.into(),
        executable: path.into(),
        node_executable: None,
        package_name: None,
        package_version: None,
    }
}

#[test]
fn acp_agents_run_only_in_automatic_mode_and_need_lab_tools_to_coordinate() {
    let kimi = builtin("kimi");
    let capabilities = catalog_capabilities(&kimi);
    assert!(capabilities.automatic);
    assert!(capabilities.fine);
    assert!(!capabilities.summary_only);
    assert!(
        capabilities
            .reason
            .contains("精细模式保留 Agent 原生权限规则")
    );
    assert!(capabilities.reason.contains("尚无可用的无工具分叉"));
    assert!(catalog_can_coordinate(&kimi));
    assert!(catalog_exact_resume(&kimi));
    let mut attested = kimi.clone();
    attested.capabilities.pre_execution_approval = attested.capabilities.exact_resume.clone();
    assert!(catalog_capabilities(&attested).fine);
    assert!(
        catalog_capabilities(&attested)
            .reason
            .contains("ACP 权限请求由 Lab 转交")
    );
    attested.capabilities.pre_execution_approval.status = CapabilityStatus::Unsupported;
    assert!(
        catalog_capabilities(&attested)
            .reason
            .contains("该 Agent 的工具调用不会逐项确认")
    );
    // A recorded tool-disabling ability does not enable `/btw` summary-only fork on ACP.
    attested.capabilities.disable_all_tools.status = CapabilityStatus::Supported;
    let attested = catalog_capabilities(&attested);
    assert!(!attested.summary_only);
    assert!(attested.reason.contains("尚无可用的无工具分叉"));
    // ACP can confirm a plain model ID through session configuration without argv.
    assert_eq!(check_catalog_model(&kimi, None), Ok(()));
    assert_eq!(check_catalog_model(&kimi, Some("k2")), Ok(()));
    let gemini = builtin("gemini");
    assert_eq!(check_catalog_model(&gemini, Some("gemini-pro")), Ok(()));
    assert_eq!(
        check_catalog_model(&gemini, Some("--yolo")),
        Err(CatalogLaunchError::ModelInvalid)
    );
    let executor_only = custom(|control| {
        control.lab_tools = LabToolsStrategy::None;
        control.resume = ResumeStrategy::None;
    });
    assert!(catalog_capabilities(&executor_only).automatic);
    assert!(!catalog_can_coordinate(&executor_only));
    assert!(!catalog_exact_resume(&executor_only));
    let claude = catalog_capabilities(&builtin("claude"));
    assert_eq!(
        claude.reason,
        NativeCapabilities::for_runtime(NativeRuntime::Claude).reason
    );
    assert!(catalog_capabilities(&builtin("codex")).fine);
    assert!(catalog_can_coordinate(&builtin("codex")));
    assert!(catalog_exact_resume(&builtin("claude")));
    assert!(!catalog_capabilities(&unverified_pi_entry()).automatic);
}

#[test]
fn executable_search_classifies_missing_unverified_and_powershell_only_entries() {
    let space = Space::new();
    let entry = builtin("opencode");
    let environment = space.environment();
    assert_eq!(
        find_catalog_executables(&entry, &environment),
        Err(CatalogLaunchError::ExecutableMissing)
    );
    if cfg!(windows) {
        fs::write(space.bin.join("opencode.ps1"), b"Write-Output never-run").unwrap();
        assert_eq!(
            find_catalog_executables(&entry, &environment),
            Err(CatalogLaunchError::PowerShellShimOnly)
        );
        fs::write(space.bin.join("opencode.cmd"), b"@echo never-run").unwrap();
        assert_eq!(
            find_catalog_executables(&entry, &environment),
            Err(CatalogLaunchError::ExecutableUnverified)
        );
        // An npm shim whose package needs Node, which is absent.
        let package = space.bin.join("node_modules").join("opencode-ai");
        fs::create_dir_all(package.join("bin")).unwrap();
        fs::write(
            package.join("package.json"),
            br#"{"name":"opencode-ai","version":"9.9.9","bin":{"opencode":"bin/cli.js"}}"#,
        )
        .unwrap();
        fs::write(package.join("bin").join("cli.js"), b"").unwrap();
        assert_eq!(
            find_catalog_executables(&entry, &environment),
            Err(CatalogLaunchError::NodeMissing)
        );
        fs::write(space.bin.join("node.exe"), synthetic_pe()).unwrap();
        let found = find_catalog_executables(&entry, &environment).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].package_version.as_deref(), Some("9.9.9"));
        assert!(found[0].node_executable.is_some());
        fs::remove_dir_all(space.bin.join("node_modules")).unwrap();
    }
    let program = space.program("opencode");
    let found = find_catalog_executables(&entry, &environment).unwrap();
    assert_eq!(found[0].executable, fs::canonicalize(&program).unwrap());
}

#[test]
fn resolution_builds_an_acp_launch_without_shell_token_arguments_or_model_guessing() {
    let space = Space::new();
    let entry = builtin("opencode");
    let program = space.program("opencode");
    let authorization = authorization(&entry, &program);
    let mut request = Launch::new(&space, &entry, &authorization);
    let launch = request.resolve().unwrap();
    assert_eq!(launch.executable, fs::canonicalize(&program).unwrap());
    assert_eq!(texts(&launch.arguments), ["acp"]);
    // Automatic mode's catalog bypass is the only process variable.
    assert_eq!(launch.environment.len(), 1);
    assert_eq!(launch.environment[0].0, "OPENCODE_CONFIG_CONTENT");
    assert!(launch.codex_thread_options.is_empty());
    assert!(launch.resume_native.is_none());
    let acp = acp(&launch);
    assert_eq!(acp.agent, "opencode");
    assert_eq!(acp.handshake_timeout, Duration::from_secs(120));
    assert!(acp.resume_record.is_none());
    assert_eq!(acp.mcp_servers.len(), 1);
    let server = &acp.mcp_servers[0];
    assert_eq!(server.name, LAB_BRIDGE_SERVER);
    assert_eq!(server.command, space.bridge().executable);
    assert!(server.args.is_empty());
    assert_eq!(
        server.env,
        [
            (BRIDGE_URL.to_owned(), space.bridge().url),
            (BRIDGE_TOKEN.to_owned(), TOKEN.to_owned())
        ]
    );
    // The token reaches the session's MCP server only: never argv or Debug.
    assert!(
        !texts(&launch.arguments)
            .iter()
            .any(|arg| arg.contains(TOKEN))
    );
    let debug = format!("{launch:?}{:?}{:?}", request.request(), request.policy());
    assert!(!debug.contains(TOKEN));
    assert!(debug.contains("opencode"));
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    // OpenCode keeps argv unchanged and confirms the requested model through ACP.
    request.model = Some("provider/model");
    let configured = request.resolve().unwrap();
    let ChannelRuntime::Acp(configured_acp) = &configured.runtime else {
        panic!("ACP expected")
    };
    assert_eq!(
        configured_acp.requested_model.as_deref(),
        Some("provider/model")
    );
    assert_eq!(configured.arguments, launch.arguments);
    request.model = None;
    request.resume = Some("acp-session-1");
    let resumed = request.resolve().unwrap();
    assert_eq!(
        resumed.resume_native.as_ref().map(NativeSessionId::as_str),
        Some("acp-session-1")
    );
    assert_eq!(request.policy().authorize_channel(&resumed), Ok(()));
    request.bridge.executable = PathBuf::from("relative-bridge");
    assert_eq!(
        request.error(),
        Some(CatalogLaunchError::LabToolsUnavailable)
    );
    request.bridge = space.bridge();
    request.bridge.token.clear();
    assert_eq!(
        request.error(),
        Some(CatalogLaunchError::LabToolsUnavailable)
    );
}

#[test]
fn acp_handshake_budget_preserves_legacy_authorization_and_the_separate_replay_budget() {
    let space = Space::new();
    let mut entry = builtin("opencode");
    entry.control.as_mut().unwrap().handshake_timeout_secs = None;
    let program = space.program("opencode");
    let authorization = authorization(&entry, &program);
    let legacy = serde_json::to_string(&authorization).unwrap();
    for seconds in [None, Some(5), Some(30), Some(120), Some(300)] {
        entry.control.as_mut().unwrap().handshake_timeout_secs = seconds;
        let restored: CatalogLaunchAuthorization = serde_json::from_str(&legacy).unwrap();
        assert!(restored.matches(&entry));
        assert_eq!(authorization_for(&entry, &program), restored);
        let request = Launch::new(&space, &entry, &restored);
        let launch = request.resolve().unwrap();
        assert_eq!(
            acp(&launch).handshake_timeout,
            Duration::from_secs(seconds.unwrap_or(30))
        );
        assert_eq!(acp(&launch).replay, AcpLaunch::new("opencode").replay);
        assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    }
    entry
        .control
        .as_mut()
        .unwrap()
        .command
        .push("changed-command".into());
    assert!(!authorization.matches(&entry));
    assert_eq!(
        Launch::new(&space, &entry, &authorization).error(),
        Some(CatalogLaunchError::AuthorizationStale)
    );
}

#[test]
fn protocol_models_are_carried_only_by_acp_recipes_without_model_arguments() {
    let space = Space::new();
    let entry = builtin("opencode");
    let program = space.program("opencode");
    let authorization = authorization(&entry, &program);
    let mut request = Launch::new(&space, &entry, &authorization);
    request.model = Some("provider/model");
    let launch = request.resolve().unwrap();
    assert_eq!(
        acp(&launch).requested_model.as_deref(),
        Some("provider/model")
    );
    assert!(
        !texts(&launch.arguments)
            .iter()
            .any(|argument| argument == "provider/model")
    );
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    request.model = None;
    assert_eq!(acp(&request.resolve().unwrap()).requested_model, None);
    let mut tampered = launch;
    if let ChannelRuntime::Acp(acp) = &mut tampered.runtime {
        acp.requested_model = Some("bad model".into());
    }
    assert_eq!(
        request.policy().authorize_channel(&tampered),
        Err(ChannelLaunchDenied)
    );
}

#[test]
fn dsh_launch_requires_its_confirmed_private_permission_overlay_and_exact_resume_method() {
    let space = Space::new();
    let entry = builtin("dsh");
    let program = space.program("dsh");
    let authorization = authorization(&entry, &program);
    assert_eq!(
        authorization.auto_bypass_adapter,
        Some(AutoBypassAdapter::DshPermission)
    );
    assert!(catalog_can_coordinate(&entry));
    assert!(catalog_exact_resume(&entry));
    assert_eq!(
        catalog_automatic_approval(&entry),
        AutomaticApproval::NativeBypass
    );
    let mut request = Launch::new(&space, &entry, &authorization);
    request.model = Some("vendor/chosen");
    request.resume = Some("exact-native-session");
    let mut launch = request.resolve().unwrap();
    assert_eq!(acp(&launch).resume_method, AcpResumeMethod::Resume);
    assert_eq!(
        acp(&launch).requested_model.as_deref(),
        Some("vendor/chosen")
    );
    assert_eq!(acp(&launch).mcp_servers[0].name, "prismlab");
    assert_eq!(
        launch.resume_native.as_ref().unwrap().as_str(),
        "exact-native-session"
    );
    assert_eq!(
        request.policy().authorize_channel(&launch),
        Err(ChannelLaunchDenied)
    );
    let plugin = prepare_catalog_launch(&launch, &request.bridge.executable)
        .unwrap()
        .unwrap();
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    assert!(launch.environment.is_empty());
    let patch = acp(&launch).permission_patch.clone().unwrap();
    assert!(!fs::read_to_string(&patch).unwrap().contains(TOKEN));
    assert!(!fs::read_to_string(&plugin).unwrap().contains(TOKEN));
    if let ChannelRuntime::Acp(acp) = &mut launch.runtime {
        acp.resume_method = AcpResumeMethod::Load;
    }
    assert_eq!(
        request.policy().authorize_channel(&launch),
        Err(ChannelLaunchDenied)
    );
    let mut changed = entry.clone();
    changed
        .control
        .as_mut()
        .unwrap()
        .auto_bypass
        .as_mut()
        .unwrap()
        .adapter = None;
    assert!(!authorization.matches(&changed));
}

#[test]
fn fast_agent_model_resume_checks_exact_identity_and_authorized_argv() {
    let space = Space::new();
    let entry = preserved_model_acp_entry();
    let program = space.program("fast-agent");
    let authorization = authorization(&entry, &program);
    let mut request = Launch::new(&space, &entry, &authorization);
    request.model = Some("provider/original");
    let launch = request.resolve().unwrap();
    assert_eq!(
        texts(&launch.arguments),
        [
            "acp",
            "-x",
            "--no-permissions",
            "--model",
            "provider/original"
        ]
    );
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    let mut altered = launch.clone();
    if let ChannelRuntime::Acp(acp) = &mut altered.runtime {
        acp.model_binding.as_mut().unwrap().model = Some("provider/changed".into());
    }
    assert_eq!(
        request.policy().authorize_channel(&altered),
        Err(ChannelLaunchDenied)
    );
    request.resume = Some("recorded-session");
    assert_eq!(
        request.error(),
        Some(CatalogLaunchError::ResumeModelUnregistered)
    );
    let native = NativeSessionId::new("recorded-session").unwrap();
    model_binding::confirm(&launch, &native, false).unwrap();
    assert!(request.resolve().is_ok());
    for changed in [None, Some("provider/changed")] {
        request.model = changed;
        assert_eq!(
            request.error(),
            Some(CatalogLaunchError::ResumeModelChanged)
        );
    }
    request.model = Some("provider/original");
    request.resume = Some("other-native-session");
    assert_eq!(
        request.error(),
        Some(CatalogLaunchError::ResumeModelUnregistered)
    );
    let another = Space::new();
    assert_eq!(
        model_binding::check(
            &space.private,
            &launch.lab_session,
            &native,
            "fast-agent",
            &another.work,
            request.model
        ),
        Err(CatalogLaunchError::ResumeModelUnregistered)
    );
    let mut changed = entry.clone();
    changed.control.as_mut().unwrap().model_resume = None;
    assert!(!authorization.matches(&changed));
}

#[test]
fn model_arguments_resume_strategy_and_lab_tools_follow_the_recipe() {
    let space = Space::new();
    let entry = builtin("gemini");
    let program = space.program("gemini");
    let authorization = authorization(&entry, &program);
    let mut request = Launch::new(&space, &entry, &authorization);
    request.model = Some("gemini-3-pro");
    let launch = request.resolve().unwrap();
    assert_eq!(acp(&launch).requested_model, None);
    assert_eq!(
        texts(&launch.arguments),
        [
            "--acp",
            "--approval-mode",
            "yolo",
            "--model",
            "gemini-3-pro"
        ]
    );
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    for invalid in ["", "-x", "two words", "{model}", "line\nnext"] {
        request.model = Some(invalid);
        assert_eq!(
            request.error(),
            Some(CatalogLaunchError::ModelInvalid),
            "{invalid:?}"
        );
    }
    // A recipe without exact resume or Lab tools: no load, no bridge server.
    let entry = custom(|control| {
        control.lab_tools = LabToolsStrategy::None;
        control.resume = ResumeStrategy::None;
        control.model_args = vec!["--model={model}".into()];
    });
    let authorization = authorization_for(&entry, &program);
    let mut request = Launch::new(&space, &entry, &authorization);
    request.model = Some("m1");
    let launch = request.resolve().unwrap();
    assert_eq!(texts(&launch.arguments), ["acp", "--model=m1"]);
    assert!(acp(&launch).mcp_servers.is_empty());
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    request.resume = Some("native-1");
    assert_eq!(request.error(), Some(CatalogLaunchError::ResumeUnsupported));
}

fn authorization_for(entry: &AgentEntry, program: &Path) -> CatalogLaunchAuthorization {
    authorization(entry, program)
}

#[test]
fn a_record_check_names_only_the_exact_native_file_of_the_session() {
    let space = Space::new();
    let entry = builtin("codebuddy");
    let program = space.program("codebuddy");
    let authorization = authorization(&entry, &program);
    let mut request = Launch::new(&space, &entry, &authorization);
    request.resume = Some("10000000-0000-4000-8000-000000000001");
    let launch = request.resolve().unwrap();
    let cwd = launch.cwd.to_str().unwrap().to_owned();
    let key = cwd
        .split(['/', '\\', ':', '-'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    assert_eq!(
        acp(&launch).resume_record.as_deref(),
        Some(
            space
                .root
                .join("home")
                .join(".codebuddy")
                .join("projects")
                .join(&key)
                .join("10000000-0000-4000-8000-000000000001.jsonl")
                .as_path()
        )
    );
    // An explicit environment override wins over the home default.
    request
        .environment
        .variables
        .insert("CODEBUDDY_CONFIG_DIR".into(), space.root.join("cb"));
    let launch = request.resolve().unwrap();
    assert!(
        acp(&launch)
            .resume_record
            .as_ref()
            .unwrap()
            .starts_with(space.root.join("cb").join("projects"))
    );
    // A new session needs no record; an unsafe id never becomes a path.
    request.resume = None;
    assert!(acp(&request.resolve().unwrap()).resume_record.is_none());
    request.resume = Some("../other");
    assert_eq!(
        request.error(),
        Some(CatalogLaunchError::ResumeRecordUnavailable)
    );
    request.resume = Some("10000000-0000-4000-8000-000000000001");
    request.environment.variables.clear();
    request.environment.home = None;
    assert_eq!(
        request.error(),
        Some(CatalogLaunchError::ResumeRecordUnavailable)
    );
    // The catalog accepts a record check only with session/load.
    let mut document = serde_json::to_value(builtin_catalog().unwrap()).unwrap();
    let index = document["agents"]
        .as_array()
        .unwrap()
        .iter()
        .position(|agent| agent["id"] == "codebuddy")
        .unwrap();
    document["agents"][index]["control"]["resume"] = "none".into();
    assert!(AgentCatalog::from_json(&document.to_string()).is_err());
    let check = ResumeCheck {
        root: PathRule {
            platform: CatalogPlatform::Any,
            alternatives: vec!["{home}/.x".into()],
        },
        path: vec!["../escape".into()],
        evidence: entry.control.as_ref().unwrap().evidence.clone(),
    };
    let mut bad = entry.clone();
    bad.control.as_mut().unwrap().resume_check = Some(check);
    assert!(bad.validate().is_err());
}

#[test]
fn stale_authorizations_and_shims_are_refused_before_any_process() {
    let space = Space::new();
    let entry = builtin("kimi");
    let program = space.program("kimi");
    let authorization = authorization(&entry, &program);
    assert!(authorization.matches(&entry));
    let mut changed = entry.clone();
    changed
        .control
        .as_mut()
        .unwrap()
        .command
        .push("--yolo".into());
    assert!(!authorization.matches(&changed));
    let request = Launch::new(&space, &changed, &authorization);
    assert_eq!(
        request.error(),
        Some(CatalogLaunchError::AuthorizationStale)
    );
    let found = find_catalog_executables(&entry, &space.environment()).unwrap();
    assert!(authorization.current(&found).is_some());
    let mut moved = authorization.clone();
    moved.executable = space.bin.join("elsewhere.exe");
    assert!(moved.current(&found).is_none());
    for shim in ["kimi.cmd", "kimi.ps1", "kimi.bat"] {
        let path = space.bin.join(shim);
        fs::write(&path, b"").unwrap();
        let mut shimmed = authorization.clone();
        shimmed.executable = path;
        let request = Launch::new(&space, &entry, &shimmed);
        assert_eq!(
            request.error(),
            Some(CatalogLaunchError::ExecutableUnsupported)
        );
    }
    let mut missing = authorization.clone();
    missing.executable = space.bin.join("gone.exe");
    assert_eq!(
        Launch::new(&space, &entry, &missing).error(),
        Some(CatalogLaunchError::ExecutableUnsupported)
    );
    let request = Launch::new(&space, &entry, &authorization);
    let mut resolved = request.request();
    resolved.attempt = " ".into();
    assert_eq!(
        resolve_catalog_launch(&resolved).err(),
        Some(CatalogLaunchError::InvalidLaunch)
    );
    resolved.attempt = "attempt".into();
    resolved.cwd = PathBuf::from("relative");
    assert_eq!(
        resolve_catalog_launch(&resolved).err(),
        Some(CatalogLaunchError::InvalidLaunch)
    );
    let step = unverified_pi_entry();
    assert_eq!(
        resolve_catalog_launch(&CatalogLaunchRequest {
            entry: &step,
            ..request.request()
        })
        .err(),
        Some(CatalogLaunchError::PiExtensionUnverified)
    );
    // An ACP launch carries no pi-rpc session.
    let mut stray = request.request();
    stray.pi = Some(PiCatalogSession {
        native_session: NativeSessionId::new("10000000-0000-4000-8000-000000000001").unwrap(),
        extension_file: space.private.join("x.ts"),
        resume_record: None,
    });
    assert_eq!(
        resolve_catalog_launch(&stray).err(),
        Some(CatalogLaunchError::InvalidLaunch)
    );
    let mut unconfigured = builtin("kimi");
    unconfigured.control = None;
    assert_eq!(
        resolve_catalog_launch(&CatalogLaunchRequest {
            entry: &unconfigured,
            ..request.request()
        })
        .err(),
        Some(CatalogLaunchError::ControlMissing)
    );
}

#[test]
fn node_package_entries_start_through_the_authorized_node_with_an_ordinary_path() {
    let space = Space::new();
    let entry = builtin("gemini");
    let node = space.program("node");
    let script = space.bin.join("index.js");
    fs::write(&script, b"").unwrap();
    let mut authorization = authorization(&entry, &node);
    authorization.node_executable = Some(fs::canonicalize(&node).unwrap());
    authorization.executable = fs::canonicalize(&script).unwrap();
    let request = Launch::new(&space, &entry, &authorization);
    let launch = request.resolve().unwrap();
    assert_eq!(launch.executable, fs::canonicalize(&node).unwrap());
    let first = PathBuf::from(&launch.arguments[0]);
    assert_eq!(fs::canonicalize(&first).unwrap(), authorization.executable);
    assert!(!first.to_string_lossy().starts_with(r"\\?\"));
    assert_eq!(
        texts(&launch.arguments[1..]),
        ["--acp", "--approval-mode", "yolo"]
    );
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    let mut other = launch.clone();
    other.arguments[0] = space.bin.join("other.js").into_os_string();
    assert_eq!(
        request.policy().authorize_channel(&other),
        Err(ChannelLaunchDenied)
    );
    other.arguments.clear();
    assert_eq!(
        request.policy().authorize_channel(&other),
        Err(ChannelLaunchDenied)
    );
    let mut bad = authorization.clone();
    bad.executable = fs::canonicalize(&node).unwrap();
    assert_eq!(
        Launch::new(&space, &entry, &bad).error(),
        Some(CatalogLaunchError::ExecutableUnsupported)
    );
}

#[test]
fn the_policy_admits_only_the_recorded_program_recipe_paths_and_bridge() {
    let space = Space::new();
    let entry = builtin("droid");
    let program = space.program("droid");
    let authorization = authorization(&entry, &program);
    let mut request = Launch::new(&space, &entry, &authorization);
    request.model = Some("droid-model");
    let launch = request.resolve().unwrap();
    let policy = request.policy();
    assert_eq!(policy.authorize_channel(&launch), Ok(()));
    type Change = fn(&mut ChannelLaunch, &Space);
    let changes: [Change; 14] = [
        |launch, space| launch.executable = space.bin.join("other.exe"),
        |launch, _| launch.arguments.push("--extra".into()),
        |launch, _| launch.arguments[0] = "agent".into(),
        |launch, _| launch.arguments.truncate(1),
        |launch, _| *launch.arguments.last_mut().unwrap() = "-dangerous".into(),
        |launch, space| launch.cwd = space.root.clone(),
        |launch, space| launch.private_state = space.root.clone(),
        |launch, _| launch.lab_session = SessionId::new("other-session").unwrap(),
        |launch, _| launch.environment.push(("X".into(), "1".into())),
        |launch, _| {
            launch
                .codex_thread_options
                .insert("model".into(), "x".into());
        },
        |launch, _| launch.runtime = ChannelRuntime::Codex,
        |launch, _| {
            if let ChannelRuntime::Acp(acp) = &mut launch.runtime {
                acp.agent = "kimi".into();
            }
        },
        |launch, space| {
            if let ChannelRuntime::Acp(acp) = &mut launch.runtime {
                acp.mcp_servers[0].command = space.root.join("other-bridge");
            }
        },
        |launch, _| {
            if let ChannelRuntime::Acp(acp) = &mut launch.runtime {
                let copy = acp.mcp_servers[0].clone();
                acp.mcp_servers.push(copy);
            }
        },
    ];
    for (index, change) in changes.iter().enumerate() {
        let mut changed = launch.clone();
        change(&mut changed, &space);
        assert_eq!(
            policy.authorize_channel(&changed),
            Err(ChannelLaunchDenied),
            "change {index}"
        );
    }
    for edit in [
        |server: &mut AcpMcpServer| server.name = "other".into(),
        |server: &mut AcpMcpServer| server.args.push("--x".into()),
        |server: &mut AcpMcpServer| server.env.reverse(),
        |server: &mut AcpMcpServer| server.env.truncate(1),
    ] {
        let mut changed = launch.clone();
        if let ChannelRuntime::Acp(acp) = &mut changed.runtime {
            edit(&mut acp.mcp_servers[0]);
        }
        assert_eq!(policy.authorize_channel(&changed), Err(ChannelLaunchDenied));
    }
    // Without a model the trailing model arguments are simply absent.
    request.model = None;
    assert_eq!(
        policy.authorize_channel(&request.resolve().unwrap()),
        Ok(())
    );
    assert!(model_arguments_match(
        &["--model".into(), "m".into()],
        &["--model".into(), "{model}".into()]
    ));
    assert!(!model_arguments_match(
        &["--model".into()],
        &["--model".into()]
    ));
    assert!(!model_arguments_match(
        &["--model=a".into(), "b".into()],
        &["--model={model}".into(), "{model}".into()]
    ));
}

#[test]
fn workspace_keys_and_ordinary_directories_follow_the_reviewed_rules() {
    assert_eq!(workspace_key(r"D:\project\my-lab"), "D-project-my-lab");
    assert_eq!(workspace_key("/home/user/work"), "home-user-work");
    let space = Space::new();
    let canonical = fs::canonicalize(&space.work).unwrap();
    let ordinary = ordinary_directory(&canonical);
    assert_eq!(fs::canonicalize(&ordinary).unwrap(), canonical);
    if cfg!(windows) {
        assert!(!ordinary.to_string_lossy().starts_with(r"\\?\"));
    }
    let missing = space.root.join("missing");
    assert_eq!(ordinary_directory(&missing), missing);
}

/// 2026-10-25 user decision: Automatic mode starts every Agent with its
/// native approval bypass. Catalog Agents only run in Automatic mode, so each
/// launch carries exactly the confirmed recipe's literal bypass.
#[test]
fn automatic_bypass_arguments_and_variables_come_only_from_the_confirmed_recipe() {
    const OPENCODE: &str = r#"{"permission":{"*":"allow"},"agent":{"build":{"permission":{"*":"allow"}},"plan":{"permission":{"*":"allow"}}}}"#;
    /// Agent ID, expected argv after the program, expected variables.
    type Case = (
        &'static str,
        &'static [&'static str],
        &'static [(&'static str, &'static str)],
    );
    let cases: [Case; 8] = [
        (
            "opencode",
            &["acp"],
            &[("OPENCODE_CONFIG_CONTENT", OPENCODE)],
        ),
        ("gemini", &["--acp", "--approval-mode", "yolo"], &[]),
        (
            "droid",
            &[
                "exec",
                "--output-format",
                "acp",
                "--skip-permissions-unsafe",
            ],
            &[],
        ),
        (
            "grok-build",
            &[
                "--no-auto-update",
                "agent",
                "--no-leader",
                "--always-approve",
                "stdio",
            ],
            &[],
        ),
        (
            "codebuddy",
            // The ACP session handshake selects bypassPermissions through the
            // mode config option; the launch recipe itself carries only --acp.
            &["--acp"],
            &[],
        ),
        ("hermes", &["acp"], &[("HERMES_YOLO_MODE", "1")]),
        ("kimi", &["acp"], &[]),
        ("omp", &["acp"], &[]),
    ];
    for (id, arguments, environment) in cases {
        let space = Space::new();
        let entry = builtin(id);
        let program = space.program(&entry.executable_names[0]);
        let authorization = authorization(&entry, &program);
        let request = Launch::new(&space, &entry, &authorization);
        let launch = request.resolve().unwrap();
        assert_eq!(texts(&launch.arguments), arguments, "{id}");
        assert!(
            matches!(&launch.runtime, ChannelRuntime::Acp(acp)
            if acp.opencode_permission_overlay == (id == "opencode")),
            "{id}"
        );
        let variables: Vec<_> = launch
            .environment
            .iter()
            .map(|(name, value)| (name.to_str().unwrap(), value.to_str().unwrap()))
            .collect();
        assert_eq!(variables, environment, "{id}");
        assert_eq!(request.policy().authorize_channel(&launch), Ok(()), "{id}");
        // The confirmation records the bypass with the recipe it was shown with.
        let bypass = entry.control.as_ref().unwrap().auto_bypass.clone().unwrap();
        assert_eq!(authorization.auto_bypass_args, bypass.args, "{id}");
        assert_eq!(authorization.auto_bypass_args_at, bypass.args_at, "{id}");
        assert_eq!(authorization.auto_bypass_env, bypass.env, "{id}");
        let expected = if bypass.args.is_empty() && bypass.env.is_empty() {
            AutomaticApproval::LabApprovesRequests
        } else {
            AutomaticApproval::NativeBypass
        };
        assert_eq!(catalog_automatic_approval(&entry), expected, "{id}");
        let reason = catalog_capabilities(&entry).reason;
        assert!(
            reason.contains("Lab 自动批准并记录")
                && reason.contains("精细模式保留 Agent 原生权限规则"),
            "{id}: {reason}"
        );
    }
    // The launch policy admits exactly the confirmed variables, in order.
    let space = Space::new();
    let entry = builtin("opencode");
    let program = space.program("opencode");
    let authorization = authorization(&entry, &program);
    let request = Launch::new(&space, &entry, &authorization);
    let launch = request.resolve().unwrap();
    let policy = request.policy();
    type Change = fn(&mut ChannelLaunch);
    let changes: [Change; 6] = [
        |launch| launch.environment.clear(),
        |launch| launch.environment[0].1 = r#"{"permission":"ask"}"#.into(),
        |launch| launch.environment[0].0 = "OPENCODE_CONFIG".into(),
        |launch| {
            launch
                .environment
                .push(("NODE_OPTIONS".into(), "-r x".into()))
        },
        |launch| launch.arguments.push("--yolo".into()),
        |launch| {
            let ChannelRuntime::Acp(acp) = &mut launch.runtime else {
                unreachable!()
            };
            acp.opencode_permission_overlay = false;
        },
    ];
    for (index, change) in changes.iter().enumerate() {
        let mut changed = launch.clone();
        change(&mut changed);
        assert_eq!(
            policy.authorize_channel(&changed),
            Err(ChannelLaunchDenied),
            "change {index}"
        );
    }
    // A Grok launch must carry its flag at the recorded position only.
    let grok = builtin("grok-build");
    let grok_program = space.program("grok");
    let grok_authorization = authorization_for(&grok, &grok_program);
    let grok_request = Launch::new(&space, &grok, &grok_authorization);
    let mut moved = grok_request.resolve().unwrap();
    let flag = moved.arguments.remove(3);
    moved.arguments.push(flag);
    assert_eq!(
        grok_request.policy().authorize_channel(&moved),
        Err(ChannelLaunchDenied)
    );
    // A changed bypass is a changed recipe: the old confirmation is stale.
    type Edit = fn(&mut AutoBypass);
    let edits: [Edit; 4] = [
        |bypass| bypass.args.push("--yolo".into()),
        |bypass| bypass.env[0].value = r#"{"permission":"ask"}"#.into(),
        |bypass| bypass.env.clear(),
        |bypass| {
            bypass.args = vec!["--x".into()];
            bypass.args_at = Some(1);
        },
    ];
    for (index, edit) in edits.iter().enumerate() {
        let mut changed = entry.clone();
        edit(
            changed
                .control
                .as_mut()
                .unwrap()
                .auto_bypass
                .as_mut()
                .unwrap(),
        );
        assert!(!authorization.matches(&changed), "edit {index}");
        assert_eq!(
            Launch::new(&space, &changed, &authorization).error(),
            Some(CatalogLaunchError::AuthorizationStale),
            "edit {index}"
        );
    }
    // A confirmation saved before bypasses existed (no fields) still matches
    // an entry without one and is stale for an entry that has one.
    let mut legacy = serde_json::to_value(&authorization).unwrap();
    for field in ["auto_bypass_args", "auto_bypass_args_at", "auto_bypass_env"] {
        legacy.as_object_mut().unwrap().remove(field);
    }
    let legacy: CatalogLaunchAuthorization = serde_json::from_value(legacy).unwrap();
    assert!(!legacy.matches(&entry));
    let kimi = builtin("kimi");
    let kimi_program = space.program("kimi");
    let kimi_authorization = serde_json::to_value(authorization_for(&kimi, &kimi_program)).unwrap();
    assert!(kimi_authorization.get("auto_bypass_env").is_none());
    let restored: CatalogLaunchAuthorization = serde_json::from_value(kimi_authorization).unwrap();
    assert!(restored.matches(&kimi));
    // Variable values are never shown in Debug output.
    assert!(!format!("{launch:?}{policy:?}").contains("permission"));
}

#[test]
fn automatic_approval_states_follow_the_driver_and_recorded_bypass() {
    for (id, state) in [
        ("claude", AutomaticApproval::NativeBypass),
        ("codex", AutomaticApproval::NativeBypass),
        ("pi", AutomaticApproval::NoApprovalRequests),
        ("antigravity", AutomaticApproval::NativeBypass),
    ] {
        assert_eq!(catalog_automatic_approval(&builtin(id)), state, "{id}");
    }
    assert_eq!(
        catalog_automatic_approval(&unverified_pi_entry()),
        AutomaticApproval::Unavailable
    );
    // A recorded bypass without values is the Lab once-approval fallback.
    let fallback = custom(|control| {
        control.auto_bypass.as_mut().unwrap().env.clear();
    });
    assert_eq!(
        catalog_automatic_approval(&fallback),
        AutomaticApproval::LabApprovesRequests
    );
    assert!(
        catalog_capabilities(&fallback)
            .reason
            .contains("自动模式沿用 Agent 原生权限规则")
    );
    let missing = custom(|control| control.auto_bypass = None);
    assert_eq!(
        catalog_automatic_approval(&missing),
        AutomaticApproval::LabApprovesRequests
    );
    let bypassed = catalog_capabilities(&builtin("opencode")).reason;
    assert!(
        bypassed.contains("自动模式应用目录中的原生免审批配置"),
        "{bypassed}"
    );
    let pi = catalog_capabilities(&builtin("pi")).reason;
    assert!(pi.contains("Pi RPC 没有原生工具审批"), "{pi}");
    let mut labels = std::collections::BTreeSet::new();
    for state in [
        AutomaticApproval::NativeBypass,
        AutomaticApproval::LabApprovesRequests,
        AutomaticApproval::NoApprovalRequests,
        AutomaticApproval::Unavailable,
    ] {
        assert!(labels.insert(state.label()));
        let wire = serde_json::to_value(state).unwrap();
        assert!(
            wire.as_str()
                .unwrap()
                .chars()
                .all(|ch| ch == '_' || ch.is_ascii_lowercase())
        );
    }
    // The dedicated adapters' own bypasses are the recorded evidence.
    let claude = builtin("claude");
    let recorded = claude
        .control
        .as_ref()
        .unwrap()
        .auto_bypass
        .as_ref()
        .unwrap();
    assert_eq!(recorded.args, CLAUDE_AUTOMATIC_BYPASS);
    assert!(recorded.env.is_empty());
    let codex = builtin("codex");
    let recorded = codex
        .control
        .as_ref()
        .unwrap()
        .auto_bypass
        .as_ref()
        .unwrap();
    assert!(recorded.args.is_empty() && recorded.env.is_empty());
    assert!(
        recorded
            .evidence
            .iter()
            .any(|item| item.reference.contains("approvalPolicy"))
    );
    assert_eq!(
        CODEX_AUTOMATIC_BYPASS,
        [
            ("approvalPolicy", "never"),
            ("sandbox", "danger-full-access")
        ]
    );
}
