use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    NativeProfileError, NativeProfileRequest, NativeProfileSelection, NativeProfileSource,
    NativeRuntime, NativeSourceLocation, selected_entries,
};

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
/// Claude's user-level `.claude.json` also accumulates per-project state, so a
/// real one can outgrow the configuration bound. DirectLocal only reads it for
/// the reserved MCP name; the read stays bounded.
const MAX_GLOBAL_BYTES: u64 = 16 * 1024 * 1024;
const DIRECT_SESSIONS: &str = "direct-sessions";
const MAX_SESSION_ID: usize = 128;
const MAX_ASSET_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILES: usize = 20_000;
const MANIFEST: &str = ".prismlab-profile.json";
static NEXT_BRIDGE: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    selection: NativeProfileSelection,
    workspace: PathBuf,
}

/// Which native configuration root a DirectLocal Lab session was created in.
/// Kept in the Lab support root, never in the user's configuration.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectBinding {
    format: u32,
    runtime: NativeRuntime,
    native_config_root: PathBuf,
}

pub(super) fn check_absolute(path: &Path) -> Result<(), NativeProfileError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(NativeProfileError::AbsolutePathRequired);
    }
    Ok(())
}

pub(super) fn check_separate(left: &Path, right: &Path) -> Result<(), NativeProfileError> {
    if left.starts_with(right) || right.starts_with(left) {
        return Err(NativeProfileError::PathOverlap);
    }
    Ok(())
}

