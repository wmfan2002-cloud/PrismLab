//! What Agents may load on demand from the resource library, and the private
//! values needed to do so.
//!
//! A saved Skill is text: an Agent that asks for it reads it, so saved and
//! built-in Skills are offered unless the user turned one off. A saved MCP
//! definition runs a program or reaches a network address, so it is offered
//! only after the user allowed exactly that definition. The choices live in
//! `resource-routing.json` beside the library, under the same lock.

use std::collections::{BTreeMap, BTreeSet};

use prismlab_domain::{
    DEFAULT_MCP_ROUTER_THRESHOLD, McpRoutingDecision, McpToolCatalogEntry, route_mcp_tools,
};
use serde::{Deserialize, Serialize};

use super::{McpTransport, StoredDefinition, load};
use crate::agent_config::{AgentConfigError, AgentConfigService, io, validation};

/// The user's on-demand choices, by resource identifier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceRouting {
    /// Saved MCP definitions Agents may call through the Lab.
    #[serde(default)]
    pub mcp_allowed: BTreeSet<String>,
    /// Saved or built-in Skills that are not offered to Agents.
    #[serde(default)]
    pub skills_off: BTreeSet<String>,
    /// Lab sessions start without the MCP servers of the Agent's own
    /// configuration, where the runtime can be told so at launch; what a
    /// task needs is reached through the Lab instead. On unless the user
    /// chose to load what each Agent has configured (2026-11-12 decision).
    #[serde(default = "on_demand")]
    pub native_mcp_on_demand: bool,
    /// Whether Lab automatically selects and injects enabled Skills per task.
    /// Defaults to true so existing resource-routing.json files deserialize cleanly.
    #[serde(default = "default_skills_auto_routing")]
    pub skills_auto_routing: bool,
}

fn on_demand() -> bool {
    true
}

fn default_skills_auto_routing() -> bool {
    true
}

/// Route tools from an already approved MCP catalog for a task. Small catalogs
/// pass through; catalogs above ten tools keep pins first and include only
/// positive task matches. The returned decision carries the exact deferred
/// count and routing mode for the caller to report.
impl AgentConfigService {
    pub fn route_approved_mcp_tools(
        task_query: &str,
        catalog: &[McpToolCatalogEntry],
    ) -> McpRoutingDecision {
        route_mcp_tools(
            catalog,
            task_query,
            DEFAULT_MCP_ROUTER_THRESHOLD,
            DEFAULT_MCP_ROUTER_THRESHOLD,
        )
    }
}

impl Default for ResourceRouting {
    fn default() -> Self {
        Self {
            mcp_allowed: BTreeSet::new(),
            skills_off: BTreeSet::new(),
            native_mcp_on_demand: true,
            skills_auto_routing: true,
        }
    }
}

/// A saved resource as the on-demand index lists it. No private value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SavedIndexEntry {
    pub resource_id: String,
    pub version: u64,
    /// `skill` or `mcp`.
    pub kind: &'static str,
    pub name: String,
    pub description: String,
    /// Matching built-in MCP catalog template ID (by URL or command+args),
    /// derived locally without exposing any private arguments or headers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub builtin_template_id: Option<String>,
}

/// One saved Skill with its text, for an Agent that asked for it.
#[derive(Clone)]
pub struct SavedSkill {
    pub name: String,
    pub version: u64,
    /// `(path, text)` in bundle order.
    pub files: Vec<(String, String)>,
}

impl std::fmt::Debug for SavedSkill {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedSkill")
            .field("name", &self.name)
            .field("file_count", &self.files.len())
            .finish_non_exhaustive()
    }
}

/// How to start or reach an allowed MCP server, private values included. It
/// is handed to the Lab's own MCP client and never serialized or logged.
#[derive(Clone)]
pub struct McpLaunch {
    pub resource_id: String,
    pub version: u64,
    pub name: String,
    pub transport: McpTransport,
    pub command: Option<String>,
    pub url: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub allow_private_network: bool,
    /// Private, live token source. Tokens never enter definitions or snapshots.
    pub oauth: Option<super::oauth::OAuthTokenSource>,
}

impl std::fmt::Debug for McpLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpLaunch")
            .field("resource_id", &self.resource_id)
            .field("transport", &self.transport)
            .field("allow_private_network", &self.allow_private_network)
            .finish_non_exhaustive()
    }
}

