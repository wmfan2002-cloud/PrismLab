//! Read-only local resource inventory and explicit private-library imports.
//! Targets come from the launcher's environment, never an HTTP filesystem path.
//! Reference: Magpie 60f0433d (MIT), library/targets.go and mcp.go; independently
//! implemented for PrismLab's versioned resources and confirmation contract.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    AgentConfigError, AgentConfigService, ArgumentsUpdate, McpTransport, ResourceDefinitionView,
    ResourceInput, ResourceReceipt, SecretUpdate, SkillBundle, SkillFile, StoredDefinition, io,
    validate, validation,
};
use crate::agent_config::{AgentCatalog, DiscoveryEnvironment, resolve_catalog_path};

const MAX_ITEMS: usize = 2048;
const MAX_DIRECTORY_ENTRIES: usize = 4096;
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SKILL_METADATA_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalResourceSource {
    pub agent_id: String,
    pub label: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalResourceView {
    pub local_id: String,
    pub kind: String,
    pub name: String,
    pub description: String,
    pub sources: Vec<LocalResourceSource>,
    pub state: String,
    pub transport: Option<String>,
    pub importable: bool,
    pub import_note: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LocalResourceNotice {
    pub source: String,
    pub code: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct LocalResourceInventory {
    pub items: Vec<LocalResourceView>,
    pub notices: Vec<LocalResourceNotice>,
    pub checked_sources: Vec<LocalResourceSource>,
}

#[derive(Clone, Debug, Serialize)]
pub struct LocalResourcePreview {
    pub preview_id: String,
    pub local_id: String,
    pub resource_id: String,
    pub definition: ResourceDefinitionView,
    pub sources: Vec<LocalResourceSource>,
    pub skill_import: Option<super::SkillImportReview>,
    pub skill_files: Option<Vec<SkillFile>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalResourceImport {
    pub command_id: String,
    pub preview_id: String,
    pub resource_id: String,
    pub confirmed: bool,
}

struct PreparedImport {
    expires: Instant,
    view: LocalResourcePreview,
    definition: StoredDefinition,
    evidence: Evidence,
}

#[derive(Default)]
pub(crate) struct LocalResourcePreviews(Mutex<BTreeMap<String, PreparedImport>>);

impl std::fmt::Debug for LocalResourcePreviews {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LocalResourcePreviews([REDACTED])")
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Evidence(Vec<(PathBuf, Vec<u8>)>);

enum Location {
    Mcp {
        file: PathBuf,
        format: Format,
        key: String,
    },
    Skill(PathBuf),
}

struct Found {
    view: LocalResourceView,
    location: Location,
}

#[derive(Clone, Copy)]
enum Format {
    Json,
    Codex,
    OpenCode,
    Gemini,
    Antigravity,
}

struct Target {
    source: LocalResourceSource,
    format: Option<Format>,
}

fn safe_absolute(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|part| part == Component::ParentDir)
}

fn path_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

fn source(agent: &str, label: &str, path: PathBuf) -> LocalResourceSource {
    LocalResourceSource {
        agent_id: agent.into(),
        label: label.into(),
        path,
    }
}

fn targets(catalog: &AgentCatalog, environment: &DiscoveryEnvironment) -> Vec<Target> {
    let mut targets = Vec::new();
    let mut seen = BTreeSet::new();
    let mut add = |source: LocalResourceSource, format: Option<Format>| {
        let key = (path_key(&source.path), format.is_some());
        if safe_absolute(&source.path) && seen.insert(key) {
            targets.push(Target { source, format });
        }
    };
    if let Some(home) = &environment.home {
        add(
            source("shared", "共享 Skills", home.join(".agents/skills")),
            None,
        );
        add(
            source("shared", "共享 Skills", home.join(".config/agents/skills")),
            None,
        );
    }
    for agent in &catalog.agents {
        let mut roots = agent
            .config_paths
            .iter()
            .filter_map(|rule| resolve_catalog_path(rule, environment))
            .collect::<Vec<_>>();
        if agent.id == "pi"
            && let Some(configured) = environment.variables.get("PI_CODING_AGENT_DIR")
        {
            // Pi expands its own home shorthand. An explicitly invalid path
            // must not make discovery quietly read the default Pi directory.
            let text = configured.to_string_lossy();
            let expanded = if text == "~" {
                environment.home.clone()
            } else if let Some(relative) =
                text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\"))
            {
                environment.home.as_ref().map(|home| home.join(relative))
            } else {
                Some(configured.clone())
            };
            roots = expanded
                .filter(|path| safe_absolute(path))
                .into_iter()
                .collect();
        }
        if agent.id == "opencode"
            && let Some(file) = environment
                .variables
                .get("OPENCODE_CONFIG")
                .filter(|path| safe_absolute(path))
        {
            // OpenCode merges its explicit file with its normal configuration
            // sources. Keep the exact file visible without inventing a skills
            // root beside a file that may live outside the config directory.
            add(
                source(&agent.id, &agent.display_name, file.clone()),
                Some(Format::OpenCode),
            );
        }
        if agent.id == "qwen"
            && let Some(root) = environment
                .variables
                .get("QWEN_HOME")
                .filter(|path| safe_absolute(path))
        {
            roots = vec![root.clone()];
        }
        if let Some(home) = &environment.home {
            match agent.id.as_str() {
                "cursor" => roots.push(home.join(".cursor")),
                "codebuddy" => roots.push(home.join(".codebuddy")),
                "devin" => roots.push(home.join(".config/devin")),
                "commandcode" => roots.push(home.join(".commandcode")),
                "qoder" => roots.push(home.join(".qoder")),
                "antigravity" => {
                    roots.clear();
                    roots.push(home.join(".gemini/config"));
                    roots.push(home.join(".gemini/antigravity"));
                    roots.push(home.join(".gemini/antigravity-cli"));
                }
                _ => {}
            }
        }
        for root in roots {
            add(
                source(&agent.id, &agent.display_name, root.join("skills")),
                None,
            );
            if matches!(agent.id.as_str(), "codex" | "claude") {
                add(
                    source(
                        &agent.id,
                        &format!("{} 插件", agent.display_name),
                        root.join("plugins/cache"),
                    ),
                    None,
                );
            }
            let files: &[(&str, Format)] = match agent.id.as_str() {
                "codex" | "grok-build" => &[("config.toml", Format::Codex)],
                "opencode" => &[
                    ("config.json", Format::OpenCode),
                    ("opencode.json", Format::OpenCode),
                    ("opencode.jsonc", Format::OpenCode),
                ],
                "gemini" | "qwen" => &[("settings.json", Format::Gemini)],
                "pi" => &[
                    ("mcp.json", Format::Json),
                    ("mcp-adapter.json", Format::Json),
                ],
                "kimi" | "omp" | "droid" | "cursor" | "commandcode" => {
                    &[("mcp.json", Format::Json)]
                }
                "copilot" => &[("mcp-config.json", Format::Json)],
                "antigravity" => &[("mcp_config.json", Format::Antigravity)],
                "codebuddy" => &[(".mcp.json", Format::Json), ("mcp.json", Format::Json)],
                "cline" => &[
                    ("data/settings/cline_mcp_settings.json", Format::Json),
                    ("settings/cline_mcp_settings.json", Format::Json),
                ],
                "devin" => &[("mcp_config.json", Format::Json)],
                "kiro" => &[("settings/mcp.json", Format::Json)],
                "qoder" => &[("settings.json", Format::Json)],
                _ => &[],
            };
            for (file, format) in files {
                add(
                    source(&agent.id, &agent.display_name, root.join(file)),
                    Some(*format),
                );
            }
            if agent.id == "claude" {
                let path = if environment.variables.contains_key("CLAUDE_CONFIG_DIR") {
                    root.join(".claude.json")
                } else if let Some(home) = &environment.home {
                    home.join(".claude.json")
                } else {
                    continue;
                };
                add(
                    source(&agent.id, &agent.display_name, path),
                    Some(Format::Json),
                );
            }
        }
    }
    targets
}

fn read_bounded(path: &Path, maximum: u64) -> Result<(PathBuf, Vec<u8>), &'static str> {
    let canonical = fs::canonicalize(path).map_err(|_| "unreadable")?;
    let file = File::open(&canonical).map_err(|_| "unreadable")?;
    let metadata = file.metadata().map_err(|_| "unreadable")?;
    if !metadata.is_file() || metadata.len() > maximum {
        return Err("too_large");
    }
    let mut bytes = Vec::new();
    file.take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "unreadable")?;
    if bytes.len() as u64 > maximum {
        return Err("too_large");
    }
    Ok((canonical, bytes))
}

/// Discovery needs frontmatter only. A long instruction body must not make a
/// real skill disappear; full-package validation still controls import.
fn read_skill_metadata(path: &Path) -> Result<(Vec<u8>, bool), &'static str> {
    let file = File::open(path).map_err(|_| "unreadable")?;
    let metadata = file.metadata().map_err(|_| "unreadable")?;
    if !metadata.is_file() {
        return Err("unreadable");
    }
    let mut bytes = Vec::new();
    file.take(MAX_SKILL_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "unreadable")?;
    let over_import_limit =
        metadata.len() > MAX_SKILL_METADATA_BYTES || bytes.len() as u64 > MAX_SKILL_METADATA_BYTES;
    bytes.truncate(MAX_SKILL_METADATA_BYTES as usize);
    Ok((bytes, over_import_limit))
}

fn json(bytes: &[u8], format: Format) -> Result<Value, &'static str> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "invalid_configuration")?
        .trim_start_matches('\u{feff}');
    match format {
        Format::Codex => toml::from_str::<toml::Table>(text)
            .ok()
            .and_then(|table| serde_json::to_value(table).ok()),
        _ => jsonc_parser::cst::CstRootNode::parse(text, &Default::default())
            .ok()
            .and_then(|root| root.to_serde_value()),
    }
    .filter(Value::is_object)
    .ok_or("invalid_configuration")
}

