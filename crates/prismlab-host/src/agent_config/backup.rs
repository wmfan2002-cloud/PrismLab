//! Same-machine, credential-free local configuration backups. This module is
//! nested under `store` so it can validate private records without publishing
//! their representation. Native configuration and its applied journal stay put.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AgentConfigError, AgentConfigService, AppliedConfigView, AppliedFile, ChannelView,
    ChannelsFile, StoredChannel, io, load, validation,
};
use crate::agent_config::resources::backup;
pub use backup::{ConfigRestoreItem, PublicResourceBackup};

const FORMAT: u32 = 1;
const BINDING_KEY: &str = "local-backup-binding.key";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicConfigBackup {
    pub format_version: u32,
    pub channel_schema: u32,
    pub channels: Vec<PublicBackupChannel>,
    pub deleted_channels: BTreeSet<String>,
    pub resources: PublicResourceBackup,
    /// Public attribution only. The native applied record and original values
    /// are deliberately not a restore input.
    pub native_attribution: Vec<AppliedConfigView>,
    pub redacted_fields: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicBackupChannel {
    pub view: ChannelView,
    pub allow_loopback_http: bool,
    pub requires_key: bool,
    pub header_names: BTreeSet<String>,
    pub connection_proof: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigRestoreSummary {
    pub status: String,
    pub items: Vec<ConfigRestoreItem>,
    pub native_configuration: String,
    pub binding_key_available: bool,
}

/// The lock and the actual secrets stay in memory. The caller can sanitize
/// Lab-held content, but cannot retrieve these values for an export.
pub struct ConfigBackupCapture {
    _lock: Option<io::LockGuard>,
    pub snapshot: PublicConfigBackup,
    secrets: Vec<String>,
}

impl std::fmt::Debug for ConfigBackupCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfigBackupCapture")
            .finish_non_exhaustive()
    }
}

impl ConfigBackupCapture {
    /// Once all source state has been captured in memory, release the short
    /// filesystem lock while retaining the in-memory content redactor.
    pub fn release_lock(&mut self) {
        self._lock.take();
    }

    pub fn redact_text(&self, text: &str) -> String {
        Self::redact_values(text, &self.secrets)
    }

    /// Detection only: immutable material bytes are excluded as a whole, not
    /// decoded and rewritten under their original version or digest.
    pub fn contains_credential_bytes(&self, bytes: &[u8]) -> bool {
        if let Ok(text) = std::str::from_utf8(bytes)
            && !text
                .chars()
                .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
            && self.redact_text(text) != text
        {
            return true;
        }
        let contains = |value: &[u8]| {
            !value.is_empty() && bytes.windows(value.len()).any(|window| window == value)
        };
        for secret in self.secrets.iter().filter(|secret| secret.len() >= 8) {
            if contains(secret.as_bytes()) {
                return true;
            }
            let little = secret
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            let big = secret
                .encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<_>>();
            if contains(&little) || contains(&big) {
                return true;
            }
        }
        let short = self
            .secrets
            .iter()
            .filter(|secret| secret.len() < 8)
            .cloned()
            .collect::<Vec<_>>();
        Self::credential_windows(bytes, &short)
    }

    pub fn contains_credential_context_bytes(bytes: &[u8]) -> bool {
        Self::credential_windows(bytes, &[])
    }

    fn credential_window(text: &str, prefix_cut: bool, suffix_cut: bool, short: &[String]) -> bool {
        // Word guards prevent a chunk boundary from inventing a standalone
        // short value or credential label. The overlap checks its real edges.
        const GUARD: &str = "__prismlab_boundary__";
        let mut context = if prefix_cut {
            format!("{GUARD}{text}")
        } else {
            text.to_owned()
        };
        if Self::redact_credential_context(&context) != context {
            return true;
        }
        if suffix_cut {
            context.push_str(GUARD);
        }
        short
            .iter()
            .any(|secret| redact_short(&context, secret) != context)
    }

