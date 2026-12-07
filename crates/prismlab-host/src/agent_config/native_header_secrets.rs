//! In-memory redaction input for the exact native configuration a launch reads.
//! This module neither discovers files nor resolves environment/file/command
//! expressions. Values have no public getter or serialization implementation.

use std::{
    collections::BTreeSet,
    fmt,
    path::{Component, Path, PathBuf},
};

use serde_json::Value;

use super::{
    AgentConfigError, ConfigRuntime, io,
    native_edit::{NativeDocument, PiDocuments},
};

const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
const MAX_VALUES: usize = 256;
const MAX_VALUE_BYTES: usize = 32 * 1024;
const MAX_TOTAL_BYTES: usize = 256 * 1024;

/// Trusted launch scope. Provider/model are effective native selector overrides;
/// None uses the defaults in the supplied read. OpenCode model is provider/id,
/// Pi accepts provider/id or an id with an explicit provider, and Kimi model is
/// its native config alias. Codex profile is resolved within that same document.
#[derive(Clone, Copy)]
pub struct NativeHeaderContext<'a> {
    pub runtime: ConfigRuntime,
    pub target_path: &'a Path,
    pub secondary_path: Option<&'a Path>,
    pub provider: Option<&'a str>,
    pub model: Option<&'a str>,
    pub profile: Option<&'a str>,
}

impl fmt::Debug for NativeHeaderContext<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeHeaderContext([REDACTED])")
    }
}

impl NativeHeaderContext<'_> {
    pub(super) fn validate(self) -> Result<(), AgentConfigError> {
        for path in std::iter::once(self.target_path).chain(self.secondary_path) {
            if !path.is_absolute()
                || path
                    .components()
                    .any(|part| matches!(part, Component::ParentDir))
            {
                return Err(AgentConfigError::UnsafePath);
            }
        }
        if self.runtime.paired_config() != self.secondary_path.is_some()
            || self
                .secondary_path
                .is_some_and(|secondary| io::same_path(self.target_path, secondary))
        {
            return Err(AgentConfigError::InvalidInput(
                "原生请求头读取须匹配准确的主、副配置目标。",
            ));
        }
        if [self.provider, self.model, self.profile]
            .into_iter()
            .flatten()
            .any(|selector| {
                selector.is_empty()
                    || selector.len() > 512
                    || selector.chars().any(char::is_control)
            })
        {
            return Err(AgentConfigError::InvalidInput(
                "原生请求头读取的选择标识无效。",
            ));
        }
        if self.profile.is_some() && self.runtime != ConfigRuntime::Codex {
            return Err(AgentConfigError::InvalidInput(
                "此请求头读取入口仅为 Codex 接收原生 profile。",
            ));
        }
        Ok(())
    }
}

/// Completeness is confined to supported header fields in the supplied read.
/// Codes reveal no source content or unresolved expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeHeaderCaptureGap {
    SelectionUnknown,
    UnsupportedFormat,
    DynamicValue,
    InvalidHeaderValue,
    LimitExceeded,
}

#[derive(Clone)]
pub struct NativeHeaderSecrets {
    runtime: ConfigRuntime,
    target_path: PathBuf,
    secondary_path: Option<PathBuf>,
    provider_override: Option<String>,
    model_override: Option<String>,
    profile_override: Option<String>,
    selected_provider: Option<String>,
    applied: Option<(String, u64, u64)>,
    values: BTreeSet<String>,
    total_bytes: usize,
    gaps: Vec<NativeHeaderCaptureGap>,
}

impl fmt::Debug for NativeHeaderSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeHeaderSecrets([REDACTED])")
    }
}

impl NativeHeaderSecrets {
    fn new(context: NativeHeaderContext<'_>) -> Self {
        Self {
            runtime: context.runtime,
            target_path: context.target_path.into(),
            secondary_path: context.secondary_path.map(Path::to_owned),
            provider_override: context.provider.map(str::to_owned),
            model_override: context.model.map(str::to_owned),
            profile_override: context.profile.map(str::to_owned),
            selected_provider: None,
            applied: None,
            values: BTreeSet::new(),
            total_bytes: 0,
            gaps: Vec::new(),
        }
    }

