//! A factual, frozen record of the inputs delivered to one Run.
//!
//! Manifests intentionally contain identities, versions, content digests and
//! byte counts rather than source contents or runtime configuration. In
//! particular, an on-demand Skill reference is metadata, not delivered text.

use std::{collections::BTreeMap, error::Error, fmt};

use prismlab_domain::{McpRoutingDecision, SkillInjectionAccounting};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

pub const CONTEXT_MANIFEST_VERSION: u32 = 1;
pub const MAX_MANIFEST_COLLECTION_ITEMS: usize = 4_096;
pub const MAX_MANIFEST_TEXT_BYTES: usize = 4_096;
pub const MAX_MANIFEST_INJECTED_BYTES: u64 = 1 << 40;

fn default_manifest_version() -> u32 {
    CONTEXT_MANIFEST_VERSION
}

/// Inputs captured for a single immutable Run attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextManifest {
    #[serde(default = "default_manifest_version")]
    pub manifest_version: u32,
    pub run_id: String,
    pub task_id: String,
    pub revision: u32,
    pub captured_at_ms: u64,
    pub coordinator_instance: Option<String>,
    pub executor_instance: String,
    pub team_members: Vec<ManifestMember>,
    pub materials: Vec<ManifestMaterial>,
    pub skills: Vec<ManifestSkill>,
    pub mcp_servers: Vec<ManifestMcpServer>,
    pub total_injected_bytes: u64,
    pub truncated: bool,
}

impl Default for ContextManifest {
    fn default() -> Self {
        Self {
            manifest_version: CONTEXT_MANIFEST_VERSION,
            run_id: String::new(),
            task_id: String::new(),
            revision: 0,
            captured_at_ms: 0,
            coordinator_instance: None,
            executor_instance: String::new(),
            team_members: Vec::new(),
            materials: Vec::new(),
            skills: Vec::new(),
            mcp_servers: Vec::new(),
            total_injected_bytes: 0,
            truncated: false,
        }
    }
}

