//! Accessibility tree pruning and generation-scoped element references (`r{gen}-{idx}`).
//!
//! Parses CDP `Accessibility.getFullAXTree` responses into compact, priority-pruned
//! interactive and structural elements with strict generation-scoped ref resolution
//! so stale refs from previous snapshots/navigations are rejected with clear guidance.

use std::{
    collections::{HashMap, HashSet},
    fmt,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::policy::truncate_chars;

pub(crate) const DEFAULT_MAX_ELEMENTS: usize = 200;
pub(crate) const MAX_ALLOWED_ELEMENTS: usize = 500;
pub(crate) const MAX_AX_DEPTH: usize = 12;
const MAX_NAME_CHARS: usize = 200;
const MAX_VALUE_CHARS: usize = 160;
const MAX_DESC_CHARS: usize = 160;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AxElement {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    pub role: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub depth: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_dom_node_id: Option<i64>,
}

#[derive(Debug, Clone)]
pub(crate) struct AxRefTarget {
    pub backend_dom_node_id: i64,
    pub role: String,
    pub name: String,
    pub is_password: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct PrunedAxTree {
    pub generation: u64,
    pub total_nodes: usize,
    pub elements: Vec<AxElement>,
    pub refs: HashMap<String, AxRefTarget>,
    pub compact_tree: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AxRefError {
    InvalidFormat(String),
    StaleGeneration {
        ref_id: String,
        ref_gen: u64,
        current_gen: u64,
    },
    NotFound(String),
}

impl fmt::Display for AxRefError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFormat(ref_id) => write!(
                f,
                "Invalid element ref '{ref_id}'. Expected format 'r<gen>-<idx>' from lab_browser_snapshot."
            ),
            Self::StaleGeneration {
                ref_id,
                ref_gen,
                current_gen,
            } => write!(
                f,
                "Element ref '{ref_id}' is stale (snapshot generation {ref_gen}, current generation is {current_gen}). Call lab_browser_snapshot to obtain fresh refs."
            ),
            Self::NotFound(ref_id) => write!(
                f,
                "Element ref '{ref_id}' was not found in the current snapshot. Call lab_browser_snapshot to obtain fresh refs."
            ),
        }
    }
}

impl std::error::Error for AxRefError {}

/// Resolves a generation-scoped ref `r{gen}-{idx}` against the active snapshot map.
pub(crate) fn resolve_ref<'a>(
    ref_id: &str,
    current_generation: u64,
    refs: &'a HashMap<String, AxRefTarget>,
) -> Result<&'a AxRefTarget, AxRefError> {
    let trimmed = ref_id.trim();
    let Some(rest) = trimmed.strip_prefix('r') else {
        return Err(AxRefError::InvalidFormat(trimmed.to_owned()));
    };
    let Some((gen_str, idx_str)) = rest.split_once('-') else {
        return Err(AxRefError::InvalidFormat(trimmed.to_owned()));
    };
    let Ok(ref_gen) = gen_str.parse::<u64>() else {
        return Err(AxRefError::InvalidFormat(trimmed.to_owned()));
    };
    if idx_str.is_empty() || !idx_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AxRefError::InvalidFormat(trimmed.to_owned()));
    }
    if ref_gen != current_generation {
        return Err(AxRefError::StaleGeneration {
            ref_id: trimmed.to_owned(),
            ref_gen,
            current_gen: current_generation,
        });
    }
    refs.get(trimmed)
        .ok_or_else(|| AxRefError::NotFound(trimmed.to_owned()))
}

struct Candidate {
    order: usize,
    priority: u8,
    element: AxElement,
    is_password: bool,
}