fn servers(value: &Value, format: Format) -> Option<&Map<String, Value>> {
    value
        .get(match format {
            Format::Codex => "mcp_servers",
            Format::OpenCode => "mcp",
            _ => "mcpServers",
        })
        .and_then(Value::as_object)
}

fn key_id(prefix: &str, target: usize, key: &str) -> String {
    let hex = key
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    format!("{prefix}-{target}-{hex}")
}

fn strings(value: Option<&Value>) -> Result<Vec<String>, &'static str> {
    let Some(value) = value else {
        return Ok(vec![]);
    };
    value
        .as_array()
        .ok_or("unsupported_configuration")?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or("unsupported_configuration")
        })
        .collect()
}

fn values(value: Option<&Value>) -> Result<BTreeMap<String, String>, &'static str> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    value
        .as_object()
        .ok_or("unsupported_configuration")?
        .iter()
        .map(|(key, value)| {
            Ok((
                key.clone(),
                value.as_str().ok_or("unsupported_configuration")?.into(),
            ))
        })
        .collect()
}

fn has_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        _ => true,
    }
}

fn optional_text(value: &Value, key: &str) -> Result<Option<String>, &'static str> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        _ => Err("unsupported_configuration"),
    }
}

fn mcp_definition(
    name: &str,
    value: &Value,
    format: Format,
) -> Result<StoredDefinition, &'static str> {
    if !value.is_object() {
        return Err("unsupported_configuration");
    }
    // Preserve native interpolation and authentication in the original source.
    // The library cannot reinterpret these references as literal credentials.
    if [
        "bearer_token_env_var",
        "env_http_headers",
        "env_vars",
        "oauth",
        "cwd",
        "transport",
    ]
    .iter()
    .any(|key| value.get(key).is_some_and(|v| !v.is_null()))
    {
        return Err("native_configuration_required");
    }
    let supported = [
        "command",
        "args",
        "env",
        "environment",
        "url",
        "httpUrl",
        "serverUrl",
        "headers",
        "http_headers",
        "type",
        "enabled",
        "disabled",
        "description",
    ];
    if value
        .as_object()
        .is_some_and(|fields| fields.keys().any(|key| !supported.contains(&key.as_str())))
    {
        return Err("native_configuration_required");
    }
    let kind = optional_text(value, "type")?.unwrap_or_default();
    if kind == "sse" || value.get("httpTransport").and_then(Value::as_str) == Some("sse") {
        return Err("unsupported_transport");
    }
    for key in ["enabled", "disabled"] {
        if value.get(key).is_some_and(|value| !value.is_boolean()) {
            return Err("unsupported_configuration");
        }
    }
    let endpoint_keys: &[&str] = match format {
        Format::Gemini => &["httpUrl", "url"],
        Format::Antigravity => &["serverUrl", "url"],
        _ => &["url"],
    };
    let endpoints = endpoint_keys
        .iter()
        .map(|key| Ok((*key, optional_text(value, key)?)))
        .collect::<Result<Vec<_>, &'static str>>()?;
    let endpoints = endpoints
        .into_iter()
        .filter_map(|(key, url)| url.filter(|text| !text.is_empty()).map(|url| (key, url)))
        .collect::<Vec<_>>();
    if endpoints.len() > 1 {
        return Err("unsupported_configuration");
    }
    let endpoint_key = endpoints.first().map(|(key, _)| *key);
    let url = endpoints.first().map(|(_, url)| url.clone());
    let kind_matches = match (format, url.is_some()) {
        (Format::OpenCode, true) => kind == "remote",
        (Format::OpenCode, false) => kind == "local",
        (Format::Gemini, true) if endpoint_key == Some("url") => kind == "http",
        (_, true) => kind.is_empty() || kind == "http",
        (_, false) => kind.is_empty() || kind == "stdio",
    };
    if !kind_matches {
        return Err("unsupported_transport");
    }
    let fields: &[&str] = match (format, url.is_some()) {
        (Format::Codex, true) => &["url", "http_headers"],
        (Format::Gemini, true) => &["httpUrl", "url", "headers"],
        (Format::Antigravity, true) => &["serverUrl", "url", "headers"],
        (_, true) => &["url", "headers"],
        (Format::OpenCode, false) => &["command", "environment"],
        (_, false) => &["command", "args", "env"],
    };
    // A format-specific field with content cannot disappear during conversion.
    // Keep mixed or incompatible native entries visible without offering import.
    if value.as_object().is_some_and(|object| {
        object.iter().any(|(key, value)| {
            !["type", "enabled", "disabled", "description"].contains(&key.as_str())
                && !fields.contains(&key.as_str())
                && has_value(value)
        })
    }) {
        return Err("native_configuration_required");
    }
    let (transport, command, args, env, headers) = if url.is_some() {
        (
            McpTransport::Http,
            None,
            vec![],
            BTreeMap::new(),
            values(value.get(if matches!(format, Format::Codex) {
                "http_headers"
            } else {
                "headers"
            }))?,
        )
    } else if matches!(format, Format::OpenCode) {
        let command = strings(value.get("command"))?;
        (
            McpTransport::Stdio,
            command.first().cloned(),
            command.into_iter().skip(1).collect(),
            values(value.get("environment"))?,
            BTreeMap::new(),
        )
    } else {
        (
            McpTransport::Stdio,
            optional_text(value, "command")?,
            strings(value.get("args"))?,
            values(value.get("env"))?,
            BTreeMap::new(),
        )
    };
    if command
        .iter()
        .chain(url.iter())
        .chain(args.iter())
        .chain(env.values())
        .chain(headers.values())
        .any(|value| value.contains("${") || value.contains("{env:") || value.contains("{file:"))
    {
        return Err("native_configuration_required");
    }
    let definition = StoredDefinition::Mcp {
        name: name.into(),
        description: optional_text(value, "description")?.unwrap_or_default(),
        transport,
        command,
        url,
        args,
        env,
        headers,
        allow_private_network: false,
    };
    validate(&definition).map_err(|_| "unsupported_configuration")?;
    Ok(definition)
}

