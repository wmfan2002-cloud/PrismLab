use super::*;

#[path = "routing_tests.rs"]
mod routing_tests;
#[path = "snapshot_flows.rs"]
mod snapshot_flows;
use crate::agent_config::{AclBackend, AgentConfigPaths};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const SECRET: &str = "synthetic-resource-secret";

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
    service: AgentConfigService,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-resource-host-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("native")).unwrap();
        fs::write(root.join("native/claude.json"), "{}\n").unwrap();
        fs::write(root.join("native/codex.toml"), "model = 'keep'\n").unwrap();
        let service = AgentConfigService::open_with_acl(
            AgentConfigPaths {
                private_root: root.join("private"),
                claude_settings: root.join("native/claude.json"),
                codex_config: root.join("native/codex.toml"),
                forbidden_roots: vec![root.join("project")],
            },
            Arc::new(FakeAcl),
        )
        .unwrap();
        Self { root, service }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.root.is_absolute()
            && self.root.starts_with(std::env::temp_dir())
            && self.root.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("prismlab-resource-host-")
            })
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

fn prompt(name: &str) -> ResourceInput {
    ResourceInput::Prompt {
        name: name.into(),
        description: "记录方法".into(),
        body: "请总结关键结论。".into(),
    }
}
fn mcp() -> ResourceInput {
    ResourceInput::Mcp {
        name: "docs".into(),
        description: "文档工具".into(),
        transport: McpTransport::Stdio,
        command: Some("node".into()),
        url: None,
        args: ArgumentsUpdate::Set {
            value: vec!["server.js".into(), SECRET.into()],
        },
        env: BTreeMap::from([(
            "API_KEY".into(),
            SecretUpdate::Set {
                value: SECRET.into(),
            },
        )]),
        headers: BTreeMap::new(),
        allow_private_network: false,
    }
}

#[test]
fn saves_prompts_and_mcp_privately_with_masked_receipts() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    assert!(service.resources().unwrap().is_empty());
    service
        .put_resource("create-prompt", "prompt-one", 0, prompt("摘要"))
        .unwrap();
    let receipt = service
        .put_resource("create-mcp", "mcp-one", 0, mcp())
        .unwrap();
    let views = serde_json::to_string(&service.resources().unwrap()).unwrap();
    assert!(views.contains("请总结关键结论"));
    assert!(!views.contains(SECRET));
    assert!(!serde_json::to_string(&receipt).unwrap().contains(SECRET));
    assert!(
        !serde_json::to_string(&service.resource_operation("create-mcp").unwrap())
            .unwrap()
            .contains(SECRET)
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.root.join("private/resources.json")).unwrap())
            .unwrap();
    assert_eq!(
        stored["items"]["mcp-one"]["definition"]["env"]["API_KEY"],
        SECRET
    );
    assert!(!stored["pending"].to_string().contains(SECRET));
    assert!(!stored["pending"].to_string().contains("请总结关键结论"));
    assert_eq!(
        fs::read_to_string(fixture.root.join("native/claude.json")).unwrap(),
        "{}\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join("native/codex.toml")).unwrap(),
        "model = 'keep'\n"
    );
    assert!(!fixture.root.join("project").exists());
}