    /// Check again at the spawn boundary, before consuming any native output.
    pub fn matches_context(&self, context: NativeHeaderContext<'_>) -> bool {
        self.runtime == context.runtime
            && io::same_path(&self.target_path, context.target_path)
            && match (self.secondary_path.as_deref(), context.secondary_path) {
                (None, None) => true,
                (Some(saved), Some(expected)) => io::same_path(saved, expected),
                _ => false,
            }
            && self.provider_override.as_deref() == context.provider
            && self.model_override.as_deref() == context.model
            && self.profile_override.as_deref() == context.profile
    }

    pub fn matches_applied_channel(&self, channel_id: &str, channel_version: u64) -> bool {
        self.applied
            .as_ref()
            .is_some_and(|(id, version, _)| id == channel_id && *version == channel_version)
    }

    pub fn applied_version(&self) -> Option<u64> {
        self.applied.as_ref().map(|(_, _, version)| *version)
    }

    pub fn is_complete(&self) -> bool {
        self.gaps.is_empty()
    }

    pub fn gaps(&self) -> &[NativeHeaderCaptureGap] {
        &self.gaps
    }

    /// Explicit nonempty headers include short values; the consumer must not
    /// apply the launch-environment minimum-length filter to these values.
    pub(crate) fn extend_redaction_values(self, values: &mut Vec<String>) {
        values.extend(self.values);
    }

    pub(super) fn bind_applied(&mut self, id: String, version: u64, applied_version: u64) {
        self.applied = Some((id, version, applied_version));
    }

    pub(super) fn selected_provider(&self) -> Option<&str> {
        self.selected_provider.as_deref()
    }

    pub(super) fn gap(&mut self, gap: NativeHeaderCaptureGap) {
        if !self.gaps.contains(&gap) {
            self.gaps.push(gap);
        }
    }

    fn value(&mut self, value: &str) {
        if value.is_empty() || self.values.contains(value) {
            return;
        }
        if value.len() > MAX_VALUE_BYTES
            || self.values.len() >= MAX_VALUES
            || self.total_bytes.saturating_add(value.len()) > MAX_TOTAL_BYTES
        {
            self.gap(NativeHeaderCaptureGap::LimitExceeded);
            return;
        }
        self.total_bytes += value.len();
        self.values.insert(value.into());
    }

    fn headers(&mut self, value: Option<&Value>, dynamic: HeaderEncoding) {
        let Some(value) = value else {
            return;
        };
        let Some(headers) = value.as_object() else {
            self.gap(NativeHeaderCaptureGap::InvalidHeaderValue);
            return;
        };
        if headers.len() > MAX_VALUES {
            self.gap(NativeHeaderCaptureGap::LimitExceeded);
        }
        for (name, value) in headers.iter().take(MAX_VALUES) {
            if ureq::http::header::HeaderName::from_bytes(name.as_bytes()).is_err() {
                self.gap(NativeHeaderCaptureGap::InvalidHeaderValue);
            }
            let Some(value) = value.as_str() else {
                self.gap(NativeHeaderCaptureGap::InvalidHeaderValue);
                continue;
            };
            self.value(value);
            if value.len() > MAX_VALUE_BYTES {
                continue;
            }
            if ureq::http::HeaderValue::from_str(value).is_err() {
                self.gap(NativeHeaderCaptureGap::InvalidHeaderValue);
            }
            match dynamic {
                HeaderEncoding::Plain => {}
                HeaderEncoding::OpenCode
                    if ["{env:", "{file:"]
                        .iter()
                        .any(|prefix| value.contains(prefix)) =>
                {
                    self.gap(NativeHeaderCaptureGap::DynamicValue);
                }
                HeaderEncoding::Pi => match pi_literal_value(value) {
                    Some(literal) => {
                        if ureq::http::HeaderValue::from_str(&literal).is_err() {
                            self.gap(NativeHeaderCaptureGap::InvalidHeaderValue);
                        }
                        self.value(&literal);
                    }
                    None => self.gap(NativeHeaderCaptureGap::DynamicValue),
                },
                HeaderEncoding::OpenCode => {}
            }
        }
    }
}