/// Parses and prunes the result of CDP `Accessibility.getFullAXTree`.
pub(crate) fn prune_ax_tree(
    raw_tree: &Value,
    generation: u64,
    max_elements: usize,
    include_text: bool,
) -> PrunedAxTree {
    let limit = max_elements.clamp(1, MAX_ALLOWED_ELEMENTS);
    let nodes = raw_tree
        .get("nodes")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let total_nodes = nodes.len();
    if nodes.is_empty() {
        return PrunedAxTree {
            generation,
            total_nodes: 0,
            elements: Vec::new(),
            refs: HashMap::new(),
            compact_tree: String::new(),
        };
    }

    let mut by_id: HashMap<&str, &Value> = HashMap::with_capacity(nodes.len());
    let mut child_referenced: HashSet<&str> = HashSet::with_capacity(nodes.len());
    for node in nodes {
        if let Some(id) = node.get("nodeId").and_then(Value::as_str) {
            by_id.insert(id, node);
        }
        if let Some(children) = node.get("childIds").and_then(Value::as_array) {
            for child in children {
                if let Some(cid) = child.as_str() {
                    child_referenced.insert(cid);
                }
            }
        }
    }

    let mut roots: Vec<&str> = Vec::new();
    for node in nodes {
        if let Some(id) = node.get("nodeId").and_then(Value::as_str)
            && !child_referenced.contains(id)
        {
            roots.push(id);
        }
    }
    if roots.is_empty()
        && let Some(first_id) = nodes[0].get("nodeId").and_then(Value::as_str)
    {
        roots.push(first_id);
    }

    let mut visited: HashSet<&str> = HashSet::with_capacity(nodes.len());
    let mut candidates: Vec<Candidate> = Vec::new();

    for root in roots {
        collect_dfs(
            root,
            0,
            "",
            include_text,
            &by_id,
            &mut visited,
            &mut candidates,
        );
    }

    // Prioritize interactive elements (tier 0) -> landmarks/headings/images (tier 1)
    // -> text/structural content (tier 2), while preserving document order.
    let selected: Vec<Candidate> = if candidates.len() <= limit {
        candidates
    } else {
        let mut indices: Vec<usize> = (0..candidates.len()).collect();
        indices.sort_by_key(|&i| (candidates[i].priority, candidates[i].order));
        indices.truncate(limit);
        indices.sort_unstable();
        let mut chosen = Vec::with_capacity(indices.len());
        let mut take_set = vec![false; candidates.len()];
        for idx in indices {
            take_set[idx] = true;
        }
        for (idx, candidate) in candidates.into_iter().enumerate() {
            if take_set[idx] {
                chosen.push(candidate);
            }
        }
        chosen
    };

    let mut elements = Vec::with_capacity(selected.len());
    let mut refs = HashMap::new();
    let mut ref_counter = 0usize;

    for mut cand in selected {
        if let Some(backend_id) = cand.element.backend_dom_node_id {
            ref_counter += 1;
            let ref_id = format!("r{generation}-{ref_counter}");
            refs.insert(
                ref_id.clone(),
                AxRefTarget {
                    backend_dom_node_id: backend_id,
                    role: cand.element.role.clone(),
                    name: cand.element.name.clone(),
                    is_password: cand.is_password,
                },
            );
            cand.element.r#ref = Some(ref_id);
        }
        elements.push(cand.element);
    }

    let compact_tree = format_compact_tree(&elements);
    PrunedAxTree {
        generation,
        total_nodes,
        elements,
        refs,
        compact_tree,
    }
}

fn collect_dfs<'a>(
    node_id: &'a str,
    depth: usize,
    parent_name: &str,
    include_text: bool,
    by_id: &HashMap<&'a str, &'a Value>,
    visited: &mut HashSet<&'a str>,
    out: &mut Vec<Candidate>,
) {
    if depth > MAX_AX_DEPTH || !visited.insert(node_id) {
        return;
    }
    let Some(node) = by_id.get(node_id).copied() else {
        return;
    };

    let ignored = node
        .get("ignored")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let role = extract_ax_string(node.get("role")).unwrap_or_default();
    let raw_name = extract_ax_string(node.get("name")).unwrap_or_default();
    let trimmed_name = raw_name.trim();

    let mut next_parent_name = parent_name;
    let mut emitted_depth_step = 0usize;

    if !ignored && !role.is_empty() {
        let priority = classify_role(&role, trimmed_name, parent_name, include_text);
        if let Some(priority) = priority {
            let backend_dom_node_id = node.get("backendDOMNodeId").and_then(Value::as_i64);
            let (states, level, is_password) = extract_properties(node, &role, trimmed_name);
            let value = extract_ax_value(node.get("value")).map(|val| {
                if is_password {
                    "[redacted]".to_owned()
                } else {
                    truncate_chars(val.trim(), MAX_VALUE_CHARS)
                }
            });
            let description = extract_ax_string(node.get("description"))
                .map(|s| truncate_chars(s.trim(), MAX_DESC_CHARS))
                .filter(|s| !s.is_empty());

            let name = truncate_chars(trimmed_name, MAX_NAME_CHARS);
            let order = out.len();
            out.push(Candidate {
                order,
                priority,
                element: AxElement {
                    r#ref: None,
                    role: role.clone(),
                    name,
                    value,
                    description,
                    depth,
                    states,
                    level,
                    backend_dom_node_id,
                },
                is_password,
            });
            if !trimmed_name.is_empty() {
                next_parent_name = trimmed_name;
            }
            emitted_depth_step = 1;
        }
    }

    if let Some(children) = node.get("childIds").and_then(Value::as_array) {
        let child_depth = depth + emitted_depth_step;
        for child in children {
            if let Some(cid) = child.as_str() {
                collect_dfs(
                    cid,
                    child_depth,
                    next_parent_name,
                    include_text,
                    by_id,
                    visited,
                    out,
                );
            }
        }
    }
}

