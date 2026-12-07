//! Bounded YAML data reader for OMP's config/model files. Supports block and
//! flow maps/lists and quoted scalars; unsupported YAML directives/tags/anchors
//! fail the read instead of producing a partial catalog.
use serde_json::{Map, Value};

pub(super) fn parse(body: &str) -> Option<Value> {
    if body.len() > 4 * 1024 * 1024 {
        return None;
    }
    let mut lines = Vec::new();
    for raw in body.trim_start_matches('\u{feff}').lines() {
        if raw.starts_with('\t') {
            return None;
        }
        let line = uncomment(raw)?;
        let text = line.trim();
        if text.is_empty() || text == "---" || text == "..." {
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        lines.push((indent, text));
        if lines.len() > 65_536 {
            return None;
        }
    }
    let mut index = 0;
    let value = block(&lines, &mut index, lines.first()?.0, 0)?;
    (index == lines.len()).then_some(value)
}

fn uncomment(line: &str) -> Option<&str> {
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
            return Some(&line[..index]);
        }
    }
    quote.is_none().then_some(line)
}

fn split(value: &str, delimiter: char) -> Option<Vec<&str>> {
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

fn pair(value: &str) -> Option<(String, &str)> {
    let parts = split(value, ':')?;
    let key = scalar(parts.first()?, 0)?.as_str()?.to_owned();
    if key.is_empty() || parts.len() < 2 {
        return None;
    }
    // Colons in plain values (provider URLs/selectors) belong to the value.
    let offset = if value.starts_with('"') || value.starts_with('\'') {
        value.find(parts[0])? + parts[0].len()
    } else {
        value.find(':')?
    };
    let offset = value[offset..].find(':').map(|next| offset + next + 1)?;
    Some((key, value[offset..].trim()))
}

fn scalar(value: &str, depth: usize) -> Option<Value> {
    if depth > 32 {
        return None;
    }
    let value = value.trim();
    if value.starts_with('"') {
        return serde_json::from_str::<String>(value)
            .ok()
            .map(Value::String);
    }
    if value.starts_with('\'') {
        return value
            .strip_prefix('\'')?
            .strip_suffix('\'')
            .map(|value| Value::String(value.replace("''", "'")));
    }
    if let Some(inner) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        if inner.trim().is_empty() {
            return Some(Value::Array(Vec::new()));
        }
        return split(inner, ',')?
            .into_iter()
            .map(|v| scalar(v, depth + 1))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array);
    }
    if let Some(inner) = value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) {
        let mut map = Map::new();
        if !inner.trim().is_empty() {
            for entry in split(inner, ',')? {
                let (key, value) = pair(entry)?;
                if map.insert(key, scalar(value, depth + 1)?).is_some() {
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
        _ => Some(
            value
                .parse::<u64>()
                .map(Value::from)
                .unwrap_or_else(|_| Value::String(value.into())),
        ),
    }
}

fn field(
    lines: &[(usize, &str)],
    index: &mut usize,
    indent: usize,
    depth: usize,
    text: &str,
) -> Option<(String, Value)> {
    let (key, rest) = pair(text)?;
    let value = if rest.is_empty() && lines.get(*index).is_some_and(|line| line.0 > indent) {
        block(lines, index, lines[*index].0, depth + 1)?
    } else {
        scalar(rest, depth + 1)?
    };
    Some((key, value))
}

fn block(lines: &[(usize, &str)], index: &mut usize, indent: usize, depth: usize) -> Option<Value> {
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
                block(lines, index, lines.get(*index)?.0, depth + 1)?
            } else if split(rest, ':')?.len() > 1 && !rest.starts_with(['[', '{', '"', '\'']) {
                let mut map = Map::new();
                let (key, value) = field(lines, index, indent + 2, depth + 1, rest)?;
                map.insert(key, value);
                if lines.get(*index).is_some_and(|line| line.0 > indent) {
                    let more = block(lines, index, indent + 2, depth + 1)?;
                    for (key, value) in more.as_object()? {
                        if map.insert(key.clone(), value.clone()).is_some() {
                            return None;
                        }
                    }
                }
                Value::Object(map)
            } else {
                scalar(rest, depth + 1)?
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
            let (key, value) = field(lines, index, indent, depth, text)?;
            if map.insert(key, value).is_some() {
                return None;
            }
        }
        Some(Value::Object(map))
    }
}
