//! Lossless, in-memory native configuration edits; no paths or I/O.
//!
//! Mechanism reference: Magpie (MIT), commit
//! 5774c790bdd62533179b705a1dba8c19cff5d481, internal/edit/{json,toml}.go.
//! PrismLab uses Rust syntax trees and only edits explicitly selected fields.

use std::{collections::BTreeSet, fmt};

use jsonc_parser::{
    ParseOptions,
    cst::{CstInputValue, CstNode, CstObject, CstObjectProp, CstRootNode},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use toml_edit::{DocumentMut, Item, Table, TableLike};

use super::{AgentConfigError, ConfigRuntime};

pub(super) type FieldPath = Vec<String>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FieldValue {
    pub value: Value,
    pub raw_toml: Option<String>,
}

impl FieldValue {
    pub fn plain(value: Value) -> Self {
        Self {
            value,
            raw_toml: None,
        }
    }
}

impl fmt::Debug for FieldValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FieldValue([REDACTED])")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FieldEdit {
    pub path: FieldPath,
    pub value: Option<FieldValue>,
    /// Declared by the writer, independent of the native field's spelling.
    #[serde(default)]
    pub sensitive: bool,
}

pub(super) struct EditedDocument {
    pub bytes: Vec<u8>,
    pub empty_without_comments: bool,
}

impl fmt::Debug for EditedDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EditedDocument")
            .field("bytes", &"[REDACTED]")
            .field("empty_without_comments", &self.empty_without_comments)
            .finish()
    }
}

pub(super) struct NativeDocument {
    runtime: ConfigRuntime,
    body: String,
    bom: bool,
    crlf: bool,
}

impl fmt::Debug for NativeDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeDocument")
            .field("runtime", &self.runtime)
            .field("body", &"[REDACTED]")
            .finish()
    }
}

impl NativeDocument {
    pub fn parse(
        runtime: impl Into<ConfigRuntime>,
        bytes: Option<&[u8]>,
    ) -> Result<Self, AgentConfigError> {
        let runtime = runtime.into();
        if runtime.paired_config() {
            let files = PiDocuments::parse(bytes)?;
            if runtime == ConfigRuntime::Dsh {
                for (name, text) in [("settings", &files.settings), ("models", &files.models)] {
                    if let Some(text) = text {
                        super::dsh_yaml::validate_document(name, text)?;
                    }
                }
                return Ok(Self {
                    runtime,
                    body: files.encode()?,
                    bom: false,
                    crlf: false,
                });
            }
            if matches!(runtime, ConfigRuntime::Codebuddy | ConfigRuntime::Copilot)
                && let Some(text) = &files.models
            {
                serde_json::from_str::<Value>(text)
                    .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
            }
            for (name, text) in [("settings", &files.settings), ("models", &files.models)] {
                if let Some(text) = text {
                    Self::parse(
                        ConfigRuntime::Claude,
                        Some(pair_text(runtime, name, text).as_bytes()),
                    )?;
                }
            }
            return Ok(Self {
                runtime,
                body: files.encode()?,
                bom: false,
                crlf: false,
            });
        }
        let default = if runtime.is_toml() { "" } else { "{}\n" };
        let source = match bytes {
            Some(bytes) => std::str::from_utf8(bytes)
                .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?,
            None => default,
        };
        let bom = source.starts_with('\u{feff}');
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let crlf = source.contains("\r\n") && !source.replace("\r\n", "").contains('\n');
        let body = if crlf {
            source.replace("\r\n", "\n")
        } else {
            source.to_owned()
        };
        if runtime.is_toml() {
            drop(parse_toml(&body)?);
        } else {
            drop(parse_json(&body)?);
        }
        Ok(Self {
            runtime,
            body,
            bom,
            crlf,
        })
    }

