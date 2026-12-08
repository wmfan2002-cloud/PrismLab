use super::*;
use crate::agent_config::{AclBackend, AgentConfigPaths, builtin_catalog};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const SECRET: &str = "fixture-local-resource-secret";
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
    environment: DiscoveryEnvironment,
    catalog: AgentCatalog,
    service: AgentConfigService,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-local-resource-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("home")).unwrap();
        let environment = DiscoveryEnvironment {
            home: Some(root.join("home")),
            ..Default::default()
        };
        let service = AgentConfigService::open_with_acl(
            AgentConfigPaths {
                private_root: root.join("private"),
                claude_settings: root.join("home/.claude/settings.json"),
                codex_config: root.join("home/.codex/config.toml"),
                forbidden_roots: vec![root.join("project")],
            },
            Arc::new(FakeAcl),
        )
        .unwrap();
        Self {
            root,
            environment,
            catalog: builtin_catalog().unwrap(),
            service,
        }
    }
    fn write(&self, path: &str, value: &str) {
        let path = self.root.join("home").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value).unwrap();
    }
    fn inventory(&self) -> LocalResourceInventory {
        local_resources(&self.catalog, &self.environment)
    }
    fn preview(&self, local: &LocalResourceView, id: &str) -> LocalResourcePreview {
        self.service
            .preview_local_resource(
                &self.catalog,
                &self.environment,
                &local.local_id,
                id,
                &local.name,
            )
            .unwrap()
    }
    fn import(
        &self,
        preview: &LocalResourcePreview,
        command: &str,
        confirmed: bool,
    ) -> Result<ResourceReceipt, AgentConfigError> {
        self.service.import_local_resource(
            &self.catalog,
            &self.environment,
            LocalResourceImport {
                command_id: command.into(),
                preview_id: preview.preview_id.clone(),
                resource_id: preview.resource_id.clone(),
                confirmed,
            },
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.root.starts_with(std::env::temp_dir())
            && self
                .root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-local-resource-")
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[test]
fn local_resources_find_json_jsonc_toml_and_skills_without_exposing_values() {
    let fixture = Fixture::new();
    fixture.write(".claude.json", &format!(r#"{{"mcpServers":{{"papers":{{"command":"node","args":["{SECRET}"],"env":{{"API_KEY":"{SECRET}"}}}}}}}}"#));
    fixture.write(".codex/config.toml", &format!("[mcp_servers.docs]\nurl = 'https://example.invalid/mcp'\n[mcp_servers.docs.http_headers]\nAuthorization = '{SECRET}'\n"));
    fixture.write(".config/opencode/opencode.jsonc", "{ // existing config\n \"mcp\": {\"search\": {\"type\":\"local\",\"command\":[\"node\",\"server.js\"],\"enabled\":false}} }");
    fixture.write(".agents/skills/research/SKILL.md", "---\nname: research\ndescription: >\n  Compare sources\n  and methods.\n---\nRead references/check.md.\n");
    fixture.write(
        ".agents/skills/research/references/check.md",
        "Evidence checklist",
    );
    let inventory = fixture.inventory();
    assert_eq!(inventory.items.len(), 4);
    assert!(inventory.notices.is_empty());
    let encoded = serde_json::to_string(&inventory).unwrap();
    assert!(!encoded.contains(SECRET));
    assert!(!encoded.contains("server.js"));
    let skill = inventory
        .items
        .iter()
        .find(|item| item.kind == "skill")
        .unwrap();
    assert_eq!(skill.description, "Compare sources and methods.");
    assert!(skill.importable);
    let disabled = inventory
        .items
        .iter()
        .find(|item| item.name == "search")
        .unwrap();
    assert_eq!(disabled.state, "disabled");
    for (index, item) in inventory.items.iter().enumerate() {
        let preview = fixture.preview(item, &format!("import-{index}"));
        assert!(!serde_json::to_string(&preview).unwrap().contains(SECRET));
        assert_eq!(
            fixture
                .import(&preview, &format!("save-{index}"), false)
                .unwrap_err(),
            AgentConfigError::ConfirmationRequired
        );
        let saved = fixture
            .import(&preview, &format!("save-{index}"), true)
            .unwrap();
        assert_eq!(
            saved,
            fixture
                .import(&preview, &format!("save-{index}"), true)
                .unwrap()
        );
    }
    let saved = fixture.service.resources().unwrap();
    assert_eq!(saved.len(), 4);
    assert!(!serde_json::to_string(&saved).unwrap().contains(SECRET));
    assert!(
        fs::read_to_string(fixture.root.join("home/.claude.json"))
            .unwrap()
            .contains(SECRET)
    );
}

#[test]
fn local_resources_obey_home_override_and_report_bad_sources_independently() {
    let mut fixture = Fixture::new();
    fixture.write(".codex/skills/wrong/SKILL.md", "# Wrong root");
    let alternate = fixture.root.join("different-codex");
    fs::create_dir_all(alternate.join("skills/right")).unwrap();
    fs::write(
        alternate.join("skills/right/SKILL.md"),
        "---\nname: chosen-root\n---\nUse this source.",
    )
    .unwrap();
    fs::write(alternate.join("config.toml"), "[invalid secret =").unwrap();
    fixture
        .environment
        .variables
        .insert("CODEX_HOME".into(), alternate);
    fixture.write(".gemini/settings.json", "{\"mcpServers\": []}");
    let inventory = fixture.inventory();
    assert_eq!(inventory.items.len(), 1);
    assert_eq!(inventory.items[0].name, "chosen-root");
    assert_eq!(inventory.notices.len(), 2);
    assert!(
        !serde_json::to_string(&inventory)
            .unwrap()
            .contains("invalid secret")
    );
    let empty = local_resources(&fixture.catalog, &DiscoveryEnvironment::default());
    assert!(empty.items.is_empty());
    assert!(empty.checked_sources.is_empty());
}

#[test]
fn local_resources_keep_script_packages_and_native_auth_visible_without_lossy_import() {
    let fixture = Fixture::new();
    fixture.write(
        ".codex/skills/runner/SKILL.md",
        "---\nname: runner\n---\nRun scripts/main.py",
    );
    fixture.write(".codex/skills/runner/scripts/main.py", "print('fixture')");
    fixture.write(".codex/config.toml", "[mcp_servers.authenticated]\nurl='https://example.invalid/mcp'\nbearer_token_env_var='TOKEN'\n[mcp_servers.interpolated]\ncommand='node'\nargs=['${TOKEN}']\n");
    let inventory = fixture.inventory();
    assert_eq!(inventory.items.len(), 3);
    assert!(inventory.items.iter().all(|item| !item.importable));
    assert_eq!(
        inventory
            .items
            .iter()
            .find(|item| item.name == "runner")
            .unwrap()
            .import_note
            .as_deref(),
        Some("native_skill_required")
    );
    let item = &inventory.items[0];
    assert!(
        fixture
            .service
            .preview_local_resource(
                &fixture.catalog,
                &fixture.environment,
                &item.local_id,
                "import",
                &item.name
            )
            .is_err()
    );
}

#[test]
fn local_resources_read_opencode_explicit_file_legacy_file_and_qwen_override() {
    let mut fixture = Fixture::new();
    let opencode = fixture.root.join("opencode-settings");
    let explicit = fixture.root.join("explicit-opencode.jsonc");
    let qwen = fixture.root.join("qwen-settings");
    fs::create_dir_all(&opencode).unwrap();
    fs::create_dir_all(&qwen).unwrap();
    fs::write(
        &explicit,
        r#"{"mcp":{"explicit":{"type":"local","command":["node","explicit.js"]}}}"#,
    )
    .unwrap();
    fs::write(
        opencode.join("config.json"),
        r#"{"mcp":{"legacy":{"type":"local","command":["node","legacy.js"]}}}"#,
    )
    .unwrap();
    fs::write(
        qwen.join("settings.json"),
        r#"{"mcpServers":{"qwen":{"command":"node","args":[]}}}"#,
    )
    .unwrap();
    fixture.write(
        ".qwen/settings.json",
        r#"{"mcpServers":{"wrong-root":{"command":"node"}}}"#,
    );
    fixture
        .environment
        .variables
        .insert("OPENCODE_CONFIG".into(), explicit.clone());
    fixture
        .environment
        .variables
        .insert("OPENCODE_CONFIG_DIR".into(), opencode.clone());
    fixture
        .environment
        .variables
        .insert("QWEN_HOME".into(), qwen.clone());
    let inventory = fixture.inventory();
    assert_eq!(
        inventory
            .items
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["explicit", "legacy", "qwen"]
    );
    let explicit_item = inventory
        .items
        .iter()
        .find(|item| item.name == "explicit")
        .unwrap();
    assert_eq!(explicit_item.sources[0].path, explicit);
    let preview = fixture.preview(explicit_item, "explicit-import");
    assert!(fixture.import(&preview, "save-explicit", true).is_ok());
    assert!(
        inventory
            .checked_sources
            .iter()
            .any(|source| source.path == opencode.join("skills"))
    );
    assert!(
        inventory
            .checked_sources
            .iter()
            .any(|source| source.path == qwen.join("skills"))
    );
    assert!(
        !inventory
            .checked_sources
            .iter()
            .any(|source| source.path == fixture.root.join("skills"))
    );
}

#[test]
fn local_resources_follow_pi_home_shorthand_without_mixing_default_resources() {
    let mut fixture = Fixture::new();
    fixture.catalog.agents.retain(|entry| entry.id == "pi");
    fixture.write(
        ".pi/agent/mcp.json",
        r#"{"mcpServers":{"default":{"command":"node"}}}"#,
    );
    fixture.write(
        ".pi/agent/skills/default/SKILL.md",
        "---\nname: default-skill\n---\nDefault",
    );
    for (configured, relative) in [
        ("~/.pi-custom", ".pi-custom"),
        ("~\\custom", "custom"),
        ("~", ""),
    ] {
        let directory = fixture.root.join("home").join(relative);
        fs::create_dir_all(directory.join("skills/chosen")).unwrap();
        fs::write(
            directory.join("mcp.json"),
            r#"{"mcpServers":{"chosen":{"command":"node"}}}"#,
        )
        .unwrap();
        fs::write(
            directory.join("skills/chosen/SKILL.md"),
            "---\nname: chosen-skill\n---\nUse explicit Pi source",
        )
        .unwrap();
        fixture
            .environment
            .variables
            .insert("PI_CODING_AGENT_DIR".into(), configured.into());
        let inventory = fixture.inventory();
        assert_eq!(
            inventory
                .items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            ["chosen", "chosen-skill"]
        );
        assert!(
            inventory
                .items
                .iter()
                .flat_map(|item| &item.sources)
                .all(|source| source.path.starts_with(&directory))
        );
        assert!(
            !inventory
                .checked_sources
                .iter()
                .filter(|source| source.agent_id == "pi")
                .any(|source| source.path.starts_with(fixture.root.join("home/.pi/agent")))
        );
    }
    for configured in ["relative-pi", "", "~other/pi", "~/../outside"] {
        fixture
            .environment
            .variables
            .insert("PI_CODING_AGENT_DIR".into(), configured.into());
        let inventory = fixture.inventory();
        assert!(inventory.items.is_empty());
        assert!(
            !inventory
                .checked_sources
                .iter()
                .any(|source| source.agent_id == "pi")
        );
    }
    fixture.environment.variables.remove("PI_CODING_AGENT_DIR");
    let inventory = fixture.inventory();
    assert_eq!(
        inventory
            .items
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        ["default", "default-skill"]
    );
}

#[test]
fn local_mcp_conversion_rejects_transport_and_format_mismatches() {
    use serde_json::json;
    let cases = [
        (
            Format::Json,
            json!({"url":"https://example.invalid/mcp","command":"node"}),
        ),
        (
            Format::Json,
            json!({"url":"https://example.invalid/mcp","args":["important"]}),
        ),
        (
            Format::Json,
            json!({"url":"https://example.invalid/mcp","env":{"KEY":SECRET}}),
        ),
        (
            Format::Json,
            json!({"type":"stdio","url":"https://example.invalid/mcp"}),
        ),
        (
            Format::Json,
            json!({"command":"node","headers":{"Authorization":SECRET}}),
        ),
        (Format::Json, json!({"command":"node","type":"mystery"})),
        (
            Format::OpenCode,
            json!({"type":"local","command":["node"],"args":["important"]}),
        ),
        (
            Format::OpenCode,
            json!({"type":"local","command":["node"],"env":{"KEY":SECRET}}),
        ),
        (
            Format::OpenCode,
            json!({"type":"local","command":["node"],"headers":{"Authorization":SECRET}}),
        ),
        (
            Format::OpenCode,
            json!({"type":"remote","url":"https://example.invalid/mcp","command":["node"]}),
        ),
        (
            Format::OpenCode,
            json!({"type":"remote","command":["node"]}),
        ),
        (
            Format::Codex,
            json!({"url":"https://example.invalid/mcp","headers":{"Authorization":SECRET}}),
        ),
        (
            Format::Codex,
            json!({"command":"node","environment":{"KEY":SECRET}}),
        ),
        (
            Format::Codex,
            json!({"command":"node","http_headers":{"Authorization":SECRET}}),
        ),
        (
            Format::Gemini,
            json!({"httpUrl":"https://example.invalid/one","url":"https://example.invalid/two"}),
        ),
        (Format::Gemini, json!({"url":"https://example.invalid/sse"})),
        (
            Format::Antigravity,
            json!({"serverUrl":"https://example.invalid/one","url":"https://example.invalid/two"}),
        ),
        (
            Format::Json,
            json!({"command":"node","description":{"malformed":true}}),
        ),
    ];
    for (index, (format, value)) in cases.into_iter().enumerate() {
        assert!(
            mcp_definition("fixture", &value, format).is_err(),
            "mixed configuration case {index} must not lose fields"
        );
    }
}

#[test]
fn local_mcp_conversion_preserves_valid_fields_and_description() {
    use serde_json::json;
    let local = mcp_definition("local", &json!({"type":"local","command":["node","server.js","--token",SECRET],"environment":{"KEY":SECRET},"description":"Research server"}), Format::OpenCode).unwrap();
    let StoredDefinition::Mcp {
        description,
        command,
        args,
        env,
        headers,
        ..
    } = local
    else {
        panic!("MCP expected")
    };
    assert_eq!(description, "Research server");
    assert_eq!(command.as_deref(), Some("node"));
    assert_eq!(args, ["server.js", "--token", SECRET]);
    assert_eq!(env.get("KEY").map(String::as_str), Some(SECRET));
    assert!(headers.is_empty());
    for (format, value) in [
        (
            Format::Codex,
            json!({"url":"https://example.invalid/mcp","http_headers":{"Authorization":SECRET},"description":"Docs"}),
        ),
        (
            Format::OpenCode,
            json!({"type":"remote","url":"https://example.invalid/mcp","headers":{"Authorization":SECRET},"description":"Docs"}),
        ),
        (
            Format::Gemini,
            json!({"httpUrl":"https://example.invalid/mcp","headers":{"Authorization":SECRET},"description":"Docs"}),
        ),
        (
            Format::Antigravity,
            json!({"serverUrl":"https://example.invalid/mcp","headers":{"Authorization":SECRET},"description":"Docs"}),
        ),
        (
            Format::Json,
            json!({"type":"http","url":"https://example.invalid/mcp","headers":{"Authorization":SECRET},"description":"Docs","command":null,"args":[],"env":{}}),
        ),
    ] {
        let definition = mcp_definition("remote", &value, format).unwrap();
        let StoredDefinition::Mcp {
            description,
            transport,
            command,
            args,
            env,
            headers,
            ..
        } = definition
        else {
            panic!("MCP expected")
        };
        assert_eq!(description, "Docs");
        assert_eq!(transport, McpTransport::Http);
        assert!(command.is_none() && args.is_empty() && env.is_empty());
        assert_eq!(
            headers.get("Authorization").map(String::as_str),
            Some(SECRET)
        );
    }
}

#[test]
fn local_resources_keep_mixed_native_mcp_entries_visible_but_refuse_import() {
    let fixture = Fixture::new();
    fixture.write(".claude.json", &serde_json::json!({"mcpServers":{"mixed":{"url":"https://example.invalid/mcp","command":"node","args":[SECRET]}}}).to_string());
    let inventory = fixture.inventory();
    assert_eq!(inventory.items.len(), 1);
    let item = &inventory.items[0];
    assert_eq!(item.name, "mixed");
    assert!(!item.importable);
    assert_eq!(
        item.import_note.as_deref(),
        Some("native_configuration_required")
    );
    assert!(!serde_json::to_string(&inventory).unwrap().contains(SECRET));
    assert!(
        fixture
            .service
            .preview_local_resource(
                &fixture.catalog,
                &fixture.environment,
                &item.local_id,
                "mixed",
                "mixed"
            )
            .is_err()
    );
    assert!(fixture.service.resources().unwrap().is_empty());
}

#[test]
fn local_resources_list_large_skills_from_bounded_metadata_without_loosening_import() {
    let fixture = Fixture::new();
    let header = "---\nname: large-reference\ndescription: A long research reference\n---\n";
    // End the bounded read inside a multi-byte character after valid frontmatter.
    let mut body = header.to_owned();
    body.push_str(&"x".repeat(64 * 1024 - header.len() - 1));
    body.push_str(&"研".repeat(20_000));
    fixture.write(".agents/skills/large/SKILL.md", &body);
    let entry = fixture.root.join("home/.agents/skills/large/SKILL.md");
    let (bytes, over_import_limit) = read_skill_metadata(&entry).unwrap();
    assert_eq!(bytes.len(), 64 * 1024);
    assert!(over_import_limit);
    let inventory = fixture.inventory();
    assert_eq!(inventory.items.len(), 1);
    assert!(inventory.notices.is_empty());
    let item = &inventory.items[0];
    assert_eq!(item.name, "large-reference");
    assert_eq!(item.description, "A long research reference");
    assert!(!item.importable);
    assert_eq!(item.import_note.as_deref(), Some("skill_entry_too_large"));
    assert!(
        fixture
            .service
            .preview_local_resource(
                &fixture.catalog,
                &fixture.environment,
                &item.local_id,
                "large",
                "large-reference"
            )
            .is_err()
    );
    fixture.write(
        ".agents/skills/large/SKILL.md",
        &format!("{header}{}", "x".repeat(64 * 1024 - header.len())),
    );
    let inventory = fixture.inventory();
    assert!(inventory.items[0].importable);
}

#[test]
fn local_resource_import_refuses_changed_source_and_new_skill_files() {
    let fixture = Fixture::new();
    fixture.write(
        ".claude.json",
        r#"{"mcpServers":{"docs":{"command":"node","args":["a.js"]}}}"#,
    );
    fixture.write(".agents/skills/check/SKILL.md", "# Check");
    let inventory = fixture.inventory();
    let mcp = fixture.preview(
        inventory
            .items
            .iter()
            .find(|item| item.kind == "mcp")
            .unwrap(),
        "mcp",
    );
    let skill = fixture.preview(
        inventory
            .items
            .iter()
            .find(|item| item.kind == "skill")
            .unwrap(),
        "skill",
    );
    fixture.write(
        ".claude.json",
        r#"{"mcpServers":{"docs":{"command":"node","args":["b.js"]}}}"#,
    );
    fixture.write(".agents/skills/check/extra.md", "new instruction");
    assert_eq!(
        fixture.import(&mcp, "save-mcp", true).unwrap_err(),
        AgentConfigError::PreviewStale
    );
    assert_eq!(
        fixture.import(&skill, "save-skill", true).unwrap_err(),
        AgentConfigError::PreviewStale
    );
    assert!(fixture.service.resources().unwrap().is_empty());
}

#[test]
fn local_resource_import_replays_receipt_after_source_disappears_and_rejects_wrong_id() {
    let fixture = Fixture::new();
    fixture.write(".agents/skills/check/SKILL.md", "# Check");
    let preview = fixture.preview(&fixture.inventory().items[0], "skill");
    let saved = fixture.import(&preview, "save", true).unwrap();
    fs::remove_file(fixture.root.join("home/.agents/skills/check/SKILL.md")).unwrap();
    assert_eq!(fixture.import(&preview, "save", true).unwrap(), saved);
    let mut wrong = preview.clone();
    wrong.resource_id = "other".into();
    assert_eq!(
        fixture.import(&wrong, "save", true).unwrap_err(),
        AgentConfigError::CommandConflict
    );
}

#[cfg(unix)]
#[test]
fn local_resources_merge_linked_roots_and_stop_directory_cycles() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    fixture.write(".agents/skills/check/SKILL.md", "# Check");
    fs::create_dir_all(fixture.root.join("home/.codex/skills")).unwrap();
    symlink(
        fixture.root.join("home/.agents/skills/check"),
        fixture.root.join("home/.codex/skills/check"),
    )
    .unwrap();
    symlink(
        fixture.root.join("home/.codex/skills"),
        fixture.root.join("home/.codex/skills/loop"),
    )
    .unwrap();
    let inventory = fixture.inventory();
    assert_eq!(inventory.items.len(), 1);
    assert_eq!(inventory.items[0].sources.len(), 2);
    assert!(inventory.items[0].importable);
}

#[test]
fn local_resources_discover_antigravity_cli_skills() {
    let fixture = Fixture::new();
    fixture.write(
        ".gemini/antigravity-cli/skills/research-cli/SKILL.md",
        "---\nname: research-cli\ndescription: CLI skill\n---\nFollow CLI steps.\n",
    );
    let inventory = fixture.inventory();
    let skill = inventory
        .items
        .iter()
        .find(|item| item.kind == "skill" && item.name == "research-cli")
        .expect("should discover skills under ~/.gemini/antigravity-cli/skills");
    assert_eq!(skill.description, "CLI skill");
    assert!(
        skill
            .sources
            .iter()
            .any(|source| source.agent_id == "antigravity")
    );
}