fn notice(inventory: &mut LocalResourceInventory, source: &str, code: &str) {
    if !inventory
        .notices
        .iter()
        .any(|value| value.source == source && value.code == code)
    {
        inventory.notices.push(LocalResourceNotice {
            source: source.into(),
            code: code.into(),
        });
    }
}

fn skill_meta(bytes: &[u8], fallback: &str) -> (String, String) {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        // The bounded prefix may stop between UTF-8 bytes of the body.
        Err(error) if error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return (fallback.into(), String::new()),
    };
    let text = text.trim_start_matches('\u{feff}');
    let mut name = fallback.to_owned();
    let mut description = String::new();
    if !text.starts_with("---") {
        return (name, description);
    }
    let mut multiline = false;
    for line in text.lines().skip(1).take(120) {
        if line.trim() == "---" {
            break;
        }
        if let Some(value) = line.strip_prefix("name:") {
            let value = value.trim().trim_matches(['\'', '"']);
            if !value.is_empty() && value.len() <= 240 {
                name = value.into();
            }
            multiline = false;
        } else if let Some(value) = line.strip_prefix("description:") {
            let value = value.trim().trim_matches(['\'', '"']);
            multiline = [">", "|", ">-", "|-"].contains(&value);
            if !multiline {
                description = value.into();
            }
        } else if multiline && line.starts_with([' ', '\t']) {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(line.trim());
        } else if !line.trim().is_empty() {
            multiline = false;
        }
        if description.len() > 2048 {
            description = description.chars().take(500).collect();
            break;
        }
    }
    (name, description)
}

