//! Catalog expansion is exercised against synthetic files, never vendor programs.

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_host::{
    CatalogLaunchAuthorization, CatalogLaunchError, CatalogLaunchRequest, CatalogLaunchSupport,
    ChannelRuntime, NativeBridgeConfig,
    agent_config::{
        AgentCatalog, CapabilityStatus, ConfigWriter, DiscoveryEnvironment, DiscoveryStatus,
        InstallShell, IntegrationStatus, VerificationStatus, builtin_catalog, discover_agent,
    },
    catalog_can_coordinate, catalog_capabilities, catalog_exact_resume, catalog_launch_support,
    find_catalog_executables, resolve_catalog_launch,
};

const ADDED: &[&str] = &[
    "qwen",
    "copilot",
    "mimocode",
    "minimax-code",
    "mistral",
    "cline",
    "cursor",
    "commandcode",
    "kilocode",
    "snow",
    "dsh",
    "amp",
    "devin",
];
const BLOCKED: &[&str] = &["devin"];
const SHELL_CLI: &[&str] = &["copilot", "cline", "cursor", "snow"];
const MCP: &[&str] = &[
    "amp",
    "qwen",
    "mimocode",
    "minimax-code",
    "mistral",
    "commandcode",
    "kilocode",
    "dsh",
];
const RESUME: &[&str] = &[
    "qwen",
    "copilot",
    "mimocode",
    "minimax-code",
    "mistral",
    "cline",
    "cursor",
    "commandcode",
    "kilocode",
    "dsh",
];

#[test]
fn expansion_keeps_every_original_recipe_and_covers_the_reviewed_difference() {
    let original =
        AgentCatalog::from_json(include_str!("../src/agent_config/catalog.json")).unwrap();
    let expanded =
        AgentCatalog::from_json(include_str!("../src/agent_config/catalog-expanded.json")).unwrap();
    let catalog = builtin_catalog().unwrap();
    assert_eq!(
        &catalog.agents[..original.agents.len()],
        original.agents.as_slice()
    );
    assert_eq!(
        &catalog.agents[original.agents.len()..],
        expanded.agents.as_slice()
    );
    assert_eq!(
        catalog.agents.len(),
        original.agents.len() + expanded.agents.len()
    );
    for id in ADDED {
        let entry = catalog.get(id).unwrap();
        assert!(entry.automatic_only);
        assert_eq!(
            entry.config_writer,
            match *id {
                "qwen" => ConfigWriter::Qwen,
                "copilot" => ConfigWriter::Copilot,
                "dsh" => ConfigWriter::Dsh,
                _ => ConfigWriter::None,
            }
        );
        assert!(
            entry
                .evidence
                .iter()
                .all(|evidence| !evidence.is_runtime_test())
        );
        assert_eq!(
            entry.capabilities.coordinator.status,
            CapabilityStatus::Unknown
        );
        assert_eq!(entry.capabilities.worker.status, CapabilityStatus::Unknown);
        assert_eq!(
            entry.capabilities.exact_resume.status,
            CapabilityStatus::Unknown
        );
        assert!(!entry.capabilities.coordinator.verified());
        assert!(!entry.capabilities.worker.verified());
        let support = catalog_launch_support(entry);
        if BLOCKED.contains(id) {
            assert_eq!(
                support,
                CatalogLaunchSupport::Blocked(CatalogLaunchError::ControlMissing)
            );
            assert_eq!(entry.integration_status, IntegrationStatus::NotIntegrated);
            assert!(!entry.notices.is_empty());
        } else {
            assert_eq!(
                support,
                CatalogLaunchSupport::Launchable { verified: false }
            );
            assert_eq!(entry.integration_status, IntegrationStatus::Experimental);
        }
        assert_eq!(
            catalog_can_coordinate(entry),
            MCP.contains(id) || SHELL_CLI.contains(id),
            "{id}"
        );
        assert_eq!(catalog_exact_resume(entry), RESUME.contains(id), "{id}");
        assert_eq!(
            catalog_capabilities(entry).fine,
            !BLOCKED.contains(id),
            "{id}"
        );
        assert!(!catalog_capabilities(entry).summary_only);
    }
}

