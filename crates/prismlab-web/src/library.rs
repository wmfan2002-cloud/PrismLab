//! The on-demand library as this service offers it to Agents: the Skills
//! shipped with PrismLab plus the Skills the user saved, and the saved MCP
//! definitions the user allowed. `prismlab_collaboration::library` ranks and
//! routes these entries; this module only supplies them and their content.

use std::path::Path;

use prismlab_collaboration::{CollaborationError as E, LibraryEntry, SkillText};
use prismlab_domain::{McpRoutingMode, McpToolCatalogEntry};
use prismlab_host::{agent_config::AgentConfigService, builtin_resources::builtin_resources};

mod metadata;

/// Every entry an Agent may ask for now. An unreadable permission catalogue
/// never re-enables built-in Skills the user may have disabled.
pub(crate) fn index(service: Option<&AgentConfigService>) -> Vec<LibraryEntry> {
    checked_index(service).unwrap_or_default()
}

pub(crate) fn checked_index(service: Option<&AgentConfigService>) -> Result<Vec<LibraryEntry>, E> {
    let (saved, choices) = match service {
        Some(service) => service.on_demand_index().map_err(|_| E::Storage)?,
        None => Default::default(),
    };
    let mut entries = builtin_resources()
        .skills
        .iter()
        .filter(|skill| !choices.skills_off.contains(&skill.id))
        .map(|skill| LibraryEntry {
            id: skill.id.clone(),
            kind: "skill".into(),
            name: if skill.title == skill.name {
                skill.name.clone()
            } else {
                format!("{} · {}", skill.title, skill.name)
            },
            // The summary leads: it is what a list line shows.
            description: format!("{} {}", skill.summary, skill.description)
                .trim()
                .to_owned(),
            category: Some(skill.category.clone()),
            source: "builtin".into(),
            version: Some(env!("CARGO_PKG_VERSION").into()),
            metadata: metadata::builtin(skill),
        })
        .collect::<Vec<_>>();
    entries.extend(saved.into_iter().map(|entry| {
        let builtin_mcp = (entry.kind == "mcp")
            .then(|| {
                entry
                    .builtin_template_id
                    .as_deref()
                    .and_then(|id| builtin_resources().mcp(id))
            })
            .flatten();
        let mut metadata = prismlab_collaboration::LibraryMetadata::default();
        if let Some(template) = builtin_mcp {
            metadata.data_flow = template.data_flow.clone();
            metadata.requires = template.requires.clone();
        }
        LibraryEntry {
            id: entry.resource_id,
            kind: entry.kind.into(),
            name: entry.name,
            description: entry.description,
            category: builtin_mcp.map(|template| template.category.clone()),
            source: "saved".into(),
            version: Some(entry.version.to_string()),
            metadata,
        }
    }));
    if !choices.skills_auto_routing {
        // Keep explicit selection and lab_skill reads available. The task
        // router excludes these entries from automatic selection/injection.
        for entry in &mut entries {
            if entry.kind == "skill" {
                entry.metadata.automatic = false;
            }
        }
    }
    Ok(entries)
}

/// One file of a Skill of the index. A built-in Skill is also written under
/// `root`, so that the Agent can read its references and run its scripts with
/// its own tools; a saved Skill is text only.
pub(crate) fn skill_text(
    service: Option<&AgentConfigService>,
    root: &Path,
    id: &str,
    file: Option<&str>,
) -> Result<SkillText, E> {
    let file = file.unwrap_or("SKILL.md");
    if let Some(skill) = builtin_resources().skill(id) {
        if let Some(service) = service {
            let choices = service.resource_routing().map_err(|_| E::Storage)?;
            if choices.skills_off.contains(id) {
                return Err(E::NotFound);
            }
        }
        let text = skill.text(file).ok_or(E::NotFound)?;
        return Ok(SkillText {
            name: skill.title.clone(),
            version: Some(env!("CARGO_PKG_VERSION").into()),
            file: file.into(),
            text: text.into(),
            files: skill.files.iter().map(|file| file.path.into()).collect(),
            directory: skill
                .materialize(&root.join("builtin"))
                .ok()
                .map(|path| path.display().to_string()),
            attribution: Some(format!(
                "来源：{}（{}，{}）",
                skill.source, skill.license, skill.copyright
            )),
        });
    }
    let saved = service
        .ok_or(E::NotFound)?
        .on_demand_skill(id)
        .map_err(|_| E::NotFound)?;
    let wanted = file.replace('\\', "/");
    let wanted = wanted.trim_start_matches("./");
    let text = saved
        .files
        .iter()
        .find(|(path, _)| path == wanted)
        .map(|(_, text)| text.clone())
        .ok_or(E::NotFound)?;
    Ok(SkillText {
        name: saved.name,
        version: Some(saved.version.to_string()),
        file: wanted.into(),
        text,
        files: saved.files.into_iter().map(|(path, _)| path).collect(),
        directory: None,
        attribution: None,
    })
}