fn linked(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0000_0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn check_ancestors(path: &Path) -> Result<(), NativeProfileError> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if linked(&metadata) => return Err(NativeProfileError::LinkedPath),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(super) fn canonical_directory(path: &Path) -> Result<PathBuf, NativeProfileError> {
    check_absolute(path)?;
    check_ancestors(path)?;
    let result = fs::canonicalize(path)?;
    if !result.is_dir() {
        return Err(NativeProfileError::NotDirectory);
    }
    Ok(result)
}

fn create_private_directory(path: &Path) -> Result<PathBuf, NativeProfileError> {
    check_absolute(path)?;
    check_ancestors(path)?;
    if !path.exists() {
        let parent = path.parent().ok_or(NativeProfileError::NotDirectory)?;
        create_private_directory(parent)?;
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        match builder.create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    canonical_directory(path)
}

pub(super) fn owned_directory(parent: &Path, name: &str) -> Result<PathBuf, NativeProfileError> {
    let result = create_private_directory(&parent.join(name))?;
    if result.parent() != Some(parent) {
        return Err(NativeProfileError::LinkedPath);
    }
    Ok(result)
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0x0000_0001).custom_flags(0x0020_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn check_file(file: &File) -> Result<(), NativeProfileError> {
    let metadata = file.metadata()?;
    if linked(&metadata) || !metadata.is_file() {
        return Err(NativeProfileError::LinkedPath);
    }
    #[cfg(windows)]
    let links = winapi_util::file::information(file)?.number_of_links();
    #[cfg(unix)]
    let links = {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink()
    };
    #[cfg(any(windows, unix))]
    if links != 1 {
        return Err(NativeProfileError::LinkedPath);
    }
    Ok(())
}

fn open_source(path: &Path) -> Result<Option<File>, NativeProfileError> {
    check_ancestors(path)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(metadata) if !metadata.is_file() || linked(&metadata) => {
            return Err(NativeProfileError::LinkedPath);
        }
        Ok(_) => {}
    }
    let file = options().read(true).open(path)?;
    check_file(&file)?;
    Ok(Some(file))
}

fn read_bytes(path: &Path, max: u64) -> Result<Option<Vec<u8>>, NativeProfileError> {
    let Some(file) = open_source(path)? else {
        return Ok(None);
    };
    if file.metadata()?.len() > max {
        return Err(NativeProfileError::ConfigurationTooLarge);
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(NativeProfileError::ConfigurationTooLarge);
    }
    Ok(Some(bytes))
}

pub(super) fn read_json(path: &Path) -> Result<Option<Value>, NativeProfileError> {
    read_json_limited(path, MAX_CONFIG_BYTES)
}

/// The user's own Claude global file (DirectLocal), under its larger bound.
pub(super) fn read_global_json(path: &Path) -> Result<Option<Value>, NativeProfileError> {
    read_json_limited(path, MAX_GLOBAL_BYTES)
}

fn read_json_limited(path: &Path, max: u64) -> Result<Option<Value>, NativeProfileError> {
    let Some(bytes) = read_bytes(path, max)? else {
        return Ok(None);
    };
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| NativeProfileError::InvalidConfiguration)?;
    if !value.is_object() {
        return Err(NativeProfileError::InvalidConfiguration);
    }
    Ok(Some(value))
}

pub(super) fn read_toml(path: &Path) -> Result<Option<toml::Value>, NativeProfileError> {
    let Some(bytes) = read_bytes(path, MAX_CONFIG_BYTES)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| NativeProfileError::InvalidConfiguration)?;
    toml::from_str(text)
        .map(Some)
        .map_err(|_| NativeProfileError::InvalidConfiguration)
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), NativeProfileError> {
    check_ancestors(path)?;
    let mut options = options();
    options.write(true).create_new(true);
    let mut file = options.open(path)?;
    check_file(&file)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn write_json(path: &Path, value: &Value) -> Result<(), NativeProfileError> {
    let bytes = serde_json::to_vec(value).map_err(|_| NativeProfileError::InvalidConfiguration)?;
    write_bytes(path, &bytes)
}

pub(super) fn write_bridge_config(
    root: &Path,
    value: &Value,
) -> Result<PathBuf, NativeProfileError> {
    write_launch_config(root, "bridges", "bridge", value)
}

pub(super) fn write_control_config(
    root: &Path,
    value: &Value,
) -> Result<PathBuf, NativeProfileError> {
    write_launch_config(root, "controls", "control", value)
}

pub(super) fn control_settings(path: &Path) -> Result<Value, NativeProfileError> {
    read_json_limited(path, MAX_CONFIG_BYTES)?.ok_or(NativeProfileError::InvalidConfiguration)
}

fn write_launch_config(
    root: &Path,
    directory: &str,
    prefix: &str,
    value: &Value,
) -> Result<PathBuf, NativeProfileError> {
    let directory = owned_directory(root, directory)?;
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| NativeProfileError::InvalidBridge)?
        .as_nanos();
    for _ in 0..8 {
        let sequence = NEXT_BRIDGE.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "{prefix}-{}-{time}-{sequence}.json",
            std::process::id()
        ));
        match write_json(&path, value) {
            Ok(()) => return Ok(path),
            Err(NativeProfileError::Io(std::io::ErrorKind::AlreadyExists)) => {}
            Err(error) => return Err(error),
        }
    }
    Err(NativeProfileError::ProfileConflict)
}