fn classify_role(role: &str, name: &str, parent_name: &str, include_text: bool) -> Option<u8> {
    let lower = role.to_ascii_lowercase();
    match lower.as_str() {
        // Tier 0: primary interactive controls
        "button" | "link" | "textbox" | "searchbox" | "combobox" | "checkbox" | "radio"
        | "switch" | "tab" | "menuitem" | "menuitemcheckbox" | "menuitemradio" | "option"
        | "slider" | "spinbutton" | "listbox" | "treeitem" | "textarea" | "select" => Some(0),

        // Tier 1: headings, dialogs, alerts, images, landmarks
        "heading" | "dialog" | "alertdialog" | "alert" | "status" => Some(1),
        "img" | "image" | "figure" if !name.is_empty() => Some(1),
        "navigation" | "main" | "form" | "search" | "region" | "banner" | "complementary"
            if !name.is_empty() =>
        {
            Some(1)
        }
        "columnheader" | "rowheader" | "gridcell" | "cell" if !name.is_empty() => Some(1),

        // Tier 2: readable text content (deduplicated against parent accessible name)
        "statictext" | "paragraph" | "listitem" | "article" | "blockquote" | "code"
            if include_text && !name.is_empty() && name != parent_name =>
        {
            Some(2)
        }
        _ => None,
    }
}

fn extract_properties(node: &Value, role: &str, name: &str) -> (Vec<String>, Option<i64>, bool) {
    let mut states = Vec::new();
    let mut level = None;
    let mut is_password = role.to_ascii_lowercase().contains("password");

    if let Some(props) = node.get("properties").and_then(Value::as_array) {
        for prop in props {
            let Some(prop_name) = prop.get("name").and_then(Value::as_str) else {
                continue;
            };
            let prop_val = prop.get("value").and_then(|v| v.get("value"));
            match prop_name {
                "disabled" if prop_val.and_then(Value::as_bool) == Some(true) => {
                    states.push("disabled".to_owned());
                }
                "focused" if prop_val.and_then(Value::as_bool) == Some(true) => {
                    states.push("focused".to_owned());
                }
                "required" if prop_val.and_then(Value::as_bool) == Some(true) => {
                    states.push("required".to_owned());
                }
                "readonly" if prop_val.and_then(Value::as_bool) == Some(true) => {
                    states.push("readonly".to_owned());
                }
                "selected" if prop_val.and_then(Value::as_bool) == Some(true) => {
                    states.push("selected".to_owned());
                }
                "modal" if prop_val.and_then(Value::as_bool) == Some(true) => {
                    states.push("modal".to_owned());
                }
                "multiline" if prop_val.and_then(Value::as_bool) == Some(true) => {
                    states.push("multiline".to_owned());
                }
                "checked" => {
                    if let Some(s) = prop_val.and_then(Value::as_str) {
                        if s == "true" || s == "mixed" {
                            states.push(format!("checked={s}"));
                        }
                    } else if prop_val.and_then(Value::as_bool) == Some(true) {
                        states.push("checked".to_owned());
                    }
                }
                "expanded" => {
                    if let Some(b) = prop_val.and_then(Value::as_bool) {
                        states.push(if b {
                            "expanded".to_owned()
                        } else {
                            "collapsed".to_owned()
                        });
                    }
                }
                "pressed" => {
                    if let Some(s) = prop_val.and_then(Value::as_str)
                        && (s == "true" || s == "mixed")
                    {
                        states.push(format!("pressed={s}"));
                    }
                }
                "invalid" => {
                    if let Some(s) = prop_val.and_then(Value::as_str)
                        && s != "false"
                    {
                        states.push(format!("invalid={s}"));
                    }
                }
                "level" => {
                    level = prop_val.and_then(Value::as_i64);
                }
                "isPassword" if prop_val.and_then(Value::as_bool) == Some(true) => {
                    is_password = true;
                }
                "inputType" if prop_val.and_then(Value::as_str) == Some("password") => {
                    is_password = true;
                }
                _ => {}
            }
        }
    }

    if !is_password && role.eq_ignore_ascii_case("textbox") {
        let lower_name = name.to_ascii_lowercase();
        if lower_name.contains("password") || name.contains("密码") {
            is_password = true;
        }
    }

    (states, level, is_password)
}

fn extract_ax_string(field: Option<&Value>) -> Option<String> {
    let val = field?.get("value")?;
    val.as_str().map(ToOwned::to_owned)
}

fn extract_ax_value(field: Option<&Value>) -> Option<String> {
    let val = field?.get("value")?;
    match val {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub(crate) fn format_compact_tree(elements: &[AxElement]) -> String {
    let mut lines = Vec::with_capacity(elements.len());
    for el in elements {
        let indent = "  ".repeat(el.depth.min(8));
        let mut line = String::new();
        line.push_str(&indent);
        if let Some(ref_id) = &el.r#ref {
            line.push('[');
            line.push_str(ref_id);
            line.push_str("] ");
        }
        line.push_str(&el.role);
        if let Some(level) = el.level {
            line.push_str(&format!("[level={level}]"));
        }
        if !el.name.is_empty() {
            line.push_str(" \"");
            line.push_str(&el.name.replace('"', "\\\""));
            line.push('"');
        }
        if let Some(val) = &el.value {
            line.push_str(" value=\"");
            line.push_str(&val.replace('"', "\\\""));
            line.push('"');
        }
        if !el.states.is_empty() {
            line.push_str(" (");
            line.push_str(&el.states.join(", "));
            line.push(')');
        }
        lines.push(line);
    }
    lines.join("\n")
}
