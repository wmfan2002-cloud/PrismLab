//! User-owned prompt and MCP definitions. Saving never installs, connects to,
//! launches, or changes a native Agent. Secret-bearing values stay in the same
//! private storage and filesystem lock as the channel configuration.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::{AgentConfigError, AgentConfigService, SecretUpdate, io, validation};
pub use crate::skill_bundle::{SkillBundle, SkillFile, SkillFileSummary};

pub(super) mod backup;
pub mod local;
mod on_demand;
mod projection;
pub use on_demand::{McpLaunch, ResourceRouting, SavedIndexEntry, SavedSkill};
pub mod skill_review;
pub use skill_review::{RemoteSkillOrigin, SkillFinding, SkillImportReview};
pub mod oauth;
pub mod remote_skill;
#[path = "resource_snapshots.rs"]
mod snapshots;
pub use projection::{CapturedResources, PreparedResources, PreparedSkill};

const MASK: &str = "••••••••";
const MAX_ENTRIES: usize = 512;
const MAX_LIBRARY_BYTES: usize = 4 * 1024 * 1024;

/// Arguments may themselves contain credentials, so they are write-only too.
#[derive(Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArgumentsUpdate {
    Keep,
    Set { value: Vec<String> },
    Clear,
}

impl fmt::Debug for ArgumentsUpdate {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str("ArgumentsUpdate([REDACTED])")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    Stdio,
    Http,
}

/// Only request bodies carry secret updates. Omitted map keys remove a saved
/// key; `keep` retains that key's stored value without returning it to the UI.
#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResourceInput {
    Prompt {
        name: String,
        description: String,
        body: String,
    },
    Skill {
        name: String,
        description: String,
        bundle: SkillBundle,
    },
    Mcp {
        name: String,
        description: String,
        transport: McpTransport,
        command: Option<String>,
        url: Option<String>,
        args: ArgumentsUpdate,
        env: BTreeMap<String, SecretUpdate>,
        headers: BTreeMap<String, SecretUpdate>,
        #[serde(default)]
        allow_private_network: bool,
    },
}

impl fmt::Debug for ResourceInput {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str("ResourceInput([REDACTED])")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum StoredDefinition {
    Prompt {
        name: String,
        description: String,
        body: String,
    },
    Skill {
        name: String,
        description: String,
        bundle: SkillBundle,
    },
    Mcp {
        name: String,
        description: String,
        transport: McpTransport,
        command: Option<String>,
        url: Option<String>,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        headers: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "is_false")]
        allow_private_network: bool,
    },
}

