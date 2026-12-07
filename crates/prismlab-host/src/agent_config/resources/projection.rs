//! Secret-bearing capture is consumed only by a verified private native profile.
use super::*;
use prismlab_application::FrozenToolSet;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub struct CapturedResources {
    pub(super) manifest: FrozenToolSet,
    pub(super) definitions: Vec<StoredDefinition>,
}
impl fmt::Debug for CapturedResources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CapturedResources([REDACTED])")
    }
}

#[derive(Clone)]
pub struct PreparedSkill {
    pub(crate) resource_id: String,
    pub(crate) path: PathBuf,
}
impl fmt::Debug for PreparedSkill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PreparedSkill([REDACTED])")
    }
}
#[derive(Clone)]
pub struct PreparedResources {
    pub(crate) manifest: FrozenToolSet,
    pub(crate) root: PathBuf,
    pub(crate) skills: Vec<PreparedSkill>,
    pub(crate) mcp_servers: Vec<String>,
    pub(crate) secrets: Vec<String>,
}
impl fmt::Debug for PreparedResources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PreparedResources([REDACTED])")
    }
}

impl CapturedResources {
    pub(crate) fn project_codex(&self, root: &Path) -> Result<PreparedResources, AgentConfigError> {
        // Root is supplied only by PreparedNativeProfile after private-root/consent validation.
        if self.manifest.resources.len() != self.definitions.len() {
            return Err(invalid_projection());
        }
        let projection = root.join("pinned-resources.json");
        let expected =
            serde_json::to_vec(&self.manifest).map_err(|_| AgentConfigError::StorageUnavailable)?;
        let existing = io::read(&projection)?;
        if existing.as_ref().is_some_and(|bytes| bytes != &expected) {
            return Err(invalid_projection());
        }
        let skill_root = root.join("pinned-skills");
        let config_path = root.join("config.toml");
        let config_bytes = io::read(&config_path)?.unwrap_or_default();
        let mut config: toml::Table = std::str::from_utf8(&config_bytes)
            .ok()
            .and_then(|text| toml::from_str(text).ok())
            .ok_or_else(invalid_projection)?;
        let mut skills = vec![];
        let mut servers = vec![];
        let mut secrets = vec![];
        let mut files = BTreeMap::new();
        for (resource, definition) in self.manifest.resources.iter().zip(&self.definitions) {
            match definition {
                StoredDefinition::Skill { bundle, .. } => {
                    let directory = skill_root.join(&resource.reference.resource_id);
                    for file in &bundle.files {
                        files.insert(directory.join(&file.path), file.text.as_bytes());
                    }
                    skills.push(PreparedSkill {
                        resource_id: resource.reference.resource_id.clone(),
                        path: directory.join("SKILL.md"),
                    });
                }
                StoredDefinition::Mcp {
                    transport,
                    command,
                    url,
                    args,
                    env,
                    headers,
                    ..
                } => {
                    secrets.extend(
                        args.iter()
                            .chain(env.values())
                            .chain(headers.values())
                            .filter(|value| !value.is_empty())
                            .cloned(),
                    );
                    let name = format!("prismlab_resource_{}", resource.reference.resource_id);
                    let mut value = toml::Table::new();
                    match transport {
                        McpTransport::Stdio => {
                            value.insert(
                                "command".into(),
                                toml::Value::String(
                                    command.clone().ok_or_else(invalid_projection)?,
                                ),
                            );
                            value.insert(
                                "args".into(),
                                toml::Value::try_from(args).map_err(|_| invalid_projection())?,
                            );
                            value.insert(
                                "env".into(),
                                toml::Value::try_from(env).map_err(|_| invalid_projection())?,
                            );
                        }
                        McpTransport::Http => {
                            value.insert(
                                "url".into(),
                                toml::Value::String(url.clone().ok_or_else(invalid_projection)?),
                            );
                            value.insert(
                                "http_headers".into(),
                                toml::Value::try_from(headers).map_err(|_| invalid_projection())?,
                            );
                        }
                    }
                    value.insert("enabled".into(), toml::Value::Boolean(true));
                    let table = config
                        .entry("mcp_servers")
                        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
                        .as_table_mut()
                        .ok_or_else(invalid_projection)?;
                    let value = toml::Value::Table(value);
                    match table.get(&name) {
                        Some(actual) if existing.is_some() && actual == &value => {}
                        Some(_) => return Err(invalid_projection()),
                        None if existing.is_none() => {
                            table.insert(name.clone(), value);
                        }
                        None => return Err(invalid_projection()),
                    }
                    servers.push(name);
                }
                StoredDefinition::Prompt { .. } => return Err(invalid_projection()),
            }
        }
        if config
            .get("mcp_servers")
            .and_then(toml::Value::as_table)
            .is_some_and(|table| {
                table
                    .keys()
                    .any(|name| name.starts_with("prismlab_resource_") && !servers.contains(name))
            })
        {
            return Err(invalid_projection());
        }
        // Inspect the complete selected tree, not just SKILL.md. An extra file,
        // directory or link could otherwise change what the native loader reads.
        verify_skill_tree(&skill_root, &files)?;
        for (target, expected) in &files {
            match io::read(target)? {
                Some(bytes) if bytes == *expected => {}
                Some(_) => return Err(invalid_projection()),
                None if existing.is_none() => {}
                None => return Err(invalid_projection()),
            }
        }
        if existing.is_none() {
            for (target, expected) in &files {
                if io::read(target)?.is_none() {
                    io::create_private(target, expected)?;
                }
            }
            let bytes = toml::to_string(&config).map_err(|_| invalid_projection())?;
            io::write_private(&config_path, bytes.as_bytes())?;
            // Completion marker after all files and configuration exist.
            io::create_private(&projection, &expected)?;
        }
        Ok(PreparedResources {
            manifest: self.manifest.clone(),
            root: skill_root,
            skills,
            mcp_servers: servers,
            secrets,
        })
    }
}

fn verify_skill_tree(
    root: &Path,
    files: &BTreeMap<PathBuf, &[u8]>,
) -> Result<(), AgentConfigError> {
    if !io::check_existing_directory(root)? {
        return Ok(());
    }
    let directories = files
        .keys()
        .flat_map(|path| path.ancestors().skip(1).take_while(|path| *path != root))
        .collect::<BTreeSet<_>>();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(directory)? {
            let path = entry?.path();
            if directories.contains(path.as_path()) {
                if !io::check_existing_directory(&path)? {
                    return Err(invalid_projection());
                }
                pending.push(path);
            } else if !files.contains_key(&path) || !io::check_existing_file(&path)? {
                return Err(invalid_projection());
            }
        }
    }
    Ok(())
}

fn invalid_projection() -> AgentConfigError {
    AgentConfigError::InvalidInput("已批准的资源投影缺失、冲突或已改变；请核对私有运行副本。")
}