#[test]
fn secret_keep_clear_and_mask_rejection_are_real_operations() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    service.put_resource("create", "docs", 0, mcp()).unwrap();
    let mut keep = mcp();
    if let ResourceInput::Mcp {
        name, args, env, ..
    } = &mut keep
    {
        *name = "docs renamed".into();
        *args = ArgumentsUpdate::Keep;
        env.insert("API_KEY".into(), SecretUpdate::Keep);
    }
    service.put_resource("rename", "docs", 1, keep).unwrap();
    let stored = load(service).unwrap();
    match &stored.items["docs"].definition {
        StoredDefinition::Mcp { args, env, .. } => {
            assert_eq!(args[1], SECRET);
            assert_eq!(env["API_KEY"], SECRET);
        }
        _ => panic!("expected MCP"),
    }
    let mut bad = mcp();
    if let ResourceInput::Mcp { env, .. } = &mut bad {
        env.insert("API_KEY".into(), SecretUpdate::Set { value: MASK.into() });
    }
    assert!(service.put_resource("bad-mask", "docs", 2, bad).is_err());
    let mut clear = mcp();
    if let ResourceInput::Mcp { args, env, .. } = &mut clear {
        *args = ArgumentsUpdate::Clear;
        env.insert("API_KEY".into(), SecretUpdate::Clear);
    }
    service.put_resource("clear", "docs", 2, clear).unwrap();
    match &load(service).unwrap().items["docs"].definition {
        StoredDefinition::Mcp { args, env, .. } => {
            assert!(args.is_empty());
            assert!(env.is_empty());
        }
        _ => panic!("expected MCP"),
    }
}

#[test]
fn retries_are_idempotent_and_stale_versions_do_not_overwrite() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let saved = service
        .put_resource("create", "one", 0, prompt("摘要"))
        .unwrap();
    assert_eq!(
        service
            .put_resource("create", "one", 0, prompt("摘要"))
            .unwrap(),
        saved
    );
    assert_eq!(
        service.put_resource("stale", "one", 0, prompt("新标题")),
        Err(AgentConfigError::VersionConflict)
    );
    assert_eq!(
        service.put_resource("create", "two", 0, prompt("另一项")),
        Err(AgentConfigError::CommandConflict)
    );
    assert!(matches!(
        service.put_resource("duplicate", "two", 0, prompt("摘要")),
        Err(AgentConfigError::InvalidInput(_))
    ));
    let deleted = service.delete_resource("remove", "one", 1).unwrap();
    assert_eq!(
        service.delete_resource("remove", "one", 1).unwrap(),
        deleted
    );
    assert!(service.resources().unwrap().is_empty());
    assert_eq!(
        service.put_resource("recreate", "one", 0, prompt("摘要")),
        Err(AgentConfigError::VersionConflict)
    );
    assert_eq!(
        service.resource_operation("missing"),
        Err(AgentConfigError::NotFound)
    );
}

#[test]
fn rejects_invalid_configs_and_never_saves_placeholder_secrets() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let mut inputs = vec![prompt(" ")];
    inputs.push(ResourceInput::Prompt {
        name: "name".into(),
        description: String::new(),
        body: String::new(),
    });
    for address in [
        "https://user:secret@example.invalid/mcp",
        "https://example.invalid/mcp?key=secret",
        "https://example.invalid/#secret",
        "http://example.invalid/mcp",
    ] {
        inputs.push(ResourceInput::Mcp {
            name: "bad".into(),
            description: String::new(),
            transport: McpTransport::Http,
            command: None,
            url: Some(address.into()),
            args: ArgumentsUpdate::Clear,
            env: BTreeMap::new(),
            headers: BTreeMap::new(),
            allow_private_network: false,
        });
    }
    for (index, input) in inputs.into_iter().enumerate() {
        assert!(
            service
                .put_resource(&format!("invalid-{index}"), "bad", 0, input)
                .is_err()
        );
    }
    assert!(service.resources().unwrap().is_empty());
    assert!(!fixture.root.join("private/resources.json").exists());
}

#[test]
fn accepts_http_headers_and_detects_corrupt_or_busy_storage() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let input = ResourceInput::Mcp {
        name: "http-docs".into(),
        description: String::new(),
        transport: McpTransport::Http,
        command: None,
        url: Some("https://docs.example.invalid/mcp".into()),
        args: ArgumentsUpdate::Clear,
        env: BTreeMap::new(),
        headers: BTreeMap::from([(
            "Authorization".into(),
            SecretUpdate::Set {
                value: SECRET.into(),
            },
        )]),
        allow_private_network: false,
    };
    service.put_resource("http", "http", 0, input).unwrap();
    assert!(
        !serde_json::to_string(&service.resources().unwrap())
            .unwrap()
            .contains(SECRET)
    );
    let lock = io::lock(service.check_root()).unwrap();
    assert_eq!(service.resources(), Err(AgentConfigError::Busy));
    drop(lock);
    fs::write(fixture.root.join("private/resources.json"), "broken").unwrap();
    assert_eq!(
        service.resources(),
        Err(AgentConfigError::StorageUnavailable)
    );
}