    pub fn field(&self, path: &[String]) -> Result<Option<FieldValue>, AgentConfigError> {
        check_path(path)?;
        if self.runtime.paired_config() {
            let files = PiDocuments::parse(Some(self.body.as_bytes()))?;
            let text = files.get(&path[0])?;
            if path.len() == 1 {
                return Ok(Some(FieldValue::plain(serde_json::json!({}))));
            }
            if self.runtime == ConfigRuntime::Dsh {
                return super::dsh_yaml::field(&path[0], text.as_deref(), &path[1..]);
            }
            let text = text.map(|text| pair_text(self.runtime, &path[0], &text));
            return Self::parse(ConfigRuntime::Claude, text.as_deref().map(str::as_bytes))?
                .field(&path[1..]);
        }
        if !self.runtime.is_toml() {
            let root = parse_json(&self.body)?;
            if path.last().is_some_and(|part| part.starts_with('@')) {
                return json_selected_field(&root, path);
            }
            let Some(parent) = json_parent(&root, &path[..path.len() - 1], false)? else {
                return Ok(None);
            };
            parent
                .get(&path[path.len() - 1])
                .map(|property| {
                    property
                        .to_serde_value()
                        .map(FieldValue::plain)
                        .ok_or(AgentConfigError::InvalidNativeConfiguration)
                })
                .transpose()
        } else {
            let document = parse_toml(&self.body)?;
            let Some(item) = toml_item(document.as_item(), path)? else {
                return Ok(None);
            };
            let semantic: toml::Value = toml::from_str(&self.body)
                .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
            let mut value = &semantic;
            for key in path {
                value = value
                    .get(key)
                    .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
            }
            Ok(Some(FieldValue {
                value: serde_json::to_value(value)
                    .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?,
                raw_toml: item.as_value().map(ToString::to_string),
            }))
        }
    }

    pub fn render(
        &self,
        edits: &[FieldEdit],
        prune_containers: &[FieldPath],
    ) -> Result<EditedDocument, AgentConfigError> {
        if self.runtime.paired_config() {
            let mut files = PiDocuments::parse(Some(self.body.as_bytes()))?;
            for name in ["settings", "models"] {
                let before = files.get(name)?;
                let selected = edits
                    .iter()
                    .filter(|edit| edit.path.first().is_some_and(|part| part == name))
                    .map(|edit| FieldEdit {
                        path: edit.path[1..].to_vec(),
                        value: edit.value.clone(),
                        sensitive: edit.sensitive,
                    })
                    .collect::<Vec<_>>();
                let prune = prune_containers
                    .iter()
                    .filter(|path| path.len() > 1 && path[0] == name)
                    .map(|path| path[1..].to_vec())
                    .collect::<Vec<_>>();
                if selected.is_empty() {
                    continue;
                }
                if self.runtime == ConfigRuntime::Dsh {
                    let output = super::dsh_yaml::render(name, before.as_deref(), &selected, &prune)?;
                    let text = String::from_utf8(output.bytes)
                        .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
                    files.set(name, Some(text))?;
                    continue;
                }
                let normalized = before
                    .as_ref()
                    .map(|text| pair_text(self.runtime, name, text));
                let doc = Self::parse(
                    ConfigRuntime::Claude,
                    normalized.as_deref().map(str::as_bytes),
                )?;
                let output = doc.render(&selected, &prune)?;
                let text = String::from_utf8(output.bytes)
                    .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
                let text = if self.runtime == ConfigRuntime::Codebuddy
                    && name == "models"
                    && before
                        .as_ref()
                        .is_some_and(|text| text.trim_start().starts_with('['))
                {
                    let root = parse_json(&text)?;
                    let array = root
                        .object_value()
                        .and_then(|object| object.get("models"))
                        .and_then(|property| property.value())
                        .map(|node| node.to_string())
                        .unwrap_or_else(|| "[]".into());
                    let original = before.as_deref().unwrap();
                    let leading = original.len() - original.trim_start().len();
                    let trailing = original.trim_end().len();
                    format!("{}{array}{}", &original[..leading], &original[trailing..])
                } else {
                    text
                };
                // Keep empty files that existed before; the store's original-file
                // record decides when a newly created bundle can be removed.
                files.set(name, Some(text))?;
            }
            let empty = if self.runtime == ConfigRuntime::Dsh {
                [("settings", &files.settings), ("models", &files.models)]
                    .into_iter()
                    .all(|(name, text)| {
                        text.as_deref()
                            .is_none_or(|text| super::dsh_yaml::is_empty_without_comments(name, text))
                    })
            } else {
                [&files.settings, &files.models]
                    .into_iter()
                    .flatten()
                    .all(|text| {
                        Self::parse(ConfigRuntime::Claude, Some(text.as_bytes()))
                            .and_then(|doc| doc.render(&[], &[]))
                            .is_ok_and(|out| out.empty_without_comments)
                    })
            };
            return Ok(EditedDocument {
                bytes: files.encode()?.into_bytes(),
                empty_without_comments: empty,
            });
        }
        for path in edits
            .iter()
            .map(|edit| edit.path.as_slice())
            .chain(prune_containers.iter().map(Vec::as_slice))
        {
            check_path(path)?;
        }
        let (body, empty_without_comments) = if self.runtime.is_toml() {
            render_toml(&self.body, edits, prune_containers)?
        } else {
            render_json(&self.body, edits, prune_containers)?
        };
        let body = if self.crlf {
            body.replace('\n', "\r\n")
        } else {
            body
        };
        let mut output = String::new();
        if self.bom {
            output.push('\u{feff}');
        }
        output.push_str(&body);
        Ok(EditedDocument {
            bytes: output.into_bytes(),
            empty_without_comments,
        })
    }
}