fn entries(path: &Path) -> Result<Vec<fs::DirEntry>, &'static str> {
    let mut entries = fs::read_dir(path)
        .map_err(|_| "unreadable")?
        .take(MAX_DIRECTORY_ENTRIES + 1)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "unreadable")?;
    if entries.len() > MAX_DIRECTORY_ENTRIES {
        return Err("truncated");
    }
    entries.sort_by_key(|entry| entry.file_name());
    Ok(entries)
}

fn skill_bundle(root: &Path) -> Result<(SkillBundle, Evidence), &'static str> {
    let root = fs::canonicalize(root).map_err(|_| "unreadable")?;
    let mut pending = vec![root.clone()];
    let mut files = vec![];
    let mut evidence = vec![];
    let mut total = 0;
    while let Some(directory) = pending.pop() {
        for entry in entries(&directory)? {
            let path = entry.path();
            let file_type = entry.file_type().map_err(|_| "unreadable")?;
            let relative = path
                .strip_prefix(&root)
                .map_err(|_| "unsupported_skill_package")?
                .to_string_lossy()
                .replace('\\', "/");
            if file_type.is_symlink() {
                return Err("linked_skill_content");
            }
            if file_type.is_dir() {
                if relative.split('/').count() > 8
                    || relative.split('/').any(|part| part.starts_with('.'))
                {
                    return Err("unsupported_skill_package");
                }
                pending.push(path);
                continue;
            }
            if !file_type.is_file() {
                return Err("unsupported_skill_package");
            }
            if !["md", "txt", "json", "yaml", "yml", "toml", "csv"].contains(
                &path
                    .extension()
                    .and_then(|v| v.to_str())
                    .unwrap_or("")
                    .to_lowercase()
                    .as_str(),
            ) {
                return Err("native_skill_required");
            }
            let (canonical, bytes) = read_bounded(&path, 128 * 1024)?;
            total += bytes.len();
            if files.len() >= 64 || total > 512 * 1024 {
                return Err("skill_package_too_large");
            }
            let text = String::from_utf8(bytes.clone()).map_err(|_| "unsupported_skill_package")?;
            files.push(SkillFile {
                path: relative,
                text,
            });
            evidence.push((canonical, bytes));
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    evidence.sort_by(|a, b| a.0.cmp(&b.0));
    let bundle = SkillBundle { files };
    bundle.validate().map_err(|_| "unsupported_skill_package")?;
    Ok((bundle, Evidence(evidence)))
}

fn scan(
    catalog: &AgentCatalog,
    environment: &DiscoveryEnvironment,
) -> (LocalResourceInventory, Vec<Found>) {
    let mut inventory = LocalResourceInventory {
        items: vec![],
        notices: vec![],
        checked_sources: vec![],
    };
    let mut found: Vec<Found> = vec![];
    let mut skills = BTreeMap::<String, usize>::new();
    for (target_index, target) in targets(catalog, environment).into_iter().enumerate() {
        inventory.checked_sources.push(target.source.clone());
        match fs::metadata(&target.source.path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                notice(&mut inventory, &target.source.label, "unreadable");
                continue;
            }
            Ok(_) => {}
        }
        if let Some(format) = target.format {
            let data = read_bounded(&target.source.path, MAX_CONFIG_BYTES)
                .and_then(|(_, bytes)| json(&bytes, format));
            let data = match data {
                Ok(value) => value,
                Err(code) => {
                    notice(&mut inventory, &target.source.label, code);
                    continue;
                }
            };
            let Some(servers) = servers(&data, format) else {
                let key = match format {
                    Format::Codex => "mcp_servers",
                    Format::OpenCode => "mcp",
                    _ => "mcpServers",
                };
                if data.get(key).is_some() {
                    notice(
                        &mut inventory,
                        &target.source.label,
                        "invalid_configuration",
                    );
                }
                continue;
            };
            for (name, value) in servers {
                if found.len() >= MAX_ITEMS {
                    notice(&mut inventory, "本机资源", "truncated");
                    break;
                }
                let definition = mcp_definition(name, value, format);
                let disabled = value.get("enabled").and_then(Value::as_bool) == Some(false)
                    || value.get("disabled").and_then(Value::as_bool) == Some(true);
                let transport = definition
                    .as_ref()
                    .ok()
                    .and_then(|definition| match definition {
                        StoredDefinition::Mcp { transport, .. } => Some(
                            match transport {
                                McpTransport::Stdio => "stdio",
                                McpTransport::Http => "http",
                            }
                            .into(),
                        ),
                        _ => None,
                    });
                found.push(Found {
                    view: LocalResourceView {
                        local_id: key_id("mcp", target_index, name),
                        kind: "mcp".into(),
                        name: name.clone(),
                        description: String::new(),
                        sources: vec![target.source.clone()],
                        state: if disabled { "disabled" } else { "configured" }.into(),
                        transport,
                        importable: definition.is_ok(),
                        import_note: definition.err().map(str::to_owned),
                    },
                    location: Location::Mcp {
                        file: target.source.path.clone(),
                        format,
                        key: name.clone(),
                    },
                });
            }
        } else {
            let mut pending = vec![(target.source.path.clone(), 0)];
            let mut visited = BTreeSet::new();
            let mut visited_count = 0;
            while let Some((directory, depth)) = pending.pop() {
                if found.len() >= MAX_ITEMS || visited_count >= MAX_DIRECTORY_ENTRIES {
                    notice(&mut inventory, &target.source.label, "truncated");
                    break;
                }
                let canonical = match fs::canonicalize(&directory) {
                    Ok(path) => path,
                    Err(_) => {
                        notice(&mut inventory, &target.source.label, "unreadable");
                        continue;
                    }
                };
                if !visited.insert(path_key(&canonical)) {
                    continue;
                }
                visited_count += 1;
                let entry = canonical.join("SKILL.md");
                if entry.is_file() {
                    let actual_source = source(
                        &target.source.agent_id,
                        &target.source.label,
                        directory.clone(),
                    );
                    let key = path_key(&canonical);
                    if let Some(index) = skills.get(&key) {
                        if !found[*index].view.sources.contains(&actual_source) {
                            found[*index].view.sources.push(actual_source);
                        }
                        continue;
                    }
                    let (bytes, over_import_limit) = match read_skill_metadata(&entry) {
                        Ok(value) => value,
                        Err(code) => {
                            notice(&mut inventory, &target.source.label, code);
                            continue;
                        }
                    };
                    let relative = directory
                        .strip_prefix(&target.source.path)
                        .unwrap_or(Path::new("."))
                        .to_string_lossy();
                    let fallback = directory
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("Skill");
                    let (name, description) = skill_meta(&bytes, fallback);
                    let package = if over_import_limit {
                        Err("skill_entry_too_large")
                    } else {
                        skill_bundle(&canonical)
                    };
                    skills.insert(key, found.len());
                    found.push(Found {
                        view: LocalResourceView {
                            local_id: key_id("skill", target_index, &relative),
                            kind: "skill".into(),
                            name,
                            description,
                            sources: vec![actual_source],
                            state: "discovered".into(),
                            transport: None,
                            importable: package.is_ok(),
                            import_note: package.err().map(str::to_owned),
                        },
                        location: Location::Skill(canonical),
                    });
                    continue;
                }
                if depth >= 6 {
                    continue;
                }
                match entries(&canonical) {
                    Ok(entries) => {
                        for entry in entries.into_iter().rev() {
                            let name = entry.file_name();
                            if ["node_modules", ".git", "target"]
                                .contains(&name.to_string_lossy().as_ref())
                            {
                                continue;
                            }
                            if entry.path().is_dir() {
                                pending.push((directory.join(name), depth + 1));
                            }
                        }
                    }
                    Err(code) => notice(&mut inventory, &target.source.label, code),
                }
            }
        }
    }
    inventory.items = found.iter().map(|item| item.view.clone()).collect();
    inventory
        .items
        .sort_by(|a, b| (&a.kind, a.name.to_lowercase()).cmp(&(&b.kind, b.name.to_lowercase())));
    (inventory, found)
}