/// How long one bridge call waits for a server that is starting and for the
/// tool itself. Agents bound their own tool calls at about a minute.
const MCP_WAIT: std::time::Duration = std::time::Duration::from_secs(50);
/// Bytes of a tool listing that still carries every input schema.
const LISTING_WITH_SCHEMAS: usize = 24 * 1024;
/// Bytes of a tool result passed on to the Agent.
const MCP_RESULT_MAX: usize = 60 * 1024;

fn route_mcp_tool_catalog(
    _server_id: &str,
    task_query: &str,
    tools: &[prismlab_host::mcp_client::McpTool],
) -> prismlab_domain::McpRoutingDecision {
    // Listing is already scoped to one approved server; omit the shared server
    // identifier from per-tool scoring so a task mentioning the server name
    // does not promote unrelated tools on that same server.
    let catalog = tools
        .iter()
        .map(|tool| McpToolCatalogEntry {
            server_id: String::new(),
            tool_name: tool.name.clone(),
            description: tool.description.clone(),
            tags: Vec::new(),
            pinned: false,
        })
        .collect::<Vec<_>>();
    AgentConfigService::route_approved_mcp_tools(task_query, &catalog)
}

fn routing_mode_label(mode: McpRoutingMode) -> &'static str {
    match mode {
        McpRoutingMode::DirectPassThrough => "direct_pass_through",
        McpRoutingMode::OnDemandRouter => "on_demand_router",
    }
}