#[derive(Clone, Copy)]
enum HeaderEncoding {
    Plain,
    OpenCode,
    Pi,
}

/// Extract from bytes the authorized launch path has already read. None means
/// the corresponding file was checked and absent, not an unread source. Paired
/// runtimes receive real primary/secondary bytes, not a private bundle format.
/// No paths are opened, no other channel is read, and no expression is executed.
pub fn native_header_secrets_from_read(
    context: NativeHeaderContext<'_>,
    primary: Option<&[u8]>,
    secondary: Option<&[u8]>,
) -> Result<NativeHeaderSecrets, AgentConfigError> {
    context.validate()?;
    if (!context.runtime.paired_config() && secondary.is_some())
        || primary
            .into_iter()
            .chain(secondary)
            .any(|bytes| bytes.len() > MAX_SOURCE_BYTES)
    {
        return Err(AgentConfigError::InvalidInput(
            "原生请求头读取来源超过大小限制或不匹配配置格式。",
        ));
    }
    if primary.is_none() && secondary.is_none() {
        return Ok(NativeHeaderSecrets::new(context));
    }
    let bundle;
    let bytes = if context.runtime.paired_config() {
        let text = |bytes: Option<&[u8]>| {
            bytes
                .map(|bytes| {
                    std::str::from_utf8(bytes)
                        .map(str::to_owned)
                        .map_err(|_| AgentConfigError::InvalidNativeConfiguration)
                })
                .transpose()
        };
        bundle = PiDocuments {
            settings: text(primary)?,
            models: text(secondary)?,
        }
        .encode()?;
        Some(bundle.as_bytes())
    } else {
        primary
    };
    let doc = NativeDocument::parse(context.runtime, bytes)?;
    capture_document(context, &doc)
}