pub fn local_resources(
    catalog: &AgentCatalog,
    environment: &DiscoveryEnvironment,
) -> LocalResourceInventory {
    scan(catalog, environment).0
}

fn capture(found: &Found, name: &str) -> Result<(StoredDefinition, Evidence), AgentConfigError> {
    let invalid =
        || AgentConfigError::InvalidInput("这项本机资源需沿用原生配置，暂不支持复制到资源库。");
    let (definition, evidence) = match &found.location {
        Location::Mcp { file, format, key } => {
            let (canonical, bytes) = read_bounded(file, MAX_CONFIG_BYTES).map_err(|_| invalid())?;
            let data = json(&bytes, *format).map_err(|_| invalid())?;
            let value = servers(&data, *format)
                .and_then(|items| items.get(key))
                .ok_or_else(invalid)?;
            (
                mcp_definition(name, value, *format).map_err(|_| invalid())?,
                Evidence(vec![(canonical, bytes)]),
            )
        }
        Location::Skill(path) => {
            let (bundle, evidence) = skill_bundle(path).map_err(|_| invalid())?;
            (
                StoredDefinition::Skill {
                    name: name.into(),
                    description: found.view.description.clone(),
                    bundle,
                },
                evidence,
            )
        }
    };
    validate(&definition)?;
    Ok((definition, evidence))
}

