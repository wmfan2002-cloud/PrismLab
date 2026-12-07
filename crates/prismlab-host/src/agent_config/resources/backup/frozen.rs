//! Frozen versions keep their own capture identities. Public Skill-only
//! versions can travel; private MCP versions stay put and are matched by a
//! keyed proof of the complete original record, not just their file name.

use std::path::{Path, PathBuf};

use prismlab_application::{ContentDigest, ToolResourceRef, ToolResourceScope};
use ring::hmac;
use serde::{Deserialize, Serialize};

use super::{ConfigRestoreItem, PublicDefinition};
use crate::agent_config::{
    AgentConfigError, ConfigBackupCapture, io,
    resources::{StoredDefinition, snapshots::SnapshotRecord},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicFrozenSkill {
    pub snapshot_id: String,
    pub capture_id: String,
    pub scope: ToolResourceScope,
    pub command_id: String,
    pub request: Vec<ToolResourceRef>,
    pub definitions: Vec<PublicDefinition>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateFrozenDependency {
    pub snapshot_id: String,
    pub capture_id: String,
    pub scope: ToolResourceScope,
    pub request: Vec<ToolResourceRef>,
    pub connection_proof: String,
}

fn path(root: &Path, id: &str) -> Result<PathBuf, AgentConfigError> {
    ContentDigest::try_from(id.to_owned()).map_err(|_| AgentConfigError::StorageUnavailable)?;
    Ok(root.join("resource-snapshots").join(format!("{id}.json")))
}

fn proof(key: &hmac::Key, record: &SnapshotRecord) -> Result<String, AgentConfigError> {
    let bytes = serde_json::to_vec(&("prismlab.backup.frozen-record.v1", record))
        .map_err(|_| AgentConfigError::StorageUnavailable)?;
    Ok(hmac::sign(key, &bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn load(root: &Path, id: &str) -> Result<Option<SnapshotRecord>, AgentConfigError> {
    let Some(bytes) = io::read(&path(root, id)?)? else {
        return Ok(None);
    };
    let record: SnapshotRecord =
        serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
    record.check(id)?;
    Ok(Some(record))
}

pub(super) fn capture(
    root: &Path,
    key: &hmac::Key,
    secrets: &[String],
) -> Result<(Vec<PublicFrozenSkill>, Vec<PrivateFrozenDependency>), AgentConfigError> {
    let directory = root.join("resource-snapshots");
    if !io::check_existing_directory(&directory)? {
        return Ok((vec![], vec![]));
    }
    let mut public = vec![];
    let mut private = vec![];
    let mut names = std::fs::read_dir(&directory)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    for name in names {
        let name = name.to_str().ok_or(AgentConfigError::StorageUnavailable)?;
        // Offline recovery retains original bytes beside their exact targets.
        // These journal members are not new frozen resource versions.
        if name.starts_with(".prismlab-original-") || name.starts_with(".prismlab-restoring-") {
            continue;
        }
        let id = name
            .strip_suffix(".json")
            .ok_or(AgentConfigError::StorageUnavailable)?;
        let record = load(root, id)?.ok_or(AgentConfigError::StorageUnavailable)?;
        let mut definitions = vec![];
        let mut sensitive = false;
        for definition in &record.definitions {
            match definition {
                StoredDefinition::Skill {
                    name,
                    description,
                    bundle,
                } => {
                    if std::iter::once(name.as_str())
                        .chain(std::iter::once(description.as_str()))
                        .chain(
                            bundle
                                .files
                                .iter()
                                .flat_map(|file| [file.path.as_str(), file.text.as_str()]),
                        )
                        .any(|text| ConfigBackupCapture::redact_values(text, secrets) != text)
                    {
                        sensitive = true;
                    }
                    definitions.push(PublicDefinition::Skill {
                        name: name.clone(),
                        description: description.clone(),
                        bundle: bundle.clone(),
                    });
                }
                _ => sensitive = true,
            }
        }
        if sensitive {
            private.push(PrivateFrozenDependency {
                snapshot_id: id.into(),
                capture_id: record.capture_id.clone(),
                scope: record.scope.clone(),
                request: record.request.clone(),
                connection_proof: proof(key, &record)?,
            });
        } else {
            public.push(PublicFrozenSkill {
                snapshot_id: id.into(),
                capture_id: record.capture_id,
                scope: record.scope,
                command_id: record.command_id,
                request: record.request,
                definitions,
            });
        }
    }
    Ok((public, private))
}

pub(super) type PreparedFrozenSkills = (
    Vec<(PathBuf, Vec<u8>)>,
    Vec<PathBuf>,
    Vec<ConfigRestoreItem>,
);

pub(super) fn prepare(
    root: &Path,
    public: &[PublicFrozenSkill],
    private: &[PrivateFrozenDependency],
    key: Option<&hmac::Key>,
) -> Result<PreparedFrozenSkills, AgentConfigError> {
    let mut files = vec![];
    let mut blocked_files = vec![];
    let mut items = vec![];
    let mut ids = std::collections::BTreeSet::new();
    for saved in public {
        if !ids.insert(&saved.snapshot_id) {
            return Err(AgentConfigError::StorageUnavailable);
        }
        let definitions = saved
            .definitions
            .iter()
            .map(|definition| match definition {
                PublicDefinition::Skill {
                    name,
                    description,
                    bundle,
                } => Ok(StoredDefinition::Skill {
                    name: name.clone(),
                    description: description.clone(),
                    bundle: bundle.clone(),
                }),
                _ => Err(AgentConfigError::StorageUnavailable),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut record = SnapshotRecord {
            schema_version: 2,
            capture_id: saved.capture_id.clone(),
            scope: saved.scope.clone(),
            command_id: saved.command_id.clone(),
            request: saved.request.clone(),
            definitions,
            private_digest: ContentDigest::from_sha256([0; 32]),
        };
        record.private_digest = record.checksum()?;
        record.check(&saved.snapshot_id)?;
        files.push((
            path(root, &saved.snapshot_id)?,
            serde_json::to_vec_pretty(&record).map_err(|_| AgentConfigError::StorageUnavailable)?,
        ));
        items.push(ConfigRestoreItem {
            kind: "frozen_skill".into(),
            id: saved.snapshot_id.clone(),
            name: "已冻结的 Skill 原版本".into(),
            outcome: "restored".into(),
            required_fields: vec![],
        });
    }
    for saved in private {
        if !ids.insert(&saved.snapshot_id) {
            return Err(AgentConfigError::StorageUnavailable);
        }
        let current = load(root, &saved.snapshot_id)?;
        let public_identity_matches = current.as_ref().is_some_and(|current| {
            current.capture_id == saved.capture_id
                && current.scope == saved.scope
                && current.request == saved.request
        });
        let matched = key.is_some_and(|key| {
            current.as_ref().is_some_and(|current| {
                public_identity_matches
                    && proof(key, current).is_ok_and(|proof| proof == saved.connection_proof)
            })
        });
        // Existing consumers compare FrozenToolSet's public identity. A slot
        // with changed private bytes can still pass that comparison, so retire
        // its exact path through the offline journal rather than only label it.
        if !matched && public_identity_matches {
            blocked_files.push(path(root, &saved.snapshot_id)?);
        }
        let required_fields = if matched {
            vec![]
        } else if public_identity_matches {
            vec!["私有原记录证明不匹配，恢复会隔离该slot，原冻结引用不可继续使用；请在原任务重新配置并批准工具版本".into()]
        } else if current.is_some() {
            vec!["原capture或资源版本不匹配，旧冻结引用不可使用；当前独立capture保留，请在原任务核对并批准需要的工具版本".into()]
        } else {
            vec!["原冻结版本缺失；请在引用它的原任务中核对资源版本，重新配置并批准需要的工具。备份不导入连接凭据".into()]
        };
        items.push(ConfigRestoreItem {
            kind: "frozen_private_resource".into(),
            id: saved.snapshot_id.clone(),
            name: "含私有连接值的冻结资源原版本".into(),
            outcome: if matched {
                "kept_current_private_snapshot"
            } else {
                "needs_values"
            }
            .into(),
            required_fields,
        });
    }
    Ok((files, blocked_files, items))
}
