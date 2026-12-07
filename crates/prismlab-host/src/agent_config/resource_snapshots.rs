//! Immutable private versions captured from the one user resource library.
//! A complete record is the publication marker and idempotent replay receipt.
//! This cooperative-lock protocol is not an OS CAS or a power-loss guarantee.
//! Frozen data is not execution authority and this module starts no process.

use std::{collections::BTreeSet, fmt, path::PathBuf};

use prismlab_application::{
    ContentDigest, FrozenToolResource, FrozenToolSet, ResourceDataFlow, ResourceRequirement,
    ToolResourceKind, ToolResourceOrigin, ToolResourceRef, ToolResourceScope,
};
use serde::{Deserialize, Serialize};

use super::{
    AgentConfigError, AgentConfigService, MAX_LIBRARY_BYTES, McpTransport, StoredDefinition, io,
    load, validate, validation,
};

const SCHEMA: u32 = 2;
const MAX_SELECTED: usize = 32;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SnapshotRecord {
    pub(super) schema_version: u32,
    pub(super) capture_id: String,
    pub(super) scope: ToolResourceScope,
    pub(super) command_id: String,
    pub(super) request: Vec<ToolResourceRef>,
    pub(super) definitions: Vec<StoredDefinition>,
    /// This hashes secret-bearing bytes and therefore NEVER leaves private storage.
    pub(super) private_digest: ContentDigest,
}

impl fmt::Debug for SnapshotRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SnapshotRecord([REDACTED])")
    }
}

fn invalid() -> AgentConfigError {
    AgentConfigError::InvalidInput("冻结资源的归属、版本或选择不符合要求。")
}

fn opaque_id(value: &str) -> Result<(), AgentConfigError> {
    if value.len() > 512 || prismlab_domain::TaskId::new(value).is_err() {
        return Err(invalid());
    }
    Ok(())
}

fn validate_scope(scope: &ToolResourceScope) -> Result<(), AgentConfigError> {
    opaque_id(&scope.project_id)?;
    opaque_id(&scope.conversation_id)
}