fn input(definition: StoredDefinition) -> ResourceInput {
    match definition {
        StoredDefinition::Skill {
            name,
            description,
            bundle,
        } => ResourceInput::Skill {
            name,
            description,
            bundle,
        },
        StoredDefinition::Mcp {
            name,
            description,
            transport,
            command,
            url,
            args,
            env,
            headers,
            allow_private_network,
        } => ResourceInput::Mcp {
            name,
            description,
            transport,
            command,
            url,
            args: ArgumentsUpdate::Set { value: args },
            env: env
                .into_iter()
                .map(|(key, value)| (key, SecretUpdate::Set { value }))
                .collect(),
            headers: headers
                .into_iter()
                .map(|(key, value)| (key, SecretUpdate::Set { value }))
                .collect(),
            allow_private_network,
        },
        StoredDefinition::Prompt {
            name,
            description,
            body,
        } => ResourceInput::Prompt {
            name,
            description,
            body,
        },
    }
}

impl AgentConfigService {
    pub fn preview_local_resource(
        &self,
        catalog: &AgentCatalog,
        environment: &DiscoveryEnvironment,
        local_id: &str,
        resource_id: &str,
        name: &str,
    ) -> Result<LocalResourcePreview, AgentConfigError> {
        validation::identifier(resource_id)?;
        let (_, found) = scan(catalog, environment);
        let found = found
            .iter()
            .find(|item| item.view.local_id == local_id)
            .ok_or(AgentConfigError::NotFound)?;
        let (definition, evidence) = capture(found, name)?;
        let view = LocalResourcePreview {
            preview_id: io::random_id()?,
            local_id: local_id.into(),
            resource_id: resource_id.into(),
            definition: definition.view(),
            sources: found.view.sources.clone(),
            skill_import: match &definition {
                StoredDefinition::Skill { bundle, .. } => {
                    Some(super::SkillImportReview::new(bundle, None))
                }
                _ => None,
            },
            skill_files: match &definition {
                StoredDefinition::Skill { bundle, .. } => Some(bundle.files.clone()),
                _ => None,
            },
        };
        let mut previews = self
            .local_resource_previews
            .0
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let now = Instant::now();
        previews.retain(|_, value| value.expires > now);
        if previews.len() >= 32 {
            return Err(AgentConfigError::Busy);
        }
        previews.insert(
            view.preview_id.clone(),
            PreparedImport {
                expires: now + Duration::from_secs(300),
                view: view.clone(),
                definition,
                evidence,
            },
        );
        Ok(view)
    }