#[test]
fn unsafe_resource_paths_are_not_followed() {
    let fixture = Fixture::new();
    let resource = fixture.root.join("private/resources.json");
    fs::create_dir(&resource).unwrap();
    assert_eq!(
        fixture.service.resources(),
        Err(AgentConfigError::UnsafePath)
    );
}

#[test]
fn large_prompt_edits_archive_small_receipts_and_old_commands_never_reexecute() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let mut original = None;
    for index in 0..80 {
        let input = ResourceInput::Prompt {
            name: "long prompt".into(),
            description: String::new(),
            body: format!("{index:04}{}", "x".repeat(65532)),
        };
        let receipt = service
            .put_resource(&format!("edit-{index}"), "long", index, input)
            .unwrap();
        if index == 0 {
            original = Some(receipt);
        }
    }
    let main = fs::read(fixture.root.join("private/resources.json")).unwrap();
    assert!(main.len() < 70_000);
    let archived = fs::read(fixture.root.join("private/resource-operations/edit-0.json")).unwrap();
    assert!(archived.len() < 400);
    assert_eq!(
        service.resource_operation("edit-0").unwrap(),
        original.clone().unwrap()
    );
    assert_eq!(
        service
            .put_resource("edit-0", "long", 0, prompt("must not replace"))
            .unwrap(),
        original.unwrap()
    );
    assert_eq!(service.resources().unwrap()[0].version, 80);
    service.delete_resource("delete-long", "long", 80).unwrap();
    assert!(service.resources().unwrap().is_empty());
    assert_eq!(
        service
            .resource_operation("edit-79")
            .unwrap()
            .resource
            .unwrap()
            .version,
        80
    );
}

#[test]
fn archive_failure_preserves_the_committed_receipt_and_prevents_the_next_mutation() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let first = service
        .put_resource("first", "one", 0, prompt("first prompt"))
        .unwrap();
    let archive = fixture.root.join("private/resource-operations");
    fs::create_dir(&archive).unwrap();
    fs::create_dir(archive.join("first.json")).unwrap();
    assert_eq!(
        service.put_resource("second", "one", 1, prompt("second prompt")),
        Err(AgentConfigError::UnsafePath)
    );
    assert_eq!(service.resource_operation("first").unwrap(), first);
    assert_eq!(service.resources().unwrap()[0].version, 1);
    fs::remove_dir(archive.join("first.json")).unwrap();
    service
        .put_resource("second", "one", 1, prompt("second prompt"))
        .unwrap();
    assert_eq!(service.resource_operation("first").unwrap(), first);
}

#[test]
fn capacity_rejection_keeps_the_library_readable_and_allows_removal() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let mut full = false;
    for index in 0..80 {
        let input = ResourceInput::Prompt {
            name: format!("prompt {index}"),
            description: String::new(),
            body: "x".repeat(65536),
        };
        match service.put_resource(
            &format!("create-{index}"),
            &format!("item-{index}"),
            0,
            input,
        ) {
            Ok(_) => {}
            Err(AgentConfigError::InvalidInput("资源库内容已达到容量限制。")) => {
                full = true;
                break;
            }
            error => panic!("unexpected save result: {error:?}"),
        }
    }
    assert!(full);
    let before = service.resources().unwrap().len();
    service
        .delete_resource("remove-first", "item-0", 1)
        .unwrap();
    assert_eq!(service.resources().unwrap().len(), before - 1);
    service
        .put_resource("new-small", "small", 0, prompt("small prompt"))
        .unwrap();
}