fn validate_request(request: &[ToolResourceRef]) -> Result<(), AgentConfigError> {
    if request.is_empty() || request.len() > MAX_SELECTED {
        return Err(invalid());
    }
    let mut ids = BTreeSet::new();
    for resource in request {
        validation::identifier(&resource.resource_id)?;
        if resource
            .version
            .parse::<u64>()
            .ok()
            .is_none_or(|version| version == 0 || version.to_string() != resource.version)
            || !ids.insert(&resource.resource_id)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn digest(value: &impl Serialize) -> Result<ContentDigest, AgentConfigError> {
    let bytes = serde_json::to_vec(value).map_err(|_| AgentConfigError::StorageUnavailable)?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &bytes);
    let mut hash = [0_u8; 32];
    hash.copy_from_slice(digest.as_ref());
    Ok(ContentDigest::from_sha256(hash))
}

fn slot(scope: &ToolResourceScope, command_id: &str) -> Result<String, AgentConfigError> {
    // Only nonsecret scope/command identity enters this public locator. Request
    // fields must not enter the key: same-command/different-request is conflict.
    Ok(digest(&("prismlab.resource-freeze.v1", scope, command_id))?
        .as_str()
        .into())
}

fn path(service: &AgentConfigService, id: &str) -> Result<PathBuf, AgentConfigError> {
    ContentDigest::try_from(id.to_owned()).map_err(|_| invalid())?;
    Ok(service
        .check_root()
        .join("resource-snapshots")
        .join(format!("{id}.json")))
}

fn kind(definition: &StoredDefinition) -> Option<ToolResourceKind> {
    match definition {
        StoredDefinition::Mcp { .. } => Some(ToolResourceKind::Mcp),
        StoredDefinition::Skill { .. } => Some(ToolResourceKind::Skill),
        StoredDefinition::Prompt { .. } => None,
    }
}

impl SnapshotRecord {
    pub(super) fn checksum(&self) -> Result<ContentDigest, AgentConfigError> {
        digest(&(
            "prismlab.private-resource-record.v2",
            self.schema_version,
            &self.capture_id,
            &self.scope,
            &self.command_id,
            &self.request,
            &self.definitions,
        ))
    }

    pub(super) fn check(&self, id: &str) -> Result<(), AgentConfigError> {
        if self.schema_version != SCHEMA {
            return Err(AgentConfigError::UnsupportedSchema);
        }
        if self.capture_id.len() != 32
            || !self
                .capture_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        validate_scope(&self.scope).map_err(|_| AgentConfigError::StorageUnavailable)?;
        opaque_id(&self.command_id).map_err(|_| AgentConfigError::StorageUnavailable)?;
        validate_request(&self.request).map_err(|_| AgentConfigError::StorageUnavailable)?;
        if slot(&self.scope, &self.command_id)? != id
            || self.definitions.len() != self.request.len()
            || self.checksum()? != self.private_digest
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        for (reference, definition) in self.request.iter().zip(&self.definitions) {
            validate(definition).map_err(|_| AgentConfigError::StorageUnavailable)?;
            if kind(definition) != Some(reference.kind) {
                return Err(AgentConfigError::StorageUnavailable);
            }
        }
        Ok(())
    }

    fn manifest(&self, id: String) -> FrozenToolSet {
        let resources = self
            .request
            .iter()
            .zip(&self.definitions)
            .map(|(reference, definition)| {
                let (requirements, data_flow) = match definition {
                    StoredDefinition::Mcp {
                        transport: McpTransport::Stdio,
                        ..
                    } => (
                        vec![
                            ResourceRequirement::LaunchProcess,
                            ResourceRequirement::UnverifiedDependenciesAndActions,
                        ],
                        vec![
                            ResourceDataFlow::ConfigurationToMcpProcess,
                            ResourceDataFlow::ToolContentToNativeAndModel,
                        ],
                    ),
                    StoredDefinition::Mcp {
                        transport: McpTransport::Http,
                        ..
                    } => (
                        vec![
                            ResourceRequirement::ConnectNetwork,
                            ResourceRequirement::UnverifiedDependenciesAndActions,
                        ],
                        vec![
                            ResourceDataFlow::ConfigurationToMcpEndpoint,
                            ResourceDataFlow::ToolContentToNativeAndModel,
                        ],
                    ),
                    StoredDefinition::Skill { .. } => (
                        vec![
                            ResourceRequirement::LoadInstructions,
                            ResourceRequirement::UnverifiedDependenciesAndActions,
                        ],
                        vec![ResourceDataFlow::PackageTextToNativeAndModel],
                    ),
                    // Unreachable after check/selection validation; never accepted
                    // as a Skill or an executable resource.
                    StoredDefinition::Prompt { .. } => (vec![], vec![]),
                };
                FrozenToolResource {
                    reference: reference.clone(),
                    name: definition.identity().1.into(),
                    source: ToolResourceOrigin::PrivateUserLibrary,
                    requirements,
                    data_flow,
                }
            })
            .collect();
        FrozenToolSet {
            snapshot_id: id,
            capture_id: self.capture_id.clone(),
            scope: self.scope.clone(),
            resources,
        }
    }
}

fn read_record(
    service: &AgentConfigService,
    id: &str,
) -> Result<Option<SnapshotRecord>, AgentConfigError> {
    let Some(bytes) = io::read(&path(service, id)?)? else {
        return Ok(None);
    };
    let record: SnapshotRecord =
        serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
    record.check(id)?;
    Ok(Some(record))
}

impl AgentConfigService {
    /// Safe exact-version metadata for user confirmation; never discovers or starts tools.
    pub fn preview_resources(
        &self,
        scope: &ToolResourceScope,
        request: &[ToolResourceRef],
    ) -> Result<Vec<FrozenToolResource>, AgentConfigError> {
        validate_scope(scope)?;
        validate_request(request)?;
        let _lock = io::lock(self.check_root())?;
        let library = load(self)?;
        let definitions = request
            .iter()
            .map(|reference| {
                let item = library
                    .items
                    .get(&reference.resource_id)
                    .ok_or(AgentConfigError::NotFound)?;
                if item.version.to_string() != reference.version {
                    return Err(AgentConfigError::VersionConflict);
                }
                if kind(&item.definition) != Some(reference.kind) {
                    return Err(invalid());
                }
                if item.skill_import.as_ref().is_some_and(|review| review.held) {
                    return Err(AgentConfigError::ConfirmationRequired);
                }
                if item.oauth_enabled
                    && let StoredDefinition::Mcp { headers, .. } = &item.definition
                    && !headers
                        .keys()
                        .any(|name| name.eq_ignore_ascii_case("authorization"))
                {
                    return Err(AgentConfigError::InvalidInput(
                        "已网页登录的MCP由Lab按需调用，请使用按需入口而非固定原生附加。",
                    ));
                }
                Ok(item.definition.clone())
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SnapshotRecord {
            schema_version: SCHEMA,
            capture_id: String::new(),
            scope: scope.clone(),
            command_id: String::new(),
            request: request.to_vec(),
            definitions,
            private_digest: ContentDigest::from_sha256([0; 32]),
        }
        .manifest(String::new())
        .resources)
    }

    /// Trusted launch handle; private definitions have no serialization or public accessor.
    pub fn captured_resources(
        &self,
        scope: &ToolResourceScope,
        expected: &FrozenToolSet,
    ) -> Result<super::CapturedResources, AgentConfigError> {
        validate_scope(scope)?;
        if expected.scope != *scope {
            return Err(invalid());
        }
        let _lock = io::lock(self.check_root())?;
        let record = read_record(self, &expected.snapshot_id)?.ok_or(AgentConfigError::NotFound)?;
        if record.manifest(expected.snapshot_id.clone()) != *expected {
            return Err(invalid());
        }
        Ok(super::CapturedResources {
            manifest: expected.clone(),
            definitions: record.definitions,
        })
    }
    /// Content capture only. The trusted caller must still commit its ordinary
    /// execution grant, and check control/budget before any native preparation.
    pub fn freeze_resources(
        &self,
        scope: &ToolResourceScope,
        command_id: &str,
        request: &[ToolResourceRef],
    ) -> Result<FrozenToolSet, AgentConfigError> {
        validate_scope(scope)?;
        opaque_id(command_id)?;
        validate_request(request)?;
        let id = slot(scope, command_id)?;
        let _lock = io::lock(self.check_root())?;
        // Replay first: editing/deleting/corrupting the current library cannot
        // substitute a newer definition for a completed private capture.
        if let Some(record) = read_record(self, &id)? {
            if record.scope != *scope
                || record.command_id != command_id
                || record.request != request
            {
                return Err(AgentConfigError::CommandConflict);
            }
            return Ok(record.manifest(id));
        }
        let library = load(self)?;
        let mut definitions = Vec::with_capacity(request.len());
        for reference in request {
            let resource = library
                .items
                .get(&reference.resource_id)
                .ok_or(AgentConfigError::NotFound)?;
            if resource.version.to_string() != reference.version {
                return Err(AgentConfigError::VersionConflict);
            }
            if kind(&resource.definition) != Some(reference.kind) {
                return Err(invalid());
            }
            if resource
                .skill_import
                .as_ref()
                .is_some_and(|review| review.held)
            {
                return Err(AgentConfigError::ConfirmationRequired);
            }
            if resource.oauth_enabled
                && let StoredDefinition::Mcp { headers, .. } = &resource.definition
                && !headers
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case("authorization"))
            {
                return Err(AgentConfigError::InvalidInput(
                    "已网页登录的MCP由Lab按需调用，请使用按需入口而非固定原生附加。",
                ));
            }
            definitions.push(resource.definition.clone());
        }
        let mut record = SnapshotRecord {
            schema_version: SCHEMA,
            // Distinguish independent captures with identical public names and
            // versions, including a new root or a recreated missing slot.
            capture_id: io::random_id()?,
            scope: scope.clone(),
            command_id: command_id.into(),
            request: request.to_vec(),
            definitions,
            private_digest: ContentDigest::from_sha256([0; 32]),
        };
        record.private_digest = record.checksum()?;
        record.check(&id)?;
        let bytes =
            serde_json::to_vec(&record).map_err(|_| AgentConfigError::StorageUnavailable)?;
        if bytes.len() > MAX_LIBRARY_BYTES {
            return Err(AgentConfigError::InvalidInput(
                "所选冻结资源超过私有记录容量限制。",
            ));
        }
        // Existing atomic tmp+fsync+rename under the same store lock. Never
        // create_private directly at the final slot or overwrite a known slot.
        io::write_private(&path(self, &id)?, &bytes)?;
        Ok(record.manifest(id))
    }

    /// Verify the original private content and safe manifest without reading the
    /// current library. No secret-bearing result is exposed by this public API.
    pub fn restore_frozen_resources(
        &self,
        scope: &ToolResourceScope,
        expected: &FrozenToolSet,
    ) -> Result<FrozenToolSet, AgentConfigError> {
        validate_scope(scope)?;
        if expected.scope != *scope {
            return Err(invalid());
        }
        let _lock = io::lock(self.check_root())?;
        let record = read_record(self, &expected.snapshot_id)?.ok_or(AgentConfigError::NotFound)?;
        let manifest = record.manifest(expected.snapshot_id.clone());
        if manifest != *expected {
            return Err(invalid());
        }
        Ok(manifest)
    }
}