impl ContextManifest {
    /// Build a manifest and derive its aggregate input-byte count from the
    /// individually recorded deliveries.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        run_id: impl Into<String>,
        task_id: impl Into<String>,
        revision: u32,
        captured_at_ms: u64,
        coordinator_instance: Option<String>,
        executor_instance: impl Into<String>,
        team_members: Vec<ManifestMember>,
        materials: Vec<ManifestMaterial>,
        skills: Vec<ManifestSkill>,
        mcp_servers: Vec<ManifestMcpServer>,
        truncated: bool,
    ) -> Result<Self, ManifestError> {
        let mut manifest = Self {
            run_id: run_id.into(),
            task_id: task_id.into(),
            revision,
            captured_at_ms,
            coordinator_instance,
            executor_instance: executor_instance.into(),
            team_members,
            materials,
            skills,
            mcp_servers,
            truncated,
            ..Self::default()
        };
        manifest.total_injected_bytes = manifest.computed_injected_bytes()?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Freeze resource choices from an already-computed MCP routing decision
    /// and per-Skill delivery accounting. This only copies the routed tool
    /// identities and hashes delivered Skill content; it never connects to MCP.
    ///
    /// Each MCP server's `injected_bytes` is the sum of UTF-8 description bytes
    /// in that decision's active tools. Deferred tools are not recorded.
    #[allow(clippy::too_many_arguments)]
    pub fn from_routing_and_skills(
        run_id: impl Into<String>,
        task_id: impl Into<String>,
        revision: u32,
        captured_at_ms: u64,
        coordinator_instance: Option<String>,
        executor_instance: impl Into<String>,
        team_members: Vec<ManifestMember>,
        materials: Vec<ManifestMaterial>,
        skills: Vec<ManifestSkillInput<'_>>,
        routing_decision: &McpRoutingDecision,
        truncated: bool,
    ) -> Result<Self, ManifestError> {
        if skills.len() > MAX_MANIFEST_COLLECTION_ITEMS
            || routing_decision.active_tools.len() > MAX_MANIFEST_COLLECTION_ITEMS
        {
            return Err(ManifestError::CollectionTooLarge);
        }
        if routing_decision
            .active_tools
            .len()
            .checked_add(routing_decision.deferred_count)
            != Some(routing_decision.total_catalog_tools)
        {
            return Err(ManifestError::InvalidRoutingDecision);
        }

        let skills = skills
            .into_iter()
            .map(ManifestSkill::from_skill_accounting_input)
            .collect::<Result<Vec<_>, _>>()?;
        let mcp_servers = mcp_servers_from_routing_decision(routing_decision)?;
        Self::new(
            run_id,
            task_id,
            revision,
            captured_at_ms,
            coordinator_instance,
            executor_instance,
            team_members,
            materials,
            skills,
            mcp_servers,
            truncated,
        )
    }

    /// Check identity, metadata, delivery-mode and aggregate-byte invariants.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.manifest_version == 0 || self.manifest_version > CONTEXT_MANIFEST_VERSION {
            return Err(ManifestError::UnsupportedVersion);
        }
        if self.run_id.trim().is_empty()
            || self.task_id.trim().is_empty()
            || self.executor_instance.trim().is_empty()
            || self.revision == 0
            || self.captured_at_ms == 0
        {
            return Err(ManifestError::MissingRunIdentity);
        }

        check_metadata(&self.run_id)?;
        check_metadata(&self.task_id)?;
        check_metadata(&self.executor_instance)?;
        if let Some(coordinator) = &self.coordinator_instance {
            check_metadata(coordinator)?;
        }

        for collection_len in [
            self.team_members.len(),
            self.materials.len(),
            self.skills.len(),
            self.mcp_servers.len(),
        ] {
            if collection_len > MAX_MANIFEST_COLLECTION_ITEMS {
                return Err(ManifestError::CollectionTooLarge);
            }
        }

        for member in &self.team_members {
            check_metadata(&member.instance_id)?;
            check_metadata(&member.role)?;
            check_optional_metadata(member.display_name.as_deref())?;
            check_optional_metadata(member.model.as_deref())?;
            check_optional_metadata(member.thinking.as_deref())?;
        }

        for material in &self.materials {
            check_metadata(&material.material_id)?;
            check_metadata(&material.display_name)?;
            if material.version == 0 {
                return Err(ManifestError::InvalidMetadata);
            }
            check_sha256(&material.content_sha256)?;
            check_injected_bytes(material.injected_bytes)?;
        }

        for skill in &self.skills {
            check_metadata(&skill.skill_id)?;
            check_optional_metadata(skill.version.as_deref())?;
            check_metadata(&skill.reference_path)?;
            check_injected_bytes(skill.injected_bytes)?;
            match skill.delivery_mode {
                SkillDeliveryMode::FullInjected => {
                    let digest = skill
                        .core_sha256
                        .as_deref()
                        .ok_or(ManifestError::MissingSkillDigest)?;
                    check_sha256(digest)?;
                    if skill.injected_bytes == 0 {
                        return Err(ManifestError::InvalidSkillDelivery);
                    }
                }
                SkillDeliveryMode::OnDemandReference => {
                    if skill.injected_bytes != 0 || skill.core_sha256.is_some() {
                        return Err(ManifestError::InvalidSkillDelivery);
                    }
                }
            }
        }

        for server in &self.mcp_servers {
            check_metadata(&server.server_id)?;
            check_metadata(&server.display_name)?;
            check_injected_bytes(server.injected_bytes)?;
            if server.tools.len() > MAX_MANIFEST_COLLECTION_ITEMS {
                return Err(ManifestError::CollectionTooLarge);
            }
            for tool in &server.tools {
                check_metadata(tool)?;
            }
        }

        if self.computed_injected_bytes()? != self.total_injected_bytes {
            return Err(ManifestError::InjectedByteTotalMismatch);
        }
        Ok(())
    }

    /// Hash the canonical serde representation of the frozen manifest.
    ///
    /// Struct field order and vector order are stable, so equivalent manifests
    /// built from the same ordered inputs have the same SHA-256 digest.
    pub fn digest_sha256(&self) -> Result<String, ManifestError> {
        self.validate()?;
        let encoded = serde_json::to_vec(self).map_err(|_| ManifestError::Serialization)?;
        Ok(sha256_hex(&encoded))
    }

    fn computed_injected_bytes(&self) -> Result<u64, ManifestError> {
        let materials = self
            .materials
            .iter()
            .try_fold(0_u64, |sum, item| sum.checked_add(item.injected_bytes))
            .ok_or(ManifestError::InjectedByteTotalOverflow)?;
        let skills = self.skills.iter().try_fold(0_u64, |sum, item| {
            let delivered = match item.delivery_mode {
                SkillDeliveryMode::FullInjected => item.injected_bytes,
                SkillDeliveryMode::OnDemandReference => 0,
            };
            sum.checked_add(delivered)
        });
        let skills = skills.ok_or(ManifestError::InjectedByteTotalOverflow)?;
        let mcp = self
            .mcp_servers
            .iter()
            .try_fold(0_u64, |sum, item| sum.checked_add(item.injected_bytes))
            .ok_or(ManifestError::InjectedByteTotalOverflow)?;
        let total = materials
            .checked_add(skills)
            .and_then(|sum| sum.checked_add(mcp))
            .ok_or(ManifestError::InjectedByteTotalOverflow)?;
        if total > MAX_MANIFEST_INJECTED_BYTES {
            return Err(ManifestError::InjectedBytesTooLarge);
        }
        Ok(total)
    }
}