/// Paired documents travel only inside the private transaction. The original
/// Pi keys remain readable; `models` also holds Copilot's providers document.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PiDocuments {
    pub settings: Option<String>,
    pub models: Option<String>,
}

impl PiDocuments {
    pub fn parse(bytes: Option<&[u8]>) -> Result<Self, AgentConfigError> {
        bytes
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|_| AgentConfigError::InvalidNativeConfiguration)
            .map(Option::unwrap_or_default)
    }
    pub fn encode(&self) -> Result<String, AgentConfigError> {
        serde_json::to_string(self).map_err(|_| AgentConfigError::InvalidNativeConfiguration)
    }
    fn get(&self, name: &str) -> Result<Option<String>, AgentConfigError> {
        match name {
            "settings" => Ok(self.settings.clone()),
            "models" => Ok(self.models.clone()),
            _ => Err(AgentConfigError::InvalidNativeConfiguration),
        }
    }
    fn set(&mut self, name: &str, text: Option<String>) -> Result<(), AgentConfigError> {
        match name {
            "settings" => self.settings = text,
            "models" => self.models = text,
            _ => return Err(AgentConfigError::InvalidNativeConfiguration),
        }
        Ok(())
    }
}

fn check_path(path: &[String]) -> Result<(), AgentConfigError> {
    if path.is_empty() {
        Err(AgentConfigError::InvalidInput("配置字段路径不能为空。"))
    } else {
        Ok(())
    }
}

fn pair_text(runtime: ConfigRuntime, name: &str, text: &str) -> String {
    if runtime == ConfigRuntime::Codebuddy && name == "models" && text.trim_start().starts_with('[')
    {
        format!("{{\"models\":{text}}}")
    } else {
        text.to_owned()
    }
}

fn parse_json(text: &str) -> Result<CstRootNode, AgentConfigError> {
    let options = ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    let root = CstRootNode::parse(text, &options)
        .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
    if root.object_value().is_none() {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    check_unique_json_names(&root.clone().into())?;
    Ok(root)
}

fn check_unique_json_names(node: &CstNode) -> Result<(), AgentConfigError> {
    if let Some(object) = node.as_object() {
        let mut names = BTreeSet::new();
        for property in object.properties() {
            let name = property
                .decoded_name()
                .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
            if !names.insert(name) {
                return Err(AgentConfigError::InvalidNativeConfiguration);
            }
        }
    }
    for child in node.children_exclude_trivia_and_tokens() {
        check_unique_json_names(&child)?;
    }
    Ok(())
}

fn json_parent(
    root: &CstRootNode,
    parents: &[String],
    create: bool,
) -> Result<Option<CstObject>, AgentConfigError> {
    let mut object = root
        .object_value()
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    for name in parents {
        let property = match object.get(name) {
            Some(property) => property,
            None if create => object.append(name, CstInputValue::Object(Vec::new())),
            None => return Ok(None),
        };
        object = property
            .object_value()
            .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    }
    Ok(Some(object))
}

fn json_input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(value) => CstInputValue::Bool(*value),
        Value::Number(value) => CstInputValue::Number(value.to_string()),
        Value::String(value) => CstInputValue::String(value.clone()),
        Value::Array(values) => CstInputValue::Array(values.iter().map(json_input).collect()),
        Value::Object(values) => CstInputValue::Object(
            values
                .iter()
                .map(|(name, value)| (name.clone(), json_input(value)))
                .collect(),
        ),
    }
}