fn mcp_tool_listing(
    server_name: &str,
    server_id: &str,
    task_query: &str,
    tools: &[prismlab_host::mcp_client::McpTool],
) -> serde_json::Value {
    let decision = route_mcp_tool_catalog(server_id, task_query, tools);
    let active_tools = decision
        .active_tools
        .iter()
        .filter_map(|routed| tools.iter().find(|tool| tool.name == routed.tool_name))
        .collect::<Vec<_>>();
    let deferred_tool_names =
        if decision.mode == McpRoutingMode::OnDemandRouter && decision.deferred_count > 0 {
            Some(
                tools
                    .iter()
                    .filter(|tool| !active_tools.iter().any(|active| active.name == tool.name))
                    .map(|tool| tool.name.as_str())
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
    let short = |text: &str| text.chars().take(300).collect::<String>();
    let mut full = serde_json::json!({
        "server": server_name,
        "routing_mode": routing_mode_label(decision.mode),
        "total_catalog_tools": decision.total_catalog_tools,
        "active_tool_count": decision.active_tools.len(),
        "deferred_tool_count": decision.deferred_count,
        "tools": active_tools.iter().map(|tool| serde_json::json!({"name": tool.name, "description": short(&tool.description), "input_schema": tool.input_schema})).collect::<Vec<_>>(),
    });
    if let Some(deferred) = &deferred_tool_names {
        full["deferred_tool_names"] = serde_json::json!(deferred);
        full["next"] = serde_json::json!(
            "Only task-relevant tools are expanded above. Call lab_mcp_tools with tool set to any deferred_tool_names entry to inspect its schema."
        );
    }
    if full.to_string().len() <= LISTING_WITH_SCHEMAS {
        return full;
    }
    let mut compact = serde_json::json!({
        "server": server_name,
        "routing_mode": routing_mode_label(decision.mode),
        "total_catalog_tools": decision.total_catalog_tools,
        "active_tool_count": decision.active_tools.len(),
        "deferred_tool_count": decision.deferred_count,
        "tools": active_tools.iter().map(|tool| serde_json::json!({"name": tool.name, "description": short(&tool.description)})).collect::<Vec<_>>(),
        "next": "The listing is long, so input schemas are left out. Call lab_mcp_tools with tool set to one name to get its schema.",
    });
    if let Some(deferred) = deferred_tool_names {
        compact["deferred_tool_names"] = serde_json::json!(deferred);
    }
    compact
}

/// Carries out a prepared MCP call with the saved definition the user allowed.
/// The answer is the text for the Agent and whether it is an error.
pub(crate) fn mcp_tool(
    hub: &prismlab_host::mcp_client::McpHub,
    service: Option<&AgentConfigService>,
    prepared: &prismlab_collaboration::McpToolPreparation,
) -> Result<(String, bool), String> {
    let launch = service
        .ok_or("资源库当前不可用。")?
        .on_demand_mcp(&prepared.server)
        .map_err(|_| "这个工具服务没有保存，或者用户没有允许按需调用它。")?;
    if prepared
        .expected_version
        .as_deref()
        .is_some_and(|expected| expected != launch.version.to_string())
    {
        return Ok(("这个 MCP 的定义已在派发后改变，本 Run 冻结的版本不可用；本次没有启动、连接或调用新版服务。".into(), true));
    }
    let Some(tool) = &prepared.tool else {
        let tools = hub
            .tools(&launch, &prepared.workspace, MCP_WAIT)
            .map_err(|failure| failure.to_string())?;
        if let Some(wanted) = prepared.arguments.as_str() {
            let tool = tools
                .iter()
                .find(|tool| tool.name == wanted)
                .ok_or_else(|| format!("这个工具服务没有名为 {wanted} 的工具。"))?;
            return Ok((
                serde_json::json!({"server": launch.name, "tool": tool.name, "description": tool.description, "input_schema": tool.input_schema}).to_string(),
                false,
            ));
        }
        return Ok((
            mcp_tool_listing(
                &launch.name,
                &launch.resource_id,
                &prepared.task_query,
                &tools,
            )
            .to_string(),
            false,
        ));
    };
    let outcome = hub
        .call(
            &launch,
            &prepared.workspace,
            tool,
            prepared.arguments.clone(),
            MCP_WAIT,
        )
        .map_err(|failure| failure.to_string())?;
    let mut text = outcome.text;
    if text.len() > MCP_RESULT_MAX {
        let mut end = MCP_RESULT_MAX;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[结果过长，已截断]");
    }
    Ok((text, outcome.is_error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str) -> prismlab_host::mcp_client::McpTool {
        prismlab_host::mcp_client::McpTool {
            name: name.into(),
            description: description.into(),
            input_schema: serde_json::json!({"type":"object","properties":{}}),
        }
    }

    #[test]
    fn ten_tool_listing_passes_through_all_tools_with_routing_metadata() {
        let tools = (0..10)
            .map(|index| tool(&format!("tool_{index}"), "unrelated"))
            .collect::<Vec<_>>();

        let listing = mcp_tool_listing("Research", "research-server", "no match", &tools);

        assert_eq!(listing["routing_mode"], "direct_pass_through");
        assert_eq!(listing["total_catalog_tools"], 10);
        assert_eq!(listing["active_tool_count"], 10);
        assert_eq!(listing["deferred_tool_count"], 0);
        assert_eq!(listing["tools"].as_array().unwrap().len(), 10);
    }

    #[test]
    fn large_tool_listing_exposes_only_task_matches_and_deferred_count() {
        let mut tools = vec![tool("search_papers", "Search academic research papers")];
        tools.extend((0..11).map(|index| tool(&format!("weather_{index}"), "Weather forecast")));

        let listing = mcp_tool_listing(
            "Research",
            "research-server",
            "search research papers",
            &tools,
        );

        assert_eq!(listing["routing_mode"], "on_demand_router");
        assert_eq!(listing["total_catalog_tools"], 12);
        assert_eq!(listing["active_tool_count"], 1);
        assert_eq!(listing["deferred_tool_count"], 11);
        assert_eq!(listing["tools"].as_array().unwrap().len(), 1);
        assert_eq!(listing["tools"][0]["name"], "search_papers");
        assert!(listing["tools"][0].get("input_schema").is_some());
        let deferred = listing["deferred_tool_names"].as_array().unwrap();
        assert_eq!(deferred.len(), 11);
        assert!(deferred.iter().any(|name| name == "weather_0"));
        assert!(listing.get("next").and_then(|v| v.as_str()).is_some());
    }

    #[test]
    fn large_tool_listing_without_query_exposes_deferred_index_for_discovery() {
        let tools = (0..12)
            .map(|index| tool(&format!("tool_{index}"), "General helper"))
            .collect::<Vec<_>>();

        let listing = mcp_tool_listing("Research", "research-server", "", &tools);

        assert_eq!(listing["routing_mode"], "on_demand_router");
        assert_eq!(listing["total_catalog_tools"], 12);
        assert_eq!(listing["active_tool_count"], 0);
        assert_eq!(listing["deferred_tool_count"], 12);
        assert_eq!(listing["tools"].as_array().unwrap().len(), 0);
        let deferred = listing["deferred_tool_names"].as_array().unwrap();
        assert_eq!(deferred.len(), 12);
        assert_eq!(deferred[0], "tool_0");
        assert!(listing["next"].as_str().unwrap().contains("lab_mcp_tools"));
    }
}