/// A team snapshot member visible to this Run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManifestMember {
    pub instance_id: String,
    pub role: String,
    pub display_name: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
}

/// A material version actually included in the Run input.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManifestMaterial {
    pub material_id: String,
    pub version: u64,
    pub display_name: String,
    pub content_sha256: String,
    pub injected_bytes: u64,
}

/// Whether the complete core Skill document was in the input or only
/// discoverable by a later on-demand read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillDeliveryMode {
    FullInjected,
    /// The safe default for older serialized manifests with no delivery field.
    #[default]
    OnDemandReference,
}

/// Skill provenance and the precise delivery claim for this Run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManifestSkill {
    pub skill_id: String,
    pub version: Option<String>,
    pub delivery_mode: SkillDeliveryMode,
    pub reference_path: String,
    /// Present only when the complete core `SKILL.md` was delivered.
    pub core_sha256: Option<String>,
    /// Always zero for `OnDemandReference`.
    pub injected_bytes: u64,
}

/// Ephemeral source data used to build a frozen Skill record.
///
/// The complete Markdown is hashed and counted only for `Injected`; it is
/// never copied into the resulting manifest. For `OnDemand`, the text is not
/// counted even if the caller has read it locally.
pub struct ManifestSkillInput<'a> {
    pub skill_id: &'a str,
    pub version: Option<&'a str>,
    pub reference_path: &'a str,
    pub accounting: SkillInjectionAccounting,
    pub complete_core_markdown: Option<&'a str>,
}

impl fmt::Debug for ManifestSkillInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManifestSkillInput")
            .field("skill_id", &self.skill_id)
            .field("version", &self.version)
            .field("reference_path", &self.reference_path)
            .field("accounting", &self.accounting)
            .field(
                "complete_core_markdown_present",
                &self.complete_core_markdown.is_some(),
            )
            .finish()
    }
}

