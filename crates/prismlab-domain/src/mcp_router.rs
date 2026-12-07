//! Deterministic selection from an already approved MCP tool catalog.
//!
//! Small catalogs pass through in full. Larger catalogs retain every explicit
//! pin and offer only relevant tools within the remaining active-tool budget.
//! Connection, authorization and serialization stay with the caller.

use std::collections::BTreeSet;

pub const DEFAULT_MCP_ROUTER_THRESHOLD: usize = 10;

/// One approved tool. Ordering is by identity, then metadata for duplicate IDs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct McpToolCatalogEntry {
    pub server_id: String,
    pub tool_name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub pinned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpRoutingMode {
    DirectPassThrough,
    OnDemandRouter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRoutingDecision {
    pub mode: McpRoutingMode,
    pub total_catalog_tools: usize,
    pub active_tools: Vec<McpToolCatalogEntry>,
    pub deferred_count: usize,
    /// Unique, sorted ASCII words/identifiers and CJK unigrams/bigrams.
    pub query_terms: Vec<String>,
}

/// Route an approved catalog without making any MCP connections.
///
/// At or below `threshold`, all tools pass through in identity order regardless
/// of `max_active`. Above it, pins come first in identity order and consume the
/// active budget; pins are preserved even when they exceed `max_active`.
/// Remaining slots contain only positive matches, ranked by descending score,
/// server ID, then tool name. Metadata breaks otherwise identical identity ties.
pub fn route_mcp_tools(
    catalog: &[McpToolCatalogEntry],
    task_query: &str,
    max_active: usize,
    threshold: usize,
) -> McpRoutingDecision {
    let query_terms: Vec<_> = terms(task_query).into_iter().collect();
    if catalog.len() <= threshold {
        let mut active_tools = catalog.to_vec();
        active_tools.sort();
        return McpRoutingDecision {
            mode: McpRoutingMode::DirectPassThrough,
            total_catalog_tools: catalog.len(),
            active_tools,
            deferred_count: 0,
            query_terms,
        };
    }

    let mut active_tools: Vec<_> = catalog.iter().filter(|tool| tool.pinned).cloned().collect();
    active_tools.sort();
    let slots = max_active.saturating_sub(active_tools.len());
    if slots > 0 && !query_terms.is_empty() {
        let mut ranked: Vec<_> = catalog
            .iter()
            .filter(|tool| !tool.pinned)
            .filter_map(|tool| {
                let score = relevance(tool, &query_terms);
                (score > 0).then_some((score, tool))
            })
            .collect();
        ranked.sort_by(|(left_score, left), (right_score, right)| {
            right_score.cmp(left_score).then_with(|| left.cmp(right))
        });
        active_tools.extend(ranked.into_iter().take(slots).map(|(_, tool)| tool.clone()));
    }
    McpRoutingDecision {
        mode: McpRoutingMode::OnDemandRouter,
        total_catalog_tools: catalog.len(),
        deferred_count: catalog.len() - active_tools.len(),
        active_tools,
        query_terms,
    }
}

fn relevance(tool: &McpToolCatalogEntry, query: &[String]) -> usize {
    let name = tool.tool_name.to_ascii_lowercase();
    let name_terms = terms(&tool.tool_name);
    let mut catalog_terms = terms(&tool.server_id);
    for tag in &tool.tags {
        catalog_terms.extend(terms(tag));
    }
    let description_terms = terms(&tool.description);
    query.iter().fold(0_usize, |score, term| {
        // Use only the strongest field per distinct term: repeated description
        // text cannot outweigh the same term in a name, server or tag.
        let weight = if *term == name {
            16
        } else if name_terms.contains(term) {
            8
        } else if catalog_terms.contains(term) {
            4
        } else if description_terms.contains(term) {
            1
        } else {
            0
        };
        let phrase_weight = if term.chars().count() == 2 && term.chars().all(cjk) {
            2
        } else {
            1
        };
        score.saturating_add(weight * phrase_weight)
    })
}

fn terms(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut ascii = String::new();
    let mut previous_cjk = None;
    for character in text.chars().chain([' ']) {
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '-') {
            ascii.push(character.to_ascii_lowercase());
        } else if !ascii.is_empty() {
            let identifier = ascii.trim_matches(['_', '-']);
            if !identifier.is_empty() {
                found.insert(identifier.to_owned());
                found.extend(
                    identifier
                        .split(['_', '-'])
                        .filter(|word| !word.is_empty())
                        .map(str::to_owned),
                );
            }
            ascii.clear();
        }
        if cjk(character) {
            found.insert(character.to_string());
            if let Some(previous) = previous_cjk {
                found.insert(format!("{previous}{character}"));
            }
            previous_cjk = Some(character);
        } else {
            previous_cjk = None;
        }
    }
    found
}