/// Array ownership follows a stable identity, never a position in the list.
pub(super) fn array_member(criteria: &[(&str, &str)]) -> String {
    let value = criteria
        .iter()
        .map(|(key, value)| (key.to_string(), Value::String(value.to_string())))
        .collect::<serde_json::Map<_, _>>();
    format!("@{}", Value::Object(value))
}

pub(super) fn array_value(value: &str) -> String {
    format!("@{}", Value::String(value.into()))
}

fn selector(part: &str) -> Result<Value, AgentConfigError> {
    let value: Value = serde_json::from_str(
        part.strip_prefix('@')
            .ok_or(AgentConfigError::InvalidNativeConfiguration)?,
    )
    .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
    if value.is_string()
        || value
            .as_object()
            .is_some_and(|map| !map.is_empty() && map.values().all(Value::is_string))
    {
        Ok(value)
    } else {
        Err(AgentConfigError::InvalidNativeConfiguration)
    }
}

fn selected(value: &Value, query: &Value) -> bool {
    match query {
        Value::Object(criteria) => criteria
            .iter()
            .all(|(key, wanted)| value.get(key) == Some(wanted)),
        _ => value == query,
    }
}

fn selected_node(
    array: &jsonc_parser::cst::CstArray,
    query: &Value,
) -> Result<Option<CstNode>, AgentConfigError> {
    let mut matches = array.elements().into_iter().filter(|node| {
        node.to_serde_value()
            .is_some_and(|value| selected(&value, query))
    });
    let first = matches.next();
    if matches.next().is_some() {
        Err(AgentConfigError::InvalidNativeConfiguration)
    } else {
        Ok(first)
    }
}

