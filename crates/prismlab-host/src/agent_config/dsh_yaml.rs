//! Lossless line-surgical YAML reader and editor for DeepSeek Harness (`dsh`).
//!
//! DSH stores custom model providers and default selection in
//! `$DSH_HOME/profiles/acp/cordis.patch.yml` (a top-level YAML sequence of
//! Cordis loader patch entries) and API keys in `$DSH_HOME/.credentials.yaml`
//! (`version: 1`, `refs: { ... }`, `records: { ... }`).
//!
//! Only explicitly targeted keys (`llm-pi-ai.config.providers.<route>`,
//! `agent-default-model.config.{provider,model}`, and `.credentials.yaml`
//! `refs.<KEY>`) are modified. Comments, sibling providers, unrelated patch
//! entries (including `!!js` expressions), other credential refs, and the
//! entire `records:` section remain byte-for-byte intact.

use serde_json::{Map, Value};

use super::{
    AgentConfigError,
    native_edit::{EditedDocument, FieldEdit, FieldPath, FieldValue},
};

const MAX_YAML_BYTES: usize = 4 * 1024 * 1024;
const MAX_YAML_LINES: usize = 65_536;

#[derive(Debug, Clone)]
struct LineBlock {
    start: usize,
    end: usize,
}

#[derive(Debug, Clone)]
struct PatchEntry {
    start: usize,
    end: usize,
    id: Option<String>,
}

fn split_wrapper(source: &str) -> (bool, bool, String) {
    let bom = source.starts_with('\u{feff}');
    let stripped = source.strip_prefix('\u{feff}').unwrap_or(source);
    let crlf = stripped.contains("\r\n") && !stripped.replace("\r\n", "").contains('\n');
    let body = if crlf {
        stripped.replace("\r\n", "\n")
    } else {
        stripped.to_owned()
    };
    (bom, crlf, body)
}

fn wrap_output(body: String, bom: bool, crlf: bool) -> String {
    let body = if crlf {
        body.replace('\n', "\r\n")
    } else {
        body
    };
    if bom { format!("\u{feff}{body}") } else { body }
}

fn raw_lines(body: &str) -> Vec<String> {
    if body.is_empty() {
        return Vec::new();
    }
    body.lines().map(str::to_owned).collect()
}

fn join_lines(lines: &[String]) -> String {
    if lines.is_empty() {
        String::new()
    } else {
        let mut out = lines.join("\n");
        out.push('\n');
        out
    }
}

fn uncomment(line: &str) -> Result<&str, AgentConfigError> {
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote == Some('"') && ch == '\\' {
            escaped = true;
            continue;
        }
        if Some(ch) == quote {
            quote = None;
        } else if quote.is_none() && matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if quote.is_none()
            && ch == '#'
            && (index == 0 || line.as_bytes()[index - 1].is_ascii_whitespace())
        {
            return Ok(&line[..index]);
        }
    }
    if quote.is_some() {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    Ok(line)
}

fn line_has_comment(line: &str) -> bool {
    uncomment(line).is_ok_and(|clean| clean.len() < line.len())
}

fn indent_of(line: &str) -> Result<usize, AgentConfigError> {
    if line.starts_with('\t') {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    let spaces = line.len() - line.trim_start_matches(' ').len();
    if line[spaces..].starts_with('\t') {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    Ok(spaces)
}

fn is_blank_or_comment(line: &str) -> Result<bool, AgentConfigError> {
    let clean = uncomment(line)?.trim();
    Ok(clean.is_empty() || clean == "---" || clean == "...")
}

fn split_flow(value: &str, delimiter: char) -> Option<Vec<&str>> {
    let mut quote = None;
    let mut escaped = false;
    let mut depth = 0u32;
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote == Some('"') && ch == '\\' {
            escaped = true;
            continue;
        }
        if Some(ch) == quote {
            quote = None;
            continue;
        }
        if quote.is_some() {
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '[' | '{' => depth = depth.checked_add(1)?,
            ']' | '}' => depth = depth.checked_sub(1)?,
            _ if ch == delimiter && depth == 0 => {
                parts.push(value[start..index].trim());
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    if quote.is_some() || depth != 0 {
        return None;
    }
    parts.push(value[start..].trim());
    Some(parts)
}

fn parse_key_value_str(text: &str) -> Option<(String, &str)> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut quote = None;
    let mut escaped = false;
    let mut colon_index = None;
    for (index, ch) in trimmed.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if quote == Some('"') && ch == '\\' {
            escaped = true;
            continue;
        }
        if Some(ch) == quote {
            quote = None;
            continue;
        }
        if quote.is_none() {
            if matches!(ch, '\'' | '"') {
                if index == 0 {
                    quote = Some(ch);
                }
                continue;
            }
            if ch == ':' {
                let next = trimmed[index + 1..].chars().next();
                if next.is_none() || next.is_some_and(|c| c.is_ascii_whitespace()) {
                    colon_index = Some(index);
                    break;
                }
            }
        }
    }
    let colon = colon_index?;
    let raw_key = trimmed[..colon].trim();
    let key = parse_scalar_string(raw_key)?;
    if key.is_empty() {
        return None;
    }
    let rest = trimmed[colon + 1..].trim();
    Some((key, rest))
}

fn parse_scalar_string(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if value.starts_with('"') {
        return serde_json::from_str::<String>(value).ok();
    }
    if value.starts_with('\'') {
        return value
            .strip_prefix('\'')?
            .strip_suffix('\'')
            .map(|inner| inner.replace("''", "'"));
    }
    Some(value.to_owned())
}

fn parse_scalar(raw: &str, depth: usize) -> Option<Value> {
    if depth > 32 {
        return None;
    }
    let value = raw.trim();
    if value.starts_with('"') {
        return serde_json::from_str::<String>(value)
            .ok()
            .map(Value::String);
    }
    if value.starts_with('\'') {
        return value
            .strip_prefix('\'')?
            .strip_suffix('\'')
            .map(|inner| Value::String(inner.replace("''", "'")));
    }
    if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        if inner.trim().is_empty() {
            return Some(Value::Array(Vec::new()));
        }
        return split_flow(inner, ',')?
            .into_iter()
            .map(|item| parse_scalar(item, depth + 1))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array);
    }
    if let Some(inner) = value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
        let mut map = Map::new();
        if !inner.trim().is_empty() {
            for entry in split_flow(inner, ',')? {
                let (key, rest) = parse_key_value_str(entry)?;
                if map.insert(key, parse_scalar(rest, depth + 1)?).is_some() {
                    return None;
                }
            }
        }
        return Some(Value::Object(map));
    }
    if value.starts_with(['&', '*', '!', '|', '>', '%', '[', '{']) {
        return None;
    }
    match value {
        "" | "null" | "Null" | "NULL" | "~" => Some(Value::Null),
        "true" | "True" | "TRUE" => Some(Value::Bool(true)),
        "false" | "False" | "FALSE" => Some(Value::Bool(false)),
        _ => {
            if let Ok(number) = value.parse::<u64>() {
                Some(Value::from(number))
            } else if let Ok(number) = value.parse::<i64>() {
                Some(Value::from(number))
            } else {
                Some(Value::String(value.to_owned()))
            }
        }
    }
}

fn parse_yaml_lines(slice: &[String]) -> Option<Value> {
    let mut lines = Vec::new();
    for raw in slice {
        if raw.starts_with('\t') {
            return None;
        }
        let clean = uncomment(raw).ok()?;
        let text = clean.trim();
        if text.is_empty() || text == "---" || text == "..." {
            continue;
        }
        let indent = clean.len() - clean.trim_start_matches(' ').len();
        lines.push((indent, text));
    }
    if lines.is_empty() {
        return Some(Value::Object(Map::new()));
    }
    let mut index = 0;
    let value = parse_block(&lines, &mut index, lines[0].0, 0)?;
    (index == lines.len()).then_some(value)
}

fn parse_field(
    lines: &[(usize, &str)],
    index: &mut usize,
    indent: usize,
    depth: usize,
    text: &str,
) -> Option<(String, Value)> {
    let (key, rest) = parse_key_value_str(text)?;
    let value = if rest.is_empty() && lines.get(*index).is_some_and(|line| line.0 > indent) {
        parse_block(lines, index, lines[*index].0, depth + 1)?
    } else {
        parse_scalar(rest, depth + 1)?
    };
    Some((key, value))
}

