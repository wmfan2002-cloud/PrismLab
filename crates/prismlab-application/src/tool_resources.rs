//! Safe references to user-selected private resources. These values locate a
//! definition; only the existing authorization/grant boundary permits its use.

use serde::{Deserialize, Serialize};

/// A draft names resources; only the trusted host can publish their private
/// capture. Both authorization entry points bind that capture to the same
/// user-confirmed metadata before committing a grant.
pub(crate) fn validate_grant(
    requested: Option<&crate::ToolSelection>,
    resolved: &crate::ResolvedTools,
    actor: &crate::Principal,
) -> Result<(), crate::ApplicationError> {
    use crate::ApplicationError as E;
    let Some(crate::ToolSelection::InheritPlusPinned { resources }) = requested else {
        return if resolved.strategy == "inherit_plus_pinned"
            || !resolved.requested_resources.is_empty()
            || resolved.frozen_set.is_some()
        {
            Err(E::BindingMismatch)
        } else {
            Ok(())
        };
    };
    if actor.role != crate::Role::User {
        return Err(E::Forbidden);
    }
    validate_refs(resources)?;
    let frozen = resolved
        .frozen_set
        .as_ref()
        .ok_or(E::ConfigurationConfirmationRequired)?;
    if resolved.strategy != "inherit_plus_pinned"
        || !resolved.selection_supported
        || frozen.resources != resolved.requested_resources
        || frozen.scope.project_id != actor.project
        || !resources
            .iter()
            .eq(frozen.resources.iter().map(|item| &item.reference))
    {
        return Err(E::BindingMismatch);
    }
    for value in [
        &frozen.snapshot_id,
        &frozen.capture_id,
        &frozen.scope.conversation_id,
    ] {
        crate::customization::identifier(value).map_err(|_| E::InvalidInput)?;
    }
    for resource in &frozen.resources {
        crate::customization::text(&resource.name, false).map_err(|_| E::InvalidInput)?;
    }
    Ok(())
}

pub(crate) fn validate_refs(resources: &[ToolResourceRef]) -> Result<(), crate::ApplicationError> {
    let mut ids = std::collections::BTreeSet::new();
    if resources.is_empty() || resources.len() > 32 {
        return Err(crate::ApplicationError::InvalidInput);
    }
    for resource in resources {
        if resource.resource_id.is_empty()
            || resource.resource_id.len() > 96
            || !resource
                .resource_id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            || !ids.insert(&resource.resource_id)
            || crate::customization_version(&resource.version)
                .ok()
                .is_none_or(|v| v.to_string() != resource.version)
        {
            return Err(crate::ApplicationError::InvalidInput);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolResourceKind {
    Mcp,
    Skill,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolResourceRef {
    pub resource_id: String,
    /// Canonical positive decimal, matching HTTP/application business versions.
    pub version: String,
    pub kind: ToolResourceKind,
}

/// A content snapshot is conversation-scoped; a later grant still binds each
/// use to its Task/Run/attempt. This scope is not an execution authorization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolResourceScope {
    pub project_id: String,
    pub conversation_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolResourceOrigin {
    PrivateUserLibrary,
}

/// Necessary startup/loading actions, not a guarantee of third-party behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceRequirement {
    LaunchProcess,
    ConnectNetwork,
    LoadInstructions,
    UnverifiedDependenciesAndActions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceDataFlow {
    ConfigurationToMcpProcess,
    ConfigurationToMcpEndpoint,
    ToolContentToNativeAndModel,
    PackageTextToNativeAndModel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenToolResource {
    pub reference: ToolResourceRef,
    pub name: String,
    pub source: ToolResourceOrigin,
    pub requirements: Vec<ResourceRequirement>,
    pub data_flow: Vec<ResourceDataFlow>,
}

/// No private definition, content hash of secrets, filesystem path or credentials.
/// The deterministic snapshot id is a locator, not an unguessable bearer token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrozenToolSet {
    pub snapshot_id: String,
    /// Random identity of this published capture, not an authorization token.
    pub capture_id: String,
    pub scope: ToolResourceScope,
    pub resources: Vec<FrozenToolResource>,
}

#[cfg(test)]
#[path = "tests/tool_resources.rs"]
mod tests;
