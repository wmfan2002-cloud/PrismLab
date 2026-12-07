//! Public resource configuration and exact same-machine credential matching.
//! A connection proof is keyed locally; args, environment, header values and
//! OAuth tokens never become fields of the public backup.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use ring::hmac;
use serde::{Deserialize, Serialize};

use super::oauth::{self, OAuthBackupFacts};
use super::{
    AgentConfigError, Library, McpTransport, ResourceRouting, SkillBundle, SkillImportReview,
    StoredDefinition, StoredResource, io, load_from_root, validate, validation,
};
mod frozen;
pub use frozen::{PrivateFrozenDependency, PublicFrozenSkill};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicResourceBackup {
    pub schema_version: u32,
    pub items: Vec<PublicResource>,
    pub deleted: BTreeSet<String>,
    pub routing: ResourceRouting,
    pub frozen_skills: Vec<PublicFrozenSkill>,
    pub private_frozen_dependencies: Vec<PrivateFrozenDependency>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicResource {
    pub resource_id: String,
    pub version: u64,
    pub updated_at_ms: u64,
    pub definition: PublicDefinition,
    pub skill_import: Option<SkillImportReview>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[allow(clippy::large_enum_variant)]
pub enum PublicDefinition {
    Prompt {
        name: String,
        description: String,
        body: String,
    },
    Skill {
        name: String,
        description: String,
        bundle: SkillBundle,
    },
    Mcp {
        name: String,
        description: String,
        transport: McpTransport,
        command: Option<String>,
        url: Option<String>,
        argument_count: usize,
        environment_names: BTreeSet<String>,
        header_names: BTreeSet<String>,
        uses_oauth: bool,
        oauth: Option<OAuthBackupFacts>,
        connection_proof: String,
        #[serde(default, skip_serializing_if = "super::is_false")]
        allow_private_network: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigRestoreItem {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub outcome: String,
    pub required_fields: Vec<String>,
}

pub(in crate::agent_config) fn collect_secrets(
    root: &Path,
) -> Result<Vec<String>, AgentConfigError> {
    let library = load_from_root(root)?;
    let mut secrets = library
        .items
        .values()
        .flat_map(|item| match &item.definition {
            StoredDefinition::Mcp {
                args, env, headers, ..
            } => args
                .iter()
                .chain(env.values())
                .chain(headers.values())
                .cloned()
                .collect::<Vec<_>>(),
            _ => vec![],
        })
        .collect::<Vec<_>>();
    if !library.oauth_cleanup_pending.is_empty()
        || library.items.values().any(StoredResource::owns_oauth)
    {
        secrets.extend(oauth::backup_redactions(root)?);
    }
    Ok(secrets)
}

fn proof_v1(
    key: &hmac::Key,
    id: &str,
    definition: &StoredDefinition,
    uses_oauth: bool,
    oauth: Option<&OAuthBackupFacts>,
) -> Result<String, AgentConfigError> {
    let StoredDefinition::Mcp {
        transport,
        command,
        url,
        args,
        env,
        headers,
        ..
    } = definition
    else {
        return Err(AgentConfigError::InvalidInput("连接证明只适用于 MCP。"));
    };
    let bytes = serde_json::to_vec(&(
        "prismlab.backup.mcp-connection.v1",
        id,
        transport,
        command,
        url,
        args,
        env,
        headers,
        uses_oauth,
        oauth,
    ))
    .map_err(|_| AgentConfigError::StorageUnavailable)?;
    Ok(hmac::sign(key, &bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn proof(
    key: &hmac::Key,
    id: &str,
    definition: &StoredDefinition,
    uses_oauth: bool,
    oauth: Option<&OAuthBackupFacts>,
) -> Result<String, AgentConfigError> {
    let StoredDefinition::Mcp {
        transport,
        command,
        url,
        args,
        env,
        headers,
        allow_private_network,
        ..
    } = definition
    else {
        return Err(AgentConfigError::InvalidInput("连接证明只适用于 MCP。"));
    };
    let bytes = serde_json::to_vec(&(
        "prismlab.backup.mcp-connection.v2",
        id,
        transport,
        command,
        url,
        args,
        env,
        headers,
        uses_oauth,
        oauth,
        allow_private_network,
    ))
    .map_err(|_| AgentConfigError::StorageUnavailable)?;
    Ok(hmac::sign(key, &bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub(in crate::agent_config) fn capture(
    root: &Path,
    key: &hmac::Key,
    secrets: &[String],
) -> Result<PublicResourceBackup, AgentConfigError> {
    let library = load_from_root(root)?;
    let routing = match io::read(&root.join("resource-routing.json"))? {
        Some(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?
        }
        None => ResourceRouting::default(),
    };
    let items = library
        .items
        .values()
        .map(|item| {
            let definition = match &item.definition {
                StoredDefinition::Prompt {
                    name,
                    description,
                    body,
                } => PublicDefinition::Prompt {
                    name: name.clone(),
                    description: description.clone(),
                    body: body.clone(),
                },
                StoredDefinition::Skill {
                    name,
                    description,
                    bundle,
                } => PublicDefinition::Skill {
                    name: name.clone(),
                    description: description.clone(),
                    bundle: bundle.clone(),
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
                } => {
                    let oauth = if item.oauth_enabled {
                        oauth::backup_facts(root, &item.resource_id, url.as_deref())?
                    } else {
                        None
                    };
                    let connection_proof = proof(
                        key,
                        &item.resource_id,
                        &item.definition,
                        item.oauth_enabled,
                        oauth.as_ref(),
                    )?;
                    PublicDefinition::Mcp {
                        name: name.clone(),
                        description: description.clone(),
                        transport: *transport,
                        command: command.clone(),
                        url: url.clone(),
                        argument_count: args.len(),
                        environment_names: env.keys().cloned().collect(),
                        header_names: headers.keys().cloned().collect(),
                        uses_oauth: item.oauth_enabled,
                        oauth,
                        connection_proof,
                        allow_private_network: *allow_private_network,
                    }
                }
            };
            Ok(PublicResource {
                resource_id: item.resource_id.clone(),
                version: item.version,
                updated_at_ms: item.updated_at_ms,
                definition,
                skill_import: item.skill_import.clone(),
            })
        })
        .collect::<Result<Vec<_>, AgentConfigError>>()?;
    let (frozen_skills, private_frozen_dependencies) = frozen::capture(root, key, secrets)?;
    Ok(PublicResourceBackup {
        schema_version: library.schema_version,
        items,
        deleted: library.deleted,
        routing,
        frozen_skills,
        private_frozen_dependencies,
    })
}

pub(in crate::agent_config) type PreparedResourceBackup = (
    Vec<u8>,
    Vec<u8>,
    Vec<ConfigRestoreItem>,
    Vec<(std::path::PathBuf, Vec<u8>)>,
    Vec<std::path::PathBuf>,
);

pub(in crate::agent_config) fn prepare(
    root: &Path,
    saved: &PublicResourceBackup,
    key: Option<&hmac::Key>,
) -> Result<PreparedResourceBackup, AgentConfigError> {
    if !matches!(saved.schema_version, 1..=3) || saved.items.len() > super::MAX_ENTRIES {
        return Err(AgentConfigError::UnsupportedSchema);
    }
    let mut current = load_from_root(root)?;
    let current_routing: ResourceRouting = match io::read(&root.join("resource-routing.json"))? {
        Some(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?
        }
        None => ResourceRouting::default(),
    };
    let mut restored = Library {
        schema_version: saved.schema_version,
        items: BTreeMap::new(),
        deleted: saved.deleted.clone(),
        pending: current.pending.clone(),
        oauth_cleanup_pending: current.oauth_cleanup_pending.clone(),
    };
    restored
        .deleted
        .extend(current.oauth_cleanup_pending.iter().cloned());
    let mut routing = saved.routing.clone();
    let mut items = vec![];
    let mut identities = BTreeSet::new();
    for public in &saved.items {
        validation::identifier(&public.resource_id)?;
        if public.version == 0
            || !identities.insert(public.resource_id.clone())
            || saved.deleted.contains(&public.resource_id)
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        if current.oauth_cleanup_pending.contains(&public.resource_id) {
            let (kind, name) = match &public.definition {
                PublicDefinition::Mcp { name, .. } => ("mcp", name),
                PublicDefinition::Skill { name, .. } => ("skill", name),
                PublicDefinition::Prompt { name, .. } => ("prompt", name),
            };
            routing.mcp_allowed.remove(&public.resource_id);
            items.push(ConfigRestoreItem {
                kind: kind.into(),
                id: public.resource_id.clone(),
                name: name.clone(),
                outcome: "needs_values".into(),
                required_fields: vec![
                    "先通过原删除回执完成浏览器授权清理，再恢复此资源；待清理 ID 的删除屏障保持"
                        .into(),
                ],
            });
            continue;
        }
        let mut required_fields = vec![];
        let previous = current.items.remove(&public.resource_id);
        let definition = match &public.definition {
            PublicDefinition::Prompt {
                name,
                description,
                body,
            } => StoredDefinition::Prompt {
                name: name.clone(),
                description: description.clone(),
                body: body.clone(),
            },
            PublicDefinition::Skill {
                name,
                description,
                bundle,
            } => StoredDefinition::Skill {
                name: name.clone(),
                description: description.clone(),
                bundle: bundle.clone(),
            },
            PublicDefinition::Mcp {
                name,
                description,
                transport,
                command,
                url,
                argument_count,
                environment_names,
                header_names,
                uses_oauth,
                oauth: saved_oauth,
                connection_proof,
                allow_private_network,
            } => {
                let sensitive = *argument_count != 0
                    || !environment_names.is_empty()
                    || !header_names.is_empty()
                    || *uses_oauth;
                let current_oauth = if *uses_oauth {
                    oauth::backup_facts(root, &public.resource_id, url.as_deref())?
                } else {
                    None
                };
                let oauth_matches =
                    !*uses_oauth
                        || (saved_oauth.as_ref().is_some_and(|facts| {
                            facts.grant_present && facts.usable_or_refreshable
                        }) && current_oauth.as_ref().is_some_and(|facts| {
                            facts.grant_present && facts.usable_or_refreshable
                        }) && saved_oauth == &current_oauth);
                // A credential-free definition can prove its opt-in from the
                // local backup key even when the resource was deleted later.
                let standalone_private_proof_matches = *allow_private_network
                    && !sensitive
                    && key.is_some_and(|key| {
                        let candidate = StoredDefinition::Mcp {
                            name: name.clone(),
                            description: description.clone(),
                            transport: *transport,
                            command: command.clone(),
                            url: url.clone(),
                            args: vec![],
                            env: BTreeMap::new(),
                            headers: BTreeMap::new(),
                            allow_private_network: *allow_private_network,
                        };
                        proof(
                            key,
                            &public.resource_id,
                            &candidate,
                            *uses_oauth,
                            saved_oauth.as_ref(),
                        )
                        .is_ok_and(|current| current == *connection_proof)
                    });
                let matched = standalone_private_proof_matches
                    || key.is_some_and(|key| {
                        previous.as_ref().is_some_and(|previous| {
                            matches!(&previous.definition, StoredDefinition::Mcp { transport: old_transport, command: old_command, url: old_url, args, env, headers, allow_private_network: old_allow_private_network, .. }
                                if old_transport == transport && old_command == command && old_url == url
                                && old_allow_private_network == allow_private_network
                                && args.len() == *argument_count && env.keys().cloned().collect::<BTreeSet<_>>() == *environment_names
                                && headers.keys().cloned().collect::<BTreeSet<_>>() == *header_names)
                                && previous.oauth_enabled == *uses_oauth
                                && oauth_matches
                                && (proof(
                                    key,
                                    &previous.resource_id,
                                    &previous.definition,
                                    previous.oauth_enabled,
                                    current_oauth.as_ref(),
                                )
                                .is_ok_and(|current| current == *connection_proof)
                                    || (!*allow_private_network
                                        && proof_v1(
                                            key,
                                            &previous.resource_id,
                                            &previous.definition,
                                            previous.oauth_enabled,
                                            current_oauth.as_ref(),
                                        )
                                        .is_ok_and(|current| current == *connection_proof)))
                        })
                    });
                if (sensitive || *allow_private_network) && !matched {
                    if *argument_count != 0 {
                        required_fields.push("启动参数与连接范围".into());
                    }
                    required_fields.extend(
                        environment_names
                            .iter()
                            .map(|name| format!("环境变量 {name}")),
                    );
                    required_fields
                        .extend(header_names.iter().map(|name| format!("请求头 {name}")));
                    if *uses_oauth {
                        required_fields.push("此服务的浏览器授权".into());
                    }
                    if *allow_private_network {
                        required_fields.push("允许访问内网/私有网络的本机配置证明".into());
                    }
                    let outcome = if previous.is_some() {
                        "kept_current"
                    } else {
                        "needs_values"
                    };
                    if let Some(previous) = previous {
                        restored.items.insert(public.resource_id.clone(), previous);
                        if !current_routing.mcp_allowed.contains(&public.resource_id) {
                            routing.mcp_allowed.remove(&public.resource_id);
                        }
                    } else {
                        routing.mcp_allowed.remove(&public.resource_id);
                    }
                    items.push(ConfigRestoreItem {
                        kind: "mcp".into(),
                        id: public.resource_id.clone(),
                        name: name.clone(),
                        outcome: outcome.into(),
                        required_fields,
                    });
                    continue;
                }
                let (args, env, headers) = if matched && sensitive {
                    match &previous
                        .as_ref()
                        .ok_or(AgentConfigError::StorageUnavailable)?
                        .definition
                    {
                        StoredDefinition::Mcp {
                            args, env, headers, ..
                        } => (args.clone(), env.clone(), headers.clone()),
                        _ => return Err(AgentConfigError::StorageUnavailable),
                    }
                } else {
                    (vec![], BTreeMap::new(), BTreeMap::new())
                };
                StoredDefinition::Mcp {
                    name: name.clone(),
                    description: description.clone(),
                    transport: *transport,
                    command: command.clone(),
                    url: url.clone(),
                    args,
                    env,
                    headers,
                    allow_private_network: *allow_private_network,
                }
            }
        };
        validate(&definition)?;
        let (kind, name) = definition.identity();
        let kept_values = matches!(&public.definition, PublicDefinition::Mcp { argument_count, environment_names, header_names, uses_oauth, .. }
            if *argument_count > 0 || !environment_names.is_empty() || !header_names.is_empty() || *uses_oauth);
        let oauth_enabled = matches!(
            &public.definition,
            PublicDefinition::Mcp {
                uses_oauth: true,
                ..
            }
        );
        let oauth_owned = previous.as_ref().is_some_and(StoredResource::owns_oauth);
        items.push(ConfigRestoreItem {
            kind: kind.into(),
            id: public.resource_id.clone(),
            name: name.into(),
            outcome: if kept_values {
                "restored_with_current_values"
            } else {
                "restored"
            }
            .into(),
            required_fields,
        });
        restored.items.insert(
            public.resource_id.clone(),
            StoredResource {
                resource_id: public.resource_id.clone(),
                version: public.version,
                updated_at_ms: public.updated_at_ms,
                definition,
                skill_import: public.skill_import.clone(),
                oauth_enabled,
                oauth_owned,
            },
        );
    }
    // A live OAuth ownership record must stay reachable for logout. A backup
    // without that resource is not permission to discard the current account.
    for (id, previous) in current.items {
        if previous.owns_oauth() {
            let (kind, name) = previous.definition.identity();
            items.push(ConfigRestoreItem {
                kind: kind.into(),
                id: id.clone(),
                name: name.into(),
                outcome: "kept_current".into(),
                required_fields: vec!["当前浏览器授权保留；可在资源详情注销".into()],
            });
            restored.deleted.remove(&id);
            if current_routing.mcp_allowed.contains(&id) {
                routing.mcp_allowed.insert(id.clone());
            }
            restored.items.insert(id, previous);
        }
    }
    if !restored.oauth_cleanup_pending.is_empty()
        || restored
            .items
            .values()
            .any(|item| item.skill_import.is_some() || item.owns_oauth())
    {
        restored.schema_version = restored.schema_version.max(3);
    } else if restored
        .items
        .values()
        .any(|item| matches!(&item.definition, StoredDefinition::Skill { .. }))
    {
        restored.schema_version = restored.schema_version.max(2);
    }
    routing.mcp_allowed.retain(|id| {
        restored
            .items
            .get(id)
            .is_some_and(|item| matches!(&item.definition, StoredDefinition::Mcp { .. }))
    });
    let bytes =
        serde_json::to_vec_pretty(&restored).map_err(|_| AgentConfigError::StorageUnavailable)?;
    if bytes.len() > super::MAX_LIBRARY_BYTES {
        return Err(AgentConfigError::StorageUnavailable);
    }
    let routing =
        serde_json::to_vec_pretty(&routing).map_err(|_| AgentConfigError::StorageUnavailable)?;
    let (frozen_files, blocked_files, frozen_items) = frozen::prepare(
        root,
        &saved.frozen_skills,
        &saved.private_frozen_dependencies,
        key,
    )?;
    items.extend(frozen_items);
    Ok((bytes, routing, items, frozen_files, blocked_files))
}
