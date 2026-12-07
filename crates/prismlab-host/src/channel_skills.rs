//! A sanitized inventory of native-listed Pi Skill metadata. Descriptions,
//! filesystem paths, package sources and native error text are never retained.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeSkillsFailure {
    RequestFailed,
    InvalidResponse,
    Timeout,
    TransportUnavailable,
    ProcessExited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeSkillScope {
    User,
    Project,
    Temporary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeSkillOrigin {
    Package,
    TopLevel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeSkillEntry {
    pub name: String,
    pub scope: Option<NativeSkillScope>,
    pub origin: Option<NativeSkillOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum NativeSkillsReport {
    Reported {
        entries: Vec<NativeSkillEntry>,
        truncated: bool,
    },
    Failed {
        reason: NativeSkillsFailure,
    },
}

pub(crate) fn pi_skills_report(frame: &Value) -> NativeSkillsReport {
    let failed = |reason| NativeSkillsReport::Failed { reason };
    if frame["command"] != "get_commands" || !frame["success"].is_boolean() {
        return failed(NativeSkillsFailure::InvalidResponse);
    }
    if frame["success"] == false {
        return failed(NativeSkillsFailure::RequestFailed);
    }
    let Some(commands) = frame["data"]["commands"].as_array() else {
        return failed(NativeSkillsFailure::InvalidResponse);
    };
    let mut entries = Vec::new();
    let mut truncated = false;
    for command in commands {
        match command["source"].as_str() {
            Some("extension" | "prompt") => continue,
            Some("skill") => {}
            _ => {
                truncated = true;
                continue;
            }
        }
        let name = command["name"]
            .as_str()
            .and_then(|name| name.strip_prefix("skill:"));
        let Some(name) = name.filter(|name| {
            !name.is_empty()
                && name.len() <= 128
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        }) else {
            truncated = true;
            continue;
        };
        if entries.len() == 256 {
            truncated = true;
            continue;
        }
        entries.push(NativeSkillEntry {
            name: name.into(),
            scope: serde_json::from_value(command["sourceInfo"]["scope"].clone()).ok(),
            origin: serde_json::from_value(command["sourceInfo"]["origin"].clone()).ok(),
        });
    }
    NativeSkillsReport::Reported { entries, truncated }
}

#[cfg(test)]
#[path = "tests/channel_skills.rs"]
mod tests;