impl McpLaunch {
    /// Values that must not appear in anything shown or stored.
    pub fn secrets(&self) -> Vec<String> {
        self.env
            .values()
            .chain(self.headers.values())
            .chain(self.args.iter())
            .filter(|value| value.len() >= 8)
            .cloned()
            .collect()
    }
}

pub(super) fn routing(service: &AgentConfigService) -> Result<ResourceRouting, AgentConfigError> {
    match io::read(&service.check_root().join("resource-routing.json"))? {
        Some(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)
        }
        None => Ok(ResourceRouting::default()),
    }
}

impl AgentConfigService {
    pub fn resource_routing(&self) -> Result<ResourceRouting, AgentConfigError> {
        let _lock = io::lock(self.check_root())?;
        routing(self)
    }

    /// Allows or withdraws on-demand use of one saved MCP definition. Only a
    /// definition that exists can be allowed.
    pub fn allow_mcp_on_demand(
        &self,
        id: &str,
        allowed: bool,
    ) -> Result<ResourceRouting, AgentConfigError> {
        validation::identifier(id)?;
        let _lock = io::lock(self.check_root())?;
        let mut choices = routing(self)?;
        if allowed {
            let library = load(self)?;
            if !library
                .items
                .get(id)
                .is_some_and(|resource| matches!(resource.definition, StoredDefinition::Mcp { .. }))
            {
                return Err(AgentConfigError::NotFound);
            }
            choices.mcp_allowed.insert(id.into());
        } else {
            choices.mcp_allowed.remove(id);
        }
        self.save_routing(&choices)?;
        Ok(choices)
    }

    /// Offers a Skill to Agents or stops offering it. `id` may name a saved
    /// or a built-in Skill; an unknown one is simply never offered.
    pub fn offer_skill_on_demand(
        &self,
        id: &str,
        offered: bool,
    ) -> Result<ResourceRouting, AgentConfigError> {
        self.batch_route_skills(&[id.into()], offered)
    }

    /// Updates a group of Skills in one write. A held import rejects the
    /// entire enable request until its saved version has been confirmed.
    /// As with single-Skill routing, unknown valid IDs never offer content.
    pub fn batch_route_skills(
        &self,
        ids: &[String],
        offered: bool,
    ) -> Result<ResourceRouting, AgentConfigError> {
        for id in ids {
            validation::identifier(id)?;
        }
        let _lock = io::lock(self.check_root())?;
        let mut choices = routing(self)?;
        if offered {
            let library = load(self)?;
            if ids.iter().any(|id| {
                library.items.get(id).is_some_and(|resource| {
                    resource
                        .skill_import
                        .as_ref()
                        .is_some_and(|review| review.held)
                })
            }) {
                return Err(AgentConfigError::ConfirmationRequired);
            }
            for id in ids {
                choices.skills_off.remove(id);
            }
        } else {
            choices.skills_off.extend(ids.iter().cloned());
        }
        self.save_routing(&choices)?;
        Ok(choices)
    }

    /// Enables or disables only existing saved MCP definitions, atomically.
    /// Validation of every ID and kind precedes the single routing write.
    pub fn batch_route_mcp(
        &self,
        ids: &[String],
        allowed: bool,
    ) -> Result<ResourceRouting, AgentConfigError> {
        for id in ids {
            validation::identifier(id)?;
        }
        let _lock = io::lock(self.check_root())?;
        let library = load(self)?;
        for id in ids {
            if !library
                .items
                .get(id)
                .is_some_and(|resource| matches!(resource.definition, StoredDefinition::Mcp { .. }))
            {
                return Err(AgentConfigError::NotFound);
            }
        }
        let mut choices = routing(self)?;
        if allowed {
            choices.mcp_allowed.extend(ids.iter().cloned());
        } else {
            for id in ids {
                choices.mcp_allowed.remove(id);
            }
        }
        self.save_routing(&choices)?;
        Ok(choices)
    }

    /// Whether Lab sessions leave the Agent's own MCP servers unloaded.
    pub fn set_native_mcp_on_demand(
        &self,
        on_demand: bool,
    ) -> Result<ResourceRouting, AgentConfigError> {
        self.set_global_routing_policy(Some(on_demand), None)
    }

    pub fn set_skills_auto_routing(
        &self,
        enabled: bool,
    ) -> Result<ResourceRouting, AgentConfigError> {
        self.set_global_routing_policy(None, Some(enabled))
    }

