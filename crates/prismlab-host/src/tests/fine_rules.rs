use super::*;
use prismlab_application::DomainApprovalPolicy;
use serde_json::json;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_DOMAIN_WORKSPACE: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct RecordingProbe {
    local: bool,
    link: Option<PathBuf>,
    file: Option<PathBuf>,
    missing: Option<PathBuf>,
    hard_link: bool,
    drive_calls: Vec<u8>,
    entries: Vec<PathBuf>,
    canonicalized: Vec<PathBuf>,
    link_checks: Vec<PathBuf>,
}

impl RecordingProbe {
    fn local() -> Self {
        Self {
            local: true,
            ..Self::default()
        }
    }

    fn assert_no_file_access(&self) {
        assert!(self.entries.is_empty());
        assert!(self.canonicalized.is_empty());
        assert!(self.link_checks.is_empty());
    }
}

impl PathProbe for RecordingProbe {
    fn local_drive(&mut self, drive: u8) -> bool {
        self.drive_calls.push(drive);
        self.local
    }

    fn entry(&mut self, path: &Path) -> io::Result<PathEntry> {
        self.entries.push(path.to_path_buf());
        if self.link.as_deref() == Some(path) {
            Ok(PathEntry::Link)
        } else if self.file.as_deref() == Some(path) {
            Ok(PathEntry::File)
        } else if self.missing.as_deref() == Some(path) {
            Err(io::ErrorKind::NotFound.into())
        } else {
            Ok(PathEntry::Directory)
        }
    }

    fn canonicalize(&mut self, path: &Path) -> io::Result<PathBuf> {
        self.canonicalized.push(path.to_path_buf());
        Ok(path.to_path_buf())
    }

    fn single_link(&mut self, path: &Path) -> bool {
        self.link_checks.push(path.to_path_buf());
        !self.hard_link
    }
}

fn rules(directory: &str) -> FineToolRules {
    FineToolRules::TaskApproved {
        edit_roots: vec!["src".into()],
        test_commands: vec![FineTestCommand {
            directory: directory.into(),
            command: "cargo test --offline".into(),
        }],
    }
}

#[test]
fn network_device_and_relative_inputs_are_rejected_before_any_probe() {
    for path in [
        r"\\server\share\file.txt",
        r"//server/share/file.txt",
        r"\\?\UNC\server\share\file.txt",
        r"\\?\C:\work\file.txt",
        r"\\.\C:\work\file.txt",
        r"\\.\pipe\test",
        r"\\?\GLOBALROOT\Device\HarddiskVolume1\file.txt",
        r"\??\C:\work\file.txt",
        r"C:file.txt",
        r"\work\file.txt",
        r"src\file.txt",
        r"C:\work\..\file.txt",
        r"C:\work\file.txt:stream",
        r"C:\work\NUL.txt",
        r"C:\work\con .txt",
        r"C:\work\COM1.txt",
        r"C:\work\LPT²",
        r"C:\work\CONOUT$",
        r"C:\work\folder.\file.txt",
        r"C:\work\folder \file.txt",
    ] {
        for kind in ["Read", "Edit"] {
            let input = if kind == "Read" {
                json!({"file_path":path})
            } else {
                json!({"file_path":path,"old_string":"","new_string":"new"})
            };
            let mut paths = CheckedPaths::new(RecordingProbe::local());
            assert_eq!(
                match_fine_tool_with(
                    &rules("src"),
                    Path::new(r"C:\work"),
                    kind,
                    &input,
                    &mut paths
                ),
                None,
                "{kind}: {path}"
            );
            assert!(paths.probe.drive_calls.is_empty(), "{path}");
            paths.probe.assert_no_file_access();
        }
    }
    for workspace in [r"\\server\share", r"\\?\UNC\server\share", r"\\.\C:\work"] {
        let mut paths = CheckedPaths::new(RecordingProbe::local());
        assert!(
            approved_test_command_with(
                Path::new(workspace),
                &FineTestCommand {
                    directory: ".".into(),
                    command: "cargo test --offline".into()
                },
                &mut paths,
            )
            .is_none()
        );
        assert!(paths.probe.drive_calls.is_empty());
        paths.probe.assert_no_file_access();
    }
}