/// All argument, environment and header values in this view are masks. A
/// saved definition is configuration evidence, never evidence of loading.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResourceDefinitionView {
    Prompt {
        name: String,
        description: String,
        body: String,
    },
    Skill {
        name: String,
        description: String,
        files: Vec<SkillFileSummary>,
        native_format_verified: bool,
    },
    Mcp {
        name: String,
        description: String,
        transport: McpTransport,
        command: Option<String>,
        url: Option<String>,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        headers: BTreeMap<String, String>,
        #[serde(default)]
        allow_private_network: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceView {
    pub resource_id: String,
    pub version: u64,
    pub updated_at_ms: u64,
    pub definition: ResourceDefinitionView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_import: Option<SkillImportReview>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub oauth_enabled: bool,
    /// A Lab authorization still belongs to this resource, including one no
    /// longer used by its current transport. Cleared only after private cleanup.
    #[serde(default, skip_serializing_if = "is_false")]
    pub oauth_owned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceReceipt {
    pub command_id: String,
    pub resource: Option<ResourceSummary>,
    pub deleted_id: Option<String>,
}

/// Save acknowledgements retain identity and revision, never a duplicate of
/// prompt bodies or MCP configuration. Read the resource list for its content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceSummary {
    pub resource_id: String,
    pub version: u64,
    pub name: String,
    pub kind: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredResource {
    resource_id: String,
    version: u64,
    updated_at_ms: u64,
    definition: StoredDefinition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skill_import: Option<SkillImportReview>,
    #[serde(default, skip_serializing_if = "is_false")]
    oauth_enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    oauth_owned: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Library {
    schema_version: u32,
    items: BTreeMap<String, StoredResource>,
    deleted: BTreeSet<String>,
    /// The last receipt commits atomically with its resource. Before another
    /// mutation replaces it, archive it to its own bounded private file.
    pending: Option<ResourceReceipt>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    oauth_cleanup_pending: BTreeSet<String>,
}

impl Default for Library {
    fn default() -> Self {
        Self {
            schema_version: 1,
            items: BTreeMap::new(),
            deleted: BTreeSet::new(),
            pending: None,
            oauth_cleanup_pending: BTreeSet::new(),
        }
    }
}

impl StoredDefinition {
    fn identity(&self) -> (&str, &str) {
        match self {
            Self::Prompt { name, .. } => ("prompt", name),
            Self::Skill { name, .. } => ("skill", name),
            Self::Mcp { name, .. } => ("mcp", name),
        }
    }

    fn view(&self) -> ResourceDefinitionView {
        match self {
            Self::Prompt {
                name,
                description,
                body,
            } => ResourceDefinitionView::Prompt {
                name: name.clone(),
                description: description.clone(),
                body: body.clone(),
            },
            Self::Skill {
                name,
                description,
                bundle,
            } => ResourceDefinitionView::Skill {
                name: name.clone(),
                description: description.clone(),
                files: bundle.summary(),
                native_format_verified: false,
            },
            Self::Mcp {
                name,
                description,
                transport,
                command,
                url,
                args,
                env,
                headers,
                allow_private_network,
            } => ResourceDefinitionView::Mcp {
                name: name.clone(),
                description: description.clone(),
                transport: *transport,
                command: command.clone(),
                url: url.clone(),
                args: args.iter().map(|_| MASK.into()).collect(),
                env: env.keys().map(|key| (key.clone(), MASK.into())).collect(),
                headers: headers
                    .keys()
                    .map(|key| (key.clone(), MASK.into()))
                    .collect(),
                allow_private_network: *allow_private_network,
            },
        }
    }
}

impl StoredResource {
    fn owns_oauth(&self) -> bool {
        // Earlier schema3 records had only the active marker. Their existing
        // authorization keeps its ownership without reading the token store.
        self.oauth_owned || self.oauth_enabled
    }

    fn view(&self) -> ResourceView {
        ResourceView {
            resource_id: self.resource_id.clone(),
            version: self.version,
            updated_at_ms: self.updated_at_ms,
            definition: self.definition.view(),
            skill_import: self.skill_import.clone(),
            oauth_enabled: self.oauth_enabled,
            oauth_owned: self.owns_oauth(),
        }
    }
}

fn invalid() -> AgentConfigError {
    AgentConfigError::InvalidInput("资源名称、内容或连接字段不符合要求。")
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn text(value: &str, max: usize, multiline: bool) -> bool {
    value.len() <= max
        && !value.chars().any(|character| {
            character.is_control() && !(multiline && matches!(character, '\n' | '\r' | '\t'))
        })
}

fn validate(definition: &StoredDefinition) -> Result<(), AgentConfigError> {
    let (name, description) = match definition {
        StoredDefinition::Prompt {
            name,
            description,
            body,
        } => {
            if body.trim().is_empty() || !text(body, 64 * 1024, true) {
                return Err(invalid());
            }
            (name, description)
        }
        StoredDefinition::Skill {
            name,
            description,
            bundle,
        } => {
            bundle.validate()?;
            (name, description)
        }
        StoredDefinition::Mcp {
            name,
            description,
            transport,
            command,
            url,
            args,
            env,
            headers,
            allow_private_network,
        } => {
            if args.len() > 64
                || args
                    .iter()
                    .any(|value| !text(value, 8192, false) || value == MASK)
                || env.len() > 64
                || headers.len() > 64
            {
                return Err(invalid());
            }
            for (key, value) in env.iter().chain(headers) {
                if key.is_empty()
                    || key.len() > 128
                    || !key
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
                    || !text(value, 8192, false)
                    || value == MASK
                {
                    return Err(invalid());
                }
            }
            match transport {
                McpTransport::Stdio => {
                    if command.as_ref().is_none_or(|value| {
                        value.trim().is_empty()
                            || value.trim() != value
                            || !text(value, 1024, false)
                    }) || url.is_some()
                        || !headers.is_empty()
                        || *allow_private_network
                    {
                        return Err(invalid());
                    }
                }
                McpTransport::Http => {
                    if command.is_some() || !args.is_empty() || !env.is_empty() {
                        return Err(invalid());
                    }
                    validation::endpoint_host(url.as_deref().ok_or_else(invalid)?, true)?;
                }
            }
            (name, description)
        }
    };
    if name.trim().is_empty()
        || name.trim() != name
        || !text(name, 240, false)
        || !text(description, 2048, true)
    {
        return Err(invalid());
    }
    Ok(())
}

fn secrets(
    updates: BTreeMap<String, SecretUpdate>,
    previous: Option<&BTreeMap<String, String>>,
) -> Result<BTreeMap<String, String>, AgentConfigError> {
    let mut result = BTreeMap::new();
    for (key, update) in updates {
        let value = match update {
            SecretUpdate::Keep => Some(
                previous
                    .and_then(|values| values.get(&key))
                    .ok_or_else(invalid)?
                    .clone(),
            ),
            SecretUpdate::Set { value } => Some(value),
            SecretUpdate::Clear => None,
        };
        if let Some(value) = value {
            result.insert(key, value);
        }
    }
    Ok(result)
}

fn resolve(
    input: ResourceInput,
    previous: Option<&StoredDefinition>,
) -> Result<StoredDefinition, AgentConfigError> {
    let definition = match input {
        ResourceInput::Prompt {
            name,
            description,
            body,
        } => StoredDefinition::Prompt {
            name,
            description,
            body,
        },
        ResourceInput::Skill {
            name,
            description,
            bundle,
        } => StoredDefinition::Skill {
            name,
            description,
            bundle,
        },
        ResourceInput::Mcp {
            name,
            description,
            transport,
            command,
            url,
            args,
            env,
            headers,
            allow_private_network,
        } => {
            let prior = match previous {
                Some(StoredDefinition::Mcp {
                    args, env, headers, ..
                }) => Some((args, env, headers)),
                _ => None,
            };
            let args = match args {
                ArgumentsUpdate::Keep => prior.map(|(args, _, _)| args.clone()).unwrap_or_default(),
                ArgumentsUpdate::Set { value } => value,
                ArgumentsUpdate::Clear => Vec::new(),
            };
            let env = secrets(env, prior.map(|(_, env, _)| env))?;
            let headers = secrets(headers, prior.map(|(_, _, headers)| headers))?;
            StoredDefinition::Mcp {
                name,
                description,
                transport,
                command,
                url,
                args,
                env,
                headers,
                allow_private_network,
            }
        }
    };
    validate(&definition)?;
    if previous.is_some_and(|value| value.identity().0 != definition.identity().0) {
        return Err(invalid());
    }
    Ok(definition)
}

fn load(service: &AgentConfigService) -> Result<Library, AgentConfigError> {
    load_from_root(service.check_root())
}

fn load_from_root(root: &std::path::Path) -> Result<Library, AgentConfigError> {
    let Some(bytes) = io::read(&root.join("resources.json"))? else {
        return Ok(Library::default());
    };
    let library: Library =
        serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
    if !matches!(library.schema_version, 1..=3) {
        return Err(AgentConfigError::UnsupportedSchema);
    }
    if library.schema_version < 3 && !library.oauth_cleanup_pending.is_empty() {
        return Err(AgentConfigError::StorageUnavailable);
    }
    for (id, resource) in &library.items {
        validation::identifier(id)?;
        if id != &resource.resource_id || resource.version == 0 || library.deleted.contains(id) {
            return Err(AgentConfigError::StorageUnavailable);
        }
        if library.schema_version == 1
            && matches!(&resource.definition, StoredDefinition::Skill { .. })
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        if library.schema_version < 3 && (resource.skill_import.is_some() || resource.owns_oauth())
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        validate(&resource.definition).map_err(|_| AgentConfigError::StorageUnavailable)?;
    }
    Ok(library)
}

fn save(service: &AgentConfigService, library: &Library) -> Result<(), AgentConfigError> {
    let bytes =
        serde_json::to_vec_pretty(library).map_err(|_| AgentConfigError::StorageUnavailable)?;
    if bytes.len() > MAX_LIBRARY_BYTES {
        return Err(AgentConfigError::InvalidInput("资源库内容已达到容量限制。"));
    }
    if let Some(previous) = io::read(&service.check_root().join("resources.json"))? {
        io::write_private(
            &service.check_root().join("resources.previous.json"),
            &previous,
        )?;
    }
    io::write_private(&service.check_root().join("resources.json"), &bytes)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportBaseline {
    schema_version: u32,
    saved_at_ms: u64,
    had_resources: bool,
    had_previous: bool,
    had_routing: bool,
    operation_files: Vec<String>,
}

/// Prepare the current pre-schema3 state under the same private lock. Only
/// publication of schema3 in resources.json freezes it: a failed conversion
/// must recapture later schema1/2 resource, routing and receipt changes.
/// OAuth tokens have a separate store and are absent from this baseline.
fn preserve_import_baseline(service: &AgentConfigService) -> Result<(), AgentConfigError> {
    let library = load(service)?;
    if library.schema_version >= 3 {
        return Ok(());
    }
    let root = service.check_root();
    let directory = root.join("backups");
    let marker = directory.join("resources-before-schema3-manifest.json");
    let resources = io::read(&root.join("resources.json"))?;
    let previous = io::read(&root.join("resources.previous.json"))?;
    let routing = io::read(&root.join("resource-routing.json"))?;
    let mut operation_files = BTreeSet::new();
    let operations = root.join("resource-operations");
    if io::check_existing_directory(&operations)? {
        for entry in std::fs::read_dir(&operations)? {
            let path = entry?.path();
            io::check_existing_file(&path)?;
            operation_files.insert(
                path.file_name()
                    .and_then(|name| name.to_str())
                    .ok_or(AgentConfigError::StorageUnavailable)?
                    .to_owned(),
            );
        }
    }
    // The baseline's pending receipt may be archived only by the first later
    // mutation. It is nevertheless part of the old command namespace.
    if let Some(pending) = library.pending {
        operation_files.insert(format!("{}.json", pending.command_id));
    }
    let empty = serde_json::to_vec(&Library::default())
        .map_err(|_| AgentConfigError::StorageUnavailable)?;
    let default_routing = serde_json::to_vec(&ResourceRouting::default())
        .map_err(|_| AgentConfigError::StorageUnavailable)?;
    let baseline = ImportBaseline {
        schema_version: 1,
        saved_at_ms: u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(u64::MAX),
        had_resources: resources.is_some(),
        had_previous: previous.is_some(),
        had_routing: routing.is_some(),
        operation_files: operation_files.into_iter().collect(),
    };
    let manifest =
        serde_json::to_vec(&baseline).map_err(|_| AgentConfigError::StorageUnavailable)?;
    // The old preparation cannot describe partially replaced backup members.
    // Invalidate it before the first write; publish the new manifest last.
    io::remove(&marker)?;
    io::write_private(
        &directory.join("resources-before-schema3.json"),
        resources.as_deref().unwrap_or(&empty),
    )?;
    io::write_private(
        &directory.join("resources-previous-before-schema3.json"),
        previous.as_deref().unwrap_or(&empty),
    )?;
    io::write_private(
        &directory.join("resource-routing-before-schema3.json"),
        routing.as_deref().unwrap_or(&default_routing),
    )?;
    io::write_private(&marker, &manifest)
}

fn receipt_path(service: &AgentConfigService, command_id: &str) -> std::path::PathBuf {
    service
        .check_root()
        .join("resource-operations")
        .join(format!("{command_id}.json"))
}

fn prior_receipt(
    service: &AgentConfigService,
    library: &Library,
    command_id: &str,
) -> Result<Option<ResourceReceipt>, AgentConfigError> {
    if let Some(receipt) = &library.pending
        && receipt.command_id == command_id
    {
        return Ok(Some(receipt.clone()));
    }
    let Some(bytes) = io::read(&receipt_path(service, command_id))? else {
        return Ok(None);
    };
    let receipt: ResourceReceipt =
        serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
    if receipt.command_id != command_id {
        return Err(AgentConfigError::StorageUnavailable);
    }
    Ok(Some(receipt))
}

fn archive_pending(
    service: &AgentConfigService,
    library: &Library,
) -> Result<(), AgentConfigError> {
    let Some(receipt) = &library.pending else {
        return Ok(());
    };
    validation::identifier(&receipt.command_id)?;
    let path = receipt_path(service, &receipt.command_id);
    if let Some(bytes) = io::read(&path)? {
        let saved: ResourceReceipt =
            serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
        return if &saved == receipt {
            Ok(())
        } else {
            Err(AgentConfigError::StorageUnavailable)
        };
    }
    let bytes = serde_json::to_vec(receipt).map_err(|_| AgentConfigError::StorageUnavailable)?;
    io::create_private(&path, &bytes)
}

impl AgentConfigService {
    pub fn resources(&self) -> Result<Vec<ResourceView>, AgentConfigError> {
        let _lock = io::lock(self.check_root())?;
        Ok(load(self)?
            .items
            .values()
            .map(StoredResource::view)
            .collect())
    }

    pub fn resource_operation(
        &self,
        command_id: &str,
    ) -> Result<ResourceReceipt, AgentConfigError> {
        validation::identifier(command_id)?;
        let _lock = io::lock(self.check_root())?;
        let mut library = load(self)?;
        let receipt =
            prior_receipt(self, &library, command_id)?.ok_or(AgentConfigError::NotFound)?;
        if let Some(id) = receipt.deleted_id.as_deref()
            && library.oauth_cleanup_pending.contains(id)
        {
            oauth::remove_resource_locked(self, id)?;
            library.oauth_cleanup_pending.remove(id);
            save(self, &library)?;
        }
        Ok(receipt)
    }

    pub fn put_resource(
        &self,
        command_id: &str,
        id: &str,
        expected_version: u64,
        input: ResourceInput,
    ) -> Result<ResourceReceipt, AgentConfigError> {
        self.put_resource_with_origin(command_id, id, expected_version, input, None)
    }

    fn put_resource_with_origin(
        &self,
        command_id: &str,
        id: &str,
        expected_version: u64,
        input: ResourceInput,
        origin: Option<RemoteSkillOrigin>,
    ) -> Result<ResourceReceipt, AgentConfigError> {
        validation::identifier(command_id)?;
        validation::identifier(id)?;
        let _lock = io::lock(self.check_root())?;
        let mut library = load(self)?;
        if let Some(receipt) = prior_receipt(self, &library, command_id)? {
            return if receipt
                .resource
                .as_ref()
                .is_some_and(|value| value.resource_id == id)
            {
                Ok(receipt.clone())
            } else {
                Err(AgentConfigError::CommandConflict)
            };
        }
        let previous = library.items.get(id);
        if library.deleted.contains(id)
            || previous.map_or(0, |value| value.version) != expected_version
        {
            return Err(AgentConfigError::VersionConflict);
        }
        if previous.is_none() && library.items.len() >= MAX_ENTRIES {
            return Err(invalid());
        }
        let definition = resolve(input, previous.map(|value| &value.definition))?;
        if library.items.iter().any(|(other_id, other)| {
            other_id != id
                && other.definition.identity().0 == definition.identity().0
                && other.definition.identity().1.to_lowercase()
                    == definition.identity().1.to_lowercase()
        }) {
            return Err(AgentConfigError::InvalidInput("已有同类型同名资源。"));
        }
        let changed = previous.is_none_or(|value| value.definition != definition);
        let version = if changed {
            expected_version
                .checked_add(1)
                .ok_or(AgentConfigError::StorageUnavailable)?
        } else {
            expected_version
        };
        let updated_at_ms = if changed {
            u64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis(),
            )
            .unwrap_or(u64::MAX)
        } else {
            previous.map_or(0, |value| value.updated_at_ms)
        };
        let resource = StoredResource {
            resource_id: id.into(),
            version,
            updated_at_ms,
            skill_import: match &definition {
                StoredDefinition::Skill { bundle, .. } if previous.is_none() => {
                    Some(SkillImportReview::new(bundle, origin))
                }
                // Existing saved Skills keep their established offer state.
                // Replacing a held import does not clear the user's hold.
                StoredDefinition::Skill { .. } => previous
                    .and_then(|value| value.skill_import.clone())
                    .map(|mut review| {
                        if let StoredDefinition::Skill { bundle, .. } = &definition {
                            review.findings = skill_review::inspect_skill(bundle);
                        }
                        if changed {
                            review.origin = None;
                        }
                        review
                    }),
                _ => None,
            },
            oauth_enabled: matches!(
                &definition,
                StoredDefinition::Mcp {
                    transport: McpTransport::Http,
                    ..
                }
            ) && previous.is_some_and(|resource| resource.oauth_enabled),
            oauth_owned: previous.is_some_and(StoredResource::owns_oauth),
            definition,
        };
        let (kind, name) = resource.definition.identity();
        let receipt = ResourceReceipt {
            command_id: command_id.into(),
            resource: Some(ResourceSummary {
                resource_id: id.into(),
                version,
                name: name.into(),
                kind: kind.into(),
            }),
            deleted_id: None,
        };
        if library.schema_version < 3 && resource.skill_import.is_some() {
            preserve_import_baseline(self)?;
        }
        archive_pending(self, &library)?;
        if matches!(&resource.definition, StoredDefinition::Skill { .. }) {
            library.schema_version = library.schema_version.max(2);
        }
        // New import review metadata has a meaning old readers cannot enforce.
        if resource.skill_import.is_some() {
            library.schema_version = library.schema_version.max(3);
        }
        library.items.insert(id.into(), resource);
        library.pending = Some(receipt.clone());
        save(self, &library)?;
        Ok(receipt)
    }

    pub fn delete_resource(
        &self,
        command_id: &str,
        id: &str,
        expected_version: u64,
    ) -> Result<ResourceReceipt, AgentConfigError> {
        validation::identifier(command_id)?;
        validation::identifier(id)?;
        let _lock = io::lock(self.check_root())?;
        let mut library = load(self)?;
        if let Some(receipt) = prior_receipt(self, &library, command_id)? {
            return if receipt.deleted_id.as_deref() == Some(id) {
                if library.oauth_cleanup_pending.contains(id) {
                    oauth::remove_resource_locked(self, id)?;
                    library.oauth_cleanup_pending.remove(id);
                    save(self, &library)?;
                }
                Ok(receipt.clone())
            } else {
                Err(AgentConfigError::CommandConflict)
            };
        }
        if library
            .items
            .get(id)
            .ok_or(AgentConfigError::NotFound)?
            .version
            != expected_version
        {
            return Err(AgentConfigError::VersionConflict);
        }
        archive_pending(self, &library)?;
        if library
            .items
            .get(id)
            .is_some_and(StoredResource::owns_oauth)
        {
            library.oauth_cleanup_pending.insert(id.into());
        }
        library.items.remove(id);
        library.deleted.insert(id.into());
        let receipt = ResourceReceipt {
            command_id: command_id.into(),
            resource: None,
            deleted_id: Some(id.into()),
        };
        library.pending = Some(receipt.clone());
        save(self, &library)?;
        if library.oauth_cleanup_pending.contains(id) {
            oauth::remove_resource_locked(self, id)?;
            library.oauth_cleanup_pending.remove(id);
            save(self, &library)?;
        }
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests;