impl ManifestSkill {
    /// Record the complete core Skill text as delivered, without retaining it.
    pub fn full_injected(
        skill_id: impl Into<String>,
        version: Option<String>,
        reference_path: impl Into<String>,
        core_markdown: &str,
    ) -> Result<Self, ManifestError> {
        if core_markdown.is_empty() {
            return Err(ManifestError::InvalidSkillDelivery);
        }
        Ok(Self {
            skill_id: skill_id.into(),
            version,
            delivery_mode: SkillDeliveryMode::FullInjected,
            reference_path: reference_path.into(),
            core_sha256: Some(sha256_hex(core_markdown.as_bytes())),
            injected_bytes: u64::try_from(core_markdown.len())
                .map_err(|_| ManifestError::InjectedBytesTooLarge)?,
        })
    }

    /// Record only a Skill reference. This contributes zero delivered bytes.
    pub fn on_demand_reference(
        skill_id: impl Into<String>,
        version: Option<String>,
        reference_path: impl Into<String>,
    ) -> Self {
        Self {
            skill_id: skill_id.into(),
            version,
            delivery_mode: SkillDeliveryMode::OnDemandReference,
            reference_path: reference_path.into(),
            core_sha256: None,
            injected_bytes: 0,
        }
    }

    /// Adapt domain delivery accounting without turning an on-demand read into
    /// an injection claim.
    pub fn from_skill_accounting(
        skill_id: impl Into<String>,
        version: Option<String>,
        reference_path: impl Into<String>,
        accounting: SkillInjectionAccounting,
        complete_core_markdown: Option<&str>,
    ) -> Result<Self, ManifestError> {
        match accounting {
            SkillInjectionAccounting::Injected => Self::full_injected(
                skill_id,
                version,
                reference_path,
                complete_core_markdown.ok_or(ManifestError::InvalidSkillDelivery)?,
            ),
            SkillInjectionAccounting::OnDemand => {
                Ok(Self::on_demand_reference(skill_id, version, reference_path))
            }
        }
    }

    fn from_skill_accounting_input(input: ManifestSkillInput<'_>) -> Result<Self, ManifestError> {
        Self::from_skill_accounting(
            input.skill_id,
            input.version.map(str::to_owned),
            input.reference_path,
            input.accounting,
            input.complete_core_markdown,
        )
    }
}

fn mcp_servers_from_routing_decision(
    routing_decision: &McpRoutingDecision,
) -> Result<Vec<ManifestMcpServer>, ManifestError> {
    let mut servers: BTreeMap<String, (Vec<String>, u64)> = BTreeMap::new();
    for tool in &routing_decision.active_tools {
        let description_bytes = u64::try_from(tool.description.len())
            .map_err(|_| ManifestError::InjectedBytesTooLarge)?;
        let (tools, injected_bytes) = servers.entry(tool.server_id.clone()).or_default();
        tools.push(tool.tool_name.clone());
        *injected_bytes = injected_bytes
            .checked_add(description_bytes)
            .ok_or(ManifestError::InjectedByteTotalOverflow)?;
    }

    Ok(servers
        .into_iter()
        .map(|(server_id, (mut tools, injected_bytes))| {
            tools.sort_unstable();
            ManifestMcpServer {
                // The domain catalog contains an identity, not a display name.
                display_name: server_id.clone(),
                server_id,
                tools,
                injected_bytes,
            }
        })
        .collect())
}

/// A selected MCP server and the tool definitions exposed to this Run.
///
/// Credential headers, environment maps and secret values deliberately have
/// no representation in this type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManifestMcpServer {
    pub server_id: String,
    pub display_name: String,
    pub tools: Vec<String>,
    /// Bytes of tool/server descriptions delivered to the model input.
    pub injected_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    UnsupportedVersion,
    MissingRunIdentity,
    InvalidMetadata,
    SensitiveValue,
    CollectionTooLarge,
    InvalidSha256,
    InvalidInjectedByteCount,
    InjectedByteTotalOverflow,
    InjectedBytesTooLarge,
    InjectedByteTotalMismatch,
    MissingSkillDigest,
    InvalidSkillDelivery,
    InvalidRoutingDecision,
    Serialization,
}