pub(super) fn prepare_files(
    request: &NativeProfileRequest,
    workspace: &Path,
) -> Result<PathBuf, NativeProfileError> {
    // Resolve the nearest existing destination ancestor before creating any
    // directories. This also resolves Windows casing aliases of a source home.
    // Check source overlap before creation, not after the side effect it forbids.
    check_ancestors(&request.private_native_root)?;
    let mut existing = request.private_native_root.as_path();
    while !existing.exists() {
        existing = existing.parent().ok_or(NativeProfileError::NotDirectory)?;
    }
    let suffix = request
        .private_native_root
        .strip_prefix(existing)
        .map_err(|_| NativeProfileError::InvalidSource)?;
    let root = canonical_directory(existing)?.join(suffix);
    check_separate(workspace, &root)?;
    let expected = Manifest {
        format: 1,
        selection: request.selection.clone(),
        workspace: workspace.into(),
    };
    let manifest = root.join(MANIFEST);
    if let Some(value) = read_json(&manifest)? {
        let actual: Manifest =
            serde_json::from_value(value).map_err(|_| NativeProfileError::ProfileConflict)?;
        return if actual == expected {
            Ok(root)
        } else {
            Err(NativeProfileError::ProfileConflict)
        };
    }
    if !matches!(request.selection.source, NativeProfileSource::PrivateLogin)
        && root.exists()
        && fs::read_dir(&root)?.next().is_some()
    {
        return Err(NativeProfileError::ProfileConflict);
    }
    let source = match &request.selection.source {
        NativeProfileSource::CopyLocal {
            source_root,
            global_config_file,
            ..
        } => {
            let source = canonical_directory(source_root)?;
            if let Some(global) = global_config_file {
                if global.file_name().and_then(|value| value.to_str()) != Some(".claude.json") {
                    return Err(NativeProfileError::InvalidSource);
                }
                let global_parent =
                    canonical_directory(global.parent().ok_or(NativeProfileError::InvalidSource)?)?;
                if global_parent != source && Some(global_parent.as_path()) != source.parent() {
                    return Err(NativeProfileError::InvalidSource);
                }
            }
            Some(source)
        }
        _ => None,
    };
    if let Some(source) = &source {
        check_separate(source, &root)?;
    }
    let root = create_private_directory(&root)?;
    if let NativeProfileSource::CopyLocal {
        global_config_file,
        include_tools,
        copy_file_credentials,
        ..
    } = &request.selection.source
    {
        let source = source.expect("copy source resolved above");
        let mut budget = CopyBudget {
            files: 0,
            bytes: 0,
            source_root: source.clone(),
            target_root: root.clone(),
        };
        // Parse configuration before copying credentials or asset trees. Invalid
        // configuration cannot leave a newly copied authentication file behind.
        match request.selection.runtime {
            NativeRuntime::Codex => copy_codex_config(&source, &root, *copy_file_credentials)?,
            NativeRuntime::Claude => copy_claude_config(
                &source,
                global_config_file.as_deref(),
                &root,
                *include_tools,
                *copy_file_credentials,
            )?,
        }
        for (name, _) in selected_entries(
            request.selection.runtime,
            *include_tools,
            *copy_file_credentials,
        ) {
            if matches!(name, "config.toml" | "settings.json") {
                continue;
            }
            copy_selected(
                &source.join(name),
                &root.join(name),
                &mut budget,
                name == "plugins",
            )?;
        }
    }
    write_json(
        &manifest,
        &serde_json::to_value(expected).map_err(|_| NativeProfileError::InvalidConfiguration)?,
    )?;
    Ok(root)
}

/// `path` with its nearest existing ancestor resolved (Windows casing aliases
/// and links included), so overlap checks compare the same spelling. Nothing
/// is created; the missing suffix is kept as given.
fn resolved(path: &Path) -> Result<PathBuf, NativeProfileError> {
    let mut existing = path;
    while !existing.exists() {
        existing = existing.parent().ok_or(NativeProfileError::NotDirectory)?;
    }
    let suffix = path
        .strip_prefix(existing)
        .map_err(|_| NativeProfileError::InvalidSource)?;
    Ok(fs::canonicalize(existing)?.join(suffix))
}

/// DirectLocal preparation: no source read, copy or manifest. Only the Lab
/// support root is created, after checking (before any side effect) that it is
/// neither the user's configuration nor inside it, and that the configuration
/// is not inside the shared workspace.
pub(super) fn prepare_direct(
    request: &NativeProfileRequest,
    direct: &NativeSourceLocation,
    workspace: &Path,
) -> Result<PathBuf, NativeProfileError> {
    check_ancestors(&request.private_native_root)?;
    let root = resolved(&request.private_native_root)?;
    check_separate(workspace, &root)?;
    let mut user = vec![resolved(&direct.source_root)?];
    if let Some(global) = &direct.global_config_file {
        user.push(resolved(global)?);
    }
    for path in &user {
        check_separate(path, &root)?;
        check_separate(path, workspace)?;
    }
    create_private_directory(&root)
}

fn direct_session_name(lab_session: Option<&str>) -> Result<String, NativeProfileError> {
    let id = lab_session.ok_or(NativeProfileError::InvalidSession)?;
    if id.is_empty()
        || id.len() > MAX_SESSION_ID
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err(NativeProfileError::InvalidSession);
    }
    Ok(format!("{id}.json"))
}