fn parse_block(
    lines: &[(usize, &str)],
    index: &mut usize,
    indent: usize,
    depth: usize,
) -> Option<Value> {
    if depth > 32 {
        return None;
    }
    if lines.get(*index)?.1.starts_with("- ") || lines[*index].1 == "-" {
        let mut list = Vec::new();
        while let Some(&(level, text)) = lines.get(*index) {
            if level < indent {
                break;
            }
            if level != indent {
                return None;
            }
            let rest = text.strip_prefix('-')?.trim_start();
            *index += 1;
            let value = if rest.is_empty() {
                parse_block(lines, index, lines.get(*index)?.0, depth + 1)?
            } else if parse_key_value_str(rest).is_some()
                && !rest.starts_with(['[', '{', '"', '\''])
            {
                let mut map = Map::new();
                let item_indent = indent + 2;
                let (key, value) = parse_field(lines, index, item_indent, depth + 1, rest)?;
                map.insert(key, value);
                if lines.get(*index).is_some_and(|line| line.0 > indent) {
                    let child_indent = lines[*index].0;
                    let more = parse_block(lines, index, child_indent, depth + 1)?;
                    for (key, value) in more.as_object()? {
                        if map.insert(key.clone(), value.clone()).is_some() {
                            return None;
                        }
                    }
                }
                Value::Object(map)
            } else {
                parse_scalar(rest, depth + 1)?
            };
            list.push(value);
        }
        Some(Value::Array(list))
    } else {
        let mut map = Map::new();
        while let Some(&(level, text)) = lines.get(*index) {
            if level < indent {
                break;
            }
            if level != indent {
                return None;
            }
            *index += 1;
            let (key, value) = parse_field(lines, index, indent, depth, text)?;
            if map.insert(key, value).is_some() {
                return None;
            }
        }
        Some(Value::Object(map))
    }
}

fn format_yaml_scalar(value: &Value) -> Result<String, AgentConfigError> {
    match value {
        Value::Null => Ok("null".into()),
        Value::Bool(flag) => Ok(if *flag { "true" } else { "false" }.into()),
        Value::Number(number) => Ok(number.to_string()),
        Value::String(text) => format_yaml_string(text),
        _ => Err(AgentConfigError::InvalidNativeConfiguration),
    }
}

fn format_yaml_string(text: &str) -> Result<String, AgentConfigError> {
    if text.contains('\n') || text.contains('\r') {
        return serde_json::to_string(text)
            .map_err(|_| AgentConfigError::InvalidNativeConfiguration);
    }
    let safe_plain = !text.is_empty()
        && text.trim() == text
        && !matches!(
            text,
            "null" | "Null" | "NULL" | "~" | "true" | "True" | "TRUE" | "false" | "False" | "FALSE"
        )
        && text.parse::<i64>().is_err()
        && text.parse::<u64>().is_err()
        && text.parse::<f64>().is_err()
        && !text.starts_with([
            '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%',
            '@', '`',
        ])
        && !text.contains(": ")
        && !text.contains(" #")
        && !text.ends_with(':')
        && text.chars().all(|ch| {
            !ch.is_control() && !matches!(ch, '[' | ']' | '{' | '}' | ',' | '"' | '\'' | '\\')
        });
    if safe_plain {
        Ok(text.to_owned())
    } else {
        serde_json::to_string(text).map_err(|_| AgentConfigError::InvalidNativeConfiguration)
    }
}

fn format_yaml_key(key: &str) -> Result<String, AgentConfigError> {
    let safe = !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if safe {
        Ok(key.to_owned())
    } else {
        serde_json::to_string(key).map_err(|_| AgentConfigError::InvalidNativeConfiguration)
    }
}

fn render_yaml_value(
    value: &Value,
    indent: usize,
    out: &mut Vec<String>,
) -> Result<(), AgentConfigError> {
    let pad = " ".repeat(indent);
    match value {
        Value::Object(map) => {
            if map.is_empty() {
                out.push(format!("{pad}{{}}"));
                return Ok(());
            }
            let preferred = [
                "displayName",
                "apiKeyEnv",
                "api",
                "baseURL",
                "headers",
                "models",
            ];
            let mut keys: Vec<&String> = Vec::with_capacity(map.len());
            for name in preferred {
                if let Some((key, _)) = map.get_key_value(name) {
                    keys.push(key);
                }
            }
            for key in map.keys() {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            for key in keys {
                let entry = &map[key];
                let formatted_key = format_yaml_key(key)?;
                match entry {
                    Value::Object(inner) if inner.is_empty() => {
                        out.push(format!("{pad}{formatted_key}: {{}}"));
                    }
                    Value::Array(items) if items.is_empty() => {
                        out.push(format!("{pad}{formatted_key}: []"));
                    }
                    Value::Object(_) | Value::Array(_) => {
                        out.push(format!("{pad}{formatted_key}:"));
                        render_yaml_value(entry, indent + 2, out)?;
                    }
                    _ => {
                        let scalar = format_yaml_scalar(entry)?;
                        out.push(format!("{pad}{formatted_key}: {scalar}"));
                    }
                }
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(map) if !map.is_empty() => {
                        let preferred =
                            ["id", "name", "contextWindow", "input", "reasoningEfforts"];
                        let mut keys: Vec<&String> = Vec::with_capacity(map.len());
                        for name in preferred {
                            if let Some((key, _)) = map.get_key_value(name) {
                                keys.push(key);
                            }
                        }
                        for key in map.keys() {
                            if !keys.contains(&key) {
                                keys.push(key);
                            }
                        }
                        for (idx, key) in keys.into_iter().enumerate() {
                            let entry = &map[key];
                            let formatted_key = format_yaml_key(key)?;
                            let prefix = if idx == 0 {
                                format!("{pad}- ")
                            } else {
                                format!("{pad}  ")
                            };
                            match entry {
                                Value::Object(inner) if inner.is_empty() => {
                                    out.push(format!("{prefix}{formatted_key}: {{}}"));
                                }
                                Value::Array(sub) if sub.is_empty() => {
                                    out.push(format!("{prefix}{formatted_key}: []"));
                                }
                                Value::Object(_) | Value::Array(_) => {
                                    out.push(format!("{prefix}{formatted_key}:"));
                                    render_yaml_value(entry, indent + 4, out)?;
                                }
                                _ => {
                                    let scalar = format_yaml_scalar(entry)?;
                                    out.push(format!("{prefix}{formatted_key}: {scalar}"));
                                }
                            }
                        }
                    }
                    Value::Object(_) => out.push(format!("{pad}- {{}}")),
                    Value::Array(sub) if sub.is_empty() => out.push(format!("{pad}- []")),
                    Value::Array(_) => {
                        out.push(format!("{pad}-"));
                        render_yaml_value(item, indent + 2, out)?;
                    }
                    _ => {
                        let scalar = format_yaml_scalar(item)?;
                        out.push(format!("{pad}- {scalar}"));
                    }
                }
            }
            Ok(())
        }
        _ => {
            out.push(format!("{pad}{}", format_yaml_scalar(value)?));
            Ok(())
        }
    }
}

// ============================================================================
// cordis.patch.yml (settings)
// ============================================================================