    pub fn import_local_resource(
        &self,
        catalog: &AgentCatalog,
        environment: &DiscoveryEnvironment,
        request: LocalResourceImport,
    ) -> Result<ResourceReceipt, AgentConfigError> {
        if !request.confirmed {
            return Err(AgentConfigError::ConfirmationRequired);
        }
        validation::identifier(&request.command_id)?;
        validation::identifier(&request.resource_id)?;
        match self.resource_operation(&request.command_id) {
            Ok(receipt)
                if receipt
                    .resource
                    .as_ref()
                    .is_some_and(|value| value.resource_id == request.resource_id) =>
            {
                return Ok(receipt);
            }
            Ok(_) => return Err(AgentConfigError::CommandConflict),
            Err(AgentConfigError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let previews = self
            .local_resource_previews
            .0
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let prepared = previews
            .get(&request.preview_id)
            .filter(|value| value.expires > Instant::now())
            .ok_or(AgentConfigError::PreviewExpired)?;
        if prepared.view.resource_id != request.resource_id {
            return Err(AgentConfigError::PreviewStale);
        }
        let (_, found) = scan(catalog, environment);
        let found = found
            .iter()
            .find(|item| item.view.local_id == prepared.view.local_id)
            .ok_or(AgentConfigError::PreviewStale)?;
        let name = prepared.definition.identity().1;
        let (definition, evidence) =
            capture(found, name).map_err(|_| AgentConfigError::PreviewStale)?;
        if definition != prepared.definition
            || evidence != prepared.evidence
            || found.view.sources != prepared.view.sources
        {
            return Err(AgentConfigError::PreviewStale);
        }
        self.put_resource(
            &request.command_id,
            &request.resource_id,
            0,
            input(definition),
        )
    }
}

#[cfg(test)]
mod tests;