pub(super) fn capture_document(
    context: NativeHeaderContext<'_>,
    doc: &NativeDocument,
) -> Result<NativeHeaderSecrets, AgentConfigError> {
    let mut out = NativeHeaderSecrets::new(context);
    match context.runtime {
        ConfigRuntime::Claude => {
            out.selected_provider = Some("anthropic-messages".into());
            if let Some(value) = field(doc, &["env", "ANTHROPIC_CUSTOM_HEADERS"])? {
                let Some(text) = value.as_str() else {
                    out.gap(NativeHeaderCaptureGap::InvalidHeaderValue);
                    return Ok(out);
                };
                for (index, line) in text.lines().enumerate() {
                    if index >= MAX_VALUES {
                        out.gap(NativeHeaderCaptureGap::LimitExceeded);
                        break;
                    }
                    if line.trim().is_empty() {
                        continue;
                    }
                    match line.split_once(':') {
                        Some((name, value))
                            if ureq::http::header::HeaderName::from_bytes(
                                name.trim().as_bytes(),
                            )
                            .is_ok() =>
                        {
                            out.value(value.trim());
                        }
                        _ => out.gap(NativeHeaderCaptureGap::InvalidHeaderValue),
                    }
                }
            }
        }
        ConfigRuntime::Codex => {
            let profile = context
                .profile
                .map(str::to_owned)
                .or(text(doc, &["profile"])?);
            let configured_profile = profile
                .as_deref()
                .map(|id| field(doc, &["profiles", id]))
                .transpose()?
                .flatten();
            if profile.is_some() && configured_profile.is_none() {
                out.gap(NativeHeaderCaptureGap::SelectionUnknown);
                return Ok(out);
            }
            let profile_provider = configured_profile
                .as_ref()
                .map(|profile| {
                    let profile = profile
                        .as_object()
                        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
                    profile
                        .get("model_provider")
                        .filter(|value| !value.is_null())
                        .map(|value| {
                            value
                                .as_str()
                                .map(str::to_owned)
                                .ok_or(AgentConfigError::InvalidNativeConfiguration)
                        })
                        .transpose()
                })
                .transpose()?
                .flatten();
            let provider = context
                .provider
                .map(str::to_owned)
                .or(profile_provider)
                .or(text(doc, &["model_provider"])?)
                .unwrap_or_else(|| "openai".into());
            out.selected_provider = Some(provider.clone());
            out.headers(
                field(doc, &["model_providers", &provider, "http_headers"])?.as_ref(),
                HeaderEncoding::Plain,
            );
            if let Some(value) = field(doc, &["model_providers", &provider, "env_http_headers"])? {
                match value.as_object() {
                    Some(headers) if headers.is_empty() => {}
                    Some(_) => out.gap(NativeHeaderCaptureGap::DynamicValue),
                    None => out.gap(NativeHeaderCaptureGap::InvalidHeaderValue),
                }
            }
        }
        ConfigRuntime::OpenCode => {
            if field(doc, &["providers"])?.is_some() {
                out.gap(NativeHeaderCaptureGap::UnsupportedFormat);
                return Ok(out);
            }
            let selected = context.model.map(str::to_owned).or(text(doc, &["model"])?);
            if context.provider.is_some()
                && selected
                    .as_deref()
                    .and_then(|model| model.split_once('/'))
                    .is_some_and(|(provider, _)| Some(provider) != context.provider)
            {
                out.gap(NativeHeaderCaptureGap::SelectionUnknown);
                return Ok(out);
            }
            let provider = context.provider.map(str::to_owned).or_else(|| {
                selected
                    .as_deref()
                    .and_then(|model| model.split_once('/'))
                    .map(|(provider, _)| provider.into())
            });
            if let Some(provider) = provider {
                out.selected_provider = Some(provider.clone());
                out.headers(
                    field(doc, &["provider", &provider, "options", "headers"])?.as_ref(),
                    HeaderEncoding::OpenCode,
                );
            } else if nonempty_object(field(doc, &["provider"])?.as_ref()) {
                out.gap(NativeHeaderCaptureGap::SelectionUnknown);
            }
        }
        ConfigRuntime::Pi => {
            let default_provider = text(doc, &["settings", "defaultProvider"])?;
            let explicit = context.model.and_then(|model| model.split_once('/'));
            let provider = context
                .provider
                .map(str::to_owned)
                .or_else(|| explicit.map(|(provider, _)| provider.into()))
                .or(default_provider.clone());
            let model = context
                .model
                .map(|model| {
                    provider
                        .as_deref()
                        .and_then(|provider| model.strip_prefix(&format!("{provider}/")))
                        .unwrap_or(model)
                        .to_owned()
                })
                .or(if provider == default_provider {
                    text(doc, &["settings", "defaultModel"])?
                } else {
                    None
                });
            if let Some(provider) = provider {
                out.selected_provider = Some(provider.clone());
                if let Some(config) = field(doc, &["models", "providers", &provider])? {
                    if !config.is_object() {
                        out.gap(NativeHeaderCaptureGap::InvalidHeaderValue);
                        return Ok(out);
                    }
                    if config
                        .get("models")
                        .is_some_and(|models| !models.is_array())
                        || config
                            .get("modelOverrides")
                            .is_some_and(|overrides| !overrides.is_object())
                    {
                        out.gap(NativeHeaderCaptureGap::InvalidHeaderValue);
                    }
                    out.headers(config.get("headers"), HeaderEncoding::Pi);
                    if let Some(model) = model {
                        out.headers(
                            config
                                .get("modelOverrides")
                                .and_then(|overrides| overrides.get(&model))
                                .and_then(|entry| entry.get("headers")),
                            HeaderEncoding::Pi,
                        );
                        if let Some(models) = config.get("models").and_then(Value::as_array) {
                            let mut matches = models.iter().filter(|entry| {
                                entry.get("id").and_then(Value::as_str) == Some(&model)
                            });
                            if let Some(entry) = matches.next() {
                                out.headers(entry.get("headers"), HeaderEncoding::Pi);
                                if matches.next().is_some() {
                                    out.gap(NativeHeaderCaptureGap::SelectionUnknown);
                                }
                            }
                        }
                    } else if config
                        .get("models")
                        .and_then(Value::as_array)
                        .is_some_and(|models| {
                            models.iter().any(|model| model.get("headers").is_some())
                        })
                        || nonempty_object(config.get("modelOverrides"))
                    {
                        out.gap(NativeHeaderCaptureGap::SelectionUnknown);
                    }
                }
            } else if nonempty_object(field(doc, &["models", "providers"])?.as_ref()) {
                out.gap(NativeHeaderCaptureGap::SelectionUnknown);
            }
        }
        ConfigRuntime::Kimi => {
            let model = context
                .model
                .map(str::to_owned)
                .or(text(doc, &["default_model"])?);
            let model_provider = model
                .as_deref()
                .map(|id| text(doc, &["models", id, "provider"]))
                .transpose()?
                .flatten();
            if context.provider.is_some()
                && model_provider
                    .as_deref()
                    .is_some_and(|provider| Some(provider) != context.provider)
            {
                out.gap(NativeHeaderCaptureGap::SelectionUnknown);
                return Ok(out);
            }
            let provider = context.provider.map(str::to_owned).or(model_provider);
            if let Some(provider) = provider {
                out.selected_provider = Some(provider.clone());
                out.headers(
                    field(doc, &["providers", &provider, "custom_headers"])?.as_ref(),
                    HeaderEncoding::Plain,
                );
            } else if nonempty_object(field(doc, &["providers"])?.as_ref()) {
                out.gap(NativeHeaderCaptureGap::SelectionUnknown);
            }
        }
        _ => out.gap(NativeHeaderCaptureGap::UnsupportedFormat),
    }
    Ok(out)
}