impl ManifestError {
    pub fn code(self) -> &'static str {
        match self {
            Self::UnsupportedVersion => "context_manifest_version_unsupported",
            Self::MissingRunIdentity => "context_manifest_identity_missing",
            Self::InvalidMetadata => "context_manifest_metadata_invalid",
            Self::SensitiveValue => "context_manifest_sensitive_value_rejected",
            Self::CollectionTooLarge => "context_manifest_collection_too_large",
            Self::InvalidSha256 => "context_manifest_sha256_invalid",
            Self::InvalidInjectedByteCount => "context_manifest_injected_byte_count_invalid",
            Self::InjectedByteTotalOverflow => "context_manifest_byte_total_overflow",
            Self::InjectedBytesTooLarge => "context_manifest_injected_bytes_too_large",
            Self::InjectedByteTotalMismatch => "context_manifest_byte_total_mismatch",
            Self::MissingSkillDigest => "context_manifest_skill_digest_missing",
            Self::InvalidSkillDelivery => "context_manifest_skill_delivery_invalid",
            Self::InvalidRoutingDecision => "context_manifest_routing_decision_invalid",
            Self::Serialization => "context_manifest_serialization_failed",
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl Error for ManifestError {}

fn check_optional_metadata(value: Option<&str>) -> Result<(), ManifestError> {
    value.map_or(Ok(()), check_metadata)
}

fn check_metadata(value: &str) -> Result<(), ManifestError> {
    if value.trim().is_empty() || value.len() > MAX_MANIFEST_TEXT_BYTES {
        return Err(ManifestError::InvalidMetadata);
    }
    if contains_sensitive_material(value) {
        return Err(ManifestError::SensitiveValue);
    }
    Ok(())
}

/// Reject common explicit credential encodings before metadata is persisted.
/// Credential-bearing fields are intentionally absent from the manifest
/// schema; this catches accidental placement in an identity or label field.
fn contains_sensitive_material(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let markers = [
        "authorization:",
        "proxy-authorization:",
        "x-api-key:",
        "api_key=",
        "api-key=",
        "access_token=",
        "refresh_token=",
        "client_secret=",
        "password=",
        "secret=",
        "bearer ",
        "basic ",
        "sk-ant-api",
        "github_pat_",
        "ghp_",
        "gho_",
        "xoxb-",
        "xoxp-",
    ];
    if markers.iter().any(|marker| lower.contains(marker)) {
        return true;
    }

    // Environment variable assignments are never valid manifest labels.
    value.split_whitespace().any(|part| {
        let Some((name, _)) = part.split_once('=') else {
            return false;
        };
        !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
            && name.bytes().any(|byte| byte.is_ascii_uppercase())
    })
}

fn check_injected_bytes(bytes: u64) -> Result<(), ManifestError> {
    if bytes > MAX_MANIFEST_INJECTED_BYTES {
        return Err(ManifestError::InjectedBytesTooLarge);
    }
    Ok(())
}

fn check_sha256(value: &str) -> Result<(), ManifestError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ManifestError::InvalidSha256);
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismlab_domain::{McpToolCatalogEntry, route_mcp_tools};