    /// Updates one or both global switches under the same lock and write.
    pub fn set_global_routing_policy(
        &self,
        native_mcp_on_demand: Option<bool>,
        skills_auto_routing: Option<bool>,
    ) -> Result<ResourceRouting, AgentConfigError> {
        if native_mcp_on_demand.is_none() && skills_auto_routing.is_none() {
            return Err(AgentConfigError::InvalidInput(
                "请至少提供一个资源路由开关。",
            ));
        }
        let _lock = io::lock(self.check_root())?;
        let mut choices = routing(self)?;
        if let Some(enabled) = native_mcp_on_demand {
            choices.native_mcp_on_demand = enabled;
        }
        if let Some(enabled) = skills_auto_routing {
            choices.skills_auto_routing = enabled;
        }
        self.save_routing(&choices)?;
        Ok(choices)
    }

    /// Restores automatic offering of all built-in and confirmed Skills.
    /// Import holds remain authoritative; MCP permissions and policy stay put.
    pub fn reset_skills_routing_defaults(&self) -> Result<ResourceRouting, AgentConfigError> {
        let _lock = io::lock(self.check_root())?;
        let mut choices = routing(self)?;
        choices.skills_off.clear();
        choices.skills_auto_routing = true;
        self.save_routing(&choices)?;
        Ok(choices)
    }

    pub(super) fn save_routing(&self, choices: &ResourceRouting) -> Result<(), AgentConfigError> {
        let bytes =
            serde_json::to_vec_pretty(choices).map_err(|_| AgentConfigError::StorageUnavailable)?;
        io::write_private(&self.check_root().join("resource-routing.json"), &bytes)
    }

    /// Saved Skills that are offered and saved MCP definitions that are
    /// allowed, with the complete routing policy. Skills remain available for
    /// explicit selection when auto-routing is off; the task index applies
    /// `skills_auto_routing` to its automatic-selection metadata.
    pub fn on_demand_index(
        &self,
    ) -> Result<(Vec<SavedIndexEntry>, ResourceRouting), AgentConfigError> {
        let _lock = io::lock(self.check_root())?;
        let choices = routing(self)?;
        let entries = load(self)?
            .items
            .values()
            .filter_map(|resource| {
                let (kind, name, description, builtin_template_id) = match &resource.definition {
                    StoredDefinition::Skill {
                        name, description, ..
                    } if !choices.skills_off.contains(&resource.resource_id)
                        && !resource
                            .skill_import
                            .as_ref()
                            .is_some_and(|review| review.held) =>
                    {
                        ("skill", name, description, None)
                    }
                    StoredDefinition::Mcp {
                        name,
                        description,
                        transport,
                        command,
                        url,
                        args,
                        ..
                    } if choices.mcp_allowed.contains(&resource.resource_id) => (
                        "mcp",
                        name,
                        description,
                        matching_builtin_mcp(*transport, command.as_deref(), url.as_deref(), args),
                    ),
                    _ => return None,
                };
                Some(SavedIndexEntry {
                    resource_id: resource.resource_id.clone(),
                    version: resource.version,
                    kind,
                    name: name.clone(),
                    description: description.clone(),
                    builtin_template_id,
                })
            })
            .collect();
        Ok((entries, choices))
    }

    /// The text of a saved Skill that is offered to Agents.
    pub fn on_demand_skill(&self, id: &str) -> Result<SavedSkill, AgentConfigError> {
        validation::identifier(id)?;
        let _lock = io::lock(self.check_root())?;
        if routing(self)?.skills_off.contains(id) {
            return Err(AgentConfigError::NotFound);
        }
        let library = load(self)?;
        let resource = library.items.get(id).ok_or(AgentConfigError::NotFound)?;
        if resource
            .skill_import
            .as_ref()
            .is_some_and(|review| review.held)
        {
            return Err(AgentConfigError::ConfirmationRequired);
        }
        let StoredDefinition::Skill { name, bundle, .. } = &resource.definition else {
            return Err(AgentConfigError::NotFound);
        };
        Ok(SavedSkill {
            name: name.clone(),
            version: resource.version,
            files: bundle
                .files
                .iter()
                .map(|file| (file.path.clone(), file.text.clone()))
                .collect(),
        })
    }

    /// The launch definition of a saved MCP server the user allowed.
    pub fn on_demand_mcp(&self, id: &str) -> Result<McpLaunch, AgentConfigError> {
        self.mcp_launch(id, true)
    }