fn json_selected_field(
    root: &CstRootNode,
    path: &[String],
) -> Result<Option<FieldValue>, AgentConfigError> {
    if path.len() < 2 {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    let query = selector(path.last().unwrap())?;
    let Some(parent) = json_parent(root, &path[..path.len() - 2], false)? else {
        return Ok(None);
    };
    let Some(property) = parent.get(&path[path.len() - 2]) else {
        return Ok(None);
    };
    if property.to_serde_value() == Some(Value::Null) {
        return Ok(None);
    }
    let array = property
        .value()
        .and_then(|node| node.as_array())
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    selected_node(&array, &query)?
        .map(|node| {
            node.to_serde_value()
                .map(FieldValue::plain)
                .ok_or(AgentConfigError::InvalidNativeConfiguration)
        })
        .transpose()
}

fn render_selected(root: &CstRootNode, edit: &FieldEdit) -> Result<String, AgentConfigError> {
    if edit.path.len() < 2 {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    let query = selector(edit.path.last().unwrap())?;
    let Some(parent) = json_parent(
        root,
        &edit.path[..edit.path.len() - 2],
        edit.value.is_some(),
    )?
    else {
        return Ok(root.to_string());
    };
    let name = &edit.path[edit.path.len() - 2];
    let property = match parent.get(name) {
        Some(property) => property,
        None if edit.value.is_some() => parent.append(name, CstInputValue::Array(Vec::new())),
        None => return Ok(root.to_string()),
    };
    if property.to_serde_value() == Some(Value::Null) {
        if edit.value.is_none() {
            return Ok(root.to_string());
        }
        property.set_value(CstInputValue::Array(Vec::new()));
    }
    let array = property
        .value()
        .and_then(|node| node.as_array())
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    let existing = selected_node(&array, &query)?;
    match (&edit.value, existing) {
        (Some(value), None) => {
            if !selected(&value.value, &query) {
                return Err(AgentConfigError::InvalidNativeConfiguration);
            }
            array.append(json_input(&value.value));
            Ok(root.to_string())
        }
        (Some(value), Some(node)) => {
            if !selected(&value.value, &query) {
                return Err(AgentConfigError::InvalidNativeConfiguration);
            }
            if let (Some(object), Some(wanted)) = (node.as_object(), value.value.as_object()) {
                if object.properties().iter().all(|property| {
                    property
                        .decoded_name()
                        .is_some_and(|key| wanted.contains_key(key.as_str()))
                }) {
                    for (key, desired) in wanted {
                        match object.get(key) {
                            Some(property)
                                if property.to_serde_value().as_ref() == Some(desired) => {}
                            Some(property) => property.set_value(json_input(desired)),
                            None => {
                                object.append(key, json_input(desired));
                            }
                        }
                    }
                    return Ok(root.to_string());
                }
            }
            replace_json_node(root, &node, Some(&value.value))
        }
        (None, Some(node)) => replace_json_node(root, &node, None),
        (None, None) => Ok(root.to_string()),
    }
}

fn replace_json_node(
    root: &CstRootNode,
    node: &CstNode,
    value: Option<&Value>,
) -> Result<String, AgentConfigError> {
    let start = json_offset(node);
    let mut comments = String::new();
    json_comments(node, &mut comments);
    let replacement = match value {
        Some(value) => format!(
            "{comments}{}",
            serde_json::to_string(value)
                .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?
        ),
        None => comments,
    };
    let mut replacements = vec![(start..start + node.to_string().len(), replacement)];
    if value.is_none() {
        let comma = node
            .next_siblings()
            .find(|node| !node.is_trivia())
            .filter(CstNode::is_comma)
            .or_else(|| {
                node.previous_siblings()
                    .find(|node| !node.is_trivia())
                    .filter(CstNode::is_comma)
            });
        if let Some(comma) = comma {
            let at = json_offset(&comma);
            replacements.push((at..at + comma.to_string().len(), String::new()));
        }
    }
    replacements.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut text = root.to_string();
    for (range, replacement) in replacements {
        text.replace_range(range, &replacement);
    }
    Ok(text)
}

fn json_has_comments(node: &CstNode) -> bool {
    node.is_comment() || node.children().iter().any(json_has_comments)
}

fn json_comments(node: &CstNode, output: &mut String) {
    if node.is_comment() {
        output.push_str(&node.to_string());
        output.push('\n');
    } else {
        for child in node.children() {
            json_comments(&child, output);
        }
    }
}

fn json_offset(node: &CstNode) -> usize {
    let Some(parent) = node.parent() else {
        return 0;
    };
    parent
        .children()
        .iter()
        .take(node.child_index())
        .map(|sibling| sibling.to_string().len())
        .sum::<usize>()
        + json_offset(&parent.into())
}

fn remove_json_property(root: &CstRootNode, property: CstObjectProp) -> String {
    // The crate's ergonomic remove() also removes neighboring comments. Use
    // CST-selected byte ranges instead: remove the property and one comma,
    // retaining sibling trivia and any comments written inside the property.
    let node: CstNode = property.clone().into();
    let start = json_offset(&node);
    let mut comments = String::new();
    json_comments(&node, &mut comments);
    let mut replacements = vec![(start..start + node.to_string().len(), comments)];
    let comma = property
        .trailing_comma()
        .map(CstNode::from)
        .or_else(|| property.previous_siblings().find(CstNode::is_comma));
    if let Some(comma) = comma {
        let start = json_offset(&comma);
        replacements.push((start..start + comma.to_string().len(), String::new()));
    }
    replacements.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut text = root.to_string();
    for (range, replacement) in replacements {
        let end = range.start + replacement.len();
        text.replace_range(range, &replacement);
        remove_empty_json_line(&mut text, end);
    }
    text
}

fn remove_empty_json_line(text: &mut String, at: usize) {
    // Only clean the line changed by this deletion. Unrelated blank lines and
    // comment trivia remain byte-for-byte intact. Earlier replacement ranges
    // still contain a property or comma, so this cannot consume their offsets.
    let start = text[..at].rfind('\n').map_or(0, |index| index + 1);
    let end = text[at..].find('\n').map_or(text.len(), |index| at + index);
    if text[start..end]
        .bytes()
        .all(|byte| matches!(byte, b' ' | b'\t' | b'\r'))
    {
        let end = end + usize::from(end < text.len());
        text.replace_range(start..end, "");
    }
}

fn render_json(
    source: &str,
    edits: &[FieldEdit],
    prune_containers: &[FieldPath],
) -> Result<(String, bool), AgentConfigError> {
    let mut text = source.to_owned();
    for edit in edits {
        let root = parse_json(&text)?;
        if edit.path.last().is_some_and(|part| part.starts_with('@')) {
            text = render_selected(&root, edit)?;
            continue;
        }
        let Some(parent) = json_parent(
            &root,
            &edit.path[..edit.path.len() - 1],
            edit.value.is_some(),
        )?
        else {
            continue;
        };
        let name = &edit.path[edit.path.len() - 1];
        match (&edit.value, parent.get(name)) {
            (Some(value), Some(property)) => property.set_value(json_input(&value.value)),
            (Some(value), None) => {
                parent.append(name, json_input(&value.value));
            }
            (None, Some(property)) => {
                text = remove_json_property(&root, property);
                continue;
            }
            (None, None) => {}
        }
        text = root.to_string();
    }
    let mut prune = prune_containers.to_vec();
    prune.sort_by_key(|path| std::cmp::Reverse(path.len()));
    for path in prune {
        let root = parse_json(&text)?;
        let Some(parent) = json_parent(&root, &path[..path.len() - 1], false)? else {
            continue;
        };
        let Some(property) = parent.get(&path[path.len() - 1]) else {
            continue;
        };
        if property.value().is_some_and(|node| {
            (node
                .as_object()
                .is_some_and(|object| object.properties().is_empty())
                || node
                    .as_array()
                    .is_some_and(|array| array.elements().is_empty()))
                && !json_has_comments(&node)
        }) {
            text = remove_json_property(&root, property);
        }
    }
    let root = parse_json(&text)?;
    let empty = root
        .object_value()
        .is_some_and(|object| object.properties().is_empty())
        && !json_has_comments(&root.clone().into());
    Ok((text, empty))
}

fn parse_toml(text: &str) -> Result<DocumentMut, AgentConfigError> {
    text.parse()
        .map_err(|_| AgentConfigError::InvalidNativeConfiguration)
}

fn toml_item<'a>(
    mut item: &'a Item,
    path: &[String],
) -> Result<Option<&'a Item>, AgentConfigError> {
    for key in path {
        let table = item
            .as_table_like()
            .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
        let Some(next) = table.get(key) else {
            return Ok(None);
        };
        item = next;
    }
    Ok(Some(item))
}

