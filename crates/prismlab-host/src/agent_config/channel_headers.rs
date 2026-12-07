//! Literal, write-only channel headers. Native carriers remain responsible for
//! their protocol and selected authentication; this module validates additions.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::{AgentConfigError, ApiAuthentication, ConfigRuntime, SecretUpdate};

pub(super) const MASK: &str = "••••••••";

pub(super) fn mask_key(value: &str) -> String {
    if value.len() >= 16
        && value.is_ascii()
        && value.trim() == value
        && !value
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
        && value[value.len() - 4..]
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric())
    {
        format!("••••{}", &value[value.len() - 4..])
    } else {
        MASK.to_owned()
    }
}

pub(super) fn resolve(
    updates: &BTreeMap<String, SecretUpdate>,
    previous: Option<&BTreeMap<String, String>>,
    auth: ApiAuthentication,
) -> Result<BTreeMap<String, String>, AgentConfigError> {
    let mut headers = previous.cloned().unwrap_or_default();
    let mut names = BTreeSet::new();
    for (name, update) in updates {
        let name = normalized_name(name)?;
        if !names.insert(name.clone()) {
            return Err(AgentConfigError::InvalidInput(
                "请求头名称重复（不区分大小写）。",
            ));
        }
        match update {
            SecretUpdate::Keep => {
                if !headers.contains_key(&name) {
                    return Err(AgentConfigError::InvalidInput("要保留的请求头尚未保存。"));
                }
            }
            SecretUpdate::Set { value } => {
                headers.insert(name, value.clone());
            }
            SecretUpdate::Clear => {
                headers.remove(&name);
            }
        }
    }
    validate(&headers, auth)?;
    Ok(headers)
}

pub(super) fn validate(
    headers: &BTreeMap<String, String>,
    auth: ApiAuthentication,
) -> Result<(), AgentConfigError> {
    if headers.len() > 64
        || headers
            .iter()
            .map(|(name, value)| name.len() + value.len())
            .sum::<usize>()
            > 65_536
    {
        return Err(AgentConfigError::InvalidInput(
            "额外请求头超过 64 项或 64 KiB。",
        ));
    }
    for (name, value) in headers {
        if normalized_name(name)? != *name {
            return Err(AgentConfigError::InvalidInput(
                "保存的请求头名称须为规范的小写名称。",
            ));
        }
        if reserved(name, auth) {
            return Err(AgentConfigError::InvalidInput(
                if name == "anthropic-version" {
                    "anthropic-version 由原协议设置，额外请求头不能覆盖。"
                } else {
                    "请求头与协议、传输或所选认证冲突；认证请使用渠道的认证方式和密钥。"
                },
            ));
        }
        if value.len() > 16_384
            || value.trim() != value
            || !value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
            || ureq::http::HeaderValue::from_str(value).is_err()
        {
            return Err(AgentConfigError::InvalidInput(
                "请求头值须为可打印 ASCII 字面值，不能含换行、控制字符或首尾空白。",
            ));
        }
    }
    Ok(())
}

fn normalized_name(name: &str) -> Result<String, AgentConfigError> {
    if name.len() > 128 {
        return Err(AgentConfigError::InvalidInput("请求头名称过长。"));
    }
    ureq::http::header::HeaderName::from_bytes(name.as_bytes())
        .map(|name| name.as_str().to_owned())
        .map_err(|_| AgentConfigError::InvalidInput("请求头名称须为有效的 HTTP 名称。"))
}

fn reserved(name: &str, auth: ApiAuthentication) -> bool {
    matches!(
        name,
        "host"
            | "connection"
            | "content-length"
            | "transfer-encoding"
            | "trailer"
            | "te"
            | "upgrade"
            | "proxy-authorization"
            | "proxy-authenticate"
            | "accept-encoding"
            | "content-type"
            | "accept"
            | "anthropic-version"
    ) || matches!(
        (name, auth),
        ("authorization", ApiAuthentication::Bearer) | ("x-api-key", ApiAuthentication::XApiKey)
    )
}

pub(super) fn masks(headers: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    headers
        .keys()
        .map(|name| (name.clone(), MASK.to_owned()))
        .collect()
}

pub(super) fn native_field(runtime: ConfigRuntime) -> Option<&'static [&'static str]> {
    match runtime {
        ConfigRuntime::Claude => Some(&["env", "ANTHROPIC_CUSTOM_HEADERS"]),
        ConfigRuntime::Codex => Some(&["model_providers", "prismlab", "http_headers"]),
        ConfigRuntime::OpenCode => Some(&["provider", "prismlab", "options", "headers"]),
        ConfigRuntime::Pi => Some(&["models", "providers", "prismlab", "headers"]),
        ConfigRuntime::Kimi => Some(&["providers", "prismlab", "custom_headers"]),
        _ => None,
    }
}

/// The writer and startup attribution compare the same literal carrier value.
pub(super) fn native_value(
    runtime: ConfigRuntime,
    headers: &BTreeMap<String, String>,
) -> Option<Value> {
    if headers.is_empty() {
        return None;
    }
    match runtime {
        ConfigRuntime::Claude => Some(json!(
            headers
                .iter()
                .map(|(name, value)| format!("{name}: {value}"))
                .collect::<Vec<_>>()
                .join("\n")
        )),
        ConfigRuntime::Pi => Some(json!(
            headers
                .iter()
                .map(|(name, value)| (name.clone(), pi_literal(value)))
                .collect::<BTreeMap<_, _>>()
        )),
        ConfigRuntime::Codex | ConfigRuntime::OpenCode | ConfigRuntime::Kimi => {
            Some(json!(headers))
        }
        _ => None,
    }
}

// Pi resolves !commands and $environment references in keys and headers.
// Its native literal escapes keep user-entered values as data.
pub(super) fn pi_literal(value: &str) -> String {
    let escaped = value.replace('$', "$$");
    if escaped.starts_with('!') {
        format!("${escaped}")
    } else {
        escaped
    }
}