fn field(doc: &NativeDocument, parts: &[&str]) -> Result<Option<Value>, AgentConfigError> {
    Ok(doc
        .field(&parts.iter().map(|part| (*part).into()).collect::<Vec<_>>())?
        .map(|field| field.value))
}

fn text(doc: &NativeDocument, parts: &[&str]) -> Result<Option<String>, AgentConfigError> {
    field(doc, parts)?
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(AgentConfigError::InvalidNativeConfiguration)
        })
        .transpose()
}

fn nonempty_object(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_object)
        .is_some_and(|object| !object.is_empty())
}

/// Only native literal escapes are decoded. Env references and leading command
/// expressions remain unresolved; invalid/unclosed $ syntax remains literal.
fn pi_literal_value(value: &str) -> Option<String> {
    if value.starts_with('!') {
        return None;
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    let mut no_more_closing_braces = false;
    while let Some(dollar) = rest.find('$') {
        out.push_str(&rest[..dollar]);
        rest = &rest[dollar + 1..];
        match rest.chars().next() {
            Some(ch @ ('$' | '!')) => {
                out.push(ch);
                rest = &rest[1..];
            }
            Some('{') if !no_more_closing_braces => {
                if let Some(end) = rest[1..].find('}').map(|end| end + 1) {
                    if environment_name(&rest[1..end]) {
                        return None;
                    }
                    // Native Pi keeps an invalid braced expression as one
                    // literal, including any dollars inside those braces.
                    out.push('$');
                    out.push_str(&rest[..end + 1]);
                    rest = &rest[end + 1..];
                } else {
                    no_more_closing_braces = true;
                    out.push('$');
                }
            }
            Some(ch) if ch.is_ascii_alphabetic() || ch == '_' => return None,
            _ => out.push('$'),
        }
    }
    out.push_str(rest);
    Some(out)
}

fn environment_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}