#[test]
fn mapped_or_unverified_drives_stop_before_file_metadata() {
    for (kind, input) in [
        ("Read", json!({"file_path":r"Z:\share\file.txt"})),
        (
            "Edit",
            json!({"file_path":r"Z:\share\src\file.txt","old_string":"","new_string":"new"}),
        ),
        (
            "Bash",
            json!({"command":"cd 'Z:/share/src' && cargo test --offline"}),
        ),
    ] {
        let mut paths = CheckedPaths::new(RecordingProbe::default());
        assert_eq!(
            match_fine_tool_with(
                &rules("src"),
                Path::new(r"Z:\share"),
                kind,
                &input,
                &mut paths
            ),
            None
        );
        assert_eq!(paths.probe.drive_calls, [b'Z']);
        paths.probe.assert_no_file_access();
    }
}

#[test]
fn root_outward_checks_stop_at_reparse_points_without_visiting_descendants() {
    let link = PathBuf::from(r"C:\work\src\network-junction");
    for (kind, input) in [
        ("Read", json!({"file_path":link.join("nested/file.txt")})),
        (
            "Edit",
            json!({"file_path":link.join("nested/file.txt"),"old_string":"","new_string":"new"}),
        ),
        (
            "Bash",
            json!({"command":"cd 'C:/work/src/network-junction/nested' && cargo test --offline"}),
        ),
    ] {
        let mut paths = CheckedPaths::new(RecordingProbe {
            link: Some(link.clone()),
            ..RecordingProbe::local()
        });
        assert_eq!(
            match_fine_tool_with(
                &rules("src/network-junction/nested"),
                Path::new(r"C:\work"),
                kind,
                &input,
                &mut paths,
            ),
            None
        );
        assert_eq!(paths.probe.entries.last(), Some(&link));
        assert!(
            paths
                .probe
                .entries
                .iter()
                .all(|path| !path.starts_with(&link) || path == &link)
        );
        assert!(
            paths
                .probe
                .canonicalized
                .iter()
                .all(|path| !path.starts_with(&link))
        );
        if kind != "Bash" {
            assert_eq!(
                paths.probe.entries,
                [
                    PathBuf::from(r"C:\"),
                    PathBuf::from(r"C:\work"),
                    PathBuf::from(r"C:\work\src"),
                    link.clone()
                ]
            );
        }
        assert_eq!(paths.probe.drive_calls, [b'C']);
        assert!(paths.probe.link_checks.is_empty());
    }
}

#[test]
fn local_reads_outside_edit_scope_do_not_inherit_the_hard_link_restriction() {
    let file = PathBuf::from(r"C:\elsewhere\shared.txt");
    let mut paths = CheckedPaths::new(RecordingProbe {
        file: Some(file.clone()),
        hard_link: true,
        ..RecordingProbe::local()
    });
    assert_eq!(
        match_fine_tool_with(
            &rules("src"),
            Path::new(r"C:\work"),
            "Read",
            &json!({"file_path":file}),
            &mut paths,
        ),
        Some(FineRuleMatch::Read)
    );
    assert!(paths.probe.link_checks.is_empty());
    assert_eq!(paths.probe.canonicalized, [file]);
    assert_eq!(paths.probe.drive_calls, [b'C']);

    let file = PathBuf::from(r"C:\work\src\shared.txt");
    let mut paths = CheckedPaths::new(RecordingProbe {
        file: Some(file.clone()),
        hard_link: true,
        ..RecordingProbe::local()
    });
    assert_eq!(
        match_fine_tool_with(
            &rules("src"),
            Path::new(r"C:\work"),
            "Edit",
            &json!({"file_path":file,"old_string":"old","new_string":"new"}),
            &mut paths,
        ),
        None
    );
    assert_eq!(paths.probe.link_checks, [file]);
    assert!(paths.probe.canonicalized.is_empty());
}

#[test]
fn a_missing_local_parent_does_not_trigger_descendant_probes() {
    let missing = PathBuf::from(r"C:\work\src\new");
    let mut paths = CheckedPaths::new(RecordingProbe {
        missing: Some(missing.clone()),
        ..RecordingProbe::local()
    });
    assert_eq!(
        match_fine_tool_with(
            &rules("src"),
            Path::new(r"C:\work"),
            "Edit",
            &json!({"file_path":missing.join("nested/file.txt"),"old_string":"","new_string":"new"}),
            &mut paths,
        ),
        Some(FineRuleMatch::Edit { root: "src".into() })
    );
    assert!(
        paths
            .probe
            .entries
            .iter()
            .all(|path| !path.starts_with(&missing) || path == &missing)
    );
    assert_eq!(paths.probe.drive_calls, [b'C']);
}

#[test]
fn stored_canonical_workspaces_remain_usable_with_ordinary_native_paths() {
    let workspace = Path::new(r"\\?\C:\work");
    let mut paths = CheckedPaths::new(RecordingProbe::local());
    assert_eq!(
        match_fine_tool_with(
            &rules("src"),
            workspace,
            "Edit",
            &json!({"file_path":r"C:\work\src\file.txt","old_string":"","new_string":"new"}),
            &mut paths,
        ),
        Some(FineRuleMatch::Edit { root: "src".into() })
    );
    assert_eq!(paths.probe.drive_calls, [b'C']);
    let mut paths = CheckedPaths::new(RecordingProbe::local());
    assert_eq!(
        approved_test_command_with(
            workspace,
            &FineTestCommand {
                directory: "src".into(),
                command: "cargo test --offline".into()
            },
            &mut paths,
        ),
        Some("cd 'C:/work/src' && cargo test --offline".into())
    );
    assert_eq!(paths.probe.drive_calls, [b'C']);
}

#[test]
fn native_approval_kinds_map_to_five_domains_and_unknowns_fail_closed() {
    for (kind, input, expected) in [
        (
            "mcp__filesystem.read_file",
            json!({}),
            ApprovalDomain::McpElicitations,
        ),
        (
            "mcp_elicitation",
            json!({}),
            ApprovalDomain::McpElicitations,
        ),
        ("elicitation", json!({}), ApprovalDomain::McpElicitations),
        ("Skill", json!({}), ApprovalDomain::Skill),
        ("skill_approval", json!({}), ApprovalDomain::Skill),
        ("load_skill", json!({}), ApprovalDomain::Skill),
        ("skill_script", json!({}), ApprovalDomain::Skill),
        (
            "request_permissions",
            json!({}),
            ApprovalDomain::RequestPermissions,
        ),
        ("WebFetch", json!({}), ApprovalDomain::RequestPermissions),
        ("WebSearch", json!({}), ApprovalDomain::RequestPermissions),
        (
            "permission_escalation",
            json!({}),
            ApprovalDomain::RequestPermissions,
        ),
        ("Bash", json!({}), ApprovalDomain::Sandbox),
        ("PowerShell", json!({}), ApprovalDomain::Sandbox),
        ("sandbox_approval", json!({}), ApprovalDomain::Sandbox),
        ("Shell", json!({}), ApprovalDomain::Sandbox),
        ("command_execution", json!({}), ApprovalDomain::Sandbox),
        ("sandbox", json!({}), ApprovalDomain::Sandbox),
        ("Read", json!({}), ApprovalDomain::Rules),
        ("FileChange", json!({}), ApprovalDomain::Rules),
        ("Edit", json!({}), ApprovalDomain::Rules),
        ("Write", json!({}), ApprovalDomain::Rules),
        ("MultiEdit", json!({}), ApprovalDomain::Rules),
        ("Glob", json!({}), ApprovalDomain::Rules),
        ("Grep", json!({}), ApprovalDomain::Rules),
        ("rules", json!({}), ApprovalDomain::Rules),
        ("rule_matched_operation", json!({}), ApprovalDomain::Rules),
        (
            "tool_use",
            json!({"tool_name":"mcp__filesystem.read_file"}),
            ApprovalDomain::McpElicitations,
        ),
        (
            "Skill",
            json!({"approval_kind":"permission_escalation"}),
            ApprovalDomain::RequestPermissions,
        ),
        (
            "Bash",
            json!({"approval_kind":"request_permissions"}),
            ApprovalDomain::RequestPermissions,
        ),
        ("custom_tool", json!({}), ApprovalDomain::RequestPermissions),
        ("thread", json!({}), ApprovalDomain::RequestPermissions),
        ("read_helper", json!({}), ApprovalDomain::RequestPermissions),
    ] {
        assert_eq!(
            classify_approval_domain(kind, &input),
            expected,
            "{kind}: {input}"
        );
    }
}

#[test]
fn domain_asks_gate_exactly_matched_scoped_operations() {
    let root = std::env::temp_dir().join(format!(
        "prismlab-domain-fine-rules-{}-{}",
        std::process::id(),
        NEXT_DOMAIN_WORKSPACE.fetch_add(1, Ordering::Relaxed)
    ));
    let workspace = root.join("work");
    fs::create_dir_all(workspace.join("src")).unwrap();
    fs::create_dir_all(workspace.join("tests")).unwrap();
    fs::write(workspace.join("src/existing.rs"), "fn main() {}\n").unwrap();

    let rules = rules("tests");
    let defaults = GranularApprovalDomains::task_approved_default();
    let read = json!({"file_path":workspace.join("src/existing.rs")});
    let edit = json!({"file_path":workspace.join("src/new.rs"),"old_string":"","new_string":"new"});
    let test_command = approved_test_command(
        &workspace,
        &FineTestCommand {
            directory: "tests".into(),
            command: "cargo test --offline".into(),
        },
    )
    .unwrap();
    let test = json!({"command":test_command});

    assert_eq!(
        match_fine_tool(&rules, &workspace, "Read", &read),
        Some(FineRuleMatch::Read)
    );
    assert_eq!(
        match_fine_tool(&rules, &workspace, "Edit", &edit),
        Some(FineRuleMatch::Edit { root: "src".into() })
    );
    assert_eq!(
        match_fine_tool(&rules, &workspace, "Bash", &test),
        Some(FineRuleMatch::Test { index: 0 })
    );

    assert_eq!(
        match_fine_tool_with_domains(&rules, &defaults, &workspace, "Read", &read),
        Some(FineRuleMatch::Read)
    );
    assert_eq!(
        match_fine_tool_with_domains(&rules, &defaults, &workspace, "Edit", &edit),
        Some(FineRuleMatch::Edit { root: "src".into() })
    );
    assert_eq!(
        match_fine_tool_with_domains(&rules, &defaults, &workspace, "Bash", &test),
        Some(FineRuleMatch::Test { index: 0 })
    );

    let sandbox_ask = GranularApprovalDomains {
        sandbox: DomainApprovalPolicy::Ask,
        ..defaults
    };
    assert!(
        match_fine_tool_with_domains(&rules, &sandbox_ask, &workspace, "Bash", &test).is_none()
    );

    let rules_ask = GranularApprovalDomains {
        rules: DomainApprovalPolicy::Ask,
        ..defaults
    };
    assert!(match_fine_tool_with_domains(&rules, &rules_ask, &workspace, "Read", &read).is_none());
    assert!(match_fine_tool_with_domains(&rules, &rules_ask, &workspace, "Edit", &edit).is_none());

    assert!(!defaults.allows(ApprovalDomain::Skill));
    assert!(!defaults.allows(ApprovalDomain::RequestPermissions));
    assert!(!defaults.allows(ApprovalDomain::McpElicitations));

    assert!(root.starts_with(std::env::temp_dir()));
    fs::remove_dir_all(root).unwrap();
}