fn scan_patch_entries(
    lines: &[String],
) -> Result<(Vec<PatchEntry>, Option<usize>), AgentConfigError> {
    if lines.len() > MAX_YAML_LINES {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    let mut entries = Vec::new();
    let mut bare_empty_array: Option<usize> = None;
    let mut index = 0;
    while index < lines.len() {
        let line = &lines[index];
        let indent = indent_of(line)?;
        if is_blank_or_comment(line)? {
            index += 1;
            continue;
        }
        let clean = uncomment(line)?.trim();
        if indent != 0 {
            return Err(AgentConfigError::InvalidNativeConfiguration);
        }
        if clean == "[]" {
            if !entries.is_empty() || bare_empty_array.is_some() {
                return Err(AgentConfigError::InvalidNativeConfiguration);
            }
            bare_empty_array = Some(index);
            index += 1;
            continue;
        }
        if bare_empty_array.is_some() || (!clean.starts_with("- ") && clean != "-") {
            return Err(AgentConfigError::InvalidNativeConfiguration);
        }
        let start = index;
        let mut id = None;
        if let Some(rest) = clean.strip_prefix('-').map(str::trim)
            && let Some((key, val)) = parse_key_value_str(rest)
            && key == "id"
        {
            id = parse_scalar_string(val);
        }
        index += 1;
        let mut entry_indent: Option<usize> = None;
        while index < lines.len() {
            let next = &lines[index];
            let next_indent = indent_of(next)?;
            if is_blank_or_comment(next)? {
                index += 1;
                continue;
            }
            if next_indent == 0 {
                break;
            }
            let key_indent = *entry_indent.get_or_insert(next_indent);
            if id.is_none()
                && next_indent == key_indent
                && let Some((key, val)) = parse_key_value_str(uncomment(next)?.trim())
                && key == "id"
            {
                id = parse_scalar_string(val);
            }
            index += 1;
        }
        // Trim trailing blank/comment lines belonging before the next item.
        let mut end = index;
        while end > start + 1 && is_blank_or_comment(&lines[end - 1])? {
            end -= 1;
        }
        entries.push(PatchEntry { start, end, id });
    }
    Ok((entries, bare_empty_array))
}

fn find_mapping_child(
    lines: &[String],
    range_start: usize,
    range_end: usize,
    expected_indent: Option<usize>,
    target_key: &str,
) -> Result<Option<(usize, usize, usize, String)>, AgentConfigError> {
    let mut index = range_start;
    let mut inferred_indent = expected_indent;
    while index < range_end {
        let line = &lines[index];
        if is_blank_or_comment(line)? {
            index += 1;
            continue;
        }
        let indent = indent_of(line)?;
        let target_indent = match inferred_indent {
            Some(level) => level,
            None => {
                inferred_indent = Some(indent);
                indent
            }
        };
        if indent < target_indent {
            break;
        }
        if indent > target_indent {
            index += 1;
            continue;
        }
        let clean = uncomment(line)?.trim();
        let Some((key, rest)) = parse_key_value_str(clean) else {
            index += 1;
            continue;
        };
        let block_start = index;
        index += 1;
        while index < range_end {
            if is_blank_or_comment(&lines[index])? {
                index += 1;
                continue;
            }
            if indent_of(&lines[index])? <= target_indent {
                break;
            }
            index += 1;
        }
        let mut block_end = index;
        while block_end > block_start + 1 && is_blank_or_comment(&lines[block_end - 1])? {
            block_end -= 1;
        }
        if key == target_key {
            return Ok(Some((
                block_start,
                block_end,
                target_indent,
                rest.to_owned(),
            )));
        }
    }
    Ok(None)
}

type MappingChild = (String, usize, usize, usize, String);

fn list_mapping_children(
    lines: &[String],
    range_start: usize,
    range_end: usize,
    min_indent: usize,
) -> Result<Vec<MappingChild>, AgentConfigError> {
    let mut children = Vec::new();
    let mut index = range_start;
    let mut child_indent: Option<usize> = None;
    while index < range_end {
        if is_blank_or_comment(&lines[index])? {
            index += 1;
            continue;
        }
        let indent = indent_of(&lines[index])?;
        if indent <= min_indent {
            break;
        }
        let level = match child_indent {
            Some(level) => level,
            None => {
                child_indent = Some(indent);
                indent
            }
        };
        if indent != level {
            return Err(AgentConfigError::InvalidNativeConfiguration);
        }
        let clean = uncomment(&lines[index])?.trim();
        let Some((key, rest)) = parse_key_value_str(clean) else {
            return Err(AgentConfigError::InvalidNativeConfiguration);
        };
        let start = index;
        index += 1;
        while index < range_end {
            if is_blank_or_comment(&lines[index])? {
                index += 1;
                continue;
            }
            if indent_of(&lines[index])? <= level {
                break;
            }
            index += 1;
        }
        let mut end = index;
        while end > start + 1 && is_blank_or_comment(&lines[end - 1])? {
            end -= 1;
        }
        children.push((key, start, end, level, rest.to_owned()));
    }
    Ok(children)
}

fn entry_body_start(entry: &PatchEntry, lines: &[String]) -> Result<usize, AgentConfigError> {
    // Line `entry.start` starts with `- ` (possibly `- id: ...`); subsequent
    // keys in the entry are at indent 2 (typically starting at `entry.start + 1`).
    let _ = uncomment(&lines[entry.start])?;
    Ok(entry.start + 1)
}

fn validate_patch(text: &str) -> Result<(), AgentConfigError> {
    if text.len() > MAX_YAML_BYTES {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    let (_, _, body) = split_wrapper(text);
    let lines = raw_lines(&body);
    let (entries, _) = scan_patch_entries(&lines)?;
    for entry in &entries {
        if matches!(entry.id.as_deref(), Some("agent-default-model" | "acp")) {
            let body_start = entry_body_start(entry, &lines)?;
            if let Some((cfg_start, cfg_end, cfg_indent, cfg_rest)) =
                find_mapping_child(&lines, body_start, entry.end, None, "config")?
            {
                if !cfg_rest.is_empty() && cfg_rest != "{}" && cfg_rest != "null" && cfg_rest != "~"
                {
                    if parse_scalar(&cfg_rest, 0)
                        .is_none_or(|value| !value.is_object() && !value.is_null())
                    {
                        return Err(AgentConfigError::InvalidNativeConfiguration);
                    }
                } else {
                    let _ = list_mapping_children(&lines, cfg_start + 1, cfg_end, cfg_indent)?;
                }
            }
        } else if entry.id.as_deref() == Some("llm-pi-ai") {
            let body_start = entry_body_start(entry, &lines)?;
            if let Some((cfg_start, cfg_end, _cfg_indent, cfg_rest)) =
                find_mapping_child(&lines, body_start, entry.end, None, "config")?
            {
                if !cfg_rest.is_empty() && cfg_rest != "{}" && cfg_rest != "null" && cfg_rest != "~"
                {
                    return Err(AgentConfigError::InvalidNativeConfiguration);
                }
                if let Some((prov_start, prov_end, prov_indent, prov_rest)) =
                    find_mapping_child(&lines, cfg_start + 1, cfg_end, None, "providers")?
                {
                    if !prov_rest.is_empty()
                        && prov_rest != "{}"
                        && prov_rest != "null"
                        && prov_rest != "~"
                    {
                        return Err(AgentConfigError::InvalidNativeConfiguration);
                    }
                    let _ = list_mapping_children(&lines, prov_start + 1, prov_end, prov_indent)?;
                }
            }
        }
    }
    Ok(())
}

fn read_patch_entry_config_key(
    lines: &[String],
    entries: &[PatchEntry],
    entry_id: &str,
    key: &str,
) -> Result<Option<Value>, AgentConfigError> {
    let mut found = None;
    for entry in entries {
        if entry.id.as_deref() != Some(entry_id) {
            continue;
        }
        let body_start = entry_body_start(entry, lines)?;
        let Some((cfg_start, cfg_end, _cfg_indent, cfg_rest)) =
            find_mapping_child(lines, body_start, entry.end, None, "config")?
        else {
            continue;
        };
        if !cfg_rest.is_empty() {
            if let Some(Value::Object(map)) = parse_scalar(&cfg_rest, 0)
                && let Some(val) = map.get(key)
                && !val.is_null()
            {
                found = Some(val.clone());
            }
            continue;
        }
        if let Some((_, _, _, val_rest)) =
            find_mapping_child(lines, cfg_start + 1, cfg_end, None, key)?
            && let Some(val) = parse_scalar(&val_rest, 0)
            && !val.is_null()
        {
            found = Some(val);
        }
    }
    Ok(found)
}

fn parse_route_block(lines: &[String], start: usize, end: usize, rest: &str) -> Option<Value> {
    if !rest.is_empty() {
        return parse_scalar(rest, 0);
    }
    parse_yaml_lines(&lines[start + 1..end])
}

fn read_patch_providers(
    lines: &[String],
    entries: &[PatchEntry],
) -> Result<Option<Map<String, Value>>, AgentConfigError> {
    let mut result = Map::new();
    let mut saw_providers = false;
    for entry in entries {
        if entry.id.as_deref() != Some("llm-pi-ai") {
            continue;
        }
        // Any pre-existing `llm-pi-ai` entry establishes container ownership so
        // restore preserves an originally empty `- id: llm-pi-ai` block instead
        // of deleting it.
        saw_providers = true;
        let body_start = entry_body_start(entry, lines)?;
        let Some((cfg_start, cfg_end, _cfg_indent, _)) =
            find_mapping_child(lines, body_start, entry.end, None, "config")?
        else {
            continue;
        };
        let Some((prov_start, prov_end, prov_indent, prov_rest)) =
            find_mapping_child(lines, cfg_start + 1, cfg_end, None, "providers")?
        else {
            continue;
        };
        if prov_rest == "{}" {
            continue;
        }
        for (route, r_start, r_end, _, r_rest) in
            list_mapping_children(lines, prov_start + 1, prov_end, prov_indent)?
        {
            if let Some(value) = parse_route_block(lines, r_start, r_end, &r_rest) {
                result.insert(route, value);
            }
        }
    }
    Ok(saw_providers.then_some(result))
}

fn read_patch_route(
    lines: &[String],
    entries: &[PatchEntry],
    route_id: &str,
) -> Result<Option<Value>, AgentConfigError> {
    let mut found = None;
    for entry in entries {
        if entry.id.as_deref() != Some("llm-pi-ai") {
            continue;
        }
        let body_start = entry_body_start(entry, lines)?;
        let Some((cfg_start, cfg_end, _cfg_indent, _)) =
            find_mapping_child(lines, body_start, entry.end, None, "config")?
        else {
            continue;
        };
        let Some((prov_start, prov_end, prov_indent, _)) =
            find_mapping_child(lines, cfg_start + 1, cfg_end, None, "providers")?
        else {
            continue;
        };
        for (route, r_start, r_end, _, r_rest) in
            list_mapping_children(lines, prov_start + 1, prov_end, prov_indent)?
        {
            if route == route_id {
                let value = parse_route_block(lines, r_start, r_end, &r_rest)
                    .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
                found = Some(value);
            }
        }
    }
    Ok(found)
}

fn patch_field(
    text: Option<&str>,
    path: &[String],
) -> Result<Option<FieldValue>, AgentConfigError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let (_, _, body) = split_wrapper(text);
    let lines = raw_lines(&body);
    let (entries, _) = scan_patch_entries(&lines)?;
    match path {
        [key] if key == "acpProvider" => Ok(read_patch_entry_config_key(
            &lines, &entries, "acp", "provider",
        )?
        .map(FieldValue::plain)),
        [key] if key == "acpModel" => Ok(read_patch_entry_config_key(
            &lines, &entries, "acp", "model",
        )?
        .map(FieldValue::plain)),
        [key] if key == "defaultProvider" => {
            Ok(
                read_patch_entry_config_key(&lines, &entries, "agent-default-model", "provider")?
                    .map(FieldValue::plain),
            )
        }
        [key] if key == "defaultModel" => {
            Ok(
                read_patch_entry_config_key(&lines, &entries, "agent-default-model", "model")?
                    .map(FieldValue::plain),
            )
        }
        [key] if key == "providers" => Ok(read_patch_providers(&lines, &entries)?
            .map(|map| FieldValue::plain(Value::Object(map)))),
        [root, route] if root == "providers" => {
            Ok(read_patch_route(&lines, &entries, route)?.map(FieldValue::plain))
        }
        [root, route, rest @ ..] if root == "providers" && !rest.is_empty() => {
            let Some(mut value) = read_patch_route(&lines, &entries, route)? else {
                return Ok(None);
            };
            for part in rest {
                match value.get(part) {
                    Some(next) => value = next.clone(),
                    None => return Ok(None),
                }
            }
            Ok(Some(FieldValue::plain(value)))
        }
        _ => Ok(None),
    }
}

fn apply_entry_config_key_edit(
    lines: &mut Vec<String>,
    entry_id: &str,
    key: &str,
    value: Option<&Value>,
) -> Result<(), AgentConfigError> {
    let (entries, bare_empty) = scan_patch_entries(lines)?;
    let target_entry = entries
        .iter()
        .rev()
        .find(|entry| entry.id.as_deref() == Some(entry_id))
        .cloned();
    match (target_entry, value) {
        (Some(entry), Some(val)) => {
            let scalar = format_yaml_scalar(val)?;
            let body_start = entry_body_start(&entry, lines)?;
            if let Some((cfg_start, cfg_end, cfg_indent, cfg_rest)) =
                find_mapping_child(lines, body_start, entry.end, None, "config")?
            {
                let child_indent = if cfg_rest.is_empty() {
                    list_mapping_children(lines, cfg_start + 1, cfg_end, cfg_indent)?
                        .first()
                        .map(|(_, _, _, lvl, _)| *lvl)
                        .unwrap_or(cfg_indent + 2)
                } else {
                    cfg_indent + 2
                };
                let pad = " ".repeat(child_indent);
                if cfg_rest == "{}" || cfg_rest == "null" || cfg_rest == "~" {
                    lines[cfg_start] = format!("{}config:", " ".repeat(cfg_indent));
                    lines.insert(cfg_start + 1, format!("{pad}{key}: {scalar}"));
                } else if !cfg_rest.is_empty() {
                    let mut map = parse_scalar(&cfg_rest, 0)
                        .and_then(|v| v.as_object().cloned())
                        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
                    map.insert(key.to_owned(), val.clone());
                    let mut rendered = vec![format!("{}config:", " ".repeat(cfg_indent))];
                    render_yaml_value(&Value::Object(map), child_indent, &mut rendered)?;
                    lines.splice(cfg_start..cfg_start + 1, rendered);
                } else if let Some((k_start, k_end, k_indent, _)) =
                    find_mapping_child(lines, cfg_start + 1, cfg_end, None, key)?
                {
                    let line = format!("{}{key}: {scalar}", " ".repeat(k_indent));
                    lines.splice(k_start..k_end, [line]);
                } else {
                    lines.insert(cfg_end, format!("{pad}{key}: {scalar}"));
                }
            } else {
                let insert = vec!["  config:".to_owned(), format!("    {key}: {scalar}")];
                lines.splice(entry.end..entry.end, insert);
            }
            Ok(())
        }
        (None, Some(val)) => {
            let scalar = format_yaml_scalar(val)?;
            let block = vec![
                format!("- id: {entry_id}"),
                "  config:".to_owned(),
                format!("    {key}: {scalar}"),
            ];
            if let Some(empty_idx) = bare_empty {
                lines.splice(empty_idx..empty_idx + 1, block);
            } else {
                lines.extend(block);
            }
            Ok(())
        }
        (Some(entry), None) => {
            let body_start = entry_body_start(&entry, lines)?;
            if let Some((cfg_start, cfg_end, cfg_indent, cfg_rest)) =
                find_mapping_child(lines, body_start, entry.end, None, "config")?
            {
                if !cfg_rest.is_empty() && cfg_rest != "{}" && cfg_rest != "null" && cfg_rest != "~"
                {
                    if let Some(mut map) =
                        parse_scalar(&cfg_rest, 0).and_then(|v| v.as_object().cloned())
                    {
                        map.remove(key);
                        if map.is_empty() {
                            lines[cfg_start] = format!("{}config: {{}}", " ".repeat(cfg_indent));
                        } else {
                            let mut rendered = vec![format!("{}config:", " ".repeat(cfg_indent))];
                            render_yaml_value(&Value::Object(map), cfg_indent + 2, &mut rendered)?;
                            lines.splice(cfg_start..cfg_start + 1, rendered);
                        }
                    }
                } else if let Some((k_start, k_end, _, _)) =
                    find_mapping_child(lines, cfg_start + 1, cfg_end, None, key)?
                {
                    lines.drain(k_start..k_end);
                }
            }
            prune_empty_config_entry(lines, entry_id)?;
            Ok(())
        }
        (None, None) => Ok(()),
    }
}

fn prune_empty_config_entry(
    lines: &mut Vec<String>,
    entry_id: &str,
) -> Result<(), AgentConfigError> {
    let (entries, _) = scan_patch_entries(lines)?;
    let Some(entry) = entries
        .into_iter()
        .rev()
        .find(|entry| entry.id.as_deref() == Some(entry_id))
    else {
        return Ok(());
    };
    if lines[entry.start..entry.end]
        .iter()
        .any(|line| line_has_comment(line))
    {
        return Ok(());
    }
    let body_start = entry_body_start(&entry, lines)?;
    let children = list_mapping_children(lines, body_start, entry.end, 0)?;
    let only_config = children.iter().all(|(k, ..)| k == "config");
    if !only_config {
        return Ok(());
    }
    let config_empty = match children.first() {
        None => true,
        Some((_, cfg_start, cfg_end, cfg_indent, cfg_rest)) => {
            cfg_rest == "{}"
                || (cfg_rest.is_empty()
                    && list_mapping_children(lines, cfg_start + 1, *cfg_end, *cfg_indent)?
                        .is_empty())
        }
    };
    if config_empty {
        lines.drain(entry.start..entry.end);
    }
    Ok(())
}

fn apply_provider_edit(
    lines: &mut Vec<String>,
    route: &str,
    value: Option<&Value>,
    prune_providers: bool,
) -> Result<(), AgentConfigError> {
    let (entries, bare_empty) = scan_patch_entries(lines)?;
    // Prefer an `llm-pi-ai` entry that already defines `route`, otherwise the last `llm-pi-ai` entry.
    let mut matched_entry = None;
    for entry in entries.iter().rev() {
        if entry.id.as_deref() != Some("llm-pi-ai") {
            continue;
        }
        if matched_entry.is_none() {
            matched_entry = Some(entry.clone());
        }
        let body_start = entry_body_start(entry, lines)?;
        if let Some((cfg_start, cfg_end, _cfg_indent, _)) =
            find_mapping_child(lines, body_start, entry.end, None, "config")?
            && let Some((prov_start, prov_end, prov_indent, _)) =
                find_mapping_child(lines, cfg_start + 1, cfg_end, None, "providers")?
            && list_mapping_children(lines, prov_start + 1, prov_end, prov_indent)?
                .iter()
                .any(|(name, ..)| name == route)
        {
            matched_entry = Some(entry.clone());
            break;
        }
    }

    match (matched_entry, value) {
        (Some(entry), Some(val)) => {
            let route_key = format_yaml_key(route)?;
            let body_start = entry_body_start(&entry, lines)?;
            if let Some((cfg_start, cfg_end, cfg_indent, cfg_rest)) =
                find_mapping_child(lines, body_start, entry.end, None, "config")?
            {
                let prov_level = if cfg_rest.is_empty() {
                    list_mapping_children(lines, cfg_start + 1, cfg_end, cfg_indent)?
                        .first()
                        .map(|(_, _, _, lvl, _)| *lvl)
                        .unwrap_or(cfg_indent + 2)
                } else {
                    cfg_indent + 2
                };
                if cfg_rest == "{}" || cfg_rest == "null" || cfg_rest == "~" {
                    lines[cfg_start] = format!("{}config:", " ".repeat(cfg_indent));
                    let mut block = vec![
                        format!("{}providers:", " ".repeat(prov_level)),
                        format!("{}{route_key}:", " ".repeat(prov_level + 2)),
                    ];
                    render_yaml_value(val, prov_level + 4, &mut block)?;
                    lines.splice(cfg_start + 1..cfg_start + 1, block);
                } else if let Some((prov_start, prov_end, prov_indent, prov_rest)) =
                    find_mapping_child(lines, cfg_start + 1, cfg_end, None, "providers")?
                {
                    let children = if prov_rest == "{}" || prov_rest == "null" || prov_rest == "~" {
                        Vec::new()
                    } else {
                        list_mapping_children(lines, prov_start + 1, prov_end, prov_indent)?
                    };
                    let route_indent = children
                        .first()
                        .map(|(_, _, _, lvl, _)| *lvl)
                        .unwrap_or(prov_indent + 2);
                    let mut rendered = vec![format!("{}{route_key}:", " ".repeat(route_indent))];
                    render_yaml_value(val, route_indent + 2, &mut rendered)?;
                    if prov_rest == "{}" || prov_rest == "null" || prov_rest == "~" {
                        lines[prov_start] = format!("{}providers:", " ".repeat(prov_indent));
                        lines.splice(prov_start + 1..prov_start + 1, rendered);
                    } else if let Some((_, r_start, r_end, _, _)) =
                        children.iter().find(|(name, ..)| name == route)
                    {
                        lines.splice(*r_start..*r_end, rendered);
                    } else {
                        lines.splice(prov_end..prov_end, rendered);
                    }
                } else {
                    let mut block = vec![
                        format!("{}providers:", " ".repeat(prov_level)),
                        format!("{}{route_key}:", " ".repeat(prov_level + 2)),
                    ];
                    render_yaml_value(val, prov_level + 4, &mut block)?;
                    lines.splice(cfg_end..cfg_end, block);
                }
            } else {
                let mut block = vec![
                    "  config:".to_owned(),
                    "    providers:".to_owned(),
                    format!("      {route_key}:"),
                ];
                render_yaml_value(val, 8, &mut block)?;
                lines.splice(entry.end..entry.end, block);
            }
            Ok(())
        }
        (None, Some(val)) => {
            let route_key = format_yaml_key(route)?;
            let mut block = vec![
                "- id: llm-pi-ai".to_owned(),
                "  name: \"@deepseek-ai/dsh-llm-pi-ai\"".to_owned(),
                "  config:".to_owned(),
                "    providers:".to_owned(),
                format!("      {route_key}:"),
            ];
            render_yaml_value(val, 8, &mut block)?;
            if let Some(empty_idx) = bare_empty {
                lines.splice(empty_idx..empty_idx + 1, block);
            } else {
                lines.extend(block);
            }
            Ok(())
        }
        (Some(entry), None) => {
            let body_start = entry_body_start(&entry, lines)?;
            if let Some((cfg_start, cfg_end, _cfg_indent, _)) =
                find_mapping_child(lines, body_start, entry.end, None, "config")?
                && let Some((prov_start, prov_end, prov_indent, prov_rest)) =
                    find_mapping_child(lines, cfg_start + 1, cfg_end, None, "providers")?
                && prov_rest.is_empty()
            {
                let children = list_mapping_children(lines, prov_start + 1, prov_end, prov_indent)?;
                if let Some((_, r_start, r_end, _, _)) =
                    children.iter().find(|(name, ..)| name == route)
                {
                    let remaining = children.len().saturating_sub(1);
                    lines.drain(*r_start..*r_end);
                    if remaining == 0 {
                        if prune_providers {
                            prune_empty_llm_pi_ai_entry(lines)?;
                        } else {
                            lines[prov_start] =
                                format!("{}providers: {{}}", " ".repeat(prov_indent));
                        }
                    }
                }
            }
            Ok(())
        }
        (None, None) => Ok(()),
    }
}

fn prune_empty_llm_pi_ai_entry(lines: &mut Vec<String>) -> Result<(), AgentConfigError> {
    let (entries, _) = scan_patch_entries(lines)?;
    let Some(entry) = entries
        .into_iter()
        .rev()
        .find(|entry| entry.id.as_deref() == Some("llm-pi-ai"))
    else {
        return Ok(());
    };
    if lines[entry.start..entry.end]
        .iter()
        .any(|line| line_has_comment(line))
    {
        return Ok(());
    }
    let body_start = entry_body_start(&entry, lines)?;
    let children = list_mapping_children(lines, body_start, entry.end, 0)?;
    if !children
        .iter()
        .all(|(k, ..)| matches!(k.as_str(), "name" | "config"))
    {
        return Ok(());
    }
    let Some((_, cfg_start, cfg_end, cfg_indent, cfg_rest)) =
        children.iter().find(|(k, ..)| k == "config")
    else {
        return Ok(());
    };
    if !cfg_rest.is_empty() {
        return Ok(());
    }
    let cfg_children = list_mapping_children(lines, cfg_start + 1, *cfg_end, *cfg_indent)?;
    if cfg_children.len() != 1 || cfg_children[0].0 != "providers" {
        return Ok(());
    }
    let (_, prov_start, prov_end, prov_indent, prov_rest) = &cfg_children[0];
    let prov_empty = prov_rest == "{}"
        || (prov_rest.is_empty()
            && list_mapping_children(lines, prov_start + 1, *prov_end, *prov_indent)?.is_empty());
    if prov_empty {
        lines.drain(entry.start..entry.end);
    }
    Ok(())
}

fn render_patch(
    source: Option<&str>,
    edits: &[FieldEdit],
    prune_containers: &[FieldPath],
) -> Result<EditedDocument, AgentConfigError> {
    let (bom, crlf, body) = split_wrapper(source.unwrap_or(""));
    let mut lines = raw_lines(&body);
    let prune_providers = prune_containers
        .iter()
        .any(|path| path.first().is_some_and(|part| part == "providers"));
    for edit in edits {
        let value = edit.value.as_ref().map(|v| &v.value);
        match edit.path.as_slice() {
            [key] if key == "acpProvider" => {
                apply_entry_config_key_edit(&mut lines, "acp", "provider", value)?;
            }
            [key] if key == "acpModel" => {
                apply_entry_config_key_edit(&mut lines, "acp", "model", value)?;
            }
            [key] if key == "defaultProvider" => {
                apply_entry_config_key_edit(&mut lines, "agent-default-model", "provider", value)?;
            }
            [key] if key == "defaultModel" => {
                apply_entry_config_key_edit(&mut lines, "agent-default-model", "model", value)?;
            }
            [root, route] if root == "providers" => {
                apply_provider_edit(&mut lines, route, value, prune_providers)?;
            }
            _ => return Err(AgentConfigError::InvalidInput("DSH 配置字段路径不受支持。")),
        }
    }
    if prune_providers {
        prune_empty_llm_pi_ai_entry(&mut lines)?;
    }
    prune_empty_config_entry(&mut lines, "acp")?;
    prune_empty_config_entry(&mut lines, "agent-default-model")?;
    let (entries, bare_empty) = scan_patch_entries(&lines)?;
    let has_comments = lines.iter().any(|line| line_has_comment(line));
    let empty_without_comments = entries.is_empty() && !has_comments;
    if entries.is_empty() && bare_empty.is_none() {
        lines.push("[]".to_owned());
    }
    let rendered = wrap_output(join_lines(&lines), bom, crlf);
    validate_patch(&rendered)?;
    Ok(EditedDocument {
        bytes: rendered.into_bytes(),
        empty_without_comments,
    })
}

// ============================================================================
// .credentials.yaml (models)
// ============================================================================

fn scan_top_level_map(
    lines: &[String],
) -> Result<Vec<(String, LineBlock, String)>, AgentConfigError> {
    if lines.len() > MAX_YAML_LINES {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    let mut sections = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = &lines[index];
        let indent = indent_of(line)?;
        if is_blank_or_comment(line)? {
            index += 1;
            continue;
        }
        if indent != 0 {
            return Err(AgentConfigError::InvalidNativeConfiguration);
        }
        let clean = uncomment(line)?.trim();
        let Some((key, rest)) = parse_key_value_str(clean) else {
            return Err(AgentConfigError::InvalidNativeConfiguration);
        };
        let start = index;
        index += 1;
        while index < lines.len() {
            let next = &lines[index];
            let next_indent = indent_of(next)?;
            if is_blank_or_comment(next)? {
                index += 1;
                continue;
            }
            if next_indent == 0 {
                break;
            }
            index += 1;
        }
        let mut end = index;
        while end > start + 1 && is_blank_or_comment(&lines[end - 1])? {
            end -= 1;
        }
        sections.push((key, LineBlock { start, end }, rest.to_owned()));
    }
    Ok(sections)
}

fn validate_credentials(text: &str) -> Result<(), AgentConfigError> {
    if text.len() > MAX_YAML_BYTES {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    let (_, _, body) = split_wrapper(text);
    let lines = raw_lines(&body);
    let sections = scan_top_level_map(&lines)?;
    for (key, block, rest) in &sections {
        if key == "refs" {
            if !rest.is_empty() && rest != "{}" && rest != "null" && rest != "~" {
                if parse_scalar(rest, 0).is_none_or(|v| !v.is_object() && !v.is_null()) {
                    return Err(AgentConfigError::InvalidNativeConfiguration);
                }
            } else {
                let _ = list_mapping_children(&lines, block.start + 1, block.end, 0)?;
            }
        }
    }
    Ok(())
}

fn read_credentials_refs(lines: &[String]) -> Result<Option<Map<String, Value>>, AgentConfigError> {
    let sections = scan_top_level_map(lines)?;
    let Some((_, block, rest)) = sections.into_iter().find(|(key, ..)| key == "refs") else {
        return Ok(None);
    };
    if !rest.is_empty() {
        if rest == "{}" {
            return Ok(Some(Map::new()));
        }
        if rest == "null" || rest == "~" {
            return Ok(None);
        }
        let val = parse_scalar(&rest, 0).ok_or(AgentConfigError::InvalidNativeConfiguration)?;
        return match val {
            Value::Object(map) => Ok(Some(map)),
            Value::Null => Ok(None),
            _ => Err(AgentConfigError::InvalidNativeConfiguration),
        };
    }
    let mut map = Map::new();
    for (key, _, _, _, val_rest) in list_mapping_children(lines, block.start + 1, block.end, 0)? {
        let val =
            parse_scalar_string(&val_rest).ok_or(AgentConfigError::InvalidNativeConfiguration)?;
        map.insert(key, Value::String(val));
    }
    Ok(Some(map))
}

fn credentials_field(
    text: Option<&str>,
    path: &[String],
) -> Result<Option<FieldValue>, AgentConfigError> {
    let Some(text) = text else {
        return Ok(None);
    };
    let (_, _, body) = split_wrapper(text);
    let lines = raw_lines(&body);
    match path {
        [key] if key == "refs" => {
            Ok(read_credentials_refs(&lines)?.map(|map| FieldValue::plain(Value::Object(map))))
        }
        [root, env_key] if root == "refs" => Ok(read_credentials_refs(&lines)?
            .and_then(|mut map| map.remove(env_key))
            .map(FieldValue::plain)),
        _ => Ok(None),
    }
}

fn render_credentials(
    source: Option<&str>,
    edits: &[FieldEdit],
    prune_containers: &[FieldPath],
) -> Result<EditedDocument, AgentConfigError> {
    let (bom, crlf, body) = split_wrapper(source.unwrap_or(""));
    let mut lines = raw_lines(&body);
    let prune_refs = prune_containers
        .iter()
        .any(|path| path.first().is_some_and(|part| part == "refs"));
    for edit in edits {
        let [root, env_key] = edit.path.as_slice() else {
            return Err(AgentConfigError::InvalidInput("DSH 凭据字段路径不受支持。"));
        };
        if root != "refs" {
            return Err(AgentConfigError::InvalidInput("DSH 凭据字段路径不受支持。"));
        }
        let sections = scan_top_level_map(&lines)?;
        let refs_section = sections.iter().find(|(key, ..)| key == "refs").cloned();
        match &edit.value {
            Some(field_val) => {
                let secret = field_val
                    .value
                    .as_str()
                    .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
                let formatted_key = format_yaml_key(env_key)?;
                let quoted = serde_json::to_string(secret)
                    .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
                match refs_section {
                    Some((_, block, rest)) => {
                        if rest == "{}" || rest == "null" || rest == "~" {
                            lines[block.start] = "refs:".to_owned();
                            lines.insert(block.start + 1, format!("  {formatted_key}: {quoted}"));
                        } else if !rest.is_empty() {
                            let mut map = parse_scalar(&rest, 0)
                                .and_then(|v| v.as_object().cloned())
                                .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
                            map.insert(env_key.clone(), Value::String(secret.to_owned()));
                            let mut rendered = vec!["refs:".to_owned()];
                            for (k, v) in map {
                                let fk = format_yaml_key(&k)?;
                                let q = serde_json::to_string(v.as_str().unwrap_or(""))
                                    .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
                                rendered.push(format!("  {fk}: {q}"));
                            }
                            lines.splice(block.start..block.start + 1, rendered);
                        } else {
                            let children =
                                list_mapping_children(&lines, block.start + 1, block.end, 0)?;
                            let child_indent =
                                children.first().map(|(_, _, _, lvl, _)| *lvl).unwrap_or(2);
                            let entry_line =
                                format!("{}{formatted_key}: {quoted}", " ".repeat(child_indent));
                            if let Some((_, c_start, c_end, _, _)) =
                                children.iter().find(|(k, ..)| k == env_key)
                            {
                                lines.splice(*c_start..*c_end, [entry_line]);
                            } else {
                                lines.insert(block.end, entry_line);
                            }
                        }
                    }
                    None => {
                        let has_version = sections.iter().any(|(key, ..)| key == "version");
                        if !has_version {
                            lines.push("version: 1".to_owned());
                        }
                        lines.push("refs:".to_owned());
                        lines.push(format!("  {formatted_key}: {quoted}"));
                    }
                }
            }
            None => {
                if let Some((_, block, rest)) = refs_section {
                    if rest.is_empty() {
                        let children =
                            list_mapping_children(&lines, block.start + 1, block.end, 0)?;
                        if let Some((_, c_start, c_end, _, _)) =
                            children.iter().find(|(k, ..)| k == env_key)
                        {
                            let remaining = children.len().saturating_sub(1);
                            lines.drain(*c_start..*c_end);
                            if remaining == 0 {
                                let refs_has_comments = lines
                                    [block.start..block.end - (c_end - c_start)]
                                    .iter()
                                    .any(|line| line_has_comment(line));
                                if prune_refs && !refs_has_comments {
                                    lines.drain(block.start..block.end - (c_end - c_start));
                                } else {
                                    lines[block.start] = "refs: {}".to_owned();
                                }
                            }
                        }
                    } else if !rest.is_empty()
                        && rest != "{}"
                        && rest != "null"
                        && rest != "~"
                        && let Some(mut map) =
                            parse_scalar(&rest, 0).and_then(|v| v.as_object().cloned())
                    {
                        map.remove(env_key);
                        if map.is_empty() {
                            if prune_refs && !line_has_comment(&lines[block.start]) {
                                lines.remove(block.start);
                            } else {
                                lines[block.start] = "refs: {}".to_owned();
                            }
                        } else {
                            let mut rendered = vec!["refs:".to_owned()];
                            for (k, v) in map {
                                let fk = format_yaml_key(&k)?;
                                let q = serde_json::to_string(v.as_str().unwrap_or(""))
                                    .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
                                rendered.push(format!("  {fk}: {q}"));
                            }
                            lines.splice(block.start..block.start + 1, rendered);
                        }
                    }
                }
            }
        }
    }
    let sections = scan_top_level_map(&lines)?;
    let has_comments = lines.iter().any(|line| line_has_comment(line));
    let has_meaningful_data = sections.iter().any(|(key, block, rest)| {
        if key == "version" {
            return false;
        }
        if key == "refs" {
            if rest == "{}" || rest == "null" || rest == "~" {
                return false;
            }
            if rest.is_empty() {
                return list_mapping_children(&lines, block.start + 1, block.end, 0)
                    .map(|children| !children.is_empty())
                    .unwrap_or(true);
            }
        }
        true
    });
    let empty_without_comments = !has_meaningful_data && !has_comments;
    let rendered = wrap_output(join_lines(&lines), bom, crlf);
    validate_credentials(&rendered)?;
    Ok(EditedDocument {
        bytes: rendered.into_bytes(),
        empty_without_comments,
    })
}

// ============================================================================
// Public entry points for native_edit, store, and native_models
// ============================================================================

pub(super) fn validate_document(name: &str, text: &str) -> Result<(), AgentConfigError> {
    match name {
        "settings" => validate_patch(text),
        "models" => validate_credentials(text),
        _ => Err(AgentConfigError::InvalidNativeConfiguration),
    }
}

pub(super) fn field(
    name: &str,
    text: Option<&str>,
    path: &[String],
) -> Result<Option<FieldValue>, AgentConfigError> {
    match name {
        "settings" => patch_field(text, path),
        "models" => credentials_field(text, path),
        _ => Err(AgentConfigError::InvalidNativeConfiguration),
    }
}

pub(super) fn render(
    name: &str,
    source: Option<&str>,
    edits: &[FieldEdit],
    prune_containers: &[FieldPath],
) -> Result<EditedDocument, AgentConfigError> {
    match name {
        "settings" => render_patch(source, edits, prune_containers),
        "models" => render_credentials(source, edits, prune_containers),
        _ => Err(AgentConfigError::InvalidNativeConfiguration),
    }
}

pub(super) fn is_empty_without_comments(name: &str, text: &str) -> bool {
    render(name, Some(text), &[], &[]).is_ok_and(|out| out.empty_without_comments)
}

pub(super) type ParsedCordisProviders = (
    Option<(String, String)>,
    Option<String>,
    Vec<(String, Value)>,
);

/// Read-only parser for local model discovery (`native_models.rs`): extracts
/// `(default_provider, default_model)`, optional `default_reasoning_effort`,
/// and all routes under `llm-pi-ai.config.providers` in source order without
/// failing on unrelated `!!js` entries.
pub(super) fn parse_cordis_providers(text: &str) -> Option<ParsedCordisProviders> {
    if text.len() > MAX_YAML_BYTES {
        return None;
    }
    let (_, _, body) = split_wrapper(text);
    let lines = raw_lines(&body);
    let (entries, _) = scan_patch_entries(&lines).ok()?;
    let default_provider = read_patch_entry_config_key(&lines, &entries, "acp", "provider")
        .ok()
        .flatten()
        .or_else(|| {
            read_patch_entry_config_key(&lines, &entries, "agent-default-model", "provider")
                .ok()
                .flatten()
        })
        .and_then(|v| v.as_str().map(str::to_owned));
    let default_model = read_patch_entry_config_key(&lines, &entries, "acp", "model")
        .ok()
        .flatten()
        .or_else(|| {
            read_patch_entry_config_key(&lines, &entries, "agent-default-model", "model")
                .ok()
                .flatten()
        })
        .and_then(|v| v.as_str().map(str::to_owned));
    let default_effort = read_patch_entry_config_key(&lines, &entries, "acp", "reasoningEffort")
        .ok()
        .flatten()
        .or_else(|| {
            read_patch_entry_config_key(&lines, &entries, "agent-default-model", "reasoningEffort")
                .ok()
                .flatten()
        })
        .and_then(|v| v.as_str().map(str::to_owned));
    let default_selection = default_provider.zip(default_model);

    let mut providers = Vec::new();
    for entry in &entries {
        if entry.id.as_deref() != Some("llm-pi-ai") {
            continue;
        }
        let Ok(body_start) = entry_body_start(entry, &lines) else {
            continue;
        };
        let Ok(Some((cfg_start, cfg_end, _cfg_indent, _))) =
            find_mapping_child(&lines, body_start, entry.end, None, "config")
        else {
            continue;
        };
        let Ok(Some((prov_start, prov_end, prov_indent, prov_rest))) =
            find_mapping_child(&lines, cfg_start + 1, cfg_end, None, "providers")
        else {
            continue;
        };
        if !prov_rest.is_empty() {
            continue;
        }
        let Ok(children) = list_mapping_children(&lines, prov_start + 1, prov_end, prov_indent)
        else {
            continue;
        };
        for (route, r_start, r_end, _, r_rest) in children {
            if let Some(value) = parse_route_block(&lines, r_start, r_end, &r_rest) {
                if let Some(existing) = providers.iter_mut().find(|(id, _)| id == &route) {
                    existing.1 = value;
                } else {
                    providers.push((route, value));
                }
            }
        }
    }
    Some((default_selection, default_effort, providers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn patch_round_trip_preserves_magpie_comments_and_js_entries() {
        let original = concat!(
            "# Your patch layer\n",
            "- id: custom-js-hook\n",
            "  fn: !!js/function 'function() { return 1; }'\n",
            "- id: llm-pi-ai # magpie\n",
            "  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n",
            "  config:\n",
            "    providers:\n",
            "      magpie:\n",
            "        displayName: Magpie\n",
            "        apiKeyEnv: MAGPIE_GATEWAY_KEY\n",
            "        api: openai-completions\n",
            "        baseURL: http://127.0.0.1:3435/v1\n",
            "        models:\n",
            "          - id: auto/deepseek-v4.1-flash\n",
            "            name: DeepSeek V4.1 Flash\n",
            "            contextWindow: 1048576\n",
            "            input: [text, image]\n",
            "            reasoningEfforts:\n",
            "              low: low\n",
            "              max: max\n",
            "- id: agent-default-model # magpie\n",
            "  config:\n",
            "    provider: magpie\n",
            "    model: \"auto/deepseek-v4.1-flash\"\n",
        );
        validate_document("settings", original).unwrap();

        let provider_value = json!({
            "displayName": "PrismLab",
            "apiKeyEnv": "PRISMLAB_API_KEY",
            "api": "openai-completions",
            "baseURL": "https://api.example.com/v1",
            "models": [
                {"id": "deepseek-chat", "name": "DeepSeek Chat"},
                {"id": "12345", "name": "Numeric: Model"}
            ]
        });
        let applied = render(
            "settings",
            Some(original),
            &[
                FieldEdit {
                    path: vec!["defaultProvider".into()],
                    value: Some(FieldValue::plain(json!("prismlab"))),
                    sensitive: false,
                },
                FieldEdit {
                    path: vec!["defaultModel".into()],
                    value: Some(FieldValue::plain(json!("deepseek-chat"))),
                    sensitive: false,
                },
                FieldEdit {
                    path: vec!["providers".into(), "prismlab".into()],
                    value: Some(FieldValue::plain(provider_value.clone())),
                    sensitive: false,
                },
            ],
            &[],
        )
        .unwrap();
        let applied_text = String::from_utf8(applied.bytes).unwrap();
        assert!(applied_text.contains("# Your patch layer"));
        assert!(applied_text.contains("!!js/function 'function() { return 1; }'"));
        assert!(applied_text.contains("- id: llm-pi-ai # magpie"));
        assert!(applied_text.contains("displayName: Magpie"));
        assert!(applied_text.contains("input: [text, image]"));
        assert!(applied_text.contains("- id: agent-default-model # magpie"));
        assert_eq!(
            field("settings", Some(&applied_text), &["defaultProvider".into()])
                .unwrap()
                .unwrap()
                .value,
            json!("prismlab")
        );
        assert_eq!(
            field("settings", Some(&applied_text), &["defaultModel".into()])
                .unwrap()
                .unwrap()
                .value,
            json!("deepseek-chat")
        );
        assert_eq!(
            field(
                "settings",
                Some(&applied_text),
                &["providers".into(), "prismlab".into()]
            )
            .unwrap()
            .unwrap()
            .value,
            provider_value
        );

        let restored = render(
            "settings",
            Some(&applied_text),
            &[
                FieldEdit {
                    path: vec!["defaultProvider".into()],
                    value: Some(FieldValue::plain(json!("magpie"))),
                    sensitive: false,
                },
                FieldEdit {
                    path: vec!["defaultModel".into()],
                    value: Some(FieldValue::plain(json!("auto/deepseek-v4.1-flash"))),
                    sensitive: false,
                },
                FieldEdit {
                    path: vec!["providers".into(), "prismlab".into()],
                    value: None,
                    sensitive: false,
                },
            ],
            &[vec!["providers".into()]],
        )
        .unwrap();
        let restored_text = String::from_utf8(restored.bytes).unwrap();
        assert!(!restored.empty_without_comments);
        assert!(restored_text.contains("displayName: Magpie"));
        assert!(!restored_text.contains("PRISMLAB_API_KEY"));
        assert_eq!(
            field(
                "settings",
                Some(&restored_text),
                &["defaultProvider".into()]
            )
            .unwrap()
            .unwrap()
            .value,
            json!("magpie")
        );
        assert_eq!(
            field("settings", Some(&restored_text), &["defaultModel".into()])
                .unwrap()
                .unwrap()
                .value,
            json!("auto/deepseek-v4.1-flash")
        );
    }

    #[test]
    fn fresh_patch_and_credentials_apply_and_restore_to_empty() {
        let provider_value = json!({
            "displayName": "PrismLab",
            "apiKeyEnv": "PRISMLAB_API_KEY",
            "api": "anthropic-messages",
            "baseURL": "https://api.example.com",
            "models": [{"id": "claude-sonnet", "name": "Claude Sonnet"}]
        });
        let applied_patch = render(
            "settings",
            None,
            &[
                FieldEdit {
                    path: vec!["defaultProvider".into()],
                    value: Some(FieldValue::plain(json!("prismlab"))),
                    sensitive: false,
                },
                FieldEdit {
                    path: vec!["defaultModel".into()],
                    value: Some(FieldValue::plain(json!("claude-sonnet"))),
                    sensitive: false,
                },
                FieldEdit {
                    path: vec!["providers".into(), "prismlab".into()],
                    value: Some(FieldValue::plain(provider_value.clone())),
                    sensitive: false,
                },
            ],
            &[],
        )
        .unwrap();
        let patch_text = String::from_utf8(applied_patch.bytes).unwrap();
        assert!(!applied_patch.empty_without_comments);
        assert_eq!(
            field(
                "settings",
                Some(&patch_text),
                &["providers".into(), "prismlab".into()]
            )
            .unwrap()
            .unwrap()
            .value,
            provider_value
        );

        let restored_patch = render(
            "settings",
            Some(&patch_text),
            &[
                FieldEdit {
                    path: vec!["defaultProvider".into()],
                    value: None,
                    sensitive: false,
                },
                FieldEdit {
                    path: vec!["defaultModel".into()],
                    value: None,
                    sensitive: false,
                },
                FieldEdit {
                    path: vec!["providers".into(), "prismlab".into()],
                    value: None,
                    sensitive: false,
                },
            ],
            &[vec!["providers".into()]],
        )
        .unwrap();
        assert!(restored_patch.empty_without_comments);

        let secret = "sk-test:with#special\"chars\\and spaces ";
        let applied_creds = render(
            "models",
            None,
            &[FieldEdit {
                path: vec!["refs".into(), "PRISMLAB_API_KEY".into()],
                value: Some(FieldValue::plain(json!(secret))),
                sensitive: true,
            }],
            &[],
        )
        .unwrap();
        let creds_text = String::from_utf8(applied_creds.bytes).unwrap();
        assert!(creds_text.contains("version: 1"));
        assert_eq!(
            field(
                "models",
                Some(&creds_text),
                &["refs".into(), "PRISMLAB_API_KEY".into()]
            )
            .unwrap()
            .unwrap()
            .value,
            json!(secret)
        );

        let restored_creds = render(
            "models",
            Some(&creds_text),
            &[FieldEdit {
                path: vec!["refs".into(), "PRISMLAB_API_KEY".into()],
                value: None,
                sensitive: true,
            }],
            &[vec!["refs".into()]],
        )
        .unwrap();
        assert!(restored_creds.empty_without_comments);
    }

    #[test]
    fn credentials_preserves_other_refs_and_records_byte_for_byte() {
        let original = concat!(
            "version: 1\n",
            "refs:\n",
            "  DEEPSEEK_API_KEY: sk-original\n",
            "  MAGPIE_GATEWAY_KEY: sk-magpie\n",
            "records:\n",
            "  deepseek-account-platform/default:\n",
            "    kind: token\n",
            "    payload:\n",
            "      version: 1\n",
            "      token: oauth-token-value\n",
        );
        let applied = render(
            "models",
            Some(original),
            &[FieldEdit {
                path: vec!["refs".into(), "PRISMLAB_API_KEY".into()],
                value: Some(FieldValue::plain(json!("sk-prismlab-123"))),
                sensitive: true,
            }],
            &[],
        )
        .unwrap();
        let applied_text = String::from_utf8(applied.bytes).unwrap();
        assert!(applied_text.contains("  DEEPSEEK_API_KEY: sk-original\n"));
        assert!(applied_text.contains("  MAGPIE_GATEWAY_KEY: sk-magpie\n"));
        assert!(applied_text.contains("records:\n  deepseek-account-platform/default:\n    kind: token\n    payload:\n      version: 1\n      token: oauth-token-value\n"));

        let restored = render(
            "models",
            Some(&applied_text),
            &[FieldEdit {
                path: vec!["refs".into(), "PRISMLAB_API_KEY".into()],
                value: None,
                sensitive: true,
            }],
            &[vec!["refs".into()]],
        )
        .unwrap();
        let restored_text = String::from_utf8(restored.bytes).unwrap();
        assert_eq!(restored_text, original);
        assert!(!restored.empty_without_comments);
    }

    #[test]
    fn malformed_yaml_fails_closed() {
        assert!(validate_document("settings", "{ broken").is_err());
        assert!(validate_document("settings", "key: value\n").is_err());
        assert!(validate_document("models", "- not-a-map\n").is_err());
        assert!(validate_document("models", "\trefs:\n").is_err());
    }

    #[test]
    fn four_space_indented_cordis_patch_reads_and_edits_cleanly() {
        let yaml = concat!(
            "- id: llm-pi-ai\n",
            "    config:\n",
            "        providers:\n",
            "            custom:\n",
            "                displayName: Custom\n",
            "                api: openai-completions\n",
            "                baseURL: https://custom.example/v1\n",
            "                models:\n",
            "                    - id: deepseek-v4\n",
            "                      name: DeepSeek V4\n",
            "- id: agent-default-model\n",
            "    config:\n",
            "        provider: custom\n",
            "        model: deepseek-v4\n",
            "        reasoningEffort: high\n",
        );
        validate_document("settings", yaml).unwrap();
        let (sel, effort, providers) = parse_cordis_providers(yaml).unwrap();
        assert_eq!(sel, Some(("custom".into(), "deepseek-v4".into())));
        assert_eq!(effort.as_deref(), Some("high"));
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].0, "custom");
        assert_eq!(
            field("settings", Some(yaml), &["defaultProvider".into()])
                .unwrap()
                .unwrap()
                .value,
            json!("custom")
        );
    }

    #[test]
    fn preexisting_empty_llm_pi_ai_is_recognized_and_preserved_on_restore() {
        let original = concat!(
            "- id: llm-pi-ai\n",
            "  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n",
            "  config: {}\n",
        );
        // Existing `- id: llm-pi-ai` reports `providers` container as present (`{}`),
        // so store won't add `providers` to `created_containers` and restore won't prune it.
        assert_eq!(
            field("settings", Some(original), &["providers".into()])
                .unwrap()
                .unwrap()
                .value,
            json!({})
        );
        let applied = render(
            "settings",
            Some(original),
            &[FieldEdit {
                path: vec!["providers".into(), "prismlab".into()],
                value: Some(FieldValue::plain(json!({
                    "displayName": "PrismLab",
                    "apiKeyEnv": "PRISMLAB_API_KEY",
                    "api": "openai-completions",
                    "baseURL": "https://api.example.com/v1",
                    "models": [{"id": "m1", "name": "M1"}]
                }))),
                sensitive: false,
            }],
            &[],
        )
        .unwrap();
        let applied_text = String::from_utf8(applied.bytes).unwrap();
        assert!(applied_text.contains("prismlab:"));
        let restored = render(
            "settings",
            Some(&applied_text),
            &[FieldEdit {
                path: vec!["providers".into(), "prismlab".into()],
                value: None,
                sensitive: false,
            }],
            &[],
        )
        .unwrap();
        let restored_text = String::from_utf8(restored.bytes).unwrap();
        assert!(restored_text.contains("- id: llm-pi-ai"));
        assert!(!restored_text.contains("prismlab"));
    }
}