fn toml_parent_mut<'a>(
    item: &'a mut Item,
    parents: &[String],
    create: bool,
) -> Result<Option<&'a mut dyn TableLike>, AgentConfigError> {
    let table = item
        .as_table_like_mut()
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    let Some((name, rest)) = parents.split_first() else {
        return Ok(Some(table));
    };
    if !table.contains_key(name) {
        if !create {
            return Ok(None);
        }
        let mut child = Table::new();
        child.set_implicit(!rest.is_empty());
        table.insert(name, Item::Table(child));
    }
    let child = table
        .get_mut(name)
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    toml_parent_mut(child, rest, create)
}

fn replacement_toml_item(value: &FieldValue) -> Result<Item, AgentConfigError> {
    let text = match &value.raw_toml {
        Some(raw) => format!("owned = {raw}\n"),
        None => toml::to_string(&std::collections::BTreeMap::from([("owned", &value.value)]))
            .map_err(|_| AgentConfigError::InvalidNativeConfiguration)?,
    };
    let mut document = parse_toml(&text)?;
    let semantic: toml::Value =
        toml::from_str(&text).map_err(|_| AgentConfigError::InvalidNativeConfiguration)?;
    if document.len() != 1
        || semantic
            .get("owned")
            .and_then(|value| serde_json::to_value(value).ok())
            .as_ref()
            != Some(&value.value)
    {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    document
        .remove("owned")
        .ok_or(AgentConfigError::InvalidNativeConfiguration)
}

fn decor_has_comments(decor: &toml_edit::Decor) -> bool {
    [decor.prefix(), decor.suffix()]
        .into_iter()
        .flatten()
        .filter_map(toml_edit::RawString::as_str)
        .any(|raw| raw.contains('#'))
}

fn toml_table_has_comments(table: &dyn TableLike) -> bool {
    table.iter().any(|(name, item)| {
        table.key(name).is_some_and(|key| {
            decor_has_comments(key.leaf_decor()) || decor_has_comments(key.dotted_decor())
        }) || toml_has_comments(item)
    })
}

fn toml_value_has_comments(value: &toml_edit::Value) -> bool {
    if decor_has_comments(value.decor()) {
        return true;
    }
    match value {
        toml_edit::Value::Array(array) => {
            array
                .trailing()
                .as_str()
                .is_some_and(|raw| raw.contains('#'))
                || array.iter().any(toml_value_has_comments)
        }
        toml_edit::Value::InlineTable(table) => {
            table
                .trailing()
                .as_str()
                .is_some_and(|raw| raw.contains('#'))
                || toml_table_has_comments(table)
        }
        _ => false,
    }
}

fn toml_has_comments(item: &Item) -> bool {
    match item {
        Item::None => false,
        Item::Value(value) => toml_value_has_comments(value),
        Item::Table(table) => decor_has_comments(table.decor()) || toml_table_has_comments(table),
        Item::ArrayOfTables(tables) => tables
            .iter()
            .any(|table| decor_has_comments(table.decor()) || toml_table_has_comments(table)),
    }
}

fn append_comment_decor(output: &mut String, decor: &toml_edit::Decor) {
    for raw in [decor.prefix(), decor.suffix()]
        .into_iter()
        .flatten()
        .filter_map(toml_edit::RawString::as_str)
    {
        if raw.contains('#') {
            output.push_str(raw);
            if !raw.ends_with('\n') {
                output.push('\n');
            }
        }
    }
}

fn removed_toml_comments(table: &dyn TableLike, name: &str) -> String {
    let mut comments = String::new();
    if let Some((key, item)) = table.get_key_value(name) {
        append_comment_decor(&mut comments, key.leaf_decor());
        append_comment_decor(&mut comments, key.dotted_decor());
        if let Some(value) = item.as_value() {
            append_comment_decor(&mut comments, value.decor());
        }
    }
    comments
}

fn toml_item_mut<'a>(
    item: &'a mut Item,
    path: &[String],
) -> Result<Option<&'a mut Item>, AgentConfigError> {
    let Some((name, rest)) = path.split_first() else {
        return Ok(Some(item));
    };
    let table = item
        .as_table_like_mut()
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    let Some(child) = table.get_mut(name) else {
        return Ok(None);
    };
    toml_item_mut(child, rest)
}