    fn credential_windows(bytes: &[u8], short: &[String]) -> bool {
        const WINDOW: usize = 8192;
        const OVERLAP: usize = 256;
        // Bounded overlapping windows cover metadata inside a non-text file,
        // including UTF-16 at either byte alignment, without exporting text.
        for start in (0..bytes.len()).step_by(WINDOW - OVERLAP) {
            let end = bytes.len().min(start.saturating_add(WINDOW));
            let window = &bytes[start..end];
            let text = String::from_utf8_lossy(window);
            if Self::credential_window(text.as_ref(), start != 0, end != bytes.len(), short) {
                return true;
            }
            for offset in 0..window.len().min(2) {
                for little in [true, false] {
                    let units = window[offset..]
                        .chunks_exact(2)
                        .map(|pair| {
                            if little {
                                u16::from_le_bytes([pair[0], pair[1]])
                            } else {
                                u16::from_be_bytes([pair[0], pair[1]])
                            }
                        })
                        .collect::<Vec<_>>();
                    let text = String::from_utf16_lossy(&units);
                    if Self::credential_window(&text, start != 0, end != bytes.len(), short) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(crate) fn redact_values(text: &str, secrets: &[String]) -> String {
        let mut redacted = text.to_owned();
        for secret in secrets {
            if secret.len() >= 8 {
                redacted = redacted.replace(secret, "[凭据已排除]");
            } else {
                redacted = redact_short(&redacted, secret);
            }
        }
        Self::redact_credential_context(&redacted)
    }

    /// Named credential contexts also work when a channel store is unavailable
    /// or a pasted value does not belong to a currently configured provider.
    pub fn redact_credential_context(text: &str) -> String {
        let lower = text.to_ascii_lowercase();
        let mut spans = vec![];
        for label in [
            "api_key",
            "api-key",
            "api key",
            "apikey",
            "access_token",
            "refresh_token",
            "client_secret",
            "password",
            "authorization",
            "密钥",
            "令牌",
            "密码",
            "口令",
            "bearer",
        ] {
            for (index, _) in lower.match_indices(label) {
                if text[..index]
                    .chars()
                    .next_back()
                    .is_some_and(|character| character.is_ascii_alphanumeric() || character == '_')
                {
                    continue;
                }
                let mut start = index + label.len();
                if label != "bearer" && matches!(text[start..].chars().next(), Some('"' | '\'')) {
                    start += 1;
                }
                while text[start..]
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace)
                {
                    start += text[start..].chars().next().map_or(0, char::len_utf8);
                }
                if label != "bearer" {
                    let Some(separator) = text[start..]
                        .chars()
                        .next()
                        .filter(|character| matches!(character, ':' | '=' | '：'))
                    else {
                        continue;
                    };
                    start += separator.len_utf8();
                    while text[start..]
                        .chars()
                        .next()
                        .is_some_and(char::is_whitespace)
                    {
                        start += text[start..].chars().next().map_or(0, char::len_utf8);
                    }
                } else if start == index + label.len() {
                    continue;
                }
                if text[start..].starts_with("[凭据已排除]") {
                    continue;
                }
                let quote = text[start..]
                    .chars()
                    .next()
                    .filter(|character| matches!(character, '"' | '\''));
                if quote.is_some() {
                    start += 1;
                }
                let end = if let Some(quote) = quote {
                    let mut escaped = false;
                    text[start..]
                        .char_indices()
                        .find(|(_, character)| {
                            if escaped {
                                escaped = false;
                                false
                            } else if *character == '\\' {
                                escaped = true;
                                false
                            } else {
                                *character == quote
                            }
                        })
                        .map_or(text.len(), |(offset, _)| start + offset)
                } else {
                    text[start..]
                        .char_indices()
                        .find(|(_, character)| {
                            character.is_whitespace()
                                || matches!(character, '"' | '\'' | ',' | ';' | '&' | '}' | ']')
                        })
                        .map_or(text.len(), |(offset, _)| start + offset)
                };
                if end > start {
                    spans.push((start, end));
                }
            }
        }
        for (start, _) in lower.match_indices("-----begin ") {
            let header_end = lower[start + 11..]
                .find("-----")
                .map(|offset| start + 11 + offset + 5);
            if let Some(header_end) = header_end
                && lower[start..header_end].contains("private key")
            {
                let end = lower[header_end..]
                    .find("-----end ")
                    .and_then(|offset| {
                        let marker = header_end + offset + 9;
                        lower[marker..]
                            .find("-----")
                            .map(|offset| marker + offset + 5)
                    })
                    .unwrap_or(text.len());
                spans.push((start, end));
            }
        }
        spans.sort_unstable();
        let mut result = String::with_capacity(text.len());
        let mut copied = 0;
        for (start, end) in spans {
            if start < copied {
                continue;
            }
            result.push_str(&text[copied..start]);
            result.push_str("[凭据已排除]");
            copied = end;
        }
        result.push_str(&text[copied..]);
        result
    }

    pub fn redact_value(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.redact_text(text),
            Value::Array(values) => values.iter_mut().for_each(|value| self.redact_value(value)),
            Value::Object(values) => values
                .values_mut()
                .for_each(|value| self.redact_value(value)),
            _ => {}
        }
    }
}

fn redact_short(text: &str, secret: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    for (index, _) in text.match_indices(secret) {
        let end = index + secret.len();
        let before = &text[..index];
        let after = &text[end..];
        let word = |character: char| character.is_alphanumeric() || matches!(character, '_' | '-');
        let standalone = before
            .chars()
            .next_back()
            .is_none_or(|character| !word(character))
            && after
                .chars()
                .next()
                .is_none_or(|character| !word(character));
        let prefix = before
            .rsplit(['\n', '\r', ';'])
            .next()
            .unwrap_or(before)
            .to_ascii_lowercase();
        let context = [
            "bearer",
            "token",
            "api_key",
            "apikey",
            "api-key",
            "api key",
            "secret",
            "password",
            "authorization",
            "credential",
            "密钥",
            "令牌",
            "密码",
            "口令",
            "认证",
        ]
        .iter()
        .any(|label| {
            prefix.rfind(label).is_some_and(|position| {
                let suffix = prefix[position + label.len()..]
                    .trim()
                    .trim_matches(['"', '\''])
                    .trim();
                matches!(
                    suffix,
                    "" | ":" | "=" | "：" | "is" | "是" | "为" | "是：" | "为："
                )
            })
        });
        // Short numeric values and single letters occur in scientific tables
        // and identities. Redact them only in an actual credential context;
        // distinctive short keys also match independent text tokens.
        let distinctive =
            secret.len() >= 4 && secret.chars().any(|character| !character.is_ascii_digit());
        if standalone && (context || distinctive) {
            result.push_str(&text[copied..index]);
            result.push_str("[凭据已排除]");
            copied = end;
        }
    }
    result.push_str(&text[copied..]);
    result
}

/// A restore plan holds the same configuration lock until publication or
/// abandonment. File bytes may carry the user's current credentials and are
/// neither serializable nor formatted in diagnostics.
pub struct PreparedConfigRestore {
    _lock: io::LockGuard,
    pub summary: ConfigRestoreSummary,
    files: Vec<(PathBuf, Vec<u8>)>,
    blocked_files: Vec<PathBuf>,
}

impl std::fmt::Debug for PreparedConfigRestore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedConfigRestore")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

impl PreparedConfigRestore {
    /// For the offline transaction's private staging area only.
    pub fn files(&self) -> &[(PathBuf, Vec<u8>)] {
        &self.files
    }
    /// Exact mismatched frozen slots to move aside through the same offline
    /// journal. Their original bytes remain available for verified rollback.
    pub fn blocked_files(&self) -> &[PathBuf] {
        &self.blocked_files
    }
}

fn load_channels(root: &Path) -> Result<ChannelsFile, AgentConfigError> {
    let value: ChannelsFile = load(&root.join("channels.json"))?;
    if !matches!(value.schema_version, 1..=3) {
        return Err(AgentConfigError::UnsupportedSchema);
    }
    for (id, channel) in &value.channels {
        channel.validate(id)?;
        if value.deleted.contains(id)
            || (value.schema_version < 2 && !channel.headers.is_empty())
            || (value.schema_version < 3 && channel.view.http_proxy.is_some())
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
    }
    Ok(value)
}

fn binding_key(root: &Path, create: bool) -> Result<Option<hmac::Key>, AgentConfigError> {
    let path = root.join(BINDING_KEY);
    let bytes = match io::read(&path)? {
        Some(bytes) => bytes,
        None if create => {
            let mut bytes = vec![0u8; 32];
            getrandom::fill(&mut bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
            // Config initialization secured this root. create_private retains
            // that private ACL (0600 on Unix) and rejects links or overwrite.
            io::create_private(&path, &bytes)?;
            bytes
        }
        None => return Ok(None),
    };
    if bytes.len() != 32 {
        return Err(AgentConfigError::StorageUnavailable);
    }
    Ok(Some(hmac::Key::new(hmac::HMAC_SHA256, &bytes)))
}

fn channel_proof(key: &hmac::Key, channel: &StoredChannel) -> Result<String, AgentConfigError> {
    // A rotated API key may be retained for the same endpoint/authentication.
    // Extra header values can change the connection's scope, so they belong
    // in the exact local proof rather than in the public manifest.
    let bytes = serde_json::to_vec(&(
        "prismlab.backup.channel-connection.v1",
        &channel.view.id,
        channel.view.protocol,
        &channel.view.base_url,
        channel.view.auth,
        &channel.view.http_proxy,
        &channel.headers,
        channel.allow_loopback_http,
    ))
    .map_err(|_| AgentConfigError::StorageUnavailable)?;
    Ok(hmac::sign(key, &bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

impl AgentConfigService {
    pub fn capture_local_config_backup(&self) -> Result<ConfigBackupCapture, AgentConfigError> {
        let lock = io::lock(self.private_root())?;
        let channels = self.load_channels()?;
        let applied = self.load_applied()?;
        let key =
            binding_key(self.private_root(), true)?.ok_or(AgentConfigError::StorageUnavailable)?;
        let mut secrets = backup::collect_secrets(self.private_root())?;
        for channel in channels.channels.values() {
            secrets.extend(channel.key.iter().cloned());
            secrets.extend(channel.headers.values().cloned());
        }
        secrets.retain(|value| !value.is_empty());
        secrets.sort_by_key(|value| std::cmp::Reverse(value.len()));
        secrets.dedup();
        let public_channels = channels
            .channels
            .values()
            .map(|channel| {
                Ok(PublicBackupChannel {
                    view: channel.view(),
                    allow_loopback_http: channel.allow_loopback_http,
                    requires_key: channel.key.is_some(),
                    header_names: channel.headers.keys().cloned().collect(),
                    connection_proof: channel_proof(&key, channel)?,
                })
            })
            .collect::<Result<Vec<_>, AgentConfigError>>()?;
        let snapshot = PublicConfigBackup {
            format_version: FORMAT,
            channel_schema: channels.schema_version,
            channels: public_channels,
            deleted_channels: channels.deleted,
            resources: backup::capture(self.private_root(), &key, &secrets)?,
            native_attribution: applied
                .records
                .values()
                .map(|record| record.view(applied.pending.is_some()))
                .collect(),
            redacted_fields: 0,
        };
        let mut capture = ConfigBackupCapture {
            _lock: Some(lock),
            snapshot,
            secrets,
        };
        let mut public = serde_json::to_value(&capture.snapshot)
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let before = public.clone();
        capture.redact_value(&mut public);
        capture.snapshot =
            serde_json::from_value(public).map_err(|_| AgentConfigError::StorageUnavailable)?;
        fn changed(before: &Value, after: &Value) -> usize {
            match (before, after) {
                (Value::String(left), Value::String(right)) => usize::from(left != right),
                (Value::Array(left), Value::Array(right)) => left
                    .iter()
                    .zip(right)
                    .map(|(left, right)| changed(left, right))
                    .sum(),
                (Value::Object(left), Value::Object(right)) => left
                    .iter()
                    .filter_map(|(name, left)| right.get(name).map(|right| changed(left, right)))
                    .sum(),
                _ => 0,
            }
        }
        capture.snapshot.redacted_fields = changed(
            &before,
            &serde_json::to_value(&capture.snapshot)
                .map_err(|_| AgentConfigError::StorageUnavailable)?,
        );
        Ok(capture)
    }
}

/// Acquires only the existing private configuration lock. It neither opens
/// nor reconciles a native Agent configuration and never generates a lost key.
pub fn prepare_local_config_restore(
    root: &Path,
    saved: &PublicConfigBackup,
) -> Result<PreparedConfigRestore, AgentConfigError> {
    if saved.format_version != FORMAT || !matches!(saved.channel_schema, 1..=3) {
        return Err(AgentConfigError::UnsupportedSchema);
    }
    if !io::check_existing_directory(root)? {
        return Err(AgentConfigError::UnsafePath);
    }
    let lock = io::lock(root)?;
    let key = binding_key(root, false)?;
    let mut current = load_channels(root)?;
    let applied: AppliedFile = load(&root.join("applied.json"))?;
    if applied.schema_version != 1 {
        return Err(AgentConfigError::UnsupportedSchema);
    }
    if applied.pending.is_some() {
        return Err(AgentConfigError::Busy);
    }
    let mut restored = ChannelsFile {
        schema_version: saved.channel_schema,
        deleted: saved.deleted_channels.clone(),
        commands: std::mem::take(&mut current.commands),
        ..ChannelsFile::default()
    };
    let mut items = vec![];
    let mut identities = BTreeSet::new();
    for public in &saved.channels {
        validation::identifier(&public.view.id)?;
        if public.view.version == 0
            || !identities.insert(public.view.id.clone())
            || restored.deleted.contains(&public.view.id)
            || public.connection_proof.len() != 64
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        let prior = current.channels.remove(&public.view.id);
        let matched = key.as_ref().is_some_and(|key| {
            prior.as_ref().is_some_and(|prior| {
                prior.view.protocol == public.view.protocol
                    && prior.view.base_url == public.view.base_url
                    && prior.view.auth == public.view.auth
                    && prior.allow_loopback_http == public.allow_loopback_http
                    && prior.view.http_proxy == public.view.http_proxy
                    && prior.headers.keys().cloned().collect::<BTreeSet<_>>() == public.header_names
                    && channel_proof(key, prior).is_ok_and(|proof| proof == public.connection_proof)
            })
        });
        let sensitive = public.requires_key || !public.header_names.is_empty();
        if sensitive
            && (!matched
                || (public.requires_key && prior.as_ref().is_none_or(|prior| prior.key.is_none())))
        {
            let mut required_fields = vec![];
            if public.requires_key {
                required_fields.push("此端点及认证方式的 API 密钥".into());
            }
            required_fields.extend(
                public
                    .header_names
                    .iter()
                    .map(|name| format!("请求头 {name}")),
            );
            let outcome = if prior.is_some() {
                "kept_current"
            } else {
                "needs_values"
            };
            if let Some(prior) = prior {
                restored.channels.insert(public.view.id.clone(), prior);
            }
            items.push(ConfigRestoreItem {
                kind: "channel".into(),
                id: public.view.id.clone(),
                name: public.view.name.clone(),
                outcome: outcome.into(),
                required_fields,
            });
            continue;
        }
        let mut view = public.view.clone();
        let changed = prior.as_ref().is_some_and(|prior| prior.view() != view);
        // Do not reuse a newer live revision number for different restored
        // metadata. Native attribution will accurately become stale.
        if changed {
            view.version = prior
                .as_ref()
                .map_or(view.version, |prior| prior.view.version.max(view.version))
                .checked_add(1)
                .ok_or(AgentConfigError::StorageUnavailable)?;
        }
        let key_value = if public.requires_key {
            prior.as_ref().and_then(|prior| prior.key.clone())
        } else {
            None
        };
        let headers = if public.header_names.is_empty() {
            BTreeMap::new()
        } else {
            prior
                .as_ref()
                .ok_or(AgentConfigError::StorageUnavailable)?
                .headers
                .clone()
        };
        view.key_mask = key_value.as_ref().map(|_| "••••••••".into());
        view.header_masks = crate::agent_config::channel_headers::masks(&headers);
        let channel = StoredChannel {
            view,
            key: key_value,
            headers,
            allow_loopback_http: public.allow_loopback_http,
        };
        channel.validate(&public.view.id)?;
        items.push(ConfigRestoreItem {
            kind: "channel".into(),
            id: public.view.id.clone(),
            name: public.view.name.clone(),
            outcome: if sensitive {
                "restored_with_current_values"
            } else {
                "restored"
            }
            .into(),
            required_fields: vec![],
        });
        restored.channels.insert(public.view.id.clone(), channel);
    }
    if restored
        .channels
        .values()
        .any(|channel| channel.view.http_proxy.is_some())
    {
        restored.schema_version = 3;
    } else if restored
        .channels
        .values()
        .any(|channel| !channel.headers.is_empty())
    {
        restored.schema_version = restored.schema_version.max(2);
    }
    let (resources, routing, resource_items, frozen_files, blocked_files) =
        backup::prepare(root, &saved.resources, key.as_ref())?;
    items.extend(resource_items);
    if saved.redacted_fields > 0 {
        items.push(ConfigRestoreItem {
            kind: "redacted_content".into(),
            id: "backup-content".into(),
            name: "凭据已排除的配置正文".into(),
            outcome: "needs_values".into(),
            required_fields: vec![format!(
                "{} 处正文已排除凭据；请在提示／Skill 详情核对需要重新提供的内容",
                saved.redacted_fields
            )],
        });
    }
    let partial = items
        .iter()
        .any(|item| matches!(item.outcome.as_str(), "kept_current" | "needs_values"));
    let summary = ConfigRestoreSummary {
        status: if partial { "partial" } else { "complete" }.into(),
        items,
        native_configuration: "kept_current".into(),
        binding_key_available: key.is_some(),
    };
    let channels =
        serde_json::to_vec_pretty(&restored).map_err(|_| AgentConfigError::StorageUnavailable)?;
    let mut files = vec![
        (root.join("channels.json"), channels),
        (root.join("resources.json"), resources),
        (root.join("resource-routing.json"), routing),
    ];
    files.extend(frozen_files);
    Ok(PreparedConfigRestore {
        _lock: lock,
        summary,
        files,
        blocked_files,
    })
}