fn same_root(left: &Path, right: &Path) -> bool {
    left == right
        || matches!(
            (fs::canonicalize(left), fs::canonicalize(right)),
            (Ok(left), Ok(right)) if left == right
        )
}

/// A DirectLocal resume must find the binding its creation recorded for the
/// same runtime and configuration root; otherwise the exact native ID would be
/// looked up in a history that does not hold it. Creation needs no binding.
pub(super) fn check_direct_session(
    support: &Path,
    lab_session: Option<&str>,
    runtime: NativeRuntime,
    native_root: &Path,
    creates: bool,
) -> Result<(), NativeProfileError> {
    let name = direct_session_name(lab_session)?;
    if creates {
        return Ok(());
    }
    let value = match read_json(&support.join(DIRECT_SESSIONS).join(name)) {
        Ok(Some(value)) => value,
        Ok(None) | Err(NativeProfileError::InvalidConfiguration) => {
            return Err(NativeProfileError::DirectRootChanged);
        }
        Err(error) => return Err(error),
    };
    match serde_json::from_value::<DirectBinding>(value) {
        Ok(binding)
            if binding.format == 1
                && binding.runtime == runtime
                && same_root(&binding.native_config_root, native_root) =>
        {
            Ok(())
        }
        _ => Err(NativeProfileError::DirectRootChanged),
    }
}