fn retain_toml_comments(
    document: &mut DocumentMut,
    parents: &[String],
    comments: &str,
) -> Result<(), AgentConfigError> {
    if comments.is_empty() {
        return Ok(());
    }
    let item = toml_item_mut(document.as_item_mut(), parents)?
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    if let Some(table) = item.as_table_mut() {
        let prefix = table
            .decor()
            .prefix()
            .and_then(toml_edit::RawString::as_str)
            .unwrap_or("")
            .to_owned();
        table.decor_mut().set_prefix(format!("{prefix}{comments}"));
        if !parents.is_empty() {
            table.set_implicit(false);
        }
    } else {
        // Inline-table comments cannot be attached outside the braces as
        // value decoration without potentially changing TOML grammar. Keep
        // them as standalone document comments; their container stays owned.
        let prefix = document
            .decor()
            .prefix()
            .and_then(toml_edit::RawString::as_str)
            .unwrap_or("")
            .to_owned();
        document
            .decor_mut()
            .set_prefix(format!("{prefix}{comments}"));
    }
    Ok(())
}

fn render_toml(
    source: &str,
    edits: &[FieldEdit],
    prune_containers: &[FieldPath],
) -> Result<(String, bool), AgentConfigError> {
    let mut document = parse_toml(source)?;
    let mut protected = BTreeSet::new();
    for path in prune_containers {
        if toml_item(document.as_item(), path)?.is_some_and(toml_has_comments) {
            protected.insert(path.clone());
        }
    }
    for edit in edits {
        let parents = &edit.path[..edit.path.len() - 1];
        let name = &edit.path[edit.path.len() - 1];
        let mut comments = String::new();
        if let Some(table) = toml_parent_mut(document.as_item_mut(), parents, edit.value.is_some())?
        {
            match &edit.value {
                Some(value) => {
                    let mut replacement = replacement_toml_item(value)?;
                    if let Some(existing) = table.get_mut(name) {
                        if let Some(existing_value) = existing.as_value()
                            && let Some(replacement_value) = replacement.as_value_mut()
                        {
                            *replacement_value.decor_mut() = existing_value.decor().clone();
                        }
                        // Assignment preserves the existing formatted Key,
                        // including comments before its first line.
                        *existing = replacement;
                    } else {
                        table.insert(name, replacement);
                    }
                }
                None => {
                    comments = removed_toml_comments(table, name);
                    table.remove(name);
                }
            }
        }
        retain_toml_comments(&mut document, parents, &comments)?;
    }
    let mut prune = prune_containers.to_vec();
    prune.sort_by_key(|path| std::cmp::Reverse(path.len()));
    for path in prune {
        if protected.contains(&path) {
            continue;
        }
        let remove = toml_item(document.as_item(), &path)?.is_some_and(|item| {
            item.as_table_like().is_some_and(TableLike::is_empty) && !toml_has_comments(item)
        });
        if remove
            && let Some(parent) =
                toml_parent_mut(document.as_item_mut(), &path[..path.len() - 1], false)?
        {
            parent.remove(&path[path.len() - 1]);
        }
    }
    let empty = document.is_empty()
        && !toml_has_comments(document.as_item())
        && !document
            .trailing()
            .as_str()
            .is_some_and(|raw| raw.contains('#'));
    let text = document.to_string();
    drop(parse_toml(&text)?);
    Ok((text, empty))
}