#[test]
fn absent_agents_stay_in_the_catalog_and_unverified_install_commands_do_not_copy() {
    let catalog = builtin_catalog().unwrap();
    let empty = DiscoveryEnvironment::default();
    for id in ADDED {
        let entry = catalog.get(id).unwrap();
        assert_eq!(
            discover_agent(entry, &empty).status,
            DiscoveryStatus::NotFound,
            "{id}"
        );
        assert_eq!(entry.install_guides.len(), 3, "{id}");
        for guide in &entry.install_guides {
            assert!(guide.source_url.starts_with("https://"));
            assert!(
                matches!(
                    guide.checked_at.as_str(),
                    "2026-11-09" | "2026-11-22" | "2026-12-04"
                ),
                "{id}: {}",
                guide.checked_at
            );
            match guide.status {
                VerificationStatus::Verified => {
                    assert!(guide.can_copy(guide.shell));
                    assert!(guide.command.is_some());
                }
                VerificationStatus::Unverified => {
                    assert!(guide.command.is_none());
                    assert!(!guide.can_copy(guide.shell));
                }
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
        if let Some(control) = &entry.control {
            assert_eq!(control.command[0], "{exe}");
            assert!(
                !control
                    .command
                    .iter()
                    .any(|arg| matches!(arg.as_str(), "npx" | "uvx" | "npm" | "bunx"))
            );
        }
    }
}

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Space(PathBuf);
impl Space {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "prismlab-expanded-catalog-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(path.join("bin")).unwrap();
        fs::create_dir_all(path.join("workspace")).unwrap();
        fs::create_dir_all(path.join("private")).unwrap();
        Self(path)
    }
    fn program(&self, name: &str) {
        let path = self
            .0
            .join("bin")
            .join(format!("{name}{}", if cfg!(windows) { ".exe" } else { "" }));
        if cfg!(windows) {
            let mut pe = vec![0u8; 90];
            pe[..2].copy_from_slice(b"MZ");
            pe[60..64].copy_from_slice(&64u32.to_le_bytes());
            pe[64..68].copy_from_slice(b"PE\0\0");
            pe[70..72].copy_from_slice(&1u16.to_le_bytes());
            pe[84..86].copy_from_slice(&2u16.to_le_bytes());
            pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
            fs::write(&path, pe).unwrap();
        } else {
            fs::write(&path, []).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    fn environment(&self) -> DiscoveryEnvironment {
        DiscoveryEnvironment {
            path: vec![self.0.join("bin")],
            ..DiscoveryEnvironment::default()
        }
    }
}
impl Drop for Space {
    fn drop(&mut self) {
        assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn authorized_native_recipes_resolve_to_exact_argv_and_session_scoped_lab_tools() {
    let catalog = builtin_catalog().unwrap();
    let space = Space::new();
    let environment = space.environment();
    for (id, executable, expected, tools) in [
        (
            "qwen",
            "qwen",
            vec!["--acp", "--approval-mode", "yolo"],
            true,
        ),
        (
            "copilot",
            "copilot",
            vec!["--acp", "--allow-all-tools"],
            false,
        ),
        ("cline", "cline", vec!["--acp"], false),
        ("cursor", "cursor-agent", vec!["acp"], false),
        ("kilocode", "kilo", vec!["acp"], true),
    ] {
        space.program(executable);
        let entry = catalog.get(id).unwrap();
        let found = find_catalog_executables(entry, &environment).unwrap();
        let authorization = CatalogLaunchAuthorization::new(entry, &found[0]).unwrap();
        let bridge = NativeBridgeConfig {
            executable: space.0.join("prismlab-bridge"),
            url: "http://127.0.0.1:9/api/bridge/v1".into(),
            token: "synthetic-catalog-test-token".into(),
        };
        let mut request = CatalogLaunchRequest {
            entry,
            authorization: &authorization,
            environment: &environment,
            lab_session: SessionId::new("catalog-lab-session").unwrap(),
            attempt: "attempt-1".into(),
            instance: InstanceId::new("catalog-instance").unwrap(),
            runtime_version: "synthetic".into(),
            cwd: space.0.join("workspace"),
            private_state: space.0.join("private"),
            model: None,
            antigravity_auth: None,
            resume_native: None,
            bridge: &bridge,
            pi: None,
        };
        let launch = resolve_catalog_launch(&request).unwrap();
        assert_eq!(
            launch
                .arguments
                .iter()
                .map(|arg| arg.to_string_lossy())
                .collect::<Vec<_>>(),
            expected
        );
        let ChannelRuntime::Acp(acp) = launch.runtime else {
            panic!("not ACP")
        };
        assert_eq!(acp.mcp_servers.len(), usize::from(tools));
        if tools {
            assert_eq!(acp.mcp_servers[0].name, "prismlab");
        }
        assert_eq!(acp.lab_shell_cli, SHELL_CLI.contains(&id));
        // A working session MCP path does not establish exact resume, or vice versa.
        let native = NativeSessionId::new("registered-native-session").unwrap();
        request.resume_native = Some(native.clone());
        let resumed = resolve_catalog_launch(&request);
        if RESUME.contains(&id) {
            assert_eq!(resumed.unwrap().resume_native, Some(native));
        } else {
            assert_eq!(resumed.unwrap_err(), CatalogLaunchError::ResumeUnsupported);
        }
        let mut changed = entry.clone();
        changed
            .control
            .as_mut()
            .unwrap()
            .command
            .push("--changed".into());
        assert!(!authorization.matches(&changed));
    }
}