    /// The launch definition of a saved MCP server for a connection check
    /// the user asked for, whether or not Agents may use it.
    pub fn mcp_for_check(&self, id: &str) -> Result<McpLaunch, AgentConfigError> {
        self.mcp_launch(id, false)
    }

    fn mcp_launch(&self, id: &str, allowed_only: bool) -> Result<McpLaunch, AgentConfigError> {
        validation::identifier(id)?;
        let _lock = io::lock(self.check_root())?;
        if allowed_only && !routing(self)?.mcp_allowed.contains(id) {
            return Err(AgentConfigError::NotFound);
        }
        let library = load(self)?;
        let resource = library.items.get(id).ok_or(AgentConfigError::NotFound)?;
        let StoredDefinition::Mcp {
            name,
            transport,
            command,
            url,
            args,
            env,
            headers,
            allow_private_network,
            ..
        } = &resource.definition
        else {
            return Err(AgentConfigError::NotFound);
        };
        let allow_private_network = *allow_private_network && *transport == McpTransport::Http;
        Ok(McpLaunch {
            resource_id: id.into(),
            version: resource.version,
            name: name.clone(),
            transport: *transport,
            command: command.clone(),
            url: url.clone(),
            args: args.clone(),
            env: env.clone(),
            headers: headers.clone(),
            allow_private_network,
            oauth: if resource.oauth_enabled
                && *transport == McpTransport::Http
                && !headers
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case("authorization"))
            {
                super::oauth::token_source(
                    self,
                    id,
                    url.as_deref().unwrap_or_default(),
                    allow_private_network,
                )?
            } else {
                None
            },
        })
    }
}

fn matching_builtin_mcp(
    transport: McpTransport,
    command: Option<&str>,
    url: Option<&str>,
    args: &[String],
) -> Option<String> {
    let normalize_url = |value: &str| value.trim().trim_end_matches('/').to_ascii_lowercase();
    let command = command.map(str::trim).filter(|value| !value.is_empty());
    let url = url.map(normalize_url).filter(|value| !value.is_empty());
    crate::builtin_resources::builtin_resources()
        .mcp
        .iter()
        .find(|template| match transport {
            McpTransport::Http => {
                template.transport == "http"
                    && url.as_deref().is_some_and(|saved| {
                        template
                            .url
                            .as_deref()
                            .is_some_and(|candidate| normalize_url(candidate) == saved)
                    })
            }
            McpTransport::Stdio => {
                template.transport == "stdio"
                    && command.is_some_and(|saved| {
                        template
                            .command
                            .as_deref()
                            .is_some_and(|candidate| candidate.trim().eq_ignore_ascii_case(saved))
                    })
                    && template.args == args
            }
        })
        .map(|template| template.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismlab_domain::McpRoutingMode;

    fn tool(name: &str, description: &str, pinned: bool) -> McpToolCatalogEntry {
        McpToolCatalogEntry {
            server_id: "approved-server".into(),
            tool_name: name.into(),
            description: description.into(),
            tags: Vec::new(),
            pinned,
        }
    }

    #[test]
    fn approved_catalog_at_ten_tools_passes_through_in_full() {
        let catalog: Vec<_> = (0..DEFAULT_MCP_ROUTER_THRESHOLD)
            .rev()
            .map(|index| tool(&format!("tool_{index:02}"), "unrelated", false))
            .collect();

        let decision = AgentConfigService::route_approved_mcp_tools("no match", &catalog);

        assert_eq!(decision.mode, McpRoutingMode::DirectPassThrough);
        assert_eq!(decision.total_catalog_tools, DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(decision.active_tools.len(), DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(decision.deferred_count, 0);
    }

    #[test]
    fn larger_approved_catalog_keeps_pins_then_only_positive_task_matches() {
        let mut catalog = vec![
            tool("always_on", "fixed for every task", true),
            tool("search_papers", "find research papers", false),
        ];
        catalog.extend(
            (0..10).map(|index| tool(&format!("weather_{index:02}"), "weather forecast", false)),
        );

        let decision = AgentConfigService::route_approved_mcp_tools("search", &catalog);

        assert_eq!(decision.mode, McpRoutingMode::OnDemandRouter);
        assert_eq!(decision.total_catalog_tools, 12);
        assert_eq!(
            decision
                .active_tools
                .iter()
                .map(|entry| entry.tool_name.as_str())
                .collect::<Vec<_>>(),
            ["always_on", "search_papers"]
        );
        assert_eq!(decision.deferred_count, 10);
    }
}
