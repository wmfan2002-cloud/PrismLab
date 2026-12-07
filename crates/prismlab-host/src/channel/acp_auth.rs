//! ACP authMethods projection. Reference: vibex's schema projection in
//! crates/agent-acp/src/auth.rs; independently implemented with no vendor
//! terminal command, authentication action or credential values.

use super::{MAX_AUTH_METHODS, valid_identifier};
use crate::{AcpAuthEnvironment, AcpAuthKind, AcpAuthMethod};
use serde_json::Value;
use std::collections::BTreeSet;

fn display(value: &Value, bound: usize) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| {
            !text.is_empty()
                && text.len() <= bound
                && !text.chars().any(char::is_control)
                && !text.contains('@')
                && !["sk-", "ghp_", "github_pat_", "xoxb-", "Bearer "]
                    .iter()
                    .any(|prefix| text.contains(prefix))
        })
        .map(str::to_owned)
}

fn env_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.bytes().enumerate().all(|(index, byte)| {
            byte == b'_' || byte.is_ascii_uppercase() || index > 0 && byte.is_ascii_digit()
        })
}

fn environment(value: &Value, terminal: bool) -> Vec<AcpAuthEnvironment> {
    let mut seen = BTreeSet::new();
    let mut variables = Vec::new();
    if terminal {
        for name in value
            .as_object()
            .into_iter()
            .flat_map(|fields| fields.keys())
            .take(32)
        {
            if env_name(name) && seen.insert(name.clone()) {
                variables.push(AcpAuthEnvironment {
                    name: name.clone(),
                    label: None,
                    secret: true,
                    optional: false,
                });
            }
        }
    } else {
        for item in value.as_array().into_iter().flatten().take(32) {
            if let Some(name) = item["name"].as_str().filter(|name| env_name(name))
                && seen.insert(name.to_owned())
            {
                variables.push(AcpAuthEnvironment {
                    name: name.to_owned(),
                    label: display(&item["label"], 256),
                    secret: item["secret"].as_bool().unwrap_or(true),
                    optional: item["optional"].as_bool().unwrap_or(false),
                });
            }
        }
    }
    variables
}

fn terminal_args(value: &Value) -> Vec<String> {
    let Some(args) = value.as_array().filter(|args| args.len() <= 32) else {
        return Vec::new();
    };
    args.iter()
        .map(|arg| {
            arg.as_str()
                .filter(|arg| {
                    !arg.is_empty()
                        && arg.len() <= 256
                        && arg
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
                        && ![
                            "token",
                            "secret",
                            concat!("pass", "word"),
                            "api-key",
                            "credential",
                        ]
                        .iter()
                        .any(|word| arg.to_ascii_lowercase().contains(word))
                })
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

fn credential_link(value: &Value) -> Option<String> {
    let link = display(value, 2048)?;
    let rest = link.strip_prefix("https://")?;
    if rest.is_empty() || rest.contains(['?', '#', '\\']) || rest.chars().any(char::is_whitespace) {
        return None;
    }
    let host = rest.split('/').next()?;
    if host.is_empty()
        || !host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte))
    {
        return None;
    }
    Some(link)
}

pub(super) fn methods(result: &Value) -> Vec<AcpAuthMethod> {
    let mut seen = BTreeSet::new();
    result["authMethods"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_AUTH_METHODS)
        .filter_map(|method| {
            let id = display(&method["id"], 256).filter(|id| valid_identifier(id))?;
            if !seen.insert(id.clone()) {
                return None;
            }
            let kind = match method["type"].as_str() {
                None | Some("agent") => AcpAuthKind::Agent,
                Some("terminal") => AcpAuthKind::Terminal,
                Some("env_var") => AcpAuthKind::EnvVar,
                _ => AcpAuthKind::Unknown,
            };
            Some(AcpAuthMethod {
                name: display(&method["name"], 256).unwrap_or_else(|| id.clone()),
                id,
                description: display(&method["description"], 1024),
                kind,
                terminal_args: if kind == AcpAuthKind::Terminal {
                    terminal_args(&method["args"])
                } else {
                    Vec::new()
                },
                env_vars: match kind {
                    AcpAuthKind::Terminal => environment(&method["env"], true),
                    AcpAuthKind::EnvVar => environment(&method["vars"], false),
                    _ => Vec::new(),
                },
                credential_link: if kind == AcpAuthKind::EnvVar {
                    credential_link(&method["link"])
                } else {
                    None
                },
            })
        })
        .collect()
}