#[cfg(test)]
#[path = "../../tests/agent_config_edit/tests.rs"]
mod tests;

#[cfg(test)]
mod optimistic_write_tests {
    use super::*;

    #[test]
    fn jsonc_patch_keeps_comments_formatting_and_unrelated_fields() {
        let source = "{\n  // Keep this note\n  \"model\": \"old\",\n  \"custom\": { \"enabled\": true },\n}\n";
        let document =
            NativeDocument::parse(ConfigRuntime::Claude, Some(source.as_bytes())).unwrap();
        let edited = document
            .render(
                &[FieldEdit {
                    path: vec!["model".into()],
                    value: Some(FieldValue::plain(Value::String("new".into()))),
                    sensitive: false,
                }],
                &[],
            )
            .unwrap();
        let output = String::from_utf8(edited.bytes).unwrap();
        assert!(output.contains("// Keep this note"));
        assert!(output.contains("\"model\": \"new\""));
        assert!(output.contains("\"custom\": { \"enabled\": true }"));
        NativeDocument::parse(ConfigRuntime::Claude, Some(output.as_bytes())).unwrap();
    }

    #[test]
    fn toml_patch_keeps_comments_and_unrelated_fields() {
        let source =
            "# provider note\nmodel = \"old\"\n\n[custom]\n# retain this\nenabled = true\n";
        let document =
            NativeDocument::parse(ConfigRuntime::Codex, Some(source.as_bytes())).unwrap();
        let edited = document
            .render(
                &[FieldEdit {
                    path: vec!["model".into()],
                    value: Some(FieldValue::plain(Value::String("new".into()))),
                    sensitive: false,
                }],
                &[],
            )
            .unwrap();
        let output = String::from_utf8(edited.bytes).unwrap();
        assert!(output.contains("# provider note"));
        assert!(output.contains("model = \"new\""));
        assert!(output.contains("# retain this"));
        assert!(output.contains("enabled = true"));
        NativeDocument::parse(ConfigRuntime::Codex, Some(output.as_bytes())).unwrap();
    }

    #[test]
    fn invalid_native_documents_fail_closed() {
        assert!(NativeDocument::parse(ConfigRuntime::Claude, Some(b"{ invalid")).is_err());
        assert!(NativeDocument::parse(ConfigRuntime::Codex, Some(b"model = [")).is_err());
    }
}
