#[path = "backup.rs"]
mod backup;

pub use backup::{
    ConfigBackupCapture, ConfigRestoreItem, ConfigRestoreSummary, PreparedConfigRestore,
    PublicConfigBackup, PublicResourceBackup, prepare_local_config_restore,
};

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::ConfigRuntime;
use super::{
    AclBackend, AgentConfigError, AgentConfigOperation, AgentConfigPaths, AntigravityAuthMode,
    AntigravityAuthResolution, AntigravityConfigSource, AntigravityEndpointReason,
    AntigravityResolvedAuth, ApiAuthentication, ApiProtocol, AppliedChannelFacts,
    AppliedChannelState, AppliedConfigView, AppliedStatus, CatalogPlatform, ChannelInput,
    ChannelModel, ChannelView, ChannelWriteReceipt, DeleteChannelReceipt, FieldChangeKind,
    FieldDisplay, HttpProxyUpdate, NativeActionKind, NativeConfigAction, NativeConfigChanged,
    NativeConfigPreview, NativeConfigTarget, NativeFieldDiff, NativePreviewRequest,
    NativeWriteReceipt, RuntimeAuthLocalConfig, RuntimeAuthView, SecretUpdate, SystemAclBackend,
    channel_headers::{
        native_field as native_header_field, native_value as native_header_value, pi_literal,
    },
    io,
    native_edit::{
        FieldEdit, FieldPath, FieldValue, NativeDocument, PiDocuments, array_member, array_value,
    },
    validation,
};

const SCHEMA: u32 = 1;
const CHANNEL_SCHEMA: u32 = 2;
const PROXY_CHANNEL_SCHEMA: u32 = 3;
const PREFERENCE_SCHEMA: u32 = 4;
const MAX_PREVIEWS: usize = 64;
const ANTIGRAVITY_SETTINGS_MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredChannel {
    view: ChannelView,
    key: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    headers: BTreeMap<String, String>,
    allow_loopback_http: bool,
}

impl fmt::Debug for StoredChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredChannel")
            .field("id", &self.view.id)
            .finish_non_exhaustive()
    }
}

impl StoredChannel {
    fn view(&self) -> ChannelView {
        let mut view = self.view.clone();
        view.key_mask = self.key.as_deref().map(super::channel_headers::mask_key);
        view.header_masks = super::channel_headers::masks(&self.headers);
        view
    }