    fn sample_manifest() -> ContextManifest {
        let skill = ManifestSkill::full_injected(
            "analysis",
            Some("2".to_owned()),
            "skills/analysis/SKILL.md",
            "# Analysis\nUse the verified evidence.",
        )
        .expect("full Skill input is valid");
        ContextManifest::new(
            "run-01",
            "task-01",
            3,
            1_795_478_400_000,
            Some("codex-main".to_owned()),
            "claude-worker-2",
            vec![ManifestMember {
                instance_id: "codex-main".to_owned(),
                role: "coordinator".to_owned(),
                display_name: Some("Codex".to_owned()),
                model: Some("gpt-6".to_owned()),
                thinking: Some("high".to_owned()),
            }],
            vec![ManifestMaterial {
                material_id: "paper".to_owned(),
                version: 4,
                display_name: "paper.pdf".to_owned(),
                content_sha256: "a".repeat(64),
                injected_bytes: 100,
            }],
            vec![
                skill,
                ManifestSkill::on_demand_reference(
                    "statistics",
                    Some("1".to_owned()),
                    "skills/statistics/SKILL.md",
                ),
            ],
            vec![ManifestMcpServer {
                server_id: "mcp-local".to_owned(),
                display_name: "Local Research Tools".to_owned(),
                tools: vec!["search_papers".to_owned()],
                injected_bytes: 48,
            }],
            false,
        )
        .expect("sample manifest is valid")
    }

