use prismlab_application::{FineTestCommand, FineToolRules};
use prismlab_host::{FineRuleMatch, approved_test_command, match_fine_tool};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(1);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-fine-match-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("work/src")).unwrap();
        fs::create_dir_all(root.join("work/tests")).unwrap();
        fs::create_dir_all(root.join("outside")).unwrap();
        Self(root)
    }
    fn workspace(&self) -> PathBuf {
        self.0.join("work")
    }
    fn rules(&self) -> FineToolRules {
        FineToolRules::TaskApproved {
            edit_roots: vec!["src".into()],
            test_commands: vec![FineTestCommand {
                directory: "tests".into(),
                command: "cargo test --offline".into(),
            }],
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self.0.starts_with(std::env::temp_dir()));
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn reads_and_scoped_edits_require_complete_known_shapes() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace();
    let rules = fixture.rules();
    let read = json!({"file_path":workspace.join("input.txt")});
    assert_eq!(
        match_fine_tool(&rules, &workspace, "Read", &read),
        Some(FineRuleMatch::Read)
    );
    let edit = json!({"file_path":workspace.join("src/new.txt"),"old_string":"","new_string":"hello","replace_all":false});
    assert_eq!(
        match_fine_tool(&rules, &workspace, "Edit", &edit),
        Some(FineRuleMatch::Edit { root: "src".into() })
    );
    assert!(match_fine_tool(&FineToolRules::default(), &workspace, "Read", &read).is_none());
    for path in [
        fixture.0.join("outside/new.txt"),
        workspace.join("src-sibling/new.txt"),
        workspace.join("src/../outside.txt"),
        PathBuf::from("src/new.txt"),
    ] {
        let mut changed = edit.clone();
        changed["file_path"] = json!(path);
        assert!(match_fine_tool(&rules, &workspace, "Edit", &changed).is_none());
    }
    for field in ["extra", "cwd", "dangerouslyDisableSandbox"] {
        let mut changed = edit.clone();
        changed[field] = json!(true);
        assert!(match_fine_tool(&rules, &workspace, "Edit", &changed).is_none());
    }
    let mut unknown = read.clone();
    unknown["mode"] = json!("write");
    assert!(match_fine_tool(&rules, &workspace, "Read", &unknown).is_none());
    assert!(match_fine_tool(&rules, &workspace, "Write", &edit).is_none());
    assert!(
        match_fine_tool(
            &rules,
            &workspace,
            "mcp__prismlab__lab_dispatch",
            &json!({})
        )
        .is_none()
    );
}

#[test]
fn tests_match_the_entire_directory_pinned_command_and_no_execution_flags() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace();
    let test = FineTestCommand {
        directory: "tests".into(),
        command: "cargo test --offline".into(),
    };
    let command = approved_test_command(&workspace, &test).unwrap();
    assert!(command.starts_with("cd '") && command.ends_with("/tests' && cargo test --offline"));
    let input = json!({"command":command,"description":"run specified tests"});
    assert_eq!(
        match_fine_tool(&fixture.rules(), &workspace, "Bash", &input),
        Some(FineRuleMatch::Test { index: 0 })
    );
    for command in [
        test.command.clone(),
        format!("{} && echo extra", input["command"].as_str().unwrap()),
        approved_test_command(
            &workspace,
            &FineTestCommand {
                directory: ".".into(),
                ..test.clone()
            },
        )
        .unwrap(),
    ] {
        assert!(
            match_fine_tool(
                &fixture.rules(),
                &workspace,
                "Bash",
                &json!({"command":command})
            )
            .is_none()
        );
    }
    for (field, value) in [
        ("dangerouslyDisableSandbox", json!(true)),
        ("run_in_background", json!(true)),
        ("cwd", json!(workspace)),
        ("timeout", json!(999999)),
    ] {
        let mut changed = input.clone();
        changed[field] = value;
        assert!(match_fine_tool(&fixture.rules(), &workspace, "Bash", &changed).is_none());
    }
    assert!(match_fine_tool(&fixture.rules(), &workspace, "PowerShell", &input).is_none());
    assert!(
        approved_test_command(
            &workspace,
            &FineTestCommand {
                directory: "missing".into(),
                ..test
            }
        )
        .is_none()
    );
}

#[test]
fn observed_hard_links_are_not_classified_as_scoped_edits() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace();
    fs::write(fixture.0.join("outside/source"), "shared").unwrap();
    fs::hard_link(
        fixture.0.join("outside/source"),
        workspace.join("src/linked"),
    )
    .unwrap();
    assert!(match_fine_tool(&fixture.rules(), &workspace, "Edit", &json!({"file_path":workspace.join("src/linked"),"old_string":"shared","new_string":"changed"})).is_none());
}

#[cfg(unix)]
#[test]
fn symlinked_directories_do_not_extend_scopes_or_test_directories() {
    let fixture = Fixture::new();
    let workspace = fixture.workspace();
    std::os::unix::fs::symlink(fixture.0.join("outside"), workspace.join("src/linked")).unwrap();
    assert!(match_fine_tool(&fixture.rules(), &workspace, "Edit", &json!({"file_path":workspace.join("src/linked/new"),"old_string":"","new_string":"changed"})).is_none());
    assert!(
        approved_test_command(
            &workspace,
            &FineTestCommand {
                directory: "src/linked".into(),
                command: "pwd".into()
            }
        )
        .is_none()
    );
}