    fn validate(&self, id: &str) -> Result<(), AgentConfigError> {
        let view = &self.view;
        let input = ChannelInput {
            name: view.name.clone(),
            preset_id: view.preset_id.clone(),
            provider_label: view.provider_label.clone(),
            protocol: view.protocol,
            base_url: view.base_url.clone(),
            auth: view.auth,
            key: SecretUpdate::Keep,
            headers: BTreeMap::new(),
            http_proxy: None,
            models: view.models.clone(),
            default_model: view.default_model.clone(),
            allow_loopback_http: self.allow_loopback_http,
        };
        if id != view.id
            || view.version == 0
            || validation::identifier(id).is_err()
            || validation::channel(&input, self.key.as_deref()).is_err()
            || super::channel_headers::validate(&self.headers, view.auth).is_err()
            || view.header_masks != super::channel_headers::masks(&self.headers)
            || view.http_proxy.as_ref().is_some_and(|proxy| {
                validation::http_proxy(proxy).ok().as_ref() != Some(proxy)
                    || self.key.as_ref().is_some_and(|key| proxy.contains(key))
                    || self
                        .headers
                        .values()
                        .any(|value| !value.is_empty() && proxy.contains(value))
            })
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ChannelCommand {
    Put(ChannelWriteReceipt),
    Delete(DeleteChannelReceipt),
    RuntimeAuth(RuntimeAuthView),
    MagpieImport {
        request: MagpieImportRecord,
        result: super::MagpieImportResult,
    },
}

/// Durable command metadata, deliberately separate from the write-only key.
/// Defaults keep receipts written before custom gateway inputs readable.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MagpieImportRecord {
    command_id: String,
    protocol: ApiProtocol,
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_url: Option<String>,
    #[serde(default)]
    has_custom_key: bool,
}

impl MagpieImportRecord {
    fn from_request(request: &super::MagpieImportRequest) -> Result<Self, AgentConfigError> {
        validation::identifier(&request.command_id)?;
        Ok(Self {
            command_id: request.command_id.clone(),
            protocol: request.protocol,
            name: request.name.clone(),
            base_url: request.origin_override()?,
            has_custom_key: request.custom_key()?.is_some(),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelsFile {
    schema_version: u32,
    channels: BTreeMap<String, StoredChannel>,
    deleted: BTreeSet<String>,
    commands: BTreeMap<String, ChannelCommand>,
    #[serde(default)]
    runtime_auth: BTreeMap<String, AntigravityAuthMode>,
    #[serde(default)]
    runtime_auth_version: u64,
}

impl Default for ChannelsFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA,
            channels: BTreeMap::new(),
            deleted: BTreeSet::new(),
            commands: BTreeMap::new(),
            runtime_auth: BTreeMap::new(),
            runtime_auth_version: 0,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnedField {
    path: FieldPath,
    original: Option<FieldValue>,
    last: Option<FieldValue>,
    #[serde(default)]
    sensitive: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppliedRecord {
    runtime: ConfigRuntime,
    version: u64,
    target_path: PathBuf,
    #[serde(default)]
    secondary_path: Option<PathBuf>,
    status: AppliedStatus,
    channel_id: Option<String>,
    channel_version: Option<u64>,
    #[serde(default)]
    released_channel_id: Option<String>,
    fields: Vec<OwnedField>,
    created_containers: Vec<FieldPath>,
    #[serde(default)]
    null_containers: Vec<FieldPath>,
    file_originally_absent: bool,
    #[serde(default)]
    absent_bundle_files: Vec<String>,
    backups: Vec<String>,
}

impl AppliedRecord {
    fn empty(runtime: ConfigRuntime, path: PathBuf) -> Self {
        Self {
            runtime,
            version: 0,
            target_path: path,
            secondary_path: None,
            status: AppliedStatus::Unmanaged,
            channel_id: None,
            channel_version: None,
            released_channel_id: None,
            fields: Vec::new(),
            created_containers: Vec::new(),
            null_containers: Vec::new(),
            file_originally_absent: false,
            absent_bundle_files: Vec::new(),
            backups: Vec::new(),
        }
    }

    fn view(&self, pending: bool) -> AppliedConfigView {
        AppliedConfigView {
            runtime: self.runtime,
            version: self.version,
            target_path: self.target_path.clone(),
            status: self.status,
            channel_id: self.channel_id.clone(),
            channel_version: self.channel_version,
            released_channel_id: self.released_channel_id.clone(),
            pending_write: pending,
            current: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeCommand {
    preview_id: Option<String>,
    receipt: NativeWriteReceipt,
    #[serde(default)]
    action: Option<NativeActionKind>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleWrite {
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingWrite {
    before_present: bool,
    after_present: bool,
    before_fields: Vec<FieldEdit>,
    after_fields: Vec<FieldEdit>,
    next_record: AppliedRecord,
    command: NativeCommand,
    #[serde(default)]
    bundle: Option<BundleWrite>,
    #[serde(default)]
    rollback_of: Option<String>,
    #[serde(default)]
    superseded: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppliedFile {
    schema_version: u32,
    records: BTreeMap<String, AppliedRecord>,
    commands: BTreeMap<String, NativeCommand>,
    pending: Option<PendingWrite>,
    /// Receipt-backed outbox. A completed native write must reach consumers
    /// even if the service stops between journal completion and notification.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pending_notifications: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    aborted: BTreeSet<String>,
}

impl Default for AppliedFile {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA,
            records: BTreeMap::new(),
            commands: BTreeMap::new(),
            pending: None,
            pending_notifications: BTreeSet::new(),
            aborted: BTreeSet::new(),
        }
    }
}

struct PreparedWrite {
    preview: NativeConfigPreview,
    expires: Instant,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
    before_fields: Vec<FieldEdit>,
    after_fields: Vec<FieldEdit>,
    next_record: AppliedRecord,
    target: NativeConfigTarget,
    rollback_of: Option<String>,
}

/// A synchronous user-level service. Construction touches only injected paths.
/// Native configuration is read by previews and pending-write reconciliation;
/// reconciliation never writes native files or launches an Agent.
pub struct AgentConfigService {
    paths: AgentConfigPaths,
    additional_targets: BTreeMap<ConfigRuntime, PathBuf>,
    secondary_targets: BTreeMap<ConfigRuntime, PathBuf>,
    kimi_legacy: bool,
    pub(super) local_resource_previews: super::resources::local::LocalResourcePreviews,
    pub(super) remote_skill_previews: super::resources::remote_skill::RemoteSkillPreviews,
    pub(super) resource_oauth: super::resources::oauth::OAuthRuntime,
    acl: Arc<dyn AclBackend>,
    previews: Mutex<BTreeMap<String, PreparedWrite>>,
    preview_lifetime: Duration,
}

impl fmt::Debug for AgentConfigService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentConfigService")
            .field("paths", &self.paths)
            .finish_non_exhaustive()
    }
}

impl AgentConfigService {
    pub fn open(paths: AgentConfigPaths) -> Result<Self, AgentConfigError> {
        Self::open_with_acl(paths, Arc::new(SystemAclBackend))
    }

    /// The trusted host chooses the ACL implementation; HTTP input cannot
    /// replace it. Tests can supply an isolated, counted filesystem double.
    pub fn open_with_acl(
        paths: AgentConfigPaths,
        acl: Arc<dyn AclBackend>,
    ) -> Result<Self, AgentConfigError> {
        Self::open_with_targets(paths, BTreeMap::new(), acl)
    }

    pub fn open_with_targets(
        paths: AgentConfigPaths,
        additional_targets: super::AdditionalConfigTargets,
        acl: Arc<dyn AclBackend>,
    ) -> Result<Self, AgentConfigError> {
        Self::open_with_target_files(paths, additional_targets, BTreeMap::new(), acl)
    }

    /// Secondary files can live outside the primary directory. Only the
    /// trusted launcher supplies these paths; HTTP requests never do.
    pub fn open_with_target_files(
        paths: AgentConfigPaths,
        additional_targets: super::AdditionalConfigTargets,
        secondary_targets: super::AdditionalConfigTargets,
        acl: Arc<dyn AclBackend>,
    ) -> Result<Self, AgentConfigError> {
        let paths = io::initialize(&paths, acl.as_ref())?;
        if additional_targets
            .keys()
            .any(|runtime| matches!(runtime, ConfigRuntime::Claude | ConfigRuntime::Codex))
        {
            return Err(AgentConfigError::InvalidInput("已有配置路径不能重复定义。"));
        }
        let service = Self {
            paths,
            additional_targets,
            secondary_targets,
            kimi_legacy: false,
            local_resource_previews: Default::default(),
            remote_skill_previews: Default::default(),
            resource_oauth: Default::default(),
            acl,
            previews: Mutex::new(BTreeMap::new()),
            preview_lifetime: Duration::from_secs(600),
        };
        let _lock = io::lock(&service.paths.private_root)?;
        service.load_channels()?;
        service.reconcile_readable_locked()?;
        Ok(service)
    }

    /// The resolved private data root selected by the trusted host.
    pub fn private_root(&self) -> &Path {
        &self.paths.private_root
    }

    /// The old Python Kimi CLI rejects the modern tool_use capability. The
    /// trusted launcher selects its legacy config directory, never an HTTP flag.
    pub fn with_legacy_kimi(mut self, legacy: bool) -> Self {
        self.kimi_legacy = legacy;
        self
    }

    fn load_channels(&self) -> Result<ChannelsFile, AgentConfigError> {
        let value: ChannelsFile = load(&self.paths.private_root.join("channels.json"))?;
        if !(SCHEMA..=PREFERENCE_SCHEMA).contains(&value.schema_version) {
            return Err(AgentConfigError::UnsupportedSchema);
        }
        if value
            .runtime_auth
            .keys()
            .any(|runtime| runtime != "antigravity")
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        for (id, channel) in &value.channels {
            if value.schema_version < CHANNEL_SCHEMA && !channel.headers.is_empty() {
                return Err(AgentConfigError::StorageUnavailable);
            }
            if value.schema_version < PROXY_CHANNEL_SCHEMA && channel.view.http_proxy.is_some() {
                return Err(AgentConfigError::StorageUnavailable);
            }
            channel.validate(id)?;
            if value.deleted.contains(id) {
                return Err(AgentConfigError::StorageUnavailable);
            }
        }
        Ok(value)
    }

    fn load_applied(&self) -> Result<AppliedFile, AgentConfigError> {
        let value: AppliedFile = load(&self.paths.private_root.join("applied.json"))?;
        if value.schema_version != SCHEMA {
            return Err(AgentConfigError::UnsupportedSchema);
        }
        Ok(value)
    }

    /// The caller holds the configuration lock. Always reload the journal:
    /// failed finish_write may already have consumed its in-memory pending.
    fn load_reconciled(&self) -> Result<AppliedFile, AgentConfigError> {
        self.recover_pending_locked()?;
        self.load_applied()
    }

    fn reconcile_readable_locked(&self) -> Result<(), AgentConfigError> {
        match self.recover_pending_locked() {
            // A mixed/externally edited target remains pending and blocks new
            // writes with ConfigDrift, not the entire management service.
            Ok(_) | Err(AgentConfigError::ConfigDrift(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn save_channels(&self, value: &ChannelsFile) -> Result<(), AgentConfigError> {
        save(&self.paths.private_root.join("channels.json"), value)
    }

    /// The old reader cannot interpret a channel's new header values. Freeze
    /// paired private state only when the schema2 channel write commits; a
    /// failed preparation is replaced from the current schema1 state on retry.
    fn preserve_channel_header_baseline(&self) -> Result<(), AgentConfigError> {
        if self.load_channels()?.schema_version >= CHANNEL_SCHEMA {
            return Ok(());
        }
        let root = &self.paths.private_root;
        let directory = root.join("backups");
        let marker = directory.join("channels-before-schema2-manifest.json");
        let channels = io::read(&root.join("channels.json"))?;
        let applied = io::read(&root.join("applied.json"))?;
        let checks = io::read(&root.join("checks.json"))?;
        let saved_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|time| u64::try_from(time.as_millis()).ok())
            .ok_or(AgentConfigError::StorageUnavailable)?;
        let manifest = json!({
            "schema_version": 1, "saved_at_ms": saved_at_ms,
            "had_channels": channels.is_some(), "had_applied": applied.is_some(),
            "had_checks": checks.is_some(),
        });
        io::remove(&marker)?;
        for (name, bytes) in [
            ("channels-before-schema2.json", channels),
            ("applied-before-channel-schema2.json", applied),
            ("checks-before-channel-schema2.json", checks),
        ] {
            io::write_private(&directory.join(name), bytes.as_deref().unwrap_or(b"null"))?;
        }
        save(&marker, &manifest)
    }

    fn preserve_channel_proxy_baseline(&self) -> Result<(), AgentConfigError> {
        let schema = self.load_channels()?.schema_version;
        if schema >= PROXY_CHANNEL_SCHEMA {
            return Ok(());
        }
        let root = &self.paths.private_root;
        let directory = root.join("backups");
        let marker = directory.join("channels-before-schema3-manifest.json");
        let channels = io::read(&root.join("channels.json"))?;
        let applied = io::read(&root.join("applied.json"))?;
        let checks = io::read(&root.join("checks.json"))?;
        let saved_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|time| u64::try_from(time.as_millis()).ok())
            .ok_or(AgentConfigError::StorageUnavailable)?;
        // A failed preparation does not freeze a baseline while the main
        // channel file is still an older schema: recapture on the next save.
        io::remove(&marker)?;
        for (name, bytes) in [
            ("channels-before-schema3.json", channels.as_deref()),
            ("applied-before-channel-schema3.json", applied.as_deref()),
            ("checks-before-channel-schema3.json", checks.as_deref()),
        ] {
            io::write_private(&directory.join(name), bytes.unwrap_or(b"null"))?;
        }
        save(
            &marker,
            &json!({
                "schema_version": 1, "source_channel_schema": schema,
                "saved_at_ms": saved_at_ms, "had_channels": channels.is_some(),
                "had_applied": applied.is_some(), "had_checks": checks.is_some(),
            }),
        )
    }

    fn save_applied(&self, value: &AppliedFile) -> Result<(), AgentConfigError> {
        save(&self.paths.private_root.join("applied.json"), value)
    }

    pub fn channels(&self) -> Result<Vec<ChannelView>, AgentConfigError> {
        let _lock = io::lock(&self.paths.private_root)?;
        Ok(self
            .load_channels()?
            .channels
            .values()
            .map(StoredChannel::view)
            .collect())
    }

    /// Match the resolved local endpoint, even while its gateway is offline.
    /// Existing endpoints are normalized but never probed independently.
    pub fn attach_magpie_channels(
        &self,
        detection: &mut super::MagpieDetection,
    ) -> Result<(), AgentConfigError> {
        detection.existing_channel_ids = self
            .channels()?
            .into_iter()
            .filter(|channel| super::magpie_local::channel_matches(channel, detection))
            .map(|channel| channel.id)
            .collect();
        Ok(())
    }

    pub fn replay_magpie_import(
        &self,
        request: &super::MagpieImportRequest,
    ) -> Result<Option<super::MagpieImportResult>, AgentConfigError> {
        let record = MagpieImportRecord::from_request(request)?;
        let _lock = io::lock(&self.paths.private_root)?;
        super::checks::ensure_command_unused(&self.paths.private_root, &request.command_id)?;
        let channels = self.load_channels()?;
        if let Some(command) = channels.commands.get(&request.command_id) {
            return match command {
                ChannelCommand::MagpieImport {
                    request: original,
                    result,
                } if original == &record => Ok(Some(result.clone())),
                _ => Err(AgentConfigError::CommandConflict),
            };
        }
        no_pending_or_command(&self.load_applied()?, &request.command_id)?;
        Ok(None)
    }

    /// Selection, update and command receipt share one store transaction. A
    /// second browser request cannot create another channel for this protocol.
    pub fn import_magpie(
        &self,
        request: &super::MagpieImportRequest,
        detection: &super::MagpieDetection,
    ) -> Result<super::MagpieImportResult, AgentConfigError> {
        let record = MagpieImportRecord::from_request(request)?;
        if let Some(result) = self.replay_magpie_import(request)? {
            return Ok(result);
        }
        let origin = match &record.base_url {
            Some(origin) => origin.clone(),
            None => super::magpie_local::gateway_origin(&detection.gateway_url)?,
        };
        // A caller-supplied origin must have its own identity and model list.
        let (running, found_models) = if origin == detection.gateway_url {
            (
                detection.running,
                detection.models_available.then(|| detection.models.clone()),
            )
        } else {
            let (identity, models) = super::magpie_local::probe_gateway(&origin);
            (identity.is_some(), models)
        };
        if !running {
            return Err(AgentConfigError::InvalidInput(
                "本机 Magpie 网关未运行，请先启动 Magpie 后再接入。",
            ));
        }
        let custom_key = request.custom_key()?;
        let found_models = if found_models.is_none() {
            custom_key.and_then(|key| super::magpie_local::fetch_models(&origin, key))
        } else {
            found_models
        };
        // Network reads finish before the store lock; selection and commit stay atomic.
        let _lock = io::lock(&self.paths.private_root)?;
        super::checks::ensure_command_unused(&self.paths.private_root, &request.command_id)?;
        let mut file = self.load_channels()?;
        if let Some(command) = file.commands.get(&request.command_id) {
            return match command {
                ChannelCommand::MagpieImport {
                    request: original,
                    result,
                } if original == &record => Ok(result.clone()),
                _ => Err(AgentConfigError::CommandConflict),
            };
        }
        no_pending_or_command(&self.load_reconciled()?, &request.command_id)?;
        let existing = file.channels.values().find(|channel| {
            channel.view.protocol == request.protocol
                && super::magpie_local::channel_matches_origin(&channel.view, &origin)
        });
        let created = existing.is_none();
        let id = match existing {
            Some(channel) => channel.view.id.clone(),
            None => format!("magpie-{}", io::random_id()?),
        };
        let version = existing.map_or(0, |channel| channel.view.version);
        let models = match found_models {
            Some(mut fresh) => {
                if let Some(prev) = existing {
                    for model in &mut fresh {
                        if let Some(old) = prev.view.models.iter().find(|item| item.id == model.id)
                        {
                            if model.label.is_none() {
                                model.label = old.label.clone();
                            }
                            if model.custom_efforts.is_none() {
                                model.custom_efforts = old.custom_efforts.clone();
                            }
                            if model.reasoning_disabled.is_none() {
                                model.reasoning_disabled = old.reasoning_disabled;
                            }
                            if model.fast_offered.is_none() {
                                model.fast_offered = old.fast_offered;
                            }
                        }
                    }
                }
                fresh
            }
            None => existing
                .map(|channel| channel.view.models.clone())
                .unwrap_or_default(),
        };
        let default_model = existing
            .and_then(|channel| channel.view.default_model.clone())
            .or_else(|| models.first().map(|model| model.id.clone()));
        let auth = existing.map(|channel| channel.view.auth).unwrap_or(
            if request.protocol == ApiProtocol::AnthropicMessages {
                ApiAuthentication::XApiKey
            } else {
                ApiAuthentication::Bearer
            },
        );
        let input = ChannelInput {
            name: request
                .name
                .clone()
                .or_else(|| existing.map(|channel| channel.view.name.clone()))
                .unwrap_or_else(|| {
                    match request.protocol {
                        ApiProtocol::AnthropicMessages => "本机 Magpie · Anthropic",
                        ApiProtocol::OpenaiResponses => "本机 Magpie · Responses",
                        ApiProtocol::OpenaiChat => "本机 Magpie · Chat",
                    }
                    .into()
                }),
            preset_id: Some("magpie-local".into()),
            provider_label: "Magpie".into(),
            protocol: request.protocol,
            base_url: match request.protocol {
                ApiProtocol::AnthropicMessages => origin.clone(),
                ApiProtocol::OpenaiResponses | ApiProtocol::OpenaiChat => {
                    format!("{origin}/v1")
                }
            },
            auth,
            key: match custom_key {
                Some(key) => SecretUpdate::Set { value: key.into() },
                None if existing.is_some() => SecretUpdate::Keep,
                None => SecretUpdate::Set {
                    value: super::magpie_local::LOCAL_TOKEN.into(),
                },
            },
            headers: BTreeMap::new(),
            http_proxy: None,
            default_model,
            models,
            allow_loopback_http: true,
        };
        let receipt =
            self.put_channel_locked(&mut file, &request.command_id, &id, version, input)?;
        let result = super::MagpieImportResult {
            channel: receipt.channel,
            created,
        };
        file.commands.insert(
            request.command_id.clone(),
            ChannelCommand::MagpieImport {
                request: record,
                result: result.clone(),
            },
        );
        self.save_channels(&file)?;
        Ok(result)
    }

    /// Read Antigravity's saved preference and currently observable local
    /// configuration. This never executes Magpie or resolves API-key refs.
    pub fn antigravity_auth(
        &self,
        environment: &super::DiscoveryEnvironment,
    ) -> Result<RuntimeAuthView, AgentConfigError> {
        let _lock = io::lock(&self.paths.private_root)?;
        let file = self.load_channels()?;
        let mode = file
            .runtime_auth
            .get("antigravity")
            .copied()
            .unwrap_or_default();
        Ok(antigravity_auth_view(
            mode,
            file.runtime_auth_version,
            environment,
            None,
        ))
    }

    /// Persist an Antigravity auth-mode choice with command replay and CAS.
    pub fn set_antigravity_auth(
        &self,
        command_id: &str,
        expected_version: u64,
        mode: AntigravityAuthMode,
        environment: &super::DiscoveryEnvironment,
    ) -> Result<RuntimeAuthView, AgentConfigError> {
        validation::identifier(command_id)?;
        let _lock = io::lock(&self.paths.private_root)?;
        super::checks::ensure_command_unused(&self.paths.private_root, command_id)?;
        let mut file = self.load_channels()?;
        if let Some(command) = file.commands.get(command_id) {
            return match command {
                ChannelCommand::RuntimeAuth(receipt)
                    if receipt.mode == mode
                        && expected_version.checked_add(1) == Some(receipt.version) =>
                {
                    Ok(receipt.clone())
                }
                _ => Err(AgentConfigError::CommandConflict),
            };
        }
        let applied = self.load_applied()?;
        if applied.commands.contains_key(command_id)
            || applied.aborted.contains(command_id)
            || applied.pending.as_ref().is_some_and(|pending| {
                pending.command.receipt.command_id == command_id
                    || pending.superseded.iter().any(|id| id == command_id)
            })
        {
            return Err(AgentConfigError::CommandConflict);
        }
        version(file.runtime_auth_version, expected_version)?;
        let next_version = increment(file.runtime_auth_version)?;

        if file.schema_version < CHANNEL_SCHEMA {
            self.preserve_channel_header_baseline()?;
        }
        if file.schema_version < PROXY_CHANNEL_SCHEMA {
            self.preserve_channel_proxy_baseline()?;
        }
        file.schema_version = PREFERENCE_SCHEMA;
        file.runtime_auth.insert("antigravity".into(), mode);
        file.runtime_auth_version = next_version;
        let receipt = antigravity_auth_view(mode, next_version, environment, Some(command_id));
        file.commands.insert(
            command_id.into(),
            ChannelCommand::RuntimeAuth(receipt.clone()),
        );
        self.save_channels(&file)?;
        Ok(receipt)
    }

    /// Resolve the requested mode using only process environment and local
    /// settings metadata. Used when channel preferences are not configured.
    pub fn resolve_antigravity_auth_mode(
        mode: AntigravityAuthMode,
        environment: &super::DiscoveryEnvironment,
    ) -> AntigravityResolvedAuth {
        let local = antigravity_local_facts(environment);
        match mode {
            AntigravityAuthMode::GoogleAccount => AntigravityResolvedAuth::GoogleAccount,
            AntigravityAuthMode::LocalApiKey => AntigravityResolvedAuth::LocalApiKey,
            AntigravityAuthMode::Auto
                if local.environment_key_available || local.magpie_available =>
            {
                AntigravityResolvedAuth::LocalApiKey
            }
            AntigravityAuthMode::Auto => AntigravityResolvedAuth::GoogleAccount,
        }
    }

    /// Editable public connection drafts from this service's already-resolved
    /// native targets. No account store, environment value or secret field is
    /// consulted; saving a channel still uses the explicit put_channel input.
    pub fn native_channel_drafts(
        &self,
        runtime: impl Into<ConfigRuntime>,
    ) -> Result<super::NativeChannelDrafts, AgentConfigError> {
        let runtime = runtime.into();
        self.validate_target(runtime)?;
        let _lock = io::lock(&self.paths.private_root)?;
        let target = self.target(runtime)?;
        let secondary = self.secondary_target(runtime)?;
        let bytes = read_native_files(runtime, target, secondary.as_deref())?;
        super::native_channels::drafts(runtime, target, secondary.as_deref(), bytes.as_deref())
    }

    /// Keep a malformed optional configuration local to its runtime; the other
    /// import drafts remain usable. Errors contain stable notices, never bytes.
    pub fn all_native_channel_drafts(
        &self,
    ) -> Result<Vec<super::NativeChannelDrafts>, AgentConfigError> {
        // Older callers have no discovery snapshot. Derive only the service's
        // native home, so isolated services never inspect the process user's home.
        let environment = super::DiscoveryEnvironment {
            home: self
                .paths
                .codex_config
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf),
            ..Default::default()
        };
        self.all_native_channel_drafts_in(&environment)
    }

    pub fn all_native_channel_drafts_in(
        &self,
        environment: &super::DiscoveryEnvironment,
    ) -> Result<Vec<super::NativeChannelDrafts>, AgentConfigError> {
        let mut result = Vec::new();
        for runtime in [ConfigRuntime::Claude, ConfigRuntime::Codex]
            .into_iter()
            .chain(self.additional_targets.keys().copied())
        {
            match self.native_channel_drafts(runtime) {
                Ok(drafts) => result.push(drafts),
                Err(AgentConfigError::Busy) => return Err(AgentConfigError::Busy),
                Err(AgentConfigError::UnsupportedSchema) => {
                    return Err(AgentConfigError::UnsupportedSchema);
                }
                Err(_) => result.push(super::NativeChannelDrafts {
                    runtime,
                    target_path: self.target(runtime)?.into(),
                    additional_paths: self.secondary_target(runtime)?.into_iter().collect(),
                    drafts: Vec::new(),
                    notices: vec!["native_configuration_unreadable".into()],
                }),
            }
        }
        let magpie_origin = super::magpie_local::configured_gateway_origin(environment);
        super::native_channels::collapse_drafts(&mut result, magpie_origin.as_deref());
        Ok(result)
    }

    pub(super) fn native_target(&self, runtime: ConfigRuntime) -> Option<&Path> {
        self.target(runtime).ok()
    }

    /// Read-only observation of the active native endpoint and whether
    /// explicit API credentials are configured in the native file. Secrets are
    /// checked for presence in memory only and never retained or returned.
    pub(super) fn native_source_observation(
        &self,
        runtime: ConfigRuntime,
        magpie_origin: Option<&str>,
    ) -> Result<Option<NativeSourceObservation>, AgentConfigError> {
        self.target(runtime)?;
        let _lock = io::lock(&self.paths.private_root)?;
        let bytes = match self
            .validate_target(runtime)
            .and_then(|()| self.read_native(runtime, self.target(runtime)?))
        {
            Ok(Some(bytes)) => bytes,
            Ok(None) | Err(_) => return Ok(None),
        };
        let parsed = NativeDocument::parse(runtime, Some(&bytes));
        drop(bytes);
        let Ok(doc) = parsed else {
            return Ok(None);
        };
        let Ok((model, provider, base, has_explicit_api_auth)) =
            native_source_fields(runtime, &doc)
        else {
            return Ok(None);
        };
        drop(doc);
        let raw_base = base
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let has_base_url = raw_base.is_some();
        let base_host = raw_base.and_then(|url| validation::endpoint_host(url, true).ok());
        let public_base_url = raw_base
            .filter(|url| {
                base_host.is_some()
                    && !url.chars().any(char::is_control)
                    && !url.contains(['{', '}', '@', '?', '#', '\\'])
            })
            .map(str::to_owned);
        let raw_base_url_matches_magpie = match (raw_base, magpie_origin) {
            (Some(url), Some(origin)) => super::magpie_local::base_url_matches_magpie(url, origin),
            _ => false,
        };
        let is_official_endpoint = base_host
            .as_deref()
            .is_some_and(|host| official_endpoint(runtime, provider.as_deref(), host));
        Ok(Some(NativeSourceObservation {
            active_model: model,
            public_base_url,
            base_host,
            has_base_url,
            is_official_endpoint,
            has_explicit_api_auth,
            raw_base_url_matches_magpie,
        }))
    }

    pub fn applied(
        &self,
        runtime: impl Into<ConfigRuntime>,
    ) -> Result<AppliedConfigView, AgentConfigError> {
        let runtime = runtime.into();
        self.target(runtime)?;
        let _lock = io::lock(&self.paths.private_root)?;
        let file = self.load_applied()?;
        let mut view = self.record(&file, runtime)?.view(
            file.pending
                .as_ref()
                .is_some_and(|pending| pending.next_record.runtime == runtime),
        );
        let facts = self
            .validate_target(runtime)
            .and_then(|()| self.read_native(runtime, self.target(runtime)?));
        let current = match facts {
            Ok(None) => super::NativeConfigSummary {
                state: "absent".into(),
                model: None,
                provider: None,
                base_host: None,
            },
            Ok(Some(bytes)) => match config_target(runtime, Some(&bytes)) {
                Ok(target) => super::NativeConfigSummary {
                    state: "read".into(),
                    model: target.model,
                    provider: target.provider,
                    base_host: target.base_host,
                },
                Err(_) => super::NativeConfigSummary {
                    state: "unreadable".into(),
                    model: None,
                    provider: None,
                    base_host: None,
                },
            },
            Err(_) => super::NativeConfigSummary {
                state: "unreadable".into(),
                model: None,
                provider: None,
                base_host: None,
            },
        };
        view.current = Some(current);
        Ok(view)
    }

    /// The channel a launch of `runtime` would read now (CONFIG DESIGN
    /// §6.2). Reads the native file (bounded, link-refusing) only to compare
    /// the owned fields with their last Lab-written values; returns no URL,
    /// key or content. A busy or unreadable store is an error, not a state.
    pub fn applied_channel(
        &self,
        runtime: impl Into<ConfigRuntime>,
    ) -> Result<AppliedChannelState, AgentConfigError> {
        let runtime = runtime.into();
        self.validate_target(runtime)?;
        let _lock = io::lock(&self.paths.private_root)?;
        let applied = self.load_applied()?;
        if applied
            .pending
            .as_ref()
            .is_some_and(|pending| pending.next_record.runtime == runtime)
        {
            return Ok(AppliedChannelState::Pending);
        }
        let record = self.record(&applied, runtime)?;
        if record.status != AppliedStatus::Managed {
            return Ok(AppliedChannelState::Unmanaged);
        }
        let (Some(channel_id), Some(channel_version)) =
            (record.channel_id.clone(), record.channel_version)
        else {
            return Err(AgentConfigError::StorageUnavailable);
        };
        if !self.matches_targets(&record)? {
            return Ok(AppliedChannelState::Drifted);
        }
        let bytes = self.read_native(runtime, &record.target_path)?;
        let Ok(document) = NativeDocument::parse(runtime, bytes.as_deref()) else {
            return Ok(AppliedChannelState::Drifted);
        };
        if check_drift(&record, &document, bytes.is_some()).is_err() {
            return Ok(AppliedChannelState::Drifted);
        }
        let channels = self.load_channels()?;
        let Some(channel) = channels
            .channels
            .get(&channel_id)
            .filter(|channel| channel.view.version == channel_version)
        else {
            return Ok(AppliedChannelState::ChannelChanged);
        };
        Ok(AppliedChannelState::Active(AppliedChannelFacts {
            channel_id,
            channel_version,
            name: channel.view.name.clone(),
            provider_label: channel.view.provider_label.clone(),
            protocol: channel.view.protocol,
            base_host: validation::endpoint_host(
                &channel.view.base_url,
                channel.allow_loopback_http,
            )
            .ok(),
            model: config_target(runtime, bytes.as_deref())?.model,
            model_provider: if runtime == ConfigRuntime::Claude {
                None
            } else {
                config_target(runtime, bytes.as_deref())?.provider
            },
            target_path: record.target_path.clone(),
        }))
    }

    /// Private in-memory redaction material for a launch reading this exact
    /// target and current applied channel. Capture immediately before spawn;
    /// the opaque result must not enter a launch DTO, journal or snapshot.
    pub fn applied_header_secrets(
        &self,
        context: super::NativeHeaderContext<'_>,
        expected_channel_id: &str,
        expected_channel_version: u64,
    ) -> Result<super::NativeHeaderSecrets, AgentConfigError> {
        context.validate()?;
        let runtime = context.runtime;
        self.validate_target(runtime)?;
        let _lock = io::lock(&self.paths.private_root)?;
        let secondary = self.secondary_target(runtime)?;
        let secondary_matches = match (secondary.as_deref(), context.secondary_path) {
            (None, None) => true,
            (Some(saved), Some(expected)) => io::same_path(saved, expected),
            _ => false,
        };
        if !io::same_path(self.target(runtime)?, context.target_path) || !secondary_matches {
            return Err(AgentConfigError::ConfigDrift(vec!["$targets".into()]));
        }
        let applied = self.load_applied()?;
        if applied.pending.is_some() {
            return Err(AgentConfigError::Busy);
        }
        let record = self.record(&applied, runtime)?;
        if record.runtime != runtime {
            return Err(AgentConfigError::StorageUnavailable);
        }
        if record.status != AppliedStatus::Managed
            || record.channel_id.as_deref() != Some(expected_channel_id)
            || record.channel_version != Some(expected_channel_version)
        {
            return Err(AgentConfigError::VersionConflict);
        }
        if !self.matches_targets(&record)? {
            return Err(AgentConfigError::ConfigDrift(vec!["$targets".into()]));
        }
        let channels = self.load_channels()?;
        let channel = channels
            .channels
            .get(expected_channel_id)
            .ok_or(AgentConfigError::NotFound)?;
        version(channel.view.version, expected_channel_version)?;
        let bytes = self.read_native(runtime, &record.target_path)?;
        let document = NativeDocument::parse(runtime, bytes.as_deref())
            .map_err(|_| AgentConfigError::ConfigDrift(vec!["$file".into()]))?;
        check_drift(&record, &document, bytes.is_some())?;
        if !channel.headers.is_empty() {
            if runtime == ConfigRuntime::Kimi && self.kimi_legacy {
                return Err(AgentConfigError::InvalidInput(
                    "旧 Kimi 的额外请求头尚未接入。",
                ));
            }
            let parts = native_header_field(runtime).ok_or(AgentConfigError::InvalidInput(
                "此 Agent 的当前额外请求头适配尚未接入。",
            ))?;
            // A no-op native write does not create field ownership. Compare
            // the expected header too, so later external edits are not missed.
            if document.field(&path(parts))?.map(|field| field.value)
                != native_header_value(runtime, &channel.headers)
            {
                return Err(AgentConfigError::ConfigDrift(vec![parts.join(".")]));
            }
        }
        let mut secrets = super::native_header_secrets::capture_document(context, &document)?;
        if native_header_field(runtime).is_some()
            && runtime != ConfigRuntime::Claude
            && secrets.selected_provider() != Some("prismlab")
        {
            return Err(AgentConfigError::ConfigDrift(vec![
                "$header_selection".into(),
            ]));
        }
        if runtime == ConfigRuntime::Kimi && self.kimi_legacy {
            secrets.gap(super::NativeHeaderCaptureGap::UnsupportedFormat);
        }
        secrets.bind_applied(
            expected_channel_id.into(),
            expected_channel_version,
            record.version,
        );
        Ok(secrets)
    }

    fn record(
        &self,
        file: &AppliedFile,
        runtime: ConfigRuntime,
    ) -> Result<AppliedRecord, AgentConfigError> {
        let target = self.target(runtime)?;
        Ok(file
            .records
            .get(runtime_key(runtime))
            .cloned()
            .unwrap_or_else(|| AppliedRecord::empty(runtime, target.into())))
    }

    fn target(&self, runtime: ConfigRuntime) -> Result<&std::path::Path, AgentConfigError> {
        match runtime {
            ConfigRuntime::Claude => Ok(&self.paths.claude_settings),
            ConfigRuntime::Codex => Ok(&self.paths.codex_config),
            other => self
                .additional_targets
                .get(&other)
                .map(PathBuf::as_path)
                .ok_or(AgentConfigError::InvalidInput(
                    "本次启动未配置此 Agent 的原生配置位置。",
                )),
        }
    }

    fn validate_target(&self, runtime: ConfigRuntime) -> Result<(), AgentConfigError> {
        if matches!(runtime, ConfigRuntime::Claude | ConfigRuntime::Codex) {
            return Ok(());
        }
        // A broken optional Agent configuration cannot disable management of
        // the user's other Agents. Validate only the target being inspected.
        io::validate_target_files(
            &self.paths,
            BTreeMap::from([(runtime, self.target(runtime)?.into())]),
            &self.secondary_targets,
        )?;
        let mut selected = vec![self.target(runtime)?.to_path_buf()];
        selected.extend(self.secondary_target(runtime)?);
        for (other, primary) in &self.additional_targets {
            if *other == runtime {
                continue;
            }
            let secondary = other.secondary_file().map(|name| {
                self.secondary_targets
                    .get(other)
                    .cloned()
                    .unwrap_or_else(|| primary.with_file_name(name))
            });
            if selected.iter().any(|target| {
                io::same_path(target, primary)
                    || secondary
                        .as_ref()
                        .is_some_and(|path| io::same_path(target, path))
            }) {
                return Err(AgentConfigError::PathOverlap);
            }
        }
        Ok(())
    }

    fn secondary_target(
        &self,
        runtime: ConfigRuntime,
    ) -> Result<Option<PathBuf>, AgentConfigError> {
        let Some(name) = runtime.secondary_file() else {
            return Ok(None);
        };
        Ok(Some(
            self.secondary_targets
                .get(&runtime)
                .cloned()
                .unwrap_or(self.target(runtime)?.with_file_name(name)),
        ))
    }

    fn matches_targets(&self, record: &AppliedRecord) -> Result<bool, AgentConfigError> {
        let saved_secondary = record.secondary_path.clone().or_else(|| {
            record
                .runtime
                .secondary_file()
                .map(|name| record.target_path.with_file_name(name))
        });
        Ok(record.target_path == self.target(record.runtime)?
            && saved_secondary == self.secondary_target(record.runtime)?)
    }

    fn read_native(
        &self,
        runtime: ConfigRuntime,
        target: &std::path::Path,
    ) -> Result<Option<Vec<u8>>, AgentConfigError> {
        read_native_files(runtime, target, self.secondary_target(runtime)?.as_deref())
    }

    pub(super) fn check_root(&self) -> &std::path::Path {
        &self.paths.private_root
    }

    /// Caller holds the shared configuration lock; the secret remains inside
    /// the check implementation and is never serializable or Debug-visible.
    pub(super) fn check_channel_locked(
        &self,
        id: &str,
        expected: u64,
    ) -> Result<super::checks::CheckConnection, AgentConfigError> {
        let channels = self.load_channels()?;
        let channel = channels
            .channels
            .get(id)
            .ok_or(AgentConfigError::NotFound)?;
        version(channel.view.version, expected)?;
        Ok(super::checks::CheckConnection {
            protocol: channel.view.protocol,
            auth: channel.view.auth,
            base_url: channel.view.base_url.clone(),
            key: channel.key.clone(),
            headers: channel.headers.clone(),
            http_proxy: channel.view.http_proxy.clone(),
            default_model: channel.view.default_model.clone(),
        })
    }

    pub(super) fn ensure_command_unused_locked(&self, id: &str) -> Result<(), AgentConfigError> {
        if self.load_channels()?.commands.contains_key(id) {
            return Err(AgentConfigError::CommandConflict);
        }
        let applied = self.load_applied()?;
        if applied.commands.contains_key(id)
            || applied.aborted.contains(id)
            || applied
                .pending
                .as_ref()
                .is_some_and(|pending| pending.command.receipt.command_id == id)
        {
            return Err(AgentConfigError::CommandConflict);
        }
        Ok(())
    }

    pub(super) fn check_native_configuration(
        &self,
        runtime: impl Into<ConfigRuntime>,
        channel_id: &str,
        channel_version: u64,
    ) -> Result<(), AgentConfigError> {
        let runtime = runtime.into();
        let applied = self.applied(runtime)?;
        let selected_model = match self.applied_channel(runtime)? {
            AppliedChannelState::Active(facts)
                if facts.channel_id == channel_id && facts.channel_version == channel_version =>
            {
                facts.model.map(|model| {
                    if runtime == ConfigRuntime::Droid {
                        model
                            .strip_prefix("custom:prismlab/")
                            .unwrap_or(&model)
                            .to_owned()
                    } else if matches!(
                        runtime,
                        ConfigRuntime::OpenCode | ConfigRuntime::Copilot | ConfigRuntime::GrokBuild
                    ) {
                        model.strip_prefix("prismlab/").unwrap_or(&model).to_owned()
                    } else {
                        model
                    }
                })
            }
            _ => None,
        };
        let preview = self.preview_with_model(
            NativePreviewRequest {
                runtime,
                expected_version: applied.version,
                action: NativeConfigAction::Apply {
                    channel_id: channel_id.into(),
                    channel_version,
                },
            },
            selected_model.as_deref(),
        )?;
        // Reuse the writer's format/drift/compatibility validation, but do not
        // retain an unconfirmable write preview for a read-only local check.
        self.previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?
            .remove(&preview.preview_id);
        Ok(())
    }

    /// Reads only masked receipts. It never reads a native file or backup.
    pub fn operation(&self, command_id: &str) -> Result<AgentConfigOperation, AgentConfigError> {
        validation::identifier(command_id)?;
        let _lock = io::lock(&self.paths.private_root)?;
        let channels = self.load_channels()?;
        if let Some(command) = channels.commands.get(command_id) {
            return Ok(match command {
                ChannelCommand::Put(receipt) => AgentConfigOperation::ChannelWrite(receipt.clone()),
                ChannelCommand::Delete(receipt) => {
                    AgentConfigOperation::ChannelDelete(receipt.clone())
                }
                ChannelCommand::RuntimeAuth(receipt) => {
                    AgentConfigOperation::RuntimeAuth(receipt.clone())
                }
                ChannelCommand::MagpieImport { request, result } => {
                    AgentConfigOperation::ChannelWrite(ChannelWriteReceipt {
                        command_id: request.command_id.clone(),
                        channel: result.channel.clone(),
                    })
                }
            });
        }
        let applied = self.load_applied()?;
        if applied.aborted.contains(command_id) {
            return Ok(AgentConfigOperation::NativeAborted {
                command_id: command_id.into(),
            });
        }
        if let Some(command) = applied.commands.get(command_id) {
            return Ok(AgentConfigOperation::NativeWrite(command.receipt.clone()));
        }
        if let Some(pending) = applied.pending.as_ref().filter(|pending| {
            pending.command.receipt.command_id == command_id
                || pending.superseded.iter().any(|id| id == command_id)
        }) {
            return Ok(AgentConfigOperation::NativePending {
                command_id: command_id.into(),
                runtime: pending.next_record.runtime,
                applied_version: pending.next_record.version,
            });
        }
        super::checks::operation_locked(&self.paths.private_root, command_id)?
            .ok_or(AgentConfigError::NotFound)
    }
}

fn load<T: DeserializeOwned + Default>(path: &std::path::Path) -> Result<T, AgentConfigError> {
    match io::read(path)? {
        None => Ok(T::default()),
        Some(bytes) => {
            serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)
        }
    }
}

fn save(path: &std::path::Path, value: &impl Serialize) -> Result<(), AgentConfigError> {
    let bytes = serde_json::to_vec(value).map_err(|_| AgentConfigError::StorageUnavailable)?;
    io::write_private(path, &bytes)
}

fn runtime_key(runtime: ConfigRuntime) -> &'static str {
    runtime.id()
}

fn equal(left: Option<&FieldValue>, right: Option<&FieldValue>) -> bool {
    left.map(|value| &value.value) == right.map(|value| &value.value)
}

fn version(current: u64, expected: u64) -> Result<(), AgentConfigError> {
    if current == expected {
        Ok(())
    } else {
        Err(AgentConfigError::VersionConflict)
    }
}

fn increment(value: u64) -> Result<u64, AgentConfigError> {
    value
        .checked_add(1)
        .ok_or(AgentConfigError::StorageUnavailable)
}

struct AntigravityAuthFacts {
    local_config: RuntimeAuthLocalConfig,
    environment_key_available: bool,
    magpie_available: bool,
}

fn antigravity_local_facts(environment: &super::DiscoveryEnvironment) -> AntigravityAuthFacts {
    let api_key = std::env::var_os("GEMINI_API_KEY");
    let environment_key_available = api_key.as_deref().is_some_and(|value| !value.is_empty());
    let key_mask = api_key.as_deref().map(|value| {
        value
            .to_str()
            .map(super::channel_headers::mask_key)
            .unwrap_or_else(|| super::channel_headers::MASK.to_owned())
    });

    let endpoint_value = std::env::var_os("GOOGLE_GEMINI_BASE_URL");
    let endpoint_is_present = endpoint_value
        .as_deref()
        .is_some_and(|value| !value.is_empty());
    let endpoint = endpoint_value
        .as_deref()
        .and_then(std::ffi::OsStr::to_str)
        .filter(|value| !value.is_empty())
        .and_then(public_endpoint)
        .filter(|endpoint| {
            api_key
                .as_deref()
                .and_then(std::ffi::OsStr::to_str)
                .filter(|key| !key.is_empty())
                .is_none_or(|key| !endpoint.contains(key))
        });

    let settings = environment
        .home
        .as_ref()
        .filter(|home| home.is_absolute())
        .and_then(|home| {
            io::read_with_limit(
                &home.join(".gemini/antigravity-cli/magpie-settings.json"),
                ANTIGRAVITY_SETTINGS_MAX_BYTES,
            )
            .ok()
            .flatten()
        })
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let magpie_selected = settings
        .as_ref()
        .is_some_and(|settings| settings["modelProvider"].as_str() == Some("gemini"));
    let magpie_available = magpie_selected && magpie_executable_exists(environment);
    let model = if magpie_available {
        settings
            .as_ref()
            .and_then(|settings| settings["model"].as_str())
            .and_then(|model| safe_model_id(model, api_key.as_deref()))
    } else {
        None
    };
    let models = if magpie_available {
        settings
            .as_ref()
            .map(super::native_models::antigravity_custom_model_count)
            .unwrap_or_default()
    } else {
        0
    };
    let source = if environment_key_available || endpoint_is_present {
        AntigravityConfigSource::Environment
    } else if magpie_available {
        AntigravityConfigSource::Magpie
    } else {
        AntigravityConfigSource::None
    };
    let endpoint_reason = if endpoint_is_present {
        AntigravityEndpointReason::Environment
    } else if magpie_available {
        AntigravityEndpointReason::ResolvedAtLaunch
    } else {
        AntigravityEndpointReason::None
    };

    AntigravityAuthFacts {
        local_config: RuntimeAuthLocalConfig {
            source,
            model,
            models,
            endpoint,
            endpoint_reason,
            key_mask,
        },
        environment_key_available,
        magpie_available,
    }
}

fn antigravity_auth_view(
    mode: AntigravityAuthMode,
    version: u64,
    environment: &super::DiscoveryEnvironment,
    command_id: Option<&str>,
) -> RuntimeAuthView {
    let facts = antigravity_local_facts(environment);
    let (resolved, resolution) = match mode {
        AntigravityAuthMode::GoogleAccount => (
            AntigravityResolvedAuth::GoogleAccount,
            AntigravityAuthResolution::Explicit,
        ),
        AntigravityAuthMode::LocalApiKey => (
            AntigravityResolvedAuth::LocalApiKey,
            AntigravityAuthResolution::Explicit,
        ),
        AntigravityAuthMode::Auto if facts.environment_key_available || facts.magpie_available => (
            AntigravityResolvedAuth::LocalApiKey,
            AntigravityAuthResolution::LocalConfigPresent,
        ),
        AntigravityAuthMode::Auto => (
            AntigravityResolvedAuth::GoogleAccount,
            AntigravityAuthResolution::NativeLogin,
        ),
    };
    RuntimeAuthView {
        command_id: command_id.map(str::to_owned),
        runtime: "antigravity".into(),
        version,
        mode,
        resolved,
        resolution,
        local_config: facts.local_config,
        hot_reload: super::HotReloadState::RequiresRestart,
    }
}

fn magpie_executable_exists(environment: &super::DiscoveryEnvironment) -> bool {
    let mut directories = environment
        .path
        .iter()
        .filter(|path| path.is_absolute())
        .cloned()
        .collect::<Vec<_>>();
    if let Some(localappdata) = environment
        .localappdata
        .as_ref()
        .filter(|path| path.is_absolute())
    {
        directories.push(localappdata.join("Programs/magpie"));
    }
    let executable = if environment.platform == CatalogPlatform::Windows {
        "magpie.exe"
    } else {
        "magpie"
    };
    directories
        .into_iter()
        .any(|directory| directory.join(executable).is_file())
}

fn public_endpoint(value: &str) -> Option<String> {
    let endpoint = oauth2::url::Url::parse(value).ok()?;
    if !matches!(endpoint.scheme(), "http" | "https") {
        return None;
    }
    let endpoint = format!(
        "{}{}",
        endpoint.origin().ascii_serialization(),
        endpoint.path()
    )
    .trim_end_matches('/')
    .to_owned();
    (!endpoint.is_empty()).then_some(endpoint)
}

fn safe_model_id(value: &str, key: Option<&std::ffi::OsStr>) -> Option<String> {
    if value.is_empty()
        || value.len() > 512
        || value.chars().any(char::is_control)
        || value.chars().any(char::is_whitespace)
        || ["sk-", "AIza", "ghp_", "github_pat_", "xoxb-"]
            .iter()
            .any(|prefix| value.contains(prefix))
        || key
            .and_then(std::ffi::OsStr::to_str)
            .filter(|key| !key.is_empty())
            .is_some_and(|key| value.contains(key))
    {
        None
    } else {
        Some(value.to_owned())
    }
}

impl AgentConfigService {
    pub fn put_channel(
        &self,
        command_id: &str,
        id: &str,
        expected_version: u64,
        input: ChannelInput,
    ) -> Result<ChannelWriteReceipt, AgentConfigError> {
        validation::identifier(command_id)?;
        validation::identifier(id)?;
        let _lock = io::lock(&self.paths.private_root)?;
        super::checks::ensure_command_unused(&self.paths.private_root, command_id)?;
        let mut file = self.load_channels()?;
        if let Some(command) = file.commands.get(command_id) {
            return match command {
                ChannelCommand::Put(receipt) if receipt.channel.id == id => Ok(receipt.clone()),
                _ => Err(AgentConfigError::CommandConflict),
            };
        }
        let applied = self.load_reconciled()?;
        no_pending_or_command(&applied, command_id)?;
        let receipt =
            self.put_channel_locked(&mut file, command_id, id, expected_version, input)?;
        file.commands
            .insert(command_id.into(), ChannelCommand::Put(receipt.clone()));
        self.save_channels(&file)?;
        Ok(receipt)
    }

    fn put_channel_locked(
        &self,
        file: &mut ChannelsFile,
        command_id: &str,
        id: &str,
        expected_version: u64,
        input: ChannelInput,
    ) -> Result<ChannelWriteReceipt, AgentConfigError> {
        if file.deleted.contains(id) {
            return Err(AgentConfigError::VersionConflict);
        }
        let existing = file.channels.get(id);
        version(
            existing.map_or(0, |item| item.view.version),
            expected_version,
        )?;
        let key = match &input.key {
            SecretUpdate::Keep => existing.and_then(|channel| channel.key.clone()),
            SecretUpdate::Set { value } => Some(value.clone()),
            SecretUpdate::Clear => None,
        };
        validation::channel(&input, key.as_deref())?;
        let headers = super::channel_headers::resolve(
            &input.headers,
            existing.map(|channel| &channel.headers),
            input.auth,
        )?;
        let http_proxy = match &input.http_proxy {
            None | Some(HttpProxyUpdate::Keep) => {
                existing.and_then(|channel| channel.view.http_proxy.clone())
            }
            Some(HttpProxyUpdate::Set { url }) => Some(validation::http_proxy(url)?),
            Some(HttpProxyUpdate::Clear) => None,
        };
        let supplied_proxy = match &input.http_proxy {
            Some(HttpProxyUpdate::Set { url }) => Some(url),
            _ => None,
        };
        if supplied_proxy
            .into_iter()
            .chain(http_proxy.as_ref())
            .any(|proxy| {
                key.as_ref().is_some_and(|key| proxy.contains(key))
                    || headers
                        .values()
                        .any(|value| !value.is_empty() && proxy.contains(value))
            })
        {
            return Err(AgentConfigError::InvalidInput(
                "渠道密钥或请求头值不能出现在代理地址中。",
            ));
        }
        let view = ChannelView {
            id: id.into(),
            version: expected_version,
            name: input.name,
            preset_id: input.preset_id,
            provider_label: input.provider_label,
            protocol: input.protocol,
            base_url: input.base_url,
            auth: input.auth,
            key_mask: key.as_deref().map(super::channel_headers::mask_key),
            header_masks: super::channel_headers::masks(&headers),
            http_proxy,
            models: input.models,
            default_model: input.default_model,
        };
        let mut stored = StoredChannel {
            view,
            key,
            headers,
            allow_loopback_http: input.allow_loopback_http,
        };
        // Compare effective content after Keep/Set/Clear resolution, not the
        // input operation or a secret mask. A new command still gets a durable
        // receipt, while an unchanged channel retains its current revision.
        if existing.is_none_or(|current| {
            current.view() != stored.view
                || current.key != stored.key
                || current.headers != stored.headers
                || current.allow_loopback_http != stored.allow_loopback_http
        }) {
            stored.view.version = increment(expected_version)?;
        }
        let receipt = ChannelWriteReceipt {
            command_id: command_id.into(),
            channel: stored.view(),
        };
        if !stored.headers.is_empty() && file.schema_version < CHANNEL_SCHEMA {
            self.preserve_channel_header_baseline()?;
            file.schema_version = CHANNEL_SCHEMA;
        }
        if stored.view.http_proxy.is_some() && file.schema_version < PROXY_CHANNEL_SCHEMA {
            self.preserve_channel_proxy_baseline()?;
            file.schema_version = PROXY_CHANNEL_SCHEMA;
        }
        file.channels.insert(id.into(), stored);
        Ok(receipt)
    }

    pub fn delete_channel(
        &self,
        command_id: &str,
        id: &str,
        expected_version: u64,
    ) -> Result<DeleteChannelReceipt, AgentConfigError> {
        validation::identifier(command_id)?;
        validation::identifier(id)?;
        let _lock = io::lock(&self.paths.private_root)?;
        super::checks::ensure_command_unused(&self.paths.private_root, command_id)?;
        let mut file = self.load_channels()?;
        if let Some(command) = file.commands.get(command_id) {
            return match command {
                ChannelCommand::Delete(receipt) if receipt.channel_id == id => Ok(receipt.clone()),
                _ => Err(AgentConfigError::CommandConflict),
            };
        }
        let applied = self.load_reconciled()?;
        no_pending_or_command(&applied, command_id)?;
        let channel = file.channels.get(id).ok_or(AgentConfigError::NotFound)?;
        version(channel.view.version, expected_version)?;
        if applied.records.values().any(|record| {
            record.status == AppliedStatus::Managed && record.channel_id.as_deref() == Some(id)
        }) {
            return Err(AgentConfigError::ActiveChannel);
        }
        file.channels.remove(id);
        file.deleted.insert(id.into());
        let receipt = DeleteChannelReceipt {
            command_id: command_id.into(),
            channel_id: id.into(),
            deleted_version: expected_version,
        };
        file.commands
            .insert(command_id.into(), ChannelCommand::Delete(receipt.clone()));
        self.save_channels(&file)?;
        Ok(receipt)
    }

    /// Explicitly releases ownership without reading or modifying native files.
    pub fn release(
        &self,
        command_id: &str,
        runtime: impl Into<ConfigRuntime>,
        expected_version: u64,
        confirmed: bool,
    ) -> Result<NativeWriteReceipt, AgentConfigError> {
        let runtime = runtime.into();
        self.target(runtime)?;
        validation::identifier(command_id)?;
        let _lock = io::lock(&self.paths.private_root)?;
        super::checks::ensure_command_unused(&self.paths.private_root, command_id)?;
        let mut file = self.load_reconciled()?;
        let channels = self.load_channels()?;
        if channels.commands.contains_key(command_id) || file.aborted.contains(command_id) {
            return Err(AgentConfigError::CommandConflict);
        }
        if let Some(command) = file.commands.get(command_id) {
            return if command.preview_id.is_none() && command.receipt.runtime == runtime {
                Ok(command.receipt.clone())
            } else {
                Err(AgentConfigError::CommandConflict)
            };
        }
        if !confirmed {
            return Err(AgentConfigError::ConfirmationRequired);
        }
        if file.pending.is_some() {
            return Err(AgentConfigError::Busy);
        }
        let mut record = self.record(&file, runtime)?;
        version(record.version, expected_version)?;
        if record.status != AppliedStatus::Managed {
            return Err(AgentConfigError::NotFound);
        }
        record.version = increment(record.version)?;
        record.status = AppliedStatus::Released;
        record.released_channel_id = record.channel_id.take();
        record.channel_version = None;
        record.fields.clear();
        record.created_containers.clear();
        record.null_containers.clear();
        let receipt = NativeWriteReceipt {
            command_id: command_id.into(),
            runtime,
            applied_version: record.version,
            status: record.status,
            backup_id: None,
            change: None,
        };
        file.records.insert(runtime_key(runtime).into(), record);
        file.commands.insert(
            command_id.into(),
            NativeCommand {
                preview_id: None,
                receipt: receipt.clone(),
                action: None,
            },
        );
        self.save_applied(&file)?;
        Ok(receipt)
    }
}

fn no_pending_or_command(file: &AppliedFile, command_id: &str) -> Result<(), AgentConfigError> {
    if file.commands.contains_key(command_id)
        || file.aborted.contains(command_id)
        || file
            .pending
            .as_ref()
            .is_some_and(|pending| pending.command.receipt.command_id == command_id)
    {
        return Err(AgentConfigError::CommandConflict);
    }
    if file.pending.is_some() {
        return Err(AgentConfigError::Busy);
    }
    Ok(())
}

impl AgentConfigService {
    /// An interrupted Pi pair requires a fresh preview and confirmation. A
    /// later external edit is never considered part of that transaction.
    fn preview_rollback(
        &self,
        runtime: ConfigRuntime,
        expected_version: u64,
    ) -> Result<NativeConfigPreview, AgentConfigError> {
        if !runtime.paired_config() {
            return Err(AgentConfigError::NotFound);
        }
        let applied = self.load_applied()?;
        let pending = applied
            .pending
            .as_ref()
            .filter(|pending| pending.next_record.runtime == runtime)
            .ok_or(AgentConfigError::NotFound)?;
        let bundle = pending
            .bundle
            .as_ref()
            .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
        let target_path = self.target(runtime)?;
        if !self.matches_targets(&pending.next_record)? {
            return Err(AgentConfigError::ConfigDrift(vec!["$targets".into()]));
        }
        let before = self.read_native(runtime, target_path)?;
        let old = PiDocuments::parse(bundle.before.as_deref())?;
        let new = PiDocuments::parse(bundle.after.as_deref())?;
        let current = PiDocuments::parse(before.as_deref())?;
        if ![
            (&current.settings, &old.settings, &new.settings),
            (&current.models, &old.models, &new.models),
        ]
        .into_iter()
        .all(|(current, old, new)| current == old || current == new)
        {
            return Err(AgentConfigError::ConfigDrift(vec!["$files".into()]));
        }
        let after = if pending.rollback_of.is_some() {
            bundle.after.clone()
        } else {
            bundle.before.clone()
        };
        let desired = NativeDocument::parse(runtime, after.as_deref())?;
        let document = NativeDocument::parse(runtime, before.as_deref())?;
        let paths = pending
            .before_fields
            .iter()
            .chain(&pending.after_fields)
            .map(|field| field.path.clone())
            .collect::<BTreeSet<_>>();
        let mut changes = Vec::new();
        let mut before_fields = Vec::new();
        let mut after_fields = Vec::new();
        for path in paths {
            let previous = document.field(&path)?;
            let edit = FieldEdit {
                sensitive: pending
                    .before_fields
                    .iter()
                    .chain(&pending.after_fields)
                    .any(|edit| edit.path == path && edit.sensitive),
                value: desired.field(&path)?,
                path,
            };
            if !equal(previous.as_ref(), edit.value.as_ref()) {
                changes.push(field_diff(&edit, previous.as_ref()));
            }
            before_fields.push(FieldEdit {
                path: edit.path.clone(),
                value: previous,
                sensitive: edit.sensitive,
            });
            after_fields.push(edit);
        }
        let mut next_record = self.record(&applied, runtime)?;
        version(next_record.version, expected_version)?;
        next_record.version = increment(next_record.version)?;
        next_record.secondary_path = self.secondary_target(runtime)?;
        let preview = NativeConfigPreview {
            preview_id: io::random_id()?,
            runtime,
            target_path: target_path.into(),
            additional_paths: self.secondary_target(runtime)?.into_iter().collect(),
            expected_version,
            action: NativeConfigAction::Rollback,
            changes,
            warnings: vec!["将两个文件恢复为上次写入开始前的内容。之后可重新选择渠道。".into()],
            valid_for_seconds: self.preview_lifetime.as_secs(),
        };
        let prepared = PreparedWrite {
            preview: preview.clone(),
            expires: Instant::now() + self.preview_lifetime,
            before,
            target: config_target(runtime, after.as_deref())?,
            after,
            before_fields,
            after_fields,
            next_record,
            rollback_of: Some(
                pending
                    .rollback_of
                    .clone()
                    .unwrap_or_else(|| pending.command.receipt.command_id.clone()),
            ),
        };
        let mut previews = self
            .previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        previews.retain(|_, item| item.expires > Instant::now());
        if previews.len() >= MAX_PREVIEWS {
            return Err(AgentConfigError::Busy);
        }
        previews.insert(preview.preview_id.clone(), prepared);
        Ok(preview)
    }

    pub fn preview<R: Into<ConfigRuntime>>(
        &self,
        request: NativePreviewRequest<R>,
    ) -> Result<NativeConfigPreview, AgentConfigError> {
        self.preview_with_model(request, None)
    }

    /// Select a native default for this Agent without changing the shared
    /// channel's default. The chosen model is frozen in the normal preview.
    pub fn preview_with_model<R: Into<ConfigRuntime>>(
        &self,
        request: NativePreviewRequest<R>,
        selected_model: Option<&str>,
    ) -> Result<NativeConfigPreview, AgentConfigError> {
        let request = NativePreviewRequest {
            runtime: request.runtime.into(),
            expected_version: request.expected_version,
            action: request.action,
        };
        if selected_model.is_some() && !matches!(request.action, NativeConfigAction::Apply { .. }) {
            return Err(AgentConfigError::InvalidInput(
                "只有应用渠道时可以选择模型。",
            ));
        }
        self.validate_target(request.runtime)?;
        let _lock = io::lock(&self.paths.private_root)?;
        if request.action == NativeConfigAction::Rollback {
            return self.preview_rollback(request.runtime, request.expected_version);
        }
        let applied = self.load_reconciled()?;
        if applied.pending.is_some() {
            return Err(AgentConfigError::Busy);
        }
        let record = self.record(&applied, request.runtime)?;
        version(record.version, request.expected_version)?;
        let target_path = self.target(request.runtime)?;
        if record.status == AppliedStatus::Managed && !self.matches_targets(&record)? {
            return Err(AgentConfigError::InvalidInput(
                "请先处理原配置位置的管理归属。",
            ));
        }
        let before = self.read_native(request.runtime, target_path)?;
        let document = NativeDocument::parse(request.runtime, before.as_deref())?;
        check_drift(&record, &document, before.is_some())?;
        let channels = self.load_channels()?;
        let mut next = record.clone();
        next.version = increment(next.version)?;
        next.target_path = target_path.into();
        next.secondary_path = self.secondary_target(request.runtime)?;
        let proposed = match &request.action {
            NativeConfigAction::Apply {
                channel_id,
                channel_version,
            } => {
                let channel = channels
                    .channels
                    .get(channel_id)
                    .ok_or(AgentConfigError::NotFound)?;
                version(channel.view.version, *channel_version)?;
                if request.runtime == ConfigRuntime::Kimi
                    && self.kimi_legacy
                    && !channel.headers.is_empty()
                {
                    return Err(AgentConfigError::InvalidInput(
                        "旧 Kimi 配置来源的额外请求头尚未接入；可继续使用不含额外请求头的渠道或原生配置。",
                    ));
                }
                if let Some(model) = selected_model
                    && !channel.view.models.iter().any(|item| item.id == model)
                    && channel.view.default_model.as_deref() != Some(model)
                {
                    return Err(AgentConfigError::InvalidInput(
                        "所选模型不在此渠道中，请重新选择。",
                    ));
                }
                let mut edits = match selected_model {
                    Some(model) => channel_edits_with_model(
                        request.runtime,
                        channel,
                        &document,
                        &record,
                        Some(model),
                    )?,
                    None => channel_edits(request.runtime, channel, &document, &record)?,
                };
                if request.runtime == ConfigRuntime::Kimi && !self.kimi_legacy {
                    let selected_meta = selected_model
                        .or(channel.view.default_model.as_deref())
                        .and_then(|id| channel.view.models.iter().find(|item| item.id == id));
                    let efforts = selected_meta.and_then(active_efforts);
                    let thinks = efforts.as_ref().is_some_and(|list| !list.is_empty())
                        || selected_meta.is_some_and(|m| {
                            m.reasoning == Some(true) && m.reasoning_disabled != Some(true)
                        });
                    let capabilities = if thinks {
                        json!(["tool_use", "thinking"])
                    } else {
                        json!(["tool_use"])
                    };
                    edits.push(setting(
                        &["models", "prismlab", "capabilities"],
                        capabilities,
                    ));
                    if let Some(efforts) = efforts.filter(|list| !list.is_empty()) {
                        let default_effort = selected_meta
                            .and_then(|m| preferred_default_effort(m, &efforts))
                            .unwrap_or_else(|| efforts[0].clone());
                        edits.push(setting(
                            &["models", "prismlab", "support_efforts"],
                            json!(efforts),
                        ));
                        edits.push(setting(
                            &["models", "prismlab", "default_effort"],
                            json!(default_effort),
                        ));
                    } else {
                        optional_setting_edit(
                            &mut edits,
                            &record,
                            &["models", "prismlab", "support_efforts"],
                            None,
                        );
                        optional_setting_edit(
                            &mut edits,
                            &record,
                            &["models", "prismlab", "default_effort"],
                            None,
                        );
                    }
                }
                if record.status != AppliedStatus::Managed {
                    next.file_originally_absent = before.is_none();
                    if request.runtime.paired_config() {
                        let files = PiDocuments::parse(before.as_deref())?;
                        next.absent_bundle_files = [
                            ("settings", files.settings.is_none()),
                            ("models", files.models.is_none()),
                        ]
                        .into_iter()
                        .filter(|(_, absent)| *absent)
                        .map(|(name, _)| name.into())
                        .collect();
                    }
                    next.fields.clear();
                    next.created_containers.clear();
                    next.null_containers.clear();
                }
                next.status = AppliedStatus::Managed;
                next.channel_id = Some(channel_id.clone());
                next.channel_version = Some(*channel_version);
                next.released_channel_id = None;
                edits
            }
            NativeConfigAction::Restore => {
                if record.status != AppliedStatus::Managed {
                    return Err(AgentConfigError::NotFound);
                }
                if request.runtime == ConfigRuntime::Copilot {
                    protect_copilot_models(&document, &record)?;
                }
                next.status = AppliedStatus::Restored;
                next.channel_id = None;
                next.channel_version = None;
                next.released_channel_id = None;
                record
                    .fields
                    .iter()
                    .map(|field| FieldEdit {
                        path: field.path.clone(),
                        value: field.original.clone(),
                        sensitive: field.sensitive,
                    })
                    .collect()
            }
            NativeConfigAction::Rollback => unreachable!(),
        };
        let mut edits = Vec::new();
        let mut before_fields = Vec::new();
        let mut changes = Vec::new();
        for mut edit in proposed {
            if let Some(owned) = next.fields.iter_mut().find(|field| field.path == edit.path) {
                // Once a leaf is declared sensitive, switching channels or a
                // no-op edit must not drop that declaration before restoration.
                edit.sensitive |= owned.sensitive;
                owned.sensitive = edit.sensitive;
            }
            let original = document.field(&edit.path)?;
            if matches!(request.action, NativeConfigAction::Apply { .. }) {
                validate_original_field(&edit, original.as_ref())?;
            }
            if equal(original.as_ref(), edit.value.as_ref()) {
                continue;
            }
            if matches!(request.action, NativeConfigAction::Apply { .. }) {
                for end in 1..edit.path.len() {
                    let container = edit.path[..end].to_vec();
                    if document
                        .field(&container)?
                        .is_some_and(|field| field.value.is_null())
                        && !next.null_containers.contains(&container)
                    {
                        next.null_containers.push(container.clone());
                    }
                    if document.field(&container)?.is_none()
                        && !next.created_containers.contains(&container)
                    {
                        next.created_containers.push(container);
                    }
                }
                match next.fields.iter_mut().find(|field| field.path == edit.path) {
                    Some(field) => {
                        field.last = edit.value.clone();
                    }
                    None => next.fields.push(OwnedField {
                        path: edit.path.clone(),
                        original: original.clone(),
                        last: edit.value.clone(),
                        sensitive: edit.sensitive,
                    }),
                }
            }
            changes.push(field_diff(&edit, original.as_ref()));
            before_fields.push(FieldEdit {
                path: edit.path.clone(),
                value: original,
                sensitive: edit.sensitive,
            });
            edits.push(edit);
        }
        let restore = matches!(request.action, NativeConfigAction::Restore);
        let after = if edits.is_empty() {
            before.clone()
        } else {
            let rendered = document.render(
                &edits,
                if restore {
                    &record.created_containers
                } else {
                    &[]
                },
            )?;
            if restore && record.file_originally_absent && rendered.empty_without_comments {
                None
            } else {
                Some(rendered.bytes)
            }
        };
        let after = if restore && !record.null_containers.is_empty() && after.is_some() {
            let document = NativeDocument::parse(request.runtime, after.as_deref())?;
            let edits = record
                .null_containers
                .iter()
                .filter_map(|container| {
                    document
                        .field(container)
                        .ok()
                        .flatten()
                        .filter(|field| field.value.as_array().is_some_and(Vec::is_empty))
                        .map(|_| FieldEdit {
                            path: container.clone(),
                            value: Some(FieldValue::plain(Value::Null)),
                            sensitive: false,
                        })
                })
                .collect::<Vec<_>>();
            if edits.is_empty() {
                after
            } else {
                Some(document.render(&edits, &[])?.bytes)
            }
        } else {
            after
        };
        let after = if restore && request.runtime.paired_config() && after.is_some() {
            let mut files = PiDocuments::parse(after.as_deref())?;
            for (name, text) in [
                ("settings", &mut files.settings),
                ("models", &mut files.models),
            ] {
                if record.absent_bundle_files.iter().any(|item| item == name)
                    && text.as_ref().is_some_and(|text| {
                        if request.runtime == ConfigRuntime::Dsh {
                            super::dsh_yaml::is_empty_without_comments(name, text)
                        } else {
                            NativeDocument::parse(ConfigRuntime::Claude, Some(text.as_bytes()))
                                .and_then(|doc| doc.render(&[], &[]))
                                .is_ok_and(|out| out.empty_without_comments)
                        }
                    })
                {
                    *text = None;
                }
            }
            if files.settings.is_none() && files.models.is_none() {
                None
            } else {
                Some(files.encode()?.into_bytes())
            }
        } else {
            after
        };
        if request.runtime == ConfigRuntime::Droid {
            protect_droid_identities(&document, after.as_deref(), &record, &next)?;
        }
        let target = config_target(request.runtime, after.as_deref())?;
        for field in &record.fields {
            if !before_fields.iter().any(|edit| edit.path == field.path) {
                before_fields.push(FieldEdit {
                    path: field.path.clone(),
                    value: field.last.clone(),
                    sensitive: field.sensitive,
                });
            }
        }
        let after_fields = if restore {
            &record.fields
        } else {
            &next.fields
        }
        .iter()
        .map(|field| FieldEdit {
            path: field.path.clone(),
            sensitive: field.sensitive,
            value: if restore {
                field.original.clone()
            } else {
                field.last.clone()
            },
        })
        .collect();
        if restore {
            next.fields.clear();
            next.created_containers.clear();
            next.null_containers.clear();
        }
        let mut warnings = vec![
            "普通终端也使用此配置；已运行会话不会自动重启。".into(),
            "配置及原值备份可能包含明文密钥，仅保存在用户私有位置。".into(),
        ];
        if request.runtime == ConfigRuntime::Droid {
            warnings.push("Droid 的 settings.local.json、项目设置及组织策略可能覆盖此选择；实际运行来源仍需原生确认。".into());
        }
        let preview = NativeConfigPreview {
            preview_id: io::random_id()?,
            runtime: request.runtime,
            target_path: target_path.into(),
            additional_paths: self
                .secondary_target(request.runtime)?
                .into_iter()
                .collect(),
            expected_version: request.expected_version,
            action: request.action,
            changes,
            warnings,
            valid_for_seconds: self.preview_lifetime.as_secs(),
        };
        let mut previews = self
            .previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let now = Instant::now();
        previews.retain(|_, prepared| prepared.expires > now);
        if previews.len() >= MAX_PREVIEWS {
            return Err(AgentConfigError::Busy);
        }
        previews.insert(
            preview.preview_id.clone(),
            PreparedWrite {
                preview: preview.clone(),
                expires: now + self.preview_lifetime,
                before,
                after,
                before_fields,
                after_fields,
                next_record: next,
                target,
                rollback_of: None,
            },
        );
        Ok(preview)
    }
}

fn check_drift(
    record: &AppliedRecord,
    doc: &NativeDocument,
    present: bool,
) -> Result<(), AgentConfigError> {
    if record.status != AppliedStatus::Managed {
        return Ok(());
    }
    let mut paths = Vec::new();
    if !present {
        paths.push("$file".into());
    }
    for field in &record.fields {
        match doc.field(&field.path) {
            Ok(value) if equal(value.as_ref(), field.last.as_ref()) => {}
            _ => paths.push(field.path.join(".")),
        }
    }
    if paths.is_empty() {
        Ok(())
    } else {
        Err(AgentConfigError::ConfigDrift(paths))
    }
}

fn field_diff(edit: &FieldEdit, before: Option<&FieldValue>) -> NativeFieldDiff {
    let path = &edit.path;
    let after = edit.value.as_ref();
    let name = path.join(".");
    let display = |value: Option<&FieldValue>| match value {
        None => FieldDisplay::Absent,
        Some(value) if value.value.is_boolean() => FieldDisplay::Value(value.value.clone()),
        Some(value)
            if path.last().is_some_and(|name| name.starts_with('@')) && value.value.is_object() =>
        {
            let mut shown = serde_json::Map::new();
            for key in [
                "id",
                "name",
                "model",
                "displayName",
                "provider",
                "authMode",
                "vendor",
                "api",
                "type",
                "wireApi",
                "supportsToolCall",
            ] {
                if let Some(value) = value
                    .value
                    .get(key)
                    .filter(|value| value.is_string() || value.is_boolean())
                {
                    shown.insert(key.into(), value.clone());
                }
            }
            for key in ["url", "baseUrl"] {
                if let Some(url) = value.value.get(key).and_then(Value::as_str) {
                    shown.insert(
                        key.into(),
                        if validation::endpoint_host(url, true).is_ok() {
                            json!(url)
                        } else {
                            json!("已掩码")
                        },
                    );
                }
            }
            for key in ["apiKey", "bearerToken"] {
                if value.value.get(key).is_some() {
                    shown.insert(key.into(), json!("已掩码"));
                }
            }
            FieldDisplay::Value(Value::Object(shown))
        }
        Some(value)
            if path.len() == 2
                && path[0] == "model"
                && path[1].starts_with("prismlab/")
                && value.value.is_object() =>
        {
            let mut shown = serde_json::Map::new();
            for key in ["model", "name", "api_backend", "default_reasoning_effort"] {
                if let Some(item) = value
                    .value
                    .get(key)
                    .filter(|item| item.is_string() || item.is_boolean())
                {
                    shown.insert(key.into(), item.clone());
                }
            }
            if let Some(efforts) = value
                .value
                .get("reasoning_efforts")
                .and_then(Value::as_array)
                .filter(|items| items.iter().all(Value::is_string))
            {
                shown.insert("reasoning_efforts".into(), Value::Array(efforts.clone()));
            }
            if let Some(url) = value.value.get("base_url").and_then(Value::as_str) {
                shown.insert(
                    "base_url".into(),
                    if validation::endpoint_host(url, true).is_ok() {
                        json!(url)
                    } else {
                        json!("[REDACTED]")
                    },
                );
            }
            if value.value.get("api_key").is_some() {
                shown.insert("api_key".into(), json!("[REDACTED]"));
            }
            FieldDisplay::Value(Value::Object(shown))
        }
        Some(value)
            if *path == ["settings", "providers", "prismlab"] && value.value.is_object() =>
        {
            let mut shown = serde_json::Map::new();
            for key in ["displayName", "apiKeyEnv", "api"] {
                if let Some(item) = value.value.get(key).filter(|item| item.is_string()) {
                    shown.insert(key.into(), item.clone());
                }
            }
            if let Some(url) = value.value.get("baseURL").and_then(Value::as_str) {
                shown.insert(
                    "baseURL".into(),
                    if validation::endpoint_host(url, true).is_ok() {
                        json!(url)
                    } else {
                        json!("[REDACTED]")
                    },
                );
            }
            if let Some(models) = value.value.get("models").and_then(Value::as_array) {
                let safe_models = models
                    .iter()
                    .filter_map(|item| {
                        let obj = item.as_object()?;
                        let mut safe = serde_json::Map::new();
                        for key in ["id", "name"] {
                            if let Some(v) = obj.get(key).filter(|v| v.is_string()) {
                                safe.insert(key.into(), v.clone());
                            }
                        }
                        if let Some(efforts) =
                            obj.get("reasoningEfforts").and_then(Value::as_object)
                        {
                            let safe_efforts = efforts
                                .iter()
                                .filter(|(_, v)| v.is_string() || v.is_null())
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect();
                            safe.insert("reasoningEfforts".into(), Value::Object(safe_efforts));
                        }
                        Some(Value::Object(safe))
                    })
                    .collect();
                shown.insert("models".into(), Value::Array(safe_models));
            }
            FieldDisplay::Value(Value::Object(shown))
        }
        Some(_) if edit.sensitive || sensitive_field(path) => FieldDisplay::Masked,
        Some(value) if value.value.is_array() || value.value.is_object() => FieldDisplay::Masked,
        Some(value)
            if name.to_ascii_lowercase().ends_with("base_url")
                || name.to_ascii_lowercase().ends_with("baseurl") =>
        {
            if value
                .value
                .as_str()
                .is_some_and(|url| validation::endpoint_host(url, true).is_ok())
            {
                FieldDisplay::Value(value.value.clone())
            } else {
                FieldDisplay::Masked
            }
        }
        Some(value) => FieldDisplay::Value(value.value.clone()),
    };
    let before_display = display(before);
    let after_display = display(after);
    NativeFieldDiff {
        path: name,
        change: if before.is_none() {
            FieldChangeKind::Add
        } else if after.is_none() {
            FieldChangeKind::Remove
        } else {
            FieldChangeKind::Change
        },
        before: before_display,
        after: after_display,
    }
}

fn sensitive_field(path: &[String]) -> bool {
    path.last().is_some_and(|name| {
        let name = name.to_ascii_lowercase();
        ["key", "token", "secret", "password", "auth", "credential"]
            .iter()
            .any(|word| name.contains(word))
    })
}

fn validate_original_field(
    edit: &FieldEdit,
    original: Option<&FieldValue>,
) -> Result<(), AgentConfigError> {
    let Some(original) = original else {
        return Ok(());
    };
    if edit.path.last().is_some_and(|name| name.starts_with('@')) && edit.value.is_none() {
        return Ok(());
    }
    let valid = if edit
        .path
        .last()
        .is_some_and(|name| name.starts_with("CLAUDE_CODE_USE_"))
    {
        original.value.is_string() || original.value.is_boolean()
    } else if edit.sensitive
        && edit.path.last().is_some_and(|name| {
            matches!(name.as_str(), "http_headers" | "headers" | "custom_headers")
        })
    {
        original
            .value
            .as_object()
            .is_some_and(|headers| headers.values().all(Value::is_string))
    } else {
        match edit.value.as_ref().map(|field| &field.value) {
            Some(Value::Bool(_)) => original.value.is_boolean(),
            Some(Value::Number(_)) => original.value.is_number(),
            Some(Value::Array(_)) => original.value.is_array(),
            Some(Value::Object(_)) => original.value.is_object(),
            _ => original.value.is_string(),
        }
    };
    if valid {
        Ok(())
    } else {
        Err(AgentConfigError::InvalidNativeConfiguration)
    }
}

fn path(parts: &[&str]) -> FieldPath {
    parts.iter().map(|part| (*part).into()).collect()
}

fn setting(parts: &[&str], value: Value) -> FieldEdit {
    FieldEdit {
        path: path(parts),
        value: Some(FieldValue::plain(value)),
        sensitive: false,
    }
}

fn secret_setting(parts: &[&str], value: Value) -> FieldEdit {
    FieldEdit {
        sensitive: true,
        ..setting(parts, value)
    }
}

fn removal(parts: &[&str]) -> FieldEdit {
    FieldEdit {
        path: path(parts),
        value: None,
        sensitive: false,
    }
}

fn secret_removal(parts: &[&str]) -> FieldEdit {
    FieldEdit {
        sensitive: true,
        ..removal(parts)
    }
}

fn channel_edits(
    runtime: ConfigRuntime,
    channel: &StoredChannel,
    doc: &NativeDocument,
    record: &AppliedRecord,
) -> Result<Vec<FieldEdit>, AgentConfigError> {
    channel_edits_with_model(runtime, channel, doc, record, None)
}

fn channel_edits_with_model(
    runtime: ConfigRuntime,
    channel: &StoredChannel,
    doc: &NativeDocument,
    record: &AppliedRecord,
    selected_model: Option<&str>,
) -> Result<Vec<FieldEdit>, AgentConfigError> {
    let model = selected_model
        .or(channel.view.default_model.as_deref())
        .ok_or(AgentConfigError::InvalidInput("应用前请选择默认模型。"))?;
    let key = channel.key.as_deref();
    if !channel.headers.is_empty()
        && matches!(
            runtime,
            ConfigRuntime::Qwen
                | ConfigRuntime::Codebuddy
                | ConfigRuntime::Copilot
                | ConfigRuntime::Droid
                | ConfigRuntime::GrokBuild
                | ConfigRuntime::Dsh
        )
    {
        return Err(AgentConfigError::InvalidInput(
            "此 Agent 的当前渠道适配尚未接入额外请求头；请使用不含额外请求头的渠道或原生配置。",
        ));
    }
    if matches!(
        runtime,
        ConfigRuntime::Codebuddy
            | ConfigRuntime::Copilot
            | ConfigRuntime::Droid
            | ConfigRuntime::GrokBuild
            | ConfigRuntime::Dsh
    ) && key.is_some_and(|key| {
        channel.view.base_url.contains(key)
            || model_entries(channel)
                .iter()
                .any(|(id, name)| id.contains(key) || name.contains(key))
    }) {
        return Err(AgentConfigError::InvalidInput(
            "密钥不能出现在地址、模型 ID 或显示名中。",
        ));
    }
    let mut edits = Vec::new();
    match runtime {
        ConfigRuntime::Claude => {
            edits.push(setting(&["model"], json!(model)));
            if channel.view.protocol != ApiProtocol::AnthropicMessages
                || channel.view.auth == ApiAuthentication::None
            {
                return Err(AgentConfigError::UnsupportedProtocol);
            }
            if doc
                .field(&path(&["apiKeyHelper"]))?
                .is_some_and(|value| value.value != Value::Null && value.value != "")
            {
                return Err(AgentConfigError::InvalidInput(
                    "apiKeyHelper 与所选认证可能冲突，请先处理原生设置。",
                ));
            }
            let key = key.ok_or(AgentConfigError::InvalidInput("所选渠道缺少密钥。"))?;
            let (selected, other) = match channel.view.auth {
                ApiAuthentication::XApiKey => ("ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"),
                ApiAuthentication::Bearer => ("ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_API_KEY"),
                ApiAuthentication::None => return Err(AgentConfigError::UnsupportedProtocol),
            };
            edits.extend([
                setting(&["env", "ANTHROPIC_BASE_URL"], json!(channel.view.base_url)),
                secret_setting(&["env", selected], json!(key)),
                secret_removal(&["env", other]),
                removal(&["env", "ANTHROPIC_MODEL"]),
            ]);
            // Only active routing switches are removed; cloud credentials remain.
            // Magpie agentenv.go:131-134 lists these literal native switches.
            for name in [
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_USE_FOUNDRY",
                "CLAUDE_CODE_USE_ANTHROPIC_AWS",
                "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
                "CLAUDE_CODE_USE_MANTLE",
            ] {
                if doc.field(&path(&["env", name]))?.is_some_and(|value| {
                    value.value == "1"
                        || value.value == "true"
                        || value.value == true
                        || value.value == 1
                }) {
                    edits.push(removal(&["env", name]));
                }
            }
            optional_setting_edit(
                &mut edits,
                record,
                &["env", "CLAUDE_CODE_MODEL_CAPABILITIES"],
                claude_channel_capabilities(channel, model).map(Value::String),
            );
        }
        ConfigRuntime::Codex => {
            edits.push(setting(&["model"], json!(model)));
            if channel.view.protocol != ApiProtocol::OpenaiResponses
                || channel.view.auth == ApiAuthentication::XApiKey
            {
                return Err(AgentConfigError::UnsupportedProtocol);
            }
            let provider = path(&["model_providers", "prismlab"]);
            if doc.field(&provider)?.is_some() && record.status != AppliedStatus::Managed {
                return Err(AgentConfigError::ProviderIdConflict);
            }
            for unexpected in [
                "env_key",
                "auth",
                "gateway_oauth",
                "aws",
                "env_http_headers",
                "query_params",
            ] {
                if doc
                    .field(&path(&["model_providers", "prismlab", unexpected]))?
                    .is_some()
                {
                    return Err(AgentConfigError::ProviderIdConflict);
                }
            }
            let headers_path = path(&["model_providers", "prismlab", "http_headers"]);
            if doc.field(&headers_path)?.is_some()
                && !record.fields.iter().any(|field| field.path == headers_path)
            {
                return Err(AgentConfigError::ProviderIdConflict);
            }
            edits.extend([
                setting(&["model_provider"], json!("prismlab")),
                setting(&["model_providers", "prismlab", "name"], json!("PrismLab")),
                setting(
                    &["model_providers", "prismlab", "base_url"],
                    json!(channel.view.base_url),
                ),
                setting(
                    &["model_providers", "prismlab", "wire_api"],
                    json!("responses"),
                ),
                setting(
                    &["model_providers", "prismlab", "requires_openai_auth"],
                    json!(false),
                ),
            ]);
            edits.push(match channel.view.auth {
                ApiAuthentication::Bearer => secret_setting(
                    &["model_providers", "prismlab", "experimental_bearer_token"],
                    json!(key.ok_or(AgentConfigError::InvalidInput("所选渠道缺少密钥。"))?),
                ),
                ApiAuthentication::None => {
                    secret_removal(&["model_providers", "prismlab", "experimental_bearer_token"])
                }
                ApiAuthentication::XApiKey => return Err(AgentConfigError::UnsupportedProtocol),
            });
        }
        ConfigRuntime::OpenCode => {
            compatible_key(channel)?;
            if channel.headers.values().any(|value| {
                ["{env:", "{file:"]
                    .iter()
                    .any(|prefix| value.contains(prefix))
            }) {
                return Err(AgentConfigError::InvalidInput(
                    "OpenCode 会展开请求头中的 {env:…}／{file:…}；此字面值无法原样写入。",
                ));
            }
            own_provider(doc, record, &["provider", "prismlab"])?;
            // OpenCode 2's native providers take precedence over v1 migration;
            // an existing v2 document needs its own adapter, never a stale write.
            if doc.field(&path(&["providers"]))?.is_some() {
                return Err(AgentConfigError::InvalidNativeConfiguration);
            }
            let npm = match channel.view.protocol {
                ApiProtocol::AnthropicMessages => "@ai-sdk/anthropic",
                ApiProtocol::OpenaiResponses => "@ai-sdk/openai",
                ApiProtocol::OpenaiChat => "@ai-sdk/openai-compatible",
            };
            let models = channel_model_entries(channel)
                .into_iter()
                .map(|entry| {
                    let mut item = json!({"name": entry.label});
                    if let Some(meta) = entry.meta {
                        if meta.reasoning_disabled == Some(true)
                            || meta.reasoning == Some(false)
                            || meta.effective_efforts().as_ref().is_some_and(Vec::is_empty)
                        {
                            item["reasoning"] = json!(false);
                            item["variants"] = json!({});
                        } else if let Some(efforts) = meta.effective_efforts() {
                            item["reasoning"] = json!(true);
                            let mut variants = serde_json::Map::new();
                            for effort in efforts {
                                variants.insert(effort.clone(), json!({"reasoningEffort": effort}));
                            }
                            item["variants"] = Value::Object(variants);
                        } else if meta.reasoning == Some(true) {
                            item["reasoning"] = json!(true);
                        }
                    }
                    (entry.id, item)
                })
                .collect::<serde_json::Map<_, _>>();
            edits.extend([
                setting(&["model"], json!(format!("prismlab/{model}"))),
                setting(&["provider", "prismlab", "name"], json!("PrismLab")),
                setting(&["provider", "prismlab", "npm"], json!(npm)),
                setting(
                    &["provider", "prismlab", "options", "baseURL"],
                    json!(channel.view.base_url),
                ),
                secret_setting(
                    &["provider", "prismlab", "options", "apiKey"],
                    json!(key.unwrap_or("")),
                ),
                setting(&["provider", "prismlab", "models"], Value::Object(models)),
            ]);
        }
        ConfigRuntime::Pi => {
            compatible_key(channel)?;
            own_provider(doc, record, &["models", "providers", "prismlab"])?;
            let api = match channel.view.protocol {
                ApiProtocol::AnthropicMessages => "anthropic-messages",
                ApiProtocol::OpenaiResponses => "openai-responses",
                ApiProtocol::OpenaiChat => "openai-completions",
            };
            let models = channel_model_entries(channel)
                .into_iter()
                .map(|entry| {
                    let mut item = json!({"id": entry.id, "name": entry.label});
                    if let Some(meta) = entry.meta {
                        if meta.reasoning_disabled == Some(true)
                            || meta.reasoning == Some(false)
                            || meta.effective_efforts().as_ref().is_some_and(Vec::is_empty)
                        {
                            item["reasoning"] = json!(false);
                        } else if let Some(efforts) = meta.effective_efforts() {
                            let has_active = efforts
                                .iter()
                                .any(|effort| !matches!(effort.as_str(), "none" | "off"));
                            item["reasoning"] = json!(has_active);
                            let mut map = serde_json::Map::new();
                            for level in prismlab_runtime::reasoning::PI_REASONING_EFFORTS {
                                let mapped = if *level == "off" {
                                    if efforts.iter().any(|e| e == "none") {
                                        json!("none")
                                    } else if efforts.iter().any(|e| e == "off") {
                                        json!("off")
                                    } else {
                                        Value::Null
                                    }
                                } else if efforts.iter().any(|e| e == level) {
                                    json!(level)
                                } else {
                                    Value::Null
                                };
                                map.insert((*level).into(), mapped);
                            }
                            item["thinkingLevelMap"] = Value::Object(map);
                        } else if meta.reasoning == Some(true) {
                            item["reasoning"] = json!(true);
                        }
                        if let Some(context) = meta.context_window {
                            item["contextWindow"] = json!(context);
                        }
                        if let Some(max_tokens) = meta.max_output_tokens {
                            item["maxTokens"] = json!(max_tokens);
                        }
                    }
                    item
                })
                .collect::<Vec<_>>();
            edits.extend([
                setting(&["settings", "defaultProvider"], json!("prismlab")),
                setting(&["settings", "defaultModel"], json!(model)),
                setting(
                    &["models", "providers", "prismlab", "baseUrl"],
                    json!(channel.view.base_url),
                ),
                setting(&["models", "providers", "prismlab", "api"], json!(api)),
                secret_setting(
                    &["models", "providers", "prismlab", "apiKey"],
                    json!(pi_literal(key.unwrap_or(""))),
                ),
                setting(
                    &["models", "providers", "prismlab", "models"],
                    json!(models),
                ),
            ]);
            // A pinned enabledModels list controls Pi's startup selection too.
            if let Some(value) = doc.field(&path(&["settings", "enabledModels"]))? {
                let mut enabled = value
                    .value
                    .as_array()
                    .cloned()
                    .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
                let full = format!("prismlab/{model}");
                if !enabled.is_empty() && !enabled.iter().any(|entry| entry.as_str() == Some(&full))
                {
                    enabled.push(json!(full));
                    edits.push(setting(&["settings", "enabledModels"], json!(enabled)));
                }
            }
        }
        ConfigRuntime::Kimi => {
            if channel.view.protocol != ApiProtocol::OpenaiChat
                || channel.view.auth != ApiAuthentication::Bearer
            {
                return Err(AgentConfigError::UnsupportedProtocol);
            }
            own_provider(doc, record, &["providers", "prismlab"])?;
            own_provider(doc, record, &["models", "prismlab"])?;
            edits.extend([
                setting(&["default_model"], json!("prismlab")),
                setting(&["providers", "prismlab", "type"], json!("kimi")),
                setting(
                    &["providers", "prismlab", "base_url"],
                    json!(channel.view.base_url),
                ),
                secret_setting(
                    &["providers", "prismlab", "api_key"],
                    json!(key.ok_or(AgentConfigError::UnsupportedProtocol)?),
                ),
                setting(&["models", "prismlab", "provider"], json!("prismlab")),
                setting(&["models", "prismlab", "model"], json!(model)),
                setting(&["models", "prismlab", "max_context_size"], json!(128000)),
            ]);
        }
        ConfigRuntime::Qwen => {
            if channel.view.protocol != ApiProtocol::OpenaiChat
                || channel.view.auth != ApiAuthentication::Bearer
            {
                return Err(AgentConfigError::UnsupportedProtocol);
            }
            let existing = doc.field(&path(&["modelProviders", "openai"]))?;
            let mut models = match existing {
                None => Vec::new(),
                Some(value) => value
                    .value
                    .as_array()
                    .cloned()
                    .ok_or(AgentConfigError::InvalidNativeConfiguration)?,
            };
            let owned = |value: &Value| {
                value.get("envKey").and_then(Value::as_str) == Some("PRISMLAB_API_KEY")
            };
            if models.iter().any(owned) && record.status != AppliedStatus::Managed {
                return Err(AgentConfigError::ProviderIdConflict);
            }
            models.retain(|value| !owned(value));
            models.extend(model_entries(channel).into_iter().map(|(id, name)| json!({"id": id, "name": name, "baseUrl": channel.view.base_url, "envKey": "PRISMLAB_API_KEY"})));
            edits.extend([
                setting(&["model", "name"], json!(model)),
                setting(&["model", "baseUrl"], json!(channel.view.base_url)),
                setting(&["security", "auth", "selectedType"], json!("openai")),
                secret_setting(
                    &["env", "PRISMLAB_API_KEY"],
                    json!(key.ok_or(AgentConfigError::UnsupportedProtocol)?),
                ),
                setting(&["modelProviders", "openai"], json!(models)),
            ]);
        }
        ConfigRuntime::Codebuddy => {
            if !matches!(
                channel.view.protocol,
                ApiProtocol::OpenaiChat | ApiProtocol::OpenaiResponses
            ) || channel.view.auth != ApiAuthentication::Bearer
            {
                return Err(AgentConfigError::UnsupportedProtocol);
            }
            let key = key.ok_or(AgentConfigError::UnsupportedProtocol)?;
            if environment_expression(key) || environment_expression(&channel.view.base_url) {
                return Err(AgentConfigError::InvalidInput(
                    "CodeBuddy 会展开 ${变量}；此渠道的字面密钥或地址无法原样写入。",
                ));
            }
            let url = if channel.view.protocol == ApiProtocol::OpenaiChat {
                let base = channel.view.base_url.trim_end_matches('/');
                if base.ends_with("/chat/completions") {
                    base.to_owned()
                } else {
                    format!("{base}/chat/completions")
                }
            } else {
                channel.view.base_url.clone()
            };
            let api = if channel.view.protocol == ApiProtocol::OpenaiResponses {
                "openai-responses"
            } else {
                "openai-completions"
            };
            for (id, name) in model_entries(channel) {
                if id.starts_with("custom-local:") {
                    return Err(AgentConfigError::InvalidInput(
                        "模型 ID 使用了 CodeBuddy 的保留前缀 custom-local:，请填写上游原始 ID。",
                    ));
                }
                let member = array_member(&[("id", &id)]);
                edits.push(owned_member(doc, record, &["models", "models", &member],
                    json!({"id":id,"name":name,"vendor":"PrismLab","url":url,"apiKey":key,"api":api,"supportsToolCall":true}), true)?);
            }
            if let Some(available) = doc.field(&path(&["models", "availableModels"]))?
                && let Some(allowed) = available.value.as_array()
                && !allowed.is_empty()
            {
                let member = array_value(model);
                let field = path(&["models", "availableModels", &member]);
                if doc.field(&field)?.is_none()
                    || record
                        .fields
                        .iter()
                        .any(|owned| owned.path == field && owned.last.is_some())
                {
                    edits.push(setting(
                        &["models", "availableModels", &member],
                        json!(model),
                    ));
                }
            }
            edits.push(setting(&["settings", "model"], json!(model)));
            remove_previous_members(&mut edits, record, &["models", "models"]);
            remove_previous_members(&mut edits, record, &["models", "availableModels"]);
        }
        ConfigRuntime::Copilot => {
            if channel.view.protocol != ApiProtocol::AnthropicMessages
                && channel.view.auth == ApiAuthentication::XApiKey
            {
                return Err(AgentConfigError::UnsupportedProtocol);
            }
            let mut provider = json!({"name":"prismlab","type":if channel.view.protocol == ApiProtocol::AnthropicMessages {"anthropic"} else {"openai"},"baseUrl":channel.view.base_url});
            if channel.view.protocol != ApiProtocol::AnthropicMessages {
                provider["wireApi"] =
                    json!(if channel.view.protocol == ApiProtocol::OpenaiResponses {
                        "responses"
                    } else {
                        "completions"
                    });
            }
            match channel.view.auth {
                ApiAuthentication::Bearer => {
                    provider["bearerToken"] =
                        json!(key.ok_or(AgentConfigError::UnsupportedProtocol)?)
                }
                ApiAuthentication::XApiKey => {
                    provider["apiKey"] = json!(key.ok_or(AgentConfigError::UnsupportedProtocol)?)
                }
                ApiAuthentication::None => {}
            }
            let member = array_member(&[("name", "prismlab")]);
            edits.push(owned_member(
                doc,
                record,
                &["models", "providers", &member],
                provider,
                true,
            )?);
            for entry in channel_model_entries(channel) {
                let id = entry.id;
                let member = array_member(&[("id", &id), ("provider", "prismlab")]);
                let mut model_obj = json!({"id": id, "provider": "prismlab", "name": entry.label});
                if let Some(efforts) = entry
                    .meta
                    .and_then(ChannelModel::effective_efforts)
                    .filter(|list| !list.is_empty())
                {
                    model_obj["capabilities"] = json!({"supports": {"reasoning_effort": efforts}});
                }
                edits.push(owned_member(
                    doc,
                    record,
                    &["models", "models", &member],
                    model_obj,
                    false,
                )?);
            }
            edits.push(setting(
                &["settings", "model"],
                json!(format!("prismlab/{model}")),
            ));
            remove_previous_members(&mut edits, record, &["models", "models"]);
        }
        ConfigRuntime::Droid => {
            if channel.view.protocol != ApiProtocol::AnthropicMessages
                && channel.view.auth == ApiAuthentication::XApiKey
            {
                return Err(AgentConfigError::UnsupportedProtocol);
            }
            if key.is_some_and(super::droid::key_expression) {
                return Err(AgentConfigError::InvalidInput(
                    "Droid 会展开密钥中的 ${变量}；此渠道的字面密钥无法原样写入。",
                ));
            }
            if matches!(key, Some("YOUR_OPENAI_API_KEY" | "YOUR_API_KEY")) {
                return Err(AgentConfigError::InvalidInput(
                    "Droid 不接受此示例密钥，请填写实际密钥或选择无认证。",
                ));
            }
            let provider = match channel.view.protocol {
                ApiProtocol::AnthropicMessages => "anthropic",
                ApiProtocol::OpenaiResponses => "openai",
                ApiProtocol::OpenaiChat => "generic-chat-completion-api",
            };
            let existing = super::droid::models(doc)?;
            for model_entry in channel_model_entries(channel) {
                let wire_model = model_entry.id;
                let name = model_entry.label;
                let id = format!("custom:prismlab/{wire_model}");
                let member = array_member(&[("id", &id)]);
                let selected = path(&["customModels", &member]);
                // Include generated identities in conflict detection; prefix
                // resemblance never grants ownership of another user's model.
                let matching = existing.iter().filter(|item| item.id == id).count();
                if matching > 1
                    || matching == 1
                        && !record
                            .fields
                            .iter()
                            .any(|field| field.path == selected && field.last.is_some())
                {
                    return Err(AgentConfigError::ProviderIdConflict);
                }
                let mut entry = json!({"id":id,"model":wire_model,"displayName":name,"baseUrl":channel.view.base_url,"provider":provider});
                if channel.view.auth != ApiAuthentication::None {
                    entry["apiKey"] = json!(key.ok_or(AgentConfigError::UnsupportedProtocol)?);
                }
                if channel.view.protocol == ApiProtocol::AnthropicMessages
                    && channel.view.auth == ApiAuthentication::Bearer
                {
                    entry["authMode"] = json!("bearer");
                }
                if let Some(meta) = model_entry.meta
                    && meta.reasoning_disabled != Some(true)
                {
                    let effort = active_efforts(meta)
                        .filter(|list| !list.is_empty())
                        .and_then(|list| preferred_default_effort(meta, &list))
                        .or_else(|| {
                            meta.default_effort
                                .as_deref()
                                .filter(|effort| !matches!(*effort, "none" | "off"))
                                .map(str::to_owned)
                        });
                    if let Some(effort) = effort {
                        entry["reasoningEffort"] = json!(effort);
                    }
                }
                edits.push(owned_member(
                    doc,
                    record,
                    &["customModels", &member],
                    entry,
                    true,
                )?);
            }
            edits.push(setting(
                &["sessionDefaultSettings", "model"],
                json!(format!("custom:prismlab/{model}")),
            ));
            remove_previous_members(&mut edits, record, &["customModels"]);
        }
        ConfigRuntime::GrokBuild => {
            if channel.view.protocol != ApiProtocol::AnthropicMessages
                && channel.view.auth == ApiAuthentication::XApiKey
            {
                return Err(AgentConfigError::UnsupportedProtocol);
            }
            let backend = match channel.view.protocol {
                ApiProtocol::AnthropicMessages => "messages",
                ApiProtocol::OpenaiResponses => "responses",
                ApiProtocol::OpenaiChat => "chat_completions",
            };
            for model_entry in channel_model_entries(channel) {
                let wire_model = model_entry.id;
                let name = model_entry.label;
                let id = format!("prismlab/{wire_model}");
                let mut entry = json!({
                    "model": wire_model,
                    "name": name,
                    "base_url": channel.view.base_url,
                    "api_backend": backend,
                });
                if channel.view.auth != ApiAuthentication::None {
                    entry["api_key"] = json!(key.ok_or(AgentConfigError::UnsupportedProtocol)?);
                }
                if let Some(meta) = model_entry.meta
                    && let Some(efforts) = meta.effective_efforts().filter(|list| !list.is_empty())
                {
                    if let Some(default_effort) = preferred_default_effort(meta, &efforts) {
                        entry["default_reasoning_effort"] = json!(default_effort);
                    }
                    entry["reasoning_efforts"] = json!(efforts);
                }
                edits.push(owned_member(doc, record, &["model", &id], entry, true)?);
            }
            edits.push(setting(
                &["models", "default"],
                json!(format!("prismlab/{model}")),
            ));
            edits.push(setting(&["features", "campaigns"], json!(false)));
            remove_previous_members(&mut edits, record, &["model"]);
        }
        ConfigRuntime::Dsh => {
            compatible_key(channel)?;
            own_provider(doc, record, &["settings", "providers", "prismlab"])?;
            let api = match channel.view.protocol {
                ApiProtocol::AnthropicMessages => "anthropic-messages",
                ApiProtocol::OpenaiResponses => "openai-responses",
                ApiProtocol::OpenaiChat => "openai-completions",
            };
            let models = channel_model_entries(channel)
                .into_iter()
                .map(|entry| {
                    let mut item = json!({"id": entry.id, "name": entry.label});
                    if let Some(efforts) = entry
                        .meta
                        .and_then(ChannelModel::effective_efforts)
                        .filter(|list| !list.is_empty())
                    {
                        let mut map = serde_json::Map::new();
                        for effort in efforts {
                            map.insert(effort.clone(), json!(effort));
                        }
                        item["reasoningEfforts"] = Value::Object(map);
                    }
                    item
                })
                .collect::<Vec<_>>();
            let secret = key.ok_or(AgentConfigError::UnsupportedProtocol)?;
            edits.extend([
                setting(&["settings", "acpProvider"], json!("prismlab")),
                setting(&["settings", "acpModel"], json!(model)),
                setting(&["settings", "defaultProvider"], json!("prismlab")),
                setting(&["settings", "defaultModel"], json!(model)),
                setting(
                    &["settings", "providers", "prismlab"],
                    json!({
                        "displayName": "PrismLab",
                        "apiKeyEnv": "PRISMLAB_API_KEY",
                        "api": api,
                        "baseURL": channel.view.base_url,
                        "models": models,
                    }),
                ),
                owned_member(
                    doc,
                    record,
                    &["models", "refs", "PRISMLAB_API_KEY"],
                    json!(secret),
                    true,
                )?,
            ]);
        }
    }
    if let Some(parts) = native_header_field(runtime) {
        optional_header_edit(
            &mut edits,
            record,
            parts,
            native_header_value(runtime, &channel.headers),
        );
    }
    Ok(edits)
}

/// Without channel headers, leave a never-owned native field alone. Clearing a
/// Lab-written field returns it to the original native value, not another
/// channel's previously written headers.
fn optional_header_edit(
    edits: &mut Vec<FieldEdit>,
    record: &AppliedRecord,
    parts: &[&str],
    value: Option<Value>,
) {
    let field = path(parts);
    if let Some(value) = value {
        edits.push(secret_setting(parts, value));
    } else if let Some(original) = record.fields.iter().find(|owned| owned.path == field) {
        edits.push(FieldEdit {
            path: field,
            value: original.original.clone(),
            sensitive: true,
        });
    }
}

fn optional_setting_edit(
    edits: &mut Vec<FieldEdit>,
    record: &AppliedRecord,
    parts: &[&str],
    value: Option<Value>,
) {
    let field = path(parts);
    if let Some(value) = value {
        edits.push(setting(parts, value));
    } else if let Some(original) = record.fields.iter().find(|owned| owned.path == field) {
        edits.push(FieldEdit {
            path: field,
            value: original.original.clone(),
            sensitive: false,
        });
    }
}

struct ModelEntry<'a> {
    id: String,
    label: String,
    meta: Option<&'a ChannelModel>,
}

fn channel_model_entries(channel: &StoredChannel) -> Vec<ModelEntry<'_>> {
    let mut entries = channel
        .view
        .models
        .iter()
        .map(|model| ModelEntry {
            id: model.id.clone(),
            label: model.label.clone().unwrap_or_else(|| model.id.clone()),
            meta: Some(model),
        })
        .collect::<Vec<_>>();
    if let Some(default) = &channel.view.default_model
        && !entries.iter().any(|entry| &entry.id == default)
    {
        entries.push(ModelEntry {
            id: default.clone(),
            label: default.clone(),
            meta: None,
        });
    }
    entries
}

fn active_efforts(model: &ChannelModel) -> Option<Vec<String>> {
    model.effective_efforts().map(|efforts| {
        efforts
            .into_iter()
            .filter(|effort| !matches!(effort.as_str(), "none" | "off"))
            .collect()
    })
}

fn preferred_default_effort(model: &ChannelModel, candidates: &[String]) -> Option<String> {
    if let Some(default) = model.default_effort.as_deref()
        && candidates.iter().any(|effort| effort == default)
    {
        return Some(default.to_owned());
    }
    for preferred in ["high", "medium", "low", "xhigh", "max", "minimal"] {
        if candidates.iter().any(|effort| effort == preferred) {
            return Some(preferred.to_owned());
        }
    }
    candidates.first().cloned()
}

fn claude_channel_capabilities(channel: &StoredChannel, selected_model: &str) -> Option<String> {
    const MAX_BYTES: usize = 8000;
    let ordered = channel
        .view
        .models
        .iter()
        .filter(|model| model.id == selected_model)
        .chain(
            channel
                .view
                .models
                .iter()
                .filter(|model| model.id != selected_model),
        );
    let mut seen = BTreeSet::new();
    let mut out = String::new();
    for model in ordered {
        let Some(key) = crate::native_profile::canonical_claude_capability_model(&model.id) else {
            continue;
        };
        if !seen.insert(key.clone()) {
            continue;
        }
        let mut caps: Vec<&'static str> = Vec::new();
        if model.reasoning_disabled != Some(true) {
            let efforts = model.effective_efforts();
            let has_active = efforts
                .as_ref()
                .is_some_and(|list| list.iter().any(|e| !matches!(e.as_str(), "none" | "off")));
            if has_active || model.reasoning == Some(true) {
                caps.push("effort");
                let has_max = efforts
                    .as_ref()
                    .is_some_and(|list| list.iter().any(|e| e == "max"));
                let has_xhigh = efforts
                    .as_ref()
                    .is_some_and(|list| list.iter().any(|e| e == "xhigh"));
                if has_xhigh || has_max {
                    caps.push("xhigh_effort");
                }
                if has_max {
                    caps.push("max_effort");
                }
            }
        }
        if model.effective_fast_mode() == Some(true) {
            caps.push("fast_mode");
        }
        if caps.is_empty() {
            continue;
        }
        let entry = format!("{key}={}", caps.join(","));
        let sep = usize::from(!out.is_empty());
        if out.len() + sep + entry.len() > MAX_BYTES {
            continue;
        }
        if !out.is_empty() {
            out.push(';');
        }
        out.push_str(&entry);
    }
    (!out.is_empty()).then_some(out)
}

fn environment_expression(value: &str) -> bool {
    value
        .split("${")
        .skip(1)
        .any(|part| part.find('}').is_some_and(|end| end > 0))
}

fn owned_member(
    doc: &NativeDocument,
    record: &AppliedRecord,
    parts: &[&str],
    value: Value,
    sensitive: bool,
) -> Result<FieldEdit, AgentConfigError> {
    let field = path(parts);
    if doc.field(&field)?.is_some()
        && !record
            .fields
            .iter()
            .any(|owned| owned.path == field && owned.last.is_some())
    {
        return Err(AgentConfigError::ProviderIdConflict);
    }
    Ok(FieldEdit {
        path: field,
        value: Some(FieldValue::plain(value)),
        sensitive,
    })
}

fn remove_previous_members(edits: &mut Vec<FieldEdit>, record: &AppliedRecord, prefix: &[&str]) {
    let prefix = path(prefix);
    for field in &record.fields {
        if field.path.starts_with(&prefix)
            && field.path.len() == prefix.len() + 1
            && field.last.is_some()
            && !edits.iter().any(|edit| edit.path == field.path)
        {
            edits.push(FieldEdit {
                path: field.path.clone(),
                value: field.original.clone(),
                sensitive: field.sensitive,
            });
        }
    }
}

fn protect_copilot_models(
    doc: &NativeDocument,
    record: &AppliedRecord,
) -> Result<(), AgentConfigError> {
    if let Some(models) = doc
        .field(&path(&["models", "models"]))?
        .and_then(|value| value.value.as_array().cloned())
    {
        for model in models
            .iter()
            .filter(|model| model.get("provider").and_then(Value::as_str) == Some("prismlab"))
        {
            let id = model
                .get("id")
                .and_then(Value::as_str)
                .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
            let member = path(&[
                "models",
                "models",
                &array_member(&[("id", id), ("provider", "prismlab")]),
            ]);
            if !record
                .fields
                .iter()
                .any(|owned| owned.path == member && owned.last.is_some())
            {
                return Err(AgentConfigError::InvalidInput(
                    "其他模型仍在使用 prismlab 提供方，请先在 Copilot 中调整，或停止由工作台管理。",
                ));
            }
        }
    }
    Ok(())
}

fn protect_droid_identities(
    before: &NativeDocument,
    after: Option<&[u8]>,
    record: &AppliedRecord,
    next: &AppliedRecord,
) -> Result<(), AgentConfigError> {
    let owned = record
        .fields
        .iter()
        .chain(&next.fields)
        .filter(|field| {
            field
                .path
                .first()
                .is_some_and(|name| name == "customModels")
                && field.path.len() == 2
        })
        .filter_map(|field| field.last.as_ref()?.value.get("id")?.as_str())
        .collect::<BTreeSet<_>>();
    let external = |doc: &NativeDocument| -> Result<Vec<String>, AgentConfigError> {
        Ok(super::droid::models(doc)?
            .into_iter()
            .filter(|item| {
                !item
                    .value
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| owned.contains(id))
            })
            .map(|item| item.id)
            .collect())
    };
    let after = NativeDocument::parse(ConfigRuntime::Droid, after)?;
    if external(before)? != external(&after)? {
        return Err(AgentConfigError::InvalidInput(
            "此修改会改变其他 Droid 模型的自动编号。请先为受影响的原生模型设置固定 id，或停止由工作台管理。",
        ));
    }
    Ok(())
}

fn model_entries(channel: &StoredChannel) -> Vec<(String, String)> {
    let mut models = channel
        .view
        .models
        .iter()
        .map(|model| {
            (
                model.id.clone(),
                model.label.clone().unwrap_or_else(|| model.id.clone()),
            )
        })
        .collect::<Vec<_>>();
    if let Some(default) = &channel.view.default_model
        && !models.iter().any(|(id, _)| id == default)
    {
        models.push((default.clone(), default.clone()));
    }
    models
}

fn compatible_key(channel: &StoredChannel) -> Result<(), AgentConfigError> {
    let matches = match channel.view.protocol {
        ApiProtocol::AnthropicMessages => channel.view.auth == ApiAuthentication::XApiKey,
        ApiProtocol::OpenaiChat | ApiProtocol::OpenaiResponses => {
            channel.view.auth == ApiAuthentication::Bearer
        }
    };
    if matches {
        Ok(())
    } else {
        Err(AgentConfigError::UnsupportedProtocol)
    }
}

fn own_provider(
    doc: &NativeDocument,
    record: &AppliedRecord,
    parts: &[&str],
) -> Result<(), AgentConfigError> {
    if doc.field(&path(parts))?.is_some() && record.status != AppliedStatus::Managed {
        Err(AgentConfigError::ProviderIdConflict)
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct NativeSourceObservation {
    pub(super) active_model: Option<String>,
    pub(super) public_base_url: Option<String>,
    pub(super) base_host: Option<String>,
    pub(super) has_base_url: bool,
    pub(super) is_official_endpoint: bool,
    pub(super) has_explicit_api_auth: bool,
    pub(super) raw_base_url_matches_magpie: bool,
}

// Endpoint ownership and authentication are separate observations: a key sent
// directly to an official API still selects an API channel, not a subscription.
fn official_endpoint(runtime: ConfigRuntime, provider: Option<&str>, host: &str) -> bool {
    match runtime {
        ConfigRuntime::Claude => host == "api.anthropic.com",
        ConfigRuntime::Codex => {
            matches!(host, "api.openai.com" | "chatgpt.com" | "chat.openai.com")
        }
        ConfigRuntime::OpenCode | ConfigRuntime::Pi => match provider {
            Some("anthropic") => host == "api.anthropic.com",
            Some("openai" | "openai-codex") => matches!(host, "api.openai.com" | "chatgpt.com"),
            Some("google" | "google-gemini-cli") => matches!(
                host,
                "generativelanguage.googleapis.com" | "cloudcode-pa.googleapis.com"
            ),
            Some("github-copilot") => matches!(
                host,
                "api.githubcopilot.com"
                    | "api.individual.githubcopilot.com"
                    | "api.business.githubcopilot.com"
                    | "api.enterprise.githubcopilot.com"
            ),
            Some("opencode") if runtime == ConfigRuntime::OpenCode => host == "opencode.ai",
            _ => false,
        },
        ConfigRuntime::Kimi => {
            matches!(host, "api.kimi.com" | "api.moonshot.cn" | "api.moonshot.ai")
        }
        ConfigRuntime::Qwen => matches!(
            host,
            "portal.qwen.ai"
                | "dashscope.aliyuncs.com"
                | "dashscope-intl.aliyuncs.com"
                | "dashscope-us.aliyuncs.com"
        ),
        ConfigRuntime::Codebuddy => matches!(host, "api.codebuddy.ai" | "api.codebuddy.cn"),
        ConfigRuntime::Copilot => matches!(
            host,
            "api.githubcopilot.com"
                | "api.individual.githubcopilot.com"
                | "api.business.githubcopilot.com"
                | "api.enterprise.githubcopilot.com"
        ),
        ConfigRuntime::Droid => matches!(host, "api.factory.ai" | "app.factory.ai"),
        ConfigRuntime::GrokBuild => matches!(host, "api.x.ai" | "grok.com" | "x.ai"),
        ConfigRuntime::Dsh => matches!(host, "api.deepseek.com" | "platform.deepseek.com"),
    }
}

/// Observe the selected provider/model only, not unused custom entries. The
/// native writer's selectors remain authoritative for paired files and Droid IDs.
#[allow(clippy::type_complexity)]
fn native_source_fields(
    runtime: ConfigRuntime,
    doc: &NativeDocument,
) -> Result<(Option<String>, Option<String>, Option<String>, bool), AgentConfigError> {
    let (mut model, mut provider, mut base) = config_target_fields(runtime, doc)?;
    let has_auth = match runtime {
        ConfigRuntime::Claude => {
            non_empty_field(doc, &["env", "ANTHROPIC_AUTH_TOKEN"])
                || non_empty_field(doc, &["env", "ANTHROPIC_API_KEY"])
                || non_empty_field(doc, &["apiKeyHelper"])
        }
        ConfigRuntime::Codex => {
            if let Some(profile) = string_field(doc, &["profile"])? {
                model = string_field(doc, &["profiles", &profile, "model"])?.or(model);
                provider =
                    string_field(doc, &["profiles", &profile, "model_provider"])?.or(provider);
            }
            let id = provider.as_deref().unwrap_or("openai");
            base = string_field(doc, &["model_providers", id, "base_url"])?;
            if id == "openai" {
                base = base.or(string_field(doc, &["openai_base_url"])?);
            }
            id != "openai"
                || non_empty_field(doc, &["model_providers", id, "experimental_bearer_token"])
                || non_empty_field(doc, &["model_providers", id, "env_key"])
                || non_empty_field(doc, &["experimental_bearer_token"])
                || non_empty_field(doc, &["env", "OPENAI_API_KEY"])
                || string_field(doc, &["forced_login_method"])?.as_deref() == Some("api")
        }
        ConfigRuntime::OpenCode => provider
            .as_deref()
            .is_some_and(|id| non_empty_field(doc, &["provider", id, "options", "apiKey"])),
        ConfigRuntime::Pi => {
            if let Some(id) = provider.as_deref() {
                if let Some(selected) = model.as_deref() {
                    let entry = native_source_entry(
                        doc,
                        &["models", "providers", id, "models"],
                        ("id", selected),
                    )?;
                    base = native_entry_string(entry.as_ref(), "baseUrl").or(base);
                }
                non_empty_field(doc, &["models", "providers", id, "apiKey"])
            } else {
                false
            }
        }
        ConfigRuntime::Kimi => provider
            .as_deref()
            .is_some_and(|id| non_empty_field(doc, &["providers", id, "api_key"])),
        ConfigRuntime::Qwen => {
            let mut explicit = provider.as_deref() == Some("openai")
                || non_empty_field(doc, &["model", "apiKey"])
                || non_empty_field(doc, &["env", "OPENAI_API_KEY"])
                || non_empty_field(doc, &["env", "PRISMLAB_API_KEY"])
                || non_empty_field(doc, &["env", "MAGPIE_QWEN_API_KEY"]);
            if let Some(selected) = model.as_deref() {
                if let Some((id, _)) = selected.split_once('/')
                    && doc.field(&path(&["providers", id]))?.is_some()
                {
                    base = string_field(doc, &["providers", id, "baseUrl"])?.or(base);
                    explicit |= non_empty_field(doc, &["providers", id, "apiKey"]);
                } else if let Some(kind) = provider.as_deref() {
                    let entry =
                        native_source_entry(doc, &["modelProviders", kind], ("id", selected))?;
                    base = base.or(native_entry_string(entry.as_ref(), "baseUrl"));
                    explicit |= native_entry_has_auth(entry.as_ref(), &["apiKey", "envKey"]);
                }
            }
            explicit
        }
        ConfigRuntime::Codebuddy => {
            let selected_auth = if let Some(selected) = model.as_deref() {
                let id = selected.strip_prefix("custom-local:").unwrap_or(selected);
                let entry = native_source_entry(doc, &["models", "models"], ("id", id))?;
                base = native_entry_string(entry.as_ref(), "url").or(base);
                provider = native_entry_string(entry.as_ref(), "vendor").or(provider);
                native_entry_has_auth(entry.as_ref(), &["apiKey"])
            } else {
                false
            };
            selected_auth
                || non_empty_field(doc, &["settings", "env", "CODEBUDDY_API_KEY"])
                || non_empty_field(doc, &["settings", "env", "CODEBUDDY_AUTH_TOKEN"])
        }
        ConfigRuntime::Copilot => {
            if let Some(id) = provider.as_deref() {
                let entry = native_source_entry(doc, &["models", "providers"], ("name", id))?;
                native_entry_has_auth(entry.as_ref(), &["apiKey", "bearerToken"])
            } else {
                false
            }
        }
        ConfigRuntime::Droid => super::droid::models(doc)?
            .into_iter()
            .any(|entry| model.as_ref() == Some(&entry.id)),
        ConfigRuntime::GrokBuild => model.as_deref().is_some_and(|selected| {
            non_empty_field(doc, &["model", selected, "api_key"])
                || non_empty_field(doc, &["model", selected, "env_key"])
        }),
        ConfigRuntime::Dsh => {
            if let Some(id) = provider.as_deref() {
                string_field(doc, &["settings", "providers", id, "apiKeyEnv"])?
                    .as_deref()
                    .is_some_and(|env_name| non_empty_field(doc, &["models", "refs", env_name]))
            } else {
                false
            }
        }
    };
    Ok((model, provider, base, has_auth))
}

fn native_source_entry(
    doc: &NativeDocument,
    parts: &[&str],
    identity: (&str, &str),
) -> Result<Option<Value>, AgentConfigError> {
    let mut selector = path(parts);
    selector.push(array_member(&[identity]));
    Ok(doc.field(&selector)?.map(|entry| entry.value))
}

fn native_entry_string(entry: Option<&Value>, field: &str) -> Option<String> {
    entry
        .and_then(|entry| entry.get(field))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn native_entry_has_auth(entry: Option<&Value>, fields: &[&str]) -> bool {
    entry.is_some_and(|entry| {
        fields.iter().any(|field| {
            entry
                .get(*field)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })
    })
}

fn non_empty_field(doc: &NativeDocument, parts: &[&str]) -> bool {
    doc.field(&path(parts))
        .ok()
        .flatten()
        .is_some_and(|field| match &field.value {
            Value::Null => false,
            Value::String(value) => !value.trim().is_empty(),
            _ => true,
        })
}

fn string_field(doc: &NativeDocument, parts: &[&str]) -> Result<Option<String>, AgentConfigError> {
    Ok(doc
        .field(&path(parts))?
        .and_then(|value| value.value.as_str().map(str::to_owned)))
}

#[allow(clippy::type_complexity)]
fn config_target_fields(
    runtime: ConfigRuntime,
    doc: &NativeDocument,
) -> Result<(Option<String>, Option<String>, Option<String>), AgentConfigError> {
    let fields = match runtime {
        ConfigRuntime::Claude => (
            string_field(doc, &["model"])?.or(string_field(doc, &["env", "ANTHROPIC_MODEL"])?),
            Some("anthropic-messages".into()),
            string_field(doc, &["env", "ANTHROPIC_BASE_URL"])?,
        ),
        ConfigRuntime::Codex => {
            let provider = string_field(doc, &["model_provider"])?;
            let base = match &provider {
                Some(id) => string_field(doc, &["model_providers", id, "base_url"])?,
                None => None,
            };
            (string_field(doc, &["model"])?, provider, base)
        }
        ConfigRuntime::OpenCode => {
            let model = string_field(doc, &["model"])?;
            let provider = model
                .as_deref()
                .and_then(|value| value.split_once('/'))
                .map(|(provider, _)| provider.to_owned());
            let base = provider
                .as_deref()
                .map(|id| string_field(doc, &["provider", id, "options", "baseURL"]))
                .transpose()?
                .flatten();
            (model, provider, base)
        }
        ConfigRuntime::Pi => {
            let provider = string_field(doc, &["settings", "defaultProvider"])?;
            let base = provider
                .as_deref()
                .map(|id| string_field(doc, &["models", "providers", id, "baseUrl"]))
                .transpose()?
                .flatten();
            (
                string_field(doc, &["settings", "defaultModel"])?,
                provider,
                base,
            )
        }
        ConfigRuntime::Kimi => {
            let id = string_field(doc, &["default_model"])?;
            let model = id
                .as_deref()
                .map(|id| string_field(doc, &["models", id, "model"]))
                .transpose()?
                .flatten();
            let provider = id
                .as_deref()
                .map(|id| string_field(doc, &["models", id, "provider"]))
                .transpose()?
                .flatten();
            let base = provider
                .as_deref()
                .map(|id| string_field(doc, &["providers", id, "base_url"]))
                .transpose()?
                .flatten();
            (model, provider, base)
        }
        ConfigRuntime::Qwen => (
            string_field(doc, &["model", "name"])?,
            string_field(doc, &["security", "auth", "selectedType"])?,
            string_field(doc, &["model", "baseUrl"])?,
        ),
        ConfigRuntime::Codebuddy => {
            let model = string_field(doc, &["settings", "model"])?;
            let entry = model
                .as_deref()
                .map(|model| {
                    doc.field(&path(&[
                        "models",
                        "models",
                        &array_member(&[("id", model)]),
                    ]))
                })
                .transpose()?
                .flatten();
            let base = entry
                .as_ref()
                .and_then(|entry| entry.value.get("url"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let provider = entry
                .as_ref()
                .and_then(|entry| entry.value.get("vendor"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            (model, provider, base)
        }
        ConfigRuntime::Copilot => {
            let model = string_field(doc, &["settings", "model"])?;
            let provider = model
                .as_deref()
                .and_then(|model| model.split_once('/'))
                .map(|(provider, _)| provider.to_owned());
            let entry = provider
                .as_deref()
                .map(|provider| {
                    doc.field(&path(&[
                        "models",
                        "providers",
                        &array_member(&[("name", provider)]),
                    ]))
                })
                .transpose()?
                .flatten();
            let base = entry
                .as_ref()
                .and_then(|entry| entry.value.get("baseUrl"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            (model, provider, base)
        }
        ConfigRuntime::Droid => {
            let model = super::droid::default_model(doc)?;
            let entry = super::droid::models(doc)?
                .into_iter()
                .find(|entry| Some(&entry.id) == model.as_ref());
            let provider = entry.as_ref().map(|entry| entry.provider.clone());
            let base = entry
                .as_ref()
                .and_then(|entry| entry.value.get("baseUrl"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            (model, provider, base)
        }
        ConfigRuntime::GrokBuild => {
            let model = string_field(doc, &["models", "default"])?;
            let provider = model
                .as_deref()
                .and_then(|value| value.split_once('/'))
                .map(|(provider, _)| provider.to_owned());
            let base = model
                .as_deref()
                .map(|id| string_field(doc, &["model", id, "base_url"]))
                .transpose()?
                .flatten();
            (model, provider, base)
        }
        ConfigRuntime::Dsh => {
            let provider = string_field(doc, &["settings", "acpProvider"])?
                .or(string_field(doc, &["settings", "defaultProvider"])?);
            let base = provider
                .as_deref()
                .map(|id| string_field(doc, &["settings", "providers", id, "baseURL"]))
                .transpose()?
                .flatten();
            let model = string_field(doc, &["settings", "acpModel"])?
                .or(string_field(doc, &["settings", "defaultModel"])?);
            (model, provider, base)
        }
    };
    Ok(fields)
}

fn config_target(
    runtime: ConfigRuntime,
    bytes: Option<&[u8]>,
) -> Result<NativeConfigTarget, AgentConfigError> {
    let doc = NativeDocument::parse(runtime, bytes)?;
    let (model, provider, base) = config_target_fields(runtime, &doc)?;
    let base_host = base
        .as_deref()
        .and_then(|base| validation::endpoint_host(base, true).ok());
    let requires_native_resolution = model.is_none() || base_host.is_none() || provider.is_none();
    Ok(NativeConfigTarget {
        provider,
        model,
        base_host,
        requires_native_resolution,
    })
}

impl AgentConfigService {
    pub fn confirm(
        &self,
        command_id: &str,
        preview_id: &str,
        expected_version: u64,
        confirm_native_write: bool,
    ) -> Result<NativeWriteReceipt, AgentConfigError> {
        self.confirm_bound(
            command_id,
            preview_id,
            expected_version,
            confirm_native_write,
            None,
        )
    }

    /// Route binding is checked before a native mutation and before replaying a
    /// receipt. The older unbound host entry point retains its original use.
    pub fn confirm_for(
        &self,
        command_id: &str,
        preview_id: &str,
        expected_version: u64,
        confirm_native_write: bool,
        runtime: impl Into<ConfigRuntime>,
        action: NativeActionKind,
    ) -> Result<NativeWriteReceipt, AgentConfigError> {
        self.confirm_bound(
            command_id,
            preview_id,
            expected_version,
            confirm_native_write,
            Some((runtime.into(), action)),
        )
    }

    fn confirm_bound(
        &self,
        command_id: &str,
        preview_id: &str,
        expected_version: u64,
        confirm_native_write: bool,
        route: Option<(ConfigRuntime, NativeActionKind)>,
    ) -> Result<NativeWriteReceipt, AgentConfigError> {
        validation::identifier(command_id)?;
        let _lock = io::lock(&self.paths.private_root)?;
        super::checks::ensure_command_unused(&self.paths.private_root, command_id)?;
        let channels = self.load_channels()?;
        let mut applied = self.load_applied()?;
        let rollback = self
            .previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?
            .get(preview_id)
            .and_then(|prepared| prepared.rollback_of.clone());
        if rollback.is_none() {
            applied = self.load_reconciled()?;
        }
        if applied.aborted.contains(command_id) {
            return Err(AgentConfigError::CommandConflict);
        }
        if channels.commands.contains_key(command_id) {
            return Err(AgentConfigError::CommandConflict);
        }
        if let Some(command) = applied.commands.get(command_id) {
            return if command.preview_id.as_deref() == Some(preview_id)
                && route.is_none_or(|(runtime, action)| {
                    command.receipt.runtime == runtime
                        && command.action.map_or_else(
                            || {
                                matches!(
                                    (action, command.receipt.status),
                                    (NativeActionKind::Apply, AppliedStatus::Managed)
                                        | (NativeActionKind::Restore, AppliedStatus::Restored)
                                )
                            },
                            |saved| saved == action,
                        )
                }) {
                Ok(command.receipt.clone())
            } else {
                Err(AgentConfigError::CommandConflict)
            };
        }
        if !confirm_native_write {
            return Err(AgentConfigError::ConfirmationRequired);
        }
        if applied.pending.is_some() && rollback.is_none() {
            return Err(AgentConfigError::Busy);
        }
        let mut previews = self
            .previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let prepared = previews
            .get(preview_id)
            .ok_or(AgentConfigError::PreviewExpired)?;
        if route.is_some_and(|(runtime, action)| {
            prepared.preview.runtime != runtime
                || !matches!(
                    (action, &prepared.preview.action),
                    (NativeActionKind::Apply, NativeConfigAction::Apply { .. })
                        | (NativeActionKind::Restore, NativeConfigAction::Restore)
                        | (NativeActionKind::Rollback, NativeConfigAction::Rollback)
                )
        }) {
            return Err(AgentConfigError::InvalidInput(
                "确认入口与预览的 Agent 或操作不符。",
            ));
        }
        if prepared.expires <= Instant::now() {
            return Err(AgentConfigError::PreviewExpired);
        }
        if let Some(original) = &prepared.rollback_of {
            let pending = applied
                .pending
                .as_ref()
                .ok_or(AgentConfigError::PreviewStale)?;
            if pending.command.receipt.command_id == command_id
                || pending.superseded.iter().any(|id| id == command_id)
            {
                return Err(AgentConfigError::CommandConflict);
            }
            if pending
                .rollback_of
                .as_ref()
                .unwrap_or(&pending.command.receipt.command_id)
                != original
            {
                return Err(AgentConfigError::PreviewStale);
            }
        }
        version(prepared.preview.expected_version, expected_version)?;
        version(
            self.record(&applied, prepared.preview.runtime)?.version,
            expected_version,
        )?;
        if let NativeConfigAction::Apply {
            channel_id,
            channel_version,
        } = &prepared.preview.action
        {
            let current = channels
                .channels
                .get(channel_id)
                .ok_or(AgentConfigError::NotFound)?;
            version(current.view.version, *channel_version)?;
        }
        if !self.matches_targets(&prepared.next_record)? {
            return Err(AgentConfigError::PreviewStale);
        }
        if self.read_native(prepared.preview.runtime, &prepared.preview.target_path)?
            != prepared.before
        {
            return Err(AgentConfigError::PreviewStale);
        }
        let prepared = previews
            .remove(preview_id)
            .ok_or(AgentConfigError::PreviewExpired)?;
        drop(previews);
        self.stage_write(&mut applied, &prepared, command_id)?;
        let result = (|| {
            if prepared.before != prepared.after {
                if self.read_native(prepared.preview.runtime, &prepared.preview.target_path)?
                    != prepared.before
                {
                    return Err(AgentConfigError::PreviewStale);
                }
                write_native_files(
                    prepared.preview.runtime,
                    &prepared.preview.target_path,
                    self.secondary_target(prepared.preview.runtime)?.as_deref(),
                    prepared.next_record.status == AppliedStatus::Managed,
                    prepared.before.as_deref(),
                    prepared.after.as_deref(),
                    &self.paths.private_root,
                    self.acl.as_ref(),
                )?;
            }
            self.finish_write(&mut applied)
        })();
        if result.is_err() {
            // Best-effort bookkeeping only. Keep the original error, consume
            // the failed preview, and never replay the native side effect.
            // Reload from disk even if finish_write took applied.pending.
            let _ = self.recover_pending_locked();
        }
        result
    }

    fn stage_write(
        &self,
        applied: &mut AppliedFile,
        prepared: &PreparedWrite,
        command_id: &str,
    ) -> Result<(), AgentConfigError> {
        let mut next_record = prepared.next_record.clone();
        let changed = prepared.before != prepared.after;
        let backup_id = if changed {
            let suffix = if prepared.before.is_some() {
                "bin"
            } else {
                "absent"
            };
            let id = format!("{}.{}", io::random_id()?, suffix);
            io::create_private(
                &self.paths.private_root.join("backups").join(&id),
                prepared.before.as_deref().unwrap_or(b""),
            )?;
            next_record.backups.push(id.clone());
            Some(id)
        } else {
            None
        };
        let change = (!prepared.preview.changes.is_empty()).then(|| NativeConfigChanged {
            runtime: prepared.preview.runtime,
            target_path: prepared.preview.target_path.clone(),
            applied_version: next_record.version,
            changed_fields: prepared
                .preview
                .changes
                .iter()
                .map(|diff| diff.path.clone())
                .collect(),
            target: prepared.target.clone(),
        });
        let receipt = NativeWriteReceipt {
            command_id: command_id.into(),
            runtime: prepared.preview.runtime,
            applied_version: next_record.version,
            status: next_record.status,
            backup_id,
            change,
        };
        let superseded = if prepared.rollback_of.is_some() {
            let pending = applied
                .pending
                .as_ref()
                .ok_or(AgentConfigError::PreviewStale)?;
            let mut commands = pending.superseded.clone();
            commands.push(pending.command.receipt.command_id.clone());
            commands
        } else {
            Vec::new()
        };
        applied.pending = Some(PendingWrite {
            before_present: prepared.before.is_some(),
            after_present: prepared.after.is_some(),
            before_fields: prepared.before_fields.clone(),
            after_fields: prepared.after_fields.clone(),
            next_record,
            command: NativeCommand {
                preview_id: Some(prepared.preview.preview_id.clone()),
                receipt,
                action: Some(match prepared.preview.action {
                    NativeConfigAction::Apply { .. } => NativeActionKind::Apply,
                    NativeConfigAction::Restore => NativeActionKind::Restore,
                    NativeConfigAction::Rollback => NativeActionKind::Rollback,
                }),
            },
            bundle: prepared
                .preview
                .runtime
                .paired_config()
                .then(|| BundleWrite {
                    before: prepared.before.clone(),
                    after: prepared.after.clone(),
                }),
            rollback_of: prepared.rollback_of.clone(),
            superseded,
        });
        self.save_applied(applied)
    }

    fn finish_write(
        &self,
        applied: &mut AppliedFile,
    ) -> Result<NativeWriteReceipt, AgentConfigError> {
        let pending = applied
            .pending
            .take()
            .ok_or(AgentConfigError::StorageUnavailable)?;
        let receipt = pending.command.receipt.clone();
        applied.aborted.extend(pending.superseded.iter().cloned());
        if let Some(original) = &pending.rollback_of {
            applied.aborted.insert(original.clone());
        }
        if receipt.change.is_some() {
            applied
                .pending_notifications
                .insert(receipt.command_id.clone());
        }
        applied.records.insert(
            runtime_key(pending.next_record.runtime).into(),
            pending.next_record,
        );
        applied
            .commands
            .insert(receipt.command_id.clone(), pending.command);
        self.save_applied(applied)?;
        Ok(receipt)
    }

    /// Reconciles a crash using only owned fields. It never repeats a native
    /// write, launches a process, or guesses that a mixed result succeeded.
    pub fn recover_pending(&self) -> Result<Option<NativeWriteReceipt>, AgentConfigError> {
        let _lock = io::lock(&self.paths.private_root)?;
        self.recover_pending_locked()
    }

    /// Durable completed receipts awaiting the host's change consumer. Reading
    /// this outbox may reconcile a pending journal, but never writes native
    /// configuration. A mixed target leaves management/old receipts readable.
    pub fn pending_notifications(&self) -> Result<Vec<NativeWriteReceipt>, AgentConfigError> {
        let _lock = io::lock(&self.paths.private_root)?;
        self.reconcile_readable_locked()?;
        let file = self.load_applied()?;
        let mut receipts = file
            .pending_notifications
            .iter()
            .map(|id| {
                file.commands
                    .get(id)
                    .map(|command| command.receipt.clone())
                    .ok_or(AgentConfigError::StorageUnavailable)
            })
            .collect::<Result<Vec<_>, _>>()?;
        receipts.sort_by_key(|receipt| receipt.applied_version);
        Ok(receipts)
    }

    /// Acknowledge only after the existing change consumer records the notice.
    /// The immutable command receipt remains available for idempotent replay.
    pub fn acknowledge_notification(&self, command_id: &str) -> Result<(), AgentConfigError> {
        validation::identifier(command_id)?;
        let _lock = io::lock(&self.paths.private_root)?;
        let mut file = self.load_applied()?;
        if file.pending_notifications.remove(command_id) {
            self.save_applied(&file)?;
        }
        Ok(())
    }

    fn recover_pending_locked(&self) -> Result<Option<NativeWriteReceipt>, AgentConfigError> {
        let mut file = self.load_applied()?;
        let Some(pending) = &file.pending else {
            return Ok(None);
        };
        if !self.matches_targets(&pending.next_record).unwrap_or(false) {
            return Err(AgentConfigError::ConfigDrift(vec!["$targets".into()]));
        }
        self.validate_target(pending.next_record.runtime)
            .map_err(|error| {
                if matches!(
                    pending.next_record.runtime,
                    ConfigRuntime::Codebuddy | ConfigRuntime::Copilot | ConfigRuntime::Dsh
                ) {
                    AgentConfigError::ConfigDrift(vec!["$targets".into()])
                } else {
                    error
                }
            })?;
        let bytes = self.read_native(
            pending.next_record.runtime,
            &pending.next_record.target_path,
        )?;
        let document = NativeDocument::parse(pending.next_record.runtime, bytes.as_deref())
            .map_err(|_| AgentConfigError::ConfigDrift(vec!["$file".into()]))?;
        if matches!(
            pending.next_record.runtime,
            ConfigRuntime::Codebuddy | ConfigRuntime::Copilot | ConfigRuntime::Dsh
        ) && let Some(bundle) = &pending.bundle
        {
            if bytes == bundle.after {
                return self.finish_write(&mut file).map(Some);
            }
            if bytes == bundle.before && pending.rollback_of.is_none() {
                file.aborted
                    .insert(pending.command.receipt.command_id.clone());
                file.pending = None;
                self.save_applied(&file)?;
                return Ok(None);
            }
            return Err(AgentConfigError::ConfigDrift(vec!["$files".into()]));
        }
        let matches = |fields: &[FieldEdit]| {
            matches_fields(&document, fields).map_err(|error| match error {
                // A syntactically valid external edit may replace an owned
                // field's parent with a scalar. It is still native drift, not
                // a reason to disable management of the private store.
                AgentConfigError::InvalidNativeConfiguration => {
                    AgentConfigError::ConfigDrift(vec!["$file".into()])
                }
                other => other,
            })
        };
        if matches(&pending.after_fields)? && bytes.is_some() == pending.after_present {
            return self.finish_write(&mut file).map(Some);
        }
        if matches(&pending.before_fields)? && bytes.is_some() == pending.before_present {
            if pending.rollback_of.is_some() {
                return Err(AgentConfigError::ConfigDrift(vec!["$files".into()]));
            }
            if pending.bundle.is_some() {
                file.aborted
                    .insert(pending.command.receipt.command_id.clone());
            }
            file.pending = None;
            self.save_applied(&file)?;
            return Ok(None);
        }
        Err(AgentConfigError::ConfigDrift(
            pending
                .after_fields
                .iter()
                .map(|field| field.path.join("."))
                .collect(),
        ))
    }
}

fn read_native_files(
    runtime: ConfigRuntime,
    target: &std::path::Path,
    secondary: Option<&std::path::Path>,
) -> Result<Option<Vec<u8>>, AgentConfigError> {
    if !runtime.paired_config() {
        return io::read(target);
    }
    let decode = |bytes: Option<Vec<u8>>| {
        bytes
            .map(String::from_utf8)
            .transpose()
            .map_err(|_| AgentConfigError::InvalidNativeConfiguration)
    };
    let files = PiDocuments {
        settings: decode(io::read(target)?)?,
        models: decode(io::read(secondary.ok_or(AgentConfigError::UnsafePath)?)?)?,
    };
    if files.settings.is_none() && files.models.is_none() {
        return Ok(None);
    }
    Ok(Some(files.encode()?.into_bytes()))
}

#[allow(clippy::too_many_arguments)]
fn write_native_files(
    runtime: ConfigRuntime,
    target: &std::path::Path,
    secondary: Option<&std::path::Path>,
    provider_first: bool,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
    private_root: &std::path::Path,
    acl: &dyn AclBackend,
) -> Result<(), AgentConfigError> {
    let write = |path: &std::path::Path, before: Option<&[u8]>, after: Option<&[u8]>| {
        if before == after {
            return Ok(());
        }
        if io::read(path)?.as_deref() != before {
            return Err(AgentConfigError::PreviewStale);
        }
        match after {
            Some(bytes) => io::replace_native(path, bytes, private_root, acl, before),
            None => io::remove(path),
        }
    };
    if !runtime.paired_config() {
        return write(target, before, after);
    }
    let old = PiDocuments::parse(before)?;
    let new = PiDocuments::parse(after)?;
    let settings = (
        target,
        old.settings.as_deref().map(str::as_bytes),
        new.settings.as_deref().map(str::as_bytes),
    );
    let models = (
        secondary.ok_or(AgentConfigError::UnsafePath)?,
        old.models.as_deref().map(str::as_bytes),
        new.models.as_deref().map(str::as_bytes),
    );
    let (first, second) = if provider_first {
        (models, settings)
    } else {
        (settings, models)
    };
    write(first.0, first.1, first.2)?;
    if let Err(error) = write(second.0, second.1, second.2) {
        // Revert only our exact first write. A concurrent edit leaves the
        // durable transaction pending for explicit recovery.
        if io::read(first.0)?.as_deref() == first.2 {
            let _ = write(first.0, first.2, first.1);
        }
        return Err(error);
    }
    Ok(())
}

fn matches_fields(
    document: &NativeDocument,
    fields: &[FieldEdit],
) -> Result<bool, AgentConfigError> {
    for field in fields {
        if !equal(document.field(&field.path)?.as_ref(), field.value.as_ref()) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
#[path = "../../tests/agent_config_store/tests.rs"]
mod tests;