    #[test]
    fn sha256_digest_is_deterministic_for_a_frozen_manifest() {
        let first = sample_manifest();
        let second = sample_manifest();
        let digest = first.digest_sha256().expect("manifest can be hashed");
        assert_eq!(digest, second.digest_sha256().expect("same inputs hash"));
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn domain_routing_and_skill_accounting_build_a_deterministic_frozen_manifest() {
        let catalog = vec![
            McpToolCatalogEntry {
                server_id: "mcp-research".to_owned(),
                tool_name: "search_papers".to_owned(),
                description: "Search public research papers.".to_owned(),
                tags: vec!["papers".to_owned()],
                pinned: false,
            },
            McpToolCatalogEntry {
                server_id: "mcp-admin".to_owned(),
                tool_name: "delete_project".to_owned(),
                description: "Delete a project.".to_owned(),
                tags: vec!["admin".to_owned()],
                pinned: false,
            },
        ];
        let routing = route_mcp_tools(&catalog, "search papers", 1, 1);
        assert_eq!(routing.active_tools.len(), 1);
        assert_eq!(routing.total_catalog_tools, 2);
        assert_eq!(routing.deferred_count, 1);

        let full_core = "# Analysis\nUse the verified evidence.";
        let build = || {
            ContextManifest::from_routing_and_skills(
                "run-bridge",
                "task-bridge",
                3,
                1_795_478_400_000,
                Some("codex-main".to_owned()),
                "claude-worker-2",
                Vec::new(),
                Vec::new(),
                vec![
                    ManifestSkillInput {
                        skill_id: "analysis",
                        version: Some("2"),
                        reference_path: "skills/analysis/SKILL.md",
                        accounting: SkillInjectionAccounting::Injected,
                        complete_core_markdown: Some(full_core),
                    },
                    ManifestSkillInput {
                        skill_id: "statistics",
                        version: Some("1"),
                        reference_path: "skills/statistics/SKILL.md",
                        accounting: SkillInjectionAccounting::OnDemand,
                        complete_core_markdown: Some("loaded locally, not delivered"),
                    },
                ],
                &routing,
                false,
            )
            .expect("domain decision builds a valid manifest")
        };
        let first = build();
        let second = build();

        assert_eq!(
            first.skills[0].delivery_mode,
            SkillDeliveryMode::FullInjected
        );
        assert_eq!(first.skills[0].injected_bytes, full_core.len() as u64);
        assert_eq!(
            first.skills[1].delivery_mode,
            SkillDeliveryMode::OnDemandReference
        );
        assert_eq!(first.skills[1].injected_bytes, 0);
        assert_eq!(first.mcp_servers.len(), 1);
        assert_eq!(first.mcp_servers[0].server_id, "mcp-research");
        assert_eq!(first.mcp_servers[0].tools, ["search_papers"]);
        assert_eq!(
            first.mcp_servers[0].injected_bytes,
            "Search public research papers.".len() as u64
        );
        assert_eq!(
            first.total_injected_bytes,
            full_core.len() as u64 + "Search public research papers.".len() as u64
        );
        assert!(
            !serde_json::to_string(&first)
                .expect("manifest serializes")
                .contains("loaded locally, not delivered")
        );
        assert_eq!(
            first.digest_sha256().expect("first manifest hashes"),
            second
                .digest_sha256()
                .expect("same routing and skills hash")
        );
    }

    #[test]
    fn domain_adapter_rejects_missing_injected_text_and_inconsistent_routing() {
        assert_eq!(
            ManifestSkill::from_skill_accounting(
                "analysis",
                None,
                "skills/analysis/SKILL.md",
                SkillInjectionAccounting::Injected,
                None,
            ),
            Err(ManifestError::InvalidSkillDelivery)
        );

        let malformed = McpRoutingDecision {
            mode: prismlab_domain::McpRoutingMode::OnDemandRouter,
            total_catalog_tools: 2,
            active_tools: Vec::new(),
            deferred_count: 1,
            query_terms: Vec::new(),
        };
        assert_eq!(
            ContextManifest::from_routing_and_skills(
                "run-bridge",
                "task-bridge",
                3,
                1_795_478_400_000,
                None,
                "worker",
                Vec::new(),
                Vec::new(),
                Vec::new(),
                &malformed,
                false,
            ),
            Err(ManifestError::InvalidRoutingDecision)
        );
    }

    #[test]
    fn only_full_skill_text_contributes_to_the_injected_byte_total() {
        let manifest = sample_manifest();
        let full_skill_bytes = "# Analysis\nUse the verified evidence.".len() as u64;
        assert_eq!(
            manifest.skills[0].delivery_mode,
            SkillDeliveryMode::FullInjected
        );
        assert_eq!(manifest.skills[0].injected_bytes, full_skill_bytes);
        assert_eq!(
            manifest.skills[1].delivery_mode,
            SkillDeliveryMode::OnDemandReference
        );
        assert_eq!(manifest.skills[1].injected_bytes, 0);
        assert_eq!(manifest.total_injected_bytes, 100 + full_skill_bytes + 48);
    }

    #[test]
    fn validation_rejects_oversized_metadata_bad_totals_and_secret_headers() {
        let mut manifest = sample_manifest();
        manifest.team_members[0].display_name = Some("Authorization: Bearer live-token".to_owned());
        assert_eq!(manifest.validate(), Err(ManifestError::SensitiveValue));

        let mut manifest = sample_manifest();
        manifest.skills[1].injected_bytes = 1;
        assert_eq!(
            manifest.validate(),
            Err(ManifestError::InvalidSkillDelivery)
        );

        let mut manifest = sample_manifest();
        manifest.total_injected_bytes += 1;
        assert_eq!(
            manifest.validate(),
            Err(ManifestError::InjectedByteTotalMismatch)
        );

        let mut manifest = sample_manifest();
        manifest.executor_instance = "x".repeat(MAX_MANIFEST_TEXT_BYTES + 1);
        assert_eq!(manifest.validate(), Err(ManifestError::InvalidMetadata));
    }

    #[test]
    fn serde_round_trip_preserves_the_frozen_manifest() {
        let manifest = sample_manifest();
        let encoded = serde_json::to_vec(&manifest).expect("manifest serializes");
        let decoded: ContextManifest =
            serde_json::from_slice(&encoded).expect("manifest deserializes");
        assert_eq!(decoded, manifest);
        decoded
            .validate()
            .expect("round-tripped manifest validates");
    }

    #[test]
    fn missing_skill_delivery_defaults_to_reference_not_injected() {
        let skill: ManifestSkill = serde_json::from_str(
            r#"{"skill_id":"legacy","reference_path":"skills/legacy/SKILL.md"}"#,
        )
        .expect("older Skill records deserialize");
        assert_eq!(skill.delivery_mode, SkillDeliveryMode::OnDemandReference);
        assert_eq!(skill.injected_bytes, 0);
        assert_eq!(skill.core_sha256, None);
    }
}