fn cjk(character: char) -> bool {
    matches!(
        character,
        '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{2fa1f}'
            | '\u{30000}'..='\u{323af}'
            | '\u{3040}'..='\u{30ff}'
            | '\u{31f0}'..='\u{31ff}'
            | '\u{ac00}'..='\u{d7af}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(server: &str, name: &str, description: &str) -> McpToolCatalogEntry {
        McpToolCatalogEntry {
            server_id: server.into(),
            tool_name: name.into(),
            description: description.into(),
            tags: Vec::new(),
            pinned: false,
        }
    }

    fn large_catalog(mut entries: Vec<McpToolCatalogEntry>) -> Vec<McpToolCatalogEntry> {
        while entries.len() <= DEFAULT_MCP_ROUTER_THRESHOLD {
            entries.push(tool(
                "unrelated",
                &format!("other_{}", entries.len()),
                "weather forecast",
            ));
        }
        entries
    }

    fn names(decision: &McpRoutingDecision) -> Vec<&str> {
        decision
            .active_tools
            .iter()
            .map(|entry| entry.tool_name.as_str())
            .collect()
    }

    #[test]
    fn empty_and_at_threshold_catalogs_pass_through_even_without_a_budget() {
        for size in 0..=DEFAULT_MCP_ROUTER_THRESHOLD {
            let catalog: Vec<_> = (0..size)
                .rev()
                .map(|index| tool("server", &format!("tool_{index:02}"), ""))
                .collect();
            let decision = route_mcp_tools(&catalog, "unmatched", 0, DEFAULT_MCP_ROUTER_THRESHOLD);
            let mut expected = catalog.clone();
            expected.sort();
            assert_eq!(decision.mode, McpRoutingMode::DirectPassThrough);
            assert_eq!(decision.active_tools, expected);
            assert_eq!(decision.total_catalog_tools, size);
            assert_eq!(decision.deferred_count, 0);
        }
    }

    #[test]
    fn switches_to_on_demand_above_ten_and_honors_custom_thresholds() {
        let catalog = large_catalog(vec![tool("docs", "search", "")]);
        let decision = route_mcp_tools(&catalog, "search", 3, DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(decision.mode, McpRoutingMode::OnDemandRouter);
        assert_eq!(decision.total_catalog_tools, 11);
        assert_eq!(names(&decision), ["search"]);
        assert_eq!(decision.deferred_count, 10);
        assert_eq!(
            route_mcp_tools(&catalog, "search", 0, 11).mode,
            McpRoutingMode::DirectPassThrough
        );
        assert_eq!(
            route_mcp_tools(&catalog[..1], "search", 1, 0).mode,
            McpRoutingMode::OnDemandRouter
        );
    }

    #[test]
    fn preserves_all_pins_first_even_when_they_exceed_the_active_budget() {
        let mut first = tool("z-server", "z_pin", "unrelated");
        first.pinned = true;
        let mut second = tool("a-server", "a_pin", "unrelated");
        second.pinned = true;
        let catalog = large_catalog(vec![first, tool("a", "search", ""), second]);
        for max_active in [0, 1, 2] {
            let decision =
                route_mcp_tools(&catalog, "search", max_active, DEFAULT_MCP_ROUTER_THRESHOLD);
            assert_eq!(names(&decision), ["a_pin", "z_pin"]);
            assert_eq!(decision.deferred_count, catalog.len() - 2);
        }
        let decision = route_mcp_tools(&catalog, "search", 3, DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(names(&decision), ["a_pin", "z_pin", "search"]);
        assert_eq!(decision.deferred_count, catalog.len() - 3);
    }

    #[test]
    fn weights_exact_names_above_servers_tags_and_descriptions() {
        let mut tagged = tool("b-tags", "lookup", "");
        tagged.tags = vec!["SEARCH".into()];
        let catalog = large_catalog(vec![
            tool("z-name", "search", ""),
            tool("search", "server_match", ""),
            tagged,
            tool("a-description", "description_match", "search search SEARCH"),
        ]);
        let decision = route_mcp_tools(&catalog, "Search search", 8, DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(
            names(&decision),
            ["search", "lookup", "server_match", "description_match"]
        );
        assert_eq!(decision.query_terms, ["search"]);
        assert_eq!(decision.deferred_count, catalog.len() - 4);
    }

    #[test]
    fn matches_ascii_identifier_components_and_whole_tool_names() {
        let catalog = large_catalog(vec![
            tool("files", "read_file", ""),
            tool("other", "read", "file"),
        ]);
        for query in ["READ_FILE", "read file"] {
            let decision = route_mcp_tools(&catalog, query, 2, DEFAULT_MCP_ROUTER_THRESHOLD);
            assert!(names(&decision).contains(&"read_file"));
        }
        assert_eq!(
            names(&route_mcp_tools(
                &catalog,
                "READ_FILE",
                1,
                DEFAULT_MCP_ROUTER_THRESHOLD
            )),
            ["read_file"]
        );
    }

    #[test]
    fn ranks_relevant_chinese_and_ascii_tools_together() {
        let mut chinese = tool("papers", "lookup", "");
        chinese.tags = vec!["论文检索".into()];
        let catalog = large_catalog(vec![
            tool("code", "rust", ""),
            chinese,
            tool("bibliography", "describe", "论文"),
        ]);
        let decision = route_mcp_tools(&catalog, "Rust 论文", 8, DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(names(&decision), ["rust", "lookup", "describe"]);
        assert!(decision.query_terms.contains(&"rust".into()));
        assert!(decision.query_terms.contains(&"论文".into()));
        assert!(decision.query_terms.contains(&"论".into()));
        assert!(decision.query_terms.contains(&"文".into()));
        assert_eq!(decision.deferred_count, catalog.len() - 3);
    }

    #[test]
    fn matches_single_cjk_characters_and_prefers_adjacent_bigrams() {
        let catalog = large_catalog(vec![
            tool("a-separated", "separated", "文，档"),
            tool("z-adjacent", "adjacent", "文档"),
        ]);
        let decision = route_mcp_tools(&catalog, "文档", 1, DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(names(&decision), ["adjacent"]);
        let single = route_mcp_tools(&catalog, "文", 8, DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(single.active_tools.len(), 2);
        assert_eq!(single.query_terms, ["文"]);
        assert!(!terms("文，档").contains("文档"));
    }

    #[test]
    fn never_pads_with_irrelevant_tools() {
        let catalog = large_catalog(vec![
            tool("papers", "search", ""),
            tool("docs", "lookup", "search"),
        ]);
        let decision = route_mcp_tools(&catalog, "search", 100, DEFAULT_MCP_ROUTER_THRESHOLD);
        assert_eq!(decision.active_tools.len(), 2);
        assert_eq!(decision.deferred_count, catalog.len() - 2);
        for query in ["", " \n\t ", "...", "nonexistent"] {
            let decision = route_mcp_tools(&catalog, query, 100, DEFAULT_MCP_ROUTER_THRESHOLD);
            assert!(decision.active_tools.is_empty(), "{query:?}");
            assert_eq!(decision.deferred_count, catalog.len());
        }
    }

    #[test]
    fn respects_the_nonpinned_active_budget() {
        let catalog = large_catalog(vec![tool("one", "search", ""), tool("two", "search", "")]);
        for limit in 0..=2 {
            let decision = route_mcp_tools(&catalog, "search", limit, DEFAULT_MCP_ROUTER_THRESHOLD);
            assert_eq!(decision.active_tools.len(), limit);
            assert_eq!(decision.deferred_count, catalog.len() - limit);
        }
    }

    #[test]
    fn tie_breaking_is_independent_of_catalog_order() {
        let mut catalog = large_catalog(vec![
            tool("z-server", "a-tool", "search"),
            tool("a-server", "z-tool", "search"),
            tool("a-server", "a-tool", "search"),
        ]);
        let expected = route_mcp_tools(&catalog, "search", 3, DEFAULT_MCP_ROUTER_THRESHOLD);
        let identities: Vec<_> = expected
            .active_tools
            .iter()
            .map(|entry| (entry.server_id.as_str(), entry.tool_name.as_str()))
            .collect();
        assert_eq!(
            identities,
            [
                ("a-server", "a-tool"),
                ("a-server", "z-tool"),
                ("z-server", "a-tool")
            ]
        );
        for _ in 0..catalog.len() {
            catalog.rotate_left(1);
            assert_eq!(
                route_mcp_tools(&catalog, "search", 3, DEFAULT_MCP_ROUTER_THRESHOLD),
                expected
            );
        }
        catalog.reverse();
        assert_eq!(
            route_mcp_tools(&catalog, "search", 3, DEFAULT_MCP_ROUTER_THRESHOLD),
            expected
        );
    }

    #[test]
    fn metadata_ties_and_direct_mode_have_a_total_deterministic_order() {
        let mut catalog = large_catalog(vec![
            tool("same", "search", "z-description"),
            tool("same", "search", "a-description"),
        ]);
        for threshold in [0, catalog.len()] {
            let expected = route_mcp_tools(&catalog, "search", 1, threshold);
            catalog.reverse();
            assert_eq!(route_mcp_tools(&catalog, "search", 1, threshold), expected);
        }
    }
}