#[test]
fn http_mcp_allow_private_network_defaults_false_forwards_to_launch_and_rejects_stdio() {
    let fixture = Fixture::new();
    let service = &fixture.service;

    // Legacy JSON payloads omitting `allow_private_network` deserialize cleanly with false.
    let legacy_input: ResourceInput = serde_json::from_value(serde_json::json!({
        "kind": "mcp",
        "name": "remote-default",
        "description": "legacy payload",
        "transport": "http",
        "command": null,
        "url": "https://mcp.example.invalid/mcp",
        "args": {"op": "clear"},
        "env": {},
        "headers": {}
    }))
    .unwrap();
    service
        .put_resource("create-default", "remote-default", 0, legacy_input)
        .unwrap();

    let views = service.resources().unwrap();
    assert!(matches!(
        &views[0].definition,
        ResourceDefinitionView::Mcp {
            allow_private_network: false,
            ..
        }
    ));
    assert!(
        !service
            .mcp_for_check("remote-default")
            .unwrap()
            .allow_private_network
    );
    service.allow_mcp_on_demand("remote-default", true).unwrap();
    assert!(
        !service
            .on_demand_mcp("remote-default")
            .unwrap()
            .allow_private_network
    );

    // Stored JSON omits `allow_private_network` when false so pre-existing frozen snapshot checksums stay stable.
    let stored: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.root.join("private/resources.json")).unwrap())
            .unwrap();
    assert!(
        stored["items"]["remote-default"]["definition"]
            .get("allow_private_network")
            .is_none()
    );

    // Explicitly opting in updates version, persists `true`, exposes it in view and McpLaunch.
    let opted_in = ResourceInput::Mcp {
        name: "remote-default".into(),
        description: "legacy payload".into(),
        transport: McpTransport::Http,
        command: None,
        url: Some("https://mcp.example.invalid/mcp".into()),
        args: ArgumentsUpdate::Clear,
        env: BTreeMap::new(),
        headers: BTreeMap::new(),
        allow_private_network: true,
    };
    let receipt = service
        .put_resource("enable-private", "remote-default", 1, opted_in)
        .unwrap();
    assert_eq!(receipt.resource.unwrap().version, 2);
    let views = service.resources().unwrap();
    assert!(matches!(
        &views[0].definition,
        ResourceDefinitionView::Mcp {
            allow_private_network: true,
            ..
        }
    ));
    assert!(
        service
            .mcp_for_check("remote-default")
            .unwrap()
            .allow_private_network
    );
    assert!(
        service
            .on_demand_mcp("remote-default")
            .unwrap()
            .allow_private_network
    );
    let stored: serde_json::Value =
        serde_json::from_slice(&fs::read(fixture.root.join("private/resources.json")).unwrap())
            .unwrap();
    assert_eq!(
        stored["items"]["remote-default"]["definition"]["allow_private_network"],
        serde_json::json!(true)
    );

    // Stdio servers reject `allow_private_network: true`.
    let stdio_invalid = ResourceInput::Mcp {
        name: "bad-stdio".into(),
        description: String::new(),
        transport: McpTransport::Stdio,
        command: Some("node".into()),
        url: None,
        args: ArgumentsUpdate::Clear,
        env: BTreeMap::new(),
        headers: BTreeMap::new(),
        allow_private_network: true,
    };
    assert!(
        service
            .put_resource("stdio-private", "bad-stdio", 0, stdio_invalid)
            .is_err()
    );
}

