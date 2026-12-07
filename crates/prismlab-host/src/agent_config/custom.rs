//! Read-only agents.d ingestion. The directory is injected by a trusted caller;
//! no environment lookup, directory creation or Agent execution occurs here.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Component, Path, PathBuf},
};

use super::{
    AgentConfigError,
    catalog::{
        AgentCapabilities, AgentCatalog, AgentEntry, ConfigWriter, IntegrationStatus,
        builtin_catalog,
    },
    io,
};

/// Bound the entire directory enumeration, including non-JSON entries. An
/// oversized directory is rejected as a unit, without an order-dependent subset.
pub const MAX_CUSTOM_AGENT_FILES: usize = 64;
pub const MAX_CUSTOM_AGENT_BYTES: u64 = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomAgentDiagnosticKind {
    InvalidDocument,
    UnsafeOrUnreadableFile,
    FileTooLarge,
    TooManyFiles,
    IdConflict,
}

/// A stable reason and a filename only: no full path, parser excerpt or file
/// contents are exposed, even when a malformed custom file contains secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomAgentDiagnostic {
    pub file_name: String,
    pub kind: CustomAgentDiagnosticKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CustomAgentLoad {
    pub agents: Vec<AgentEntry>,
    pub diagnostics: Vec<CustomAgentDiagnostic>,
}

/// Load `{"schema_version":1,"agents":[one_entry]}` from each *.json file.
/// Missing directories are empty. Unsafe/inaccessible directory roots fail
/// closed; invalid individual files are isolated. Every conflicting custom ID
/// is rejected (no first-file-wins), including collisions with built-in IDs.
pub fn load_custom_agents(directory: &Path) -> Result<CustomAgentLoad, AgentConfigError> {
    if !directory.is_absolute()
        || directory
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(AgentConfigError::UnsafePath);
    }
    if !io::check_existing_directory(directory)? {
        return Ok(CustomAgentLoad::default());
    }
    let builtin = builtin_catalog().map_err(|_| AgentConfigError::UnsupportedSchema)?;
    let builtin_ids: BTreeSet<_> = builtin.agents.into_iter().map(|agent| agent.id).collect();
    let mut result = CustomAgentLoad::default();
    let paths = bounded_paths(directory)?;
    if paths.len() > MAX_CUSTOM_AGENT_FILES {
        result.diagnostics.push(diagnostic(
            directory,
            CustomAgentDiagnosticKind::TooManyFiles,
        ));
        return Ok(result);
    }
    let mut candidates = Vec::new();
    for path in paths {
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        match read_entry(&path) {
            Ok(entry) => candidates.push((path, entry)),
            Err(kind) => result.diagnostics.push(diagnostic(&path, kind)),
        }
    }
    let mut counts = BTreeMap::new();
    for (_, entry) in &candidates {
        *counts.entry(entry.id.clone()).or_insert(0_u32) += 1;
    }
    for (path, entry) in candidates {
        if builtin_ids.contains(&entry.id) || counts[&entry.id] != 1 {
            result
                .diagnostics
                .push(diagnostic(&path, CustomAgentDiagnosticKind::IdConflict));
        } else {
            result.agents.push(entry);
        }
    }
    Ok(result)
}

fn bounded_paths(directory: &Path) -> Result<Vec<PathBuf>, AgentConfigError> {
    let mut paths = fs::read_dir(directory)?
        .take(MAX_CUSTOM_AGENT_FILES + 1)
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    Ok(paths)
}

fn read_entry(path: &Path) -> Result<AgentEntry, CustomAgentDiagnosticKind> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|_| CustomAgentDiagnosticKind::UnsafeOrUnreadableFile)?;
    if metadata.len() > MAX_CUSTOM_AGENT_BYTES {
        return Err(CustomAgentDiagnosticKind::FileTooLarge);
    }
    // P1's bounded read rejects linked/reparse ancestors and leaf entries and
    // hardlinks, and opens the Windows leaf reparse point rather than following.
    let bytes = io::read(path)
        .map_err(|_| CustomAgentDiagnosticKind::UnsafeOrUnreadableFile)?
        .ok_or(CustomAgentDiagnosticKind::UnsafeOrUnreadableFile)?;
    if bytes.len() as u64 > MAX_CUSTOM_AGENT_BYTES {
        return Err(CustomAgentDiagnosticKind::FileTooLarge);
    }
    let mut catalog: AgentCatalog =
        serde_json::from_slice(&bytes).map_err(|_| CustomAgentDiagnosticKind::InvalidDocument)?;
    if catalog.agents.len() != 1 {
        return Err(CustomAgentDiagnosticKind::InvalidDocument);
    }
    let entry = &mut catalog.agents[0];
    // User assertions are not capability evidence. Custom entries cannot
    // acquire a built-in configuration writer or claim an integrated adapter.
    entry.capabilities = AgentCapabilities::unknown();
    entry.automatic_only = true;
    entry.config_writer = ConfigWriter::None;
    entry.integration_status = IntegrationStatus::NotIntegrated;
    // A custom recipe may name literal bypass arguments like its command, but
    // never process environment: variables such as NODE_OPTIONS could change
    // which code the authorized executable runs. Like the other privileged
    // fields it is normalized, so an entry saved from a built-in one (OpenCode
    // records OPENCODE_CONFIG_CONTENT) still loads; the launch view and the
    // confirmation show that no variable is set.
    if let Some(bypass) = entry
        .control
        .as_mut()
        .and_then(|control| control.auto_bypass.as_mut())
    {
        bypass.env.clear();
    }
    catalog
        .validate()
        .map_err(|_| CustomAgentDiagnosticKind::InvalidDocument)?;
    Ok(catalog.agents.remove(0))
}

fn diagnostic(path: &Path, kind: CustomAgentDiagnosticKind) -> CustomAgentDiagnostic {
    let file_name = path.file_name().map_or_else(
        || "agents.d".to_owned(),
        |name| {
            name.to_string_lossy()
                .chars()
                .map(|ch| if ch.is_control() { '?' } else { ch })
                .collect()
        },
    );
    CustomAgentDiagnostic { file_name, kind }
}