/// Records (or, for a new native session in the same Lab session, replaces)
/// the configuration root of a DirectLocal session: written to a fresh file
/// and renamed into place, so a reader never sees a partial record.
pub(super) fn bind_direct_session(
    support: &Path,
    lab_session: Option<&str>,
    runtime: NativeRuntime,
    native_root: &Path,
) -> Result<(), NativeProfileError> {
    let name = direct_session_name(lab_session)?;
    let directory = owned_directory(support, DIRECT_SESSIONS)?;
    let target = directory.join(&name);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if linked(&metadata) || !metadata.is_file() => {
            return Err(NativeProfileError::LinkedPath);
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let value = serde_json::to_value(DirectBinding {
        format: 1,
        runtime,
        native_config_root: native_root.into(),
    })
    .map_err(|_| NativeProfileError::InvalidConfiguration)?;
    let temporary = directory.join(format!(
        "{name}.{}-{}.tmp",
        std::process::id(),
        NEXT_BRIDGE.fetch_add(1, Ordering::Relaxed)
    ));
    write_json(&temporary, &value)?;
    if let Err(error) = fs::rename(&temporary, &target) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

fn copy_codex_config(
    source: &Path,
    root: &Path,
    file_credentials: bool,
) -> Result<(), NativeProfileError> {
    let Some(mut value) = read_toml(&source.join("config.toml"))? else {
        return Ok(());
    };
    let table = value
        .as_table_mut()
        .ok_or(NativeProfileError::InvalidConfiguration)?;
    if table
        .get("mcp_servers")
        .and_then(|value| value.get("prismlab"))
        .is_some()
    {
        return Err(NativeProfileError::BridgeNameConflict);
    }
    preserve_codex_paths(table, source)?;
    // Trust decisions belong to their original Projects, not this new Lab home.
    table.remove("projects");
    // A selected file credential must actually use the private file, not a
    // different home-derived keyring entry. Nothing is read from the keyring.
    if file_credentials && source.join("auth.json").is_file() {
        table.insert(
            "cli_auth_credentials_store".into(),
            toml::Value::String("file".into()),
        );
    }
    let encoded = toml::to_string(&value).map_err(|_| NativeProfileError::InvalidConfiguration)?;
    write_bytes(&root.join("config.toml"), encoded.as_bytes())
}

fn preserve_codex_paths(
    table: &mut toml::map::Map<String, toml::Value>,
    source: &Path,
) -> Result<(), NativeProfileError> {
    // These are the native config's AbsolutePathBuf fields. Do not reinterpret
    // arbitrary strings, shell arguments, MCP commands or runtime-relative cwd.
    for key in [
        "model_instructions_file",
        "model_catalog_json",
        "experimental_compact_prompt_file",
        "js_repl_node_path",
    ] {
        if let Some(value) = table.get_mut(key) {
            resolve_path(value, source)?;
        }
    }
    if let Some(value) = table.get_mut("js_repl_node_module_dirs") {
        resolve_paths(value, source)?;
    }
    if let Some(profiles) = table
        .get_mut("profiles")
        .and_then(toml::Value::as_table_mut)
    {
        for (_, profile) in profiles.iter_mut() {
            preserve_codex_paths(
                profile
                    .as_table_mut()
                    .ok_or(NativeProfileError::InvalidConfiguration)?,
                source,
            )?;
        }
    }
    if let Some(agents) = table.get_mut("agents").and_then(toml::Value::as_table_mut) {
        for role in agents
            .iter_mut()
            .filter_map(|(_, value)| value.as_table_mut())
        {
            if let Some(path) = role.get_mut("config_file") {
                resolve_path(path, source)?;
            }
        }
    }
    if let Some(roots) = table
        .get_mut("sandbox_workspace_write")
        .and_then(|value| value.get_mut("writable_roots"))
    {
        resolve_paths(roots, source)?;
    }
    if let Some(otel) = table.get_mut("otel") {
        resolve_tls_paths(otel, source)?;
    }
    Ok(())
}

fn resolve_tls_paths(value: &mut toml::Value, source: &Path) -> Result<(), NativeProfileError> {
    if let Some(table) = value.as_table_mut() {
        for (key, value) in table {
            if ["ca-certificate", "client-certificate", "client-private-key"]
                .contains(&key.as_str())
            {
                resolve_path(value, source)?;
            } else {
                resolve_tls_paths(value, source)?;
            }
        }
    }
    Ok(())
}

fn resolve_paths(value: &mut toml::Value, source: &Path) -> Result<(), NativeProfileError> {
    for value in value
        .as_array_mut()
        .ok_or(NativeProfileError::InvalidConfiguration)?
    {
        resolve_path(value, source)?;
    }
    Ok(())
}

fn resolve_path(value: &mut toml::Value, source: &Path) -> Result<(), NativeProfileError> {
    let text = value
        .as_str()
        .ok_or(NativeProfileError::InvalidConfiguration)?;
    if !Path::new(text).is_absolute() && !text.starts_with('~') {
        *value = toml::Value::String(
            source
                .join(text)
                .to_str()
                .ok_or(NativeProfileError::InvalidConfiguration)?
                .into(),
        );
    }
    Ok(())
}

fn copy_claude_config(
    source: &Path,
    global: Option<&Path>,
    root: &Path,
    tools: bool,
    credentials: bool,
) -> Result<(), NativeProfileError> {
    let settings = read_json(&source.join("settings.json"))?;
    if let Some(settings) = &settings {
        validate_claude_settings(settings)?;
    }
    let global = match global {
        Some(path) => read_json(path)?,
        None => None,
    };
    let mut selected = Map::new();
    if let Some(global) = &global {
        if tools && let Some(mcp) = global.get("mcpServers") {
            if !mcp.is_object() {
                return Err(NativeProfileError::InvalidConfiguration);
            }
            if mcp.get("prismlab").is_some() {
                return Err(NativeProfileError::BridgeNameConflict);
            }
            selected.insert("mcpServers".into(), mcp.clone());
        }
        if credentials && let Some(key) = global.get("primaryApiKey") {
            if !key.is_string() && !key.is_null() {
                return Err(NativeProfileError::InvalidConfiguration);
            }
            if !key.is_null() {
                selected.insert("primaryApiKey".into(), key.clone());
            }
        }
    }
    if let Some(settings) = &settings {
        write_json(&root.join("settings.json"), settings)?;
    }
    if !selected.is_empty() {
        write_json(&root.join(".claude.json"), &Value::Object(selected))?;
    }
    Ok(())
}

pub(super) fn validate_claude_settings(settings: &Value) -> Result<(), NativeProfileError> {
    if let Some(env) = settings.get("env") {
        let env = env
            .as_object()
            .ok_or(NativeProfileError::InvalidConfiguration)?;
        if env.keys().any(|key| {
            [
                "CLAUDE_CONFIG_DIR",
                "CLAUDE_CODE_TMPDIR",
                "PRISMLAB_BRIDGE_URL",
                "PRISMLAB_BRIDGE_TOKEN",
            ]
            .iter()
            .any(|protected| key.eq_ignore_ascii_case(protected))
        }) {
            return Err(NativeProfileError::ProtectedEnvironment);
        }
    }
    Ok(())
}

struct CopyBudget {
    files: usize,
    bytes: u64,
    source_root: PathBuf,
    target_root: PathBuf,
}

fn copy_selected(
    source: &Path,
    target: &Path,
    budget: &mut CopyBudget,
    plugin_root: bool,
) -> Result<(), NativeProfileError> {
    let metadata = match fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if linked(&metadata) {
        return Err(NativeProfileError::LinkedPath);
    }
    if metadata.is_dir() {
        create_private_directory(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let name = entry.file_name();
            // Only plugin installation assets/registries; never plugin runtime
            // data, saved chats, backups, deleted assets or per-project state.
            if plugin_root
                && ![
                    "installed_plugins.json",
                    "known_marketplaces.json",
                    "cache",
                    "marketplaces",
                    "synced",
                ]
                .iter()
                .any(|allowed| name == *allowed)
            {
                continue;
            }
            // Names such as data/, projects/ or sessions/ can be legitimate
            // skill/plugin source files. The top-level allowlist excludes
            // native histories; do not silently remove nested tool assets.
            if [".trash", ".git"].iter().any(|excluded| name == *excluded) {
                continue;
            }
            copy_selected(&entry.path(), &target.join(name), budget, false)?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Err(NativeProfileError::LinkedPath);
    }
    budget.files += 1;
    budget.bytes = budget.bytes.saturating_add(metadata.len());
    if budget.files > MAX_FILES
        || metadata.len() > MAX_ASSET_BYTES
        || budget.bytes > MAX_TOTAL_BYTES
    {
        return Err(NativeProfileError::ConfigurationTooLarge);
    }
    if source == budget.source_root.join("plugins/installed_plugins.json") {
        let mut value = read_json(source)?.ok_or(NativeProfileError::InvalidConfiguration)?;
        if let Some(plugins) = value.get_mut("plugins").and_then(Value::as_object_mut) {
            for entries in plugins.values_mut() {
                let entries = entries
                    .as_array_mut()
                    .ok_or(NativeProfileError::InvalidConfiguration)?;
                entries.retain(|entry| entry.get("scope").and_then(Value::as_str) == Some("user"));
            }
            plugins.retain(|_, entries| {
                entries
                    .as_array()
                    .is_some_and(|entries| !entries.is_empty())
            });
        } else {
            return Err(NativeProfileError::InvalidConfiguration);
        }
        rebase_plugin_registry_paths(&mut value, &budget.source_root, &budget.target_root);
        return write_json(target, &value);
    }
    if source == budget.source_root.join("plugins/known_marketplaces.json") {
        let mut value = read_json(source)?.ok_or(NativeProfileError::InvalidConfiguration)?;
        rebase_plugin_registry_paths(&mut value, &budget.source_root, &budget.target_root);
        return write_json(target, &value);
    }
    let bytes =
        read_bytes(source, MAX_ASSET_BYTES)?.ok_or(NativeProfileError::InvalidConfiguration)?;
    write_bytes(target, &bytes)
}

fn rebase_plugin_registry_paths(value: &mut Value, source: &Path, target: &Path) {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                if ["installPath", "installLocation"].contains(&key.as_str()) {
                    if let Some(path) = value.as_str() {
                        let canonical = fs::canonicalize(path).ok();
                        let path = canonical.as_deref().unwrap_or_else(|| Path::new(path));
                        if let Ok(relative) = path.strip_prefix(source) {
                            *value =
                                Value::String(target.join(relative).to_string_lossy().into_owned());
                        }
                    }
                } else {
                    rebase_plugin_registry_paths(value, source, target);
                }
            }
        }
        Value::Array(array) => {
            for value in array {
                rebase_plugin_registry_paths(value, source, target);
            }
        }
        _ => {}
    }
}
