//! Passive, thread-scoped MCP startup observations. No catalogue query is
//! needed: in Codex those queries can start or refresh MCP connections.

use prismlab_domain::NativeSessionId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpStartupStatus {
    Starting,
    Ready,
    Failed,
    Cancelled,
}

impl McpStartupStatus {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "starting" => Self::Starting,
            "ready" => Self::Ready,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }
}

impl Serialize for McpStartupStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        })
    }
}

impl<'de> Deserialize<'de> for McpStartupStatus {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| serde::de::Error::custom("unknown MCP startup status"))
    }
}

/// Only identifiers and the finite status survive decoding. Native errors,
/// configuration, environment and arbitrary extra fields are never retained.
#[derive(Clone, PartialEq, Eq)]
pub struct McpStartupUpdate {
    pub thread: NativeSessionId,
    pub name: String,
    pub status: McpStartupStatus,
}

impl std::fmt::Debug for McpStartupUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("McpStartupUpdate(<redacted>)")
    }
}

impl McpStartupUpdate {
    /// A missing/null thread cannot establish ownership. Unknown status or
    /// malformed display data is simply unreported, not a protocol failure.
    pub fn from_notification(frame: &Value) -> Option<Self> {
        if frame.get("id").is_some() || frame["method"] != "mcpServer/startupStatus/updated" {
            return None;
        }
        let params = &frame["params"];
        let thread = NativeSessionId::new(params["threadId"].as_str()?).ok()?;
        let name = params["name"].as_str()?;
        if name.is_empty()
            || name.len() > 128
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return None;
        }
        Some(Self {
            thread,
            name: name.into(),
            status: serde_json::from_value(params["status"].clone()).ok()?,
        })
    }
}

#[cfg(test)]
#[path = "../tests/codex_mcp_startup.rs"]
mod tests;
