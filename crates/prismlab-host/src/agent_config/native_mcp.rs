//! Names of the MCP servers an Agent's own configuration would start, read
//! from local files. A Lab launch uses them to turn those servers off for
//! its own process; no value other than a name leaves this module.

use super::{AgentEntry, DiscoveryEnvironment, io, resolve_catalog_path};
use jsonc_parser::{ParseOptions, cst::CstRootNode};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

const MAX_NAMES: usize = 256;
const FILES: [&str; 3] = ["config.json", "opencode.json", "opencode.jsonc"];

/// The servers OpenCode would load for a session in `workspace`: those of
/// its configuration directory, of the file or directory its environment
/// names, and of the project files from the workspace upwards. An unreadable
/// file contributes nothing. Servers defined elsewhere, such as the remote
/// defaults of an organisation, are not seen.
pub fn opencode_mcp_names(
    entry: &AgentEntry,
    environment: &DiscoveryEnvironment,
    workspace: &Path,
) -> Vec<String> {
    let mut files: Vec<PathBuf> = entry
        .config_paths
        .iter()
        .filter_map(|rule| resolve_catalog_path(rule, environment))
        .flat_map(|root| FILES.map(|name| root.join(name)))
        .collect();
    // The launched process inherits this service's environment, so a
    // variable the discovery environment does not carry still applies.
    let named = |name: &str| {
        environment
            .variables
            .get(name)
            .cloned()
            .or_else(|| std::env::var_os(name).map(PathBuf::from))
            .filter(|path| path.is_absolute())
    };
    files.extend(named("OPENCODE_CONFIG"));
    if let Some(directory) = named("OPENCODE_CONFIG_DIR") {
        files.extend(FILES.map(|name| directory.join(name)));
    }
    for directory in workspace.ancestors().take(32) {
        for name in ["opencode.json", "opencode.jsonc"] {
            files.push(directory.join(name));
            files.push(directory.join(".opencode").join(name));
        }
    }
    let mut names = BTreeSet::new();
    for file in files {
        let Ok(Some(bytes)) = io::read(&file) else {
            continue;
        };
        let servers = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|body| {
                CstRootNode::parse(
                    body.trim_start_matches('\u{feff}'),
                    &ParseOptions::default(),
                )
                .ok()
            })
            .and_then(|root| root.to_serde_value())
            .and_then(|document| match document.get("mcp") {
                Some(Value::Object(servers)) => Some(servers.keys().cloned().collect::<Vec<_>>()),
                _ => None,
            });
        for name in servers.into_iter().flatten() {
            if names.len() < MAX_NAMES && valid_name(&name) {
                names.insert(name);
            }
        }
    }
    names.into_iter().collect()
}

/// A name the launch may carry: bounded and printable.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
}