#[test]
fn backup_preserves_allow_private_network_and_binds_connection_proof() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let input = ResourceInput::Mcp {
        name: "lan-mcp".into(),
        description: "LAN server".into(),
        transport: McpTransport::Http,
        command: None,
        url: Some("https://mcp.internal/mcp".into()),
        args: ArgumentsUpdate::Clear,
        env: BTreeMap::new(),
        headers: BTreeMap::from([(
            "Authorization".into(),
            SecretUpdate::Set {
                value: SECRET.into(),
            },
        )]),
        allow_private_network: true,
    };
    service
        .put_resource("create-lan", "lan-mcp", 0, input)
        .unwrap();
    let capture = service.capture_local_config_backup().unwrap();
    let snapshot = capture.snapshot.clone();
    drop(capture);
    assert!(matches!(
        &snapshot.resources.items[0].definition,
        backup::PublicDefinition::Mcp {
            allow_private_network: true,
            ..
        }
    ));

    // Exact restore matches live secret proof and retains `allow_private_network: true`.
    let restored =
        crate::agent_config::prepare_local_config_restore(service.check_root(), &snapshot).unwrap();
    assert_eq!(restored.summary.status, "complete");
    drop(restored);

    // Flipping `allow_private_network` in the backup JSON breaks the connection proof.
    let mut tampered = snapshot;
    if let backup::PublicDefinition::Mcp {
        allow_private_network,
        ..
    } = &mut tampered.resources.items[0].definition
    {
        *allow_private_network = false;
    }
    let tampered_restore =
        crate::agent_config::prepare_local_config_restore(service.check_root(), &tampered).unwrap();
    assert_eq!(tampered_restore.summary.status, "partial");
}

#[test]
fn keyless_http_backup_cannot_enable_private_network_without_a_local_proof() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    let definition = |allow_private_network| ResourceInput::Mcp {
        name: "keyless-mcp".into(),
        description: "MCP without credentials".into(),
        transport: McpTransport::Http,
        command: None,
        url: Some("https://mcp.example.invalid/mcp".into()),
        args: ArgumentsUpdate::Clear,
        env: BTreeMap::new(),
        headers: BTreeMap::new(),
        allow_private_network,
    };
    service
        .put_resource("create-keyless", "keyless-mcp", 0, definition(false))
        .unwrap();

    let capture = service.capture_local_config_backup().unwrap();
    let mut tampered = capture.snapshot.clone();
    drop(capture);
    let backup::PublicDefinition::Mcp {
        allow_private_network,
        ..
    } = &mut tampered.resources.items[0].definition
    else {
        panic!("expected an HTTP MCP backup");
    };
    assert!(!*allow_private_network);
    *allow_private_network = true;

    let rejected =
        crate::agent_config::prepare_local_config_restore(service.check_root(), &tampered).unwrap();
    assert_eq!(rejected.summary.status, "partial");
    let item = rejected
        .summary
        .items
        .iter()
        .find(|item| item.id == "keyless-mcp")
        .expect("the MCP restore decision is reported");
    assert_eq!(item.outcome, "kept_current");
    assert!(
        item.required_fields
            .iter()
            .any(|field| field == "允许访问内网/私有网络的本机配置证明")
    );
    let resources_file = rejected
        .files()
        .iter()
        .find(|(path, _)| path.file_name().and_then(|name| name.to_str()) == Some("resources.json"))
        .expect("restore plan contains resources.json");
    let resources: serde_json::Value = serde_json::from_slice(&resources_file.1).unwrap();
    assert_ne!(
        resources["items"]["keyless-mcp"]["definition"]["allow_private_network"],
        serde_json::json!(true),
        "a tampered public backup must not enable private-network access"
    );
    drop(rejected);

    // A true setting captured and restored on the same machine has a valid v2 proof.
    service
        .put_resource("enable-keyless-private", "keyless-mcp", 1, definition(true))
        .unwrap();
    let capture = service.capture_local_config_backup().unwrap();
    let trusted = capture.snapshot.clone();
    drop(capture);
    service
        .delete_resource("delete-keyless-private", "keyless-mcp", 2)
        .unwrap();
    let restored =
        crate::agent_config::prepare_local_config_restore(service.check_root(), &trusted).unwrap();
    assert_eq!(restored.summary.status, "complete");
    let resources_file = restored
        .files()
        .iter()
        .find(|(path, _)| path.file_name().and_then(|name| name.to_str()) == Some("resources.json"))
        .expect("restore plan contains resources.json");
    let resources: serde_json::Value = serde_json::from_slice(&resources_file.1).unwrap();
    assert_eq!(
        resources["items"]["keyless-mcp"]["definition"]["allow_private_network"],
        serde_json::json!(true)
    );
}
