//! Safe header-observation facts and opaque, process-local source material.
use std::{
    fmt,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    NativeModelReport,
    agent_config::{
        AgentConfigError, ConfigRuntime, NativeHeaderCaptureGap, NativeHeaderContext,
        NativeHeaderSecrets, native_header_secrets_from_read, read_native_header_source,
        validate_native_header_scope,
    },
};

mod codex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeHeaderGap {
    Unread,
    UnsupportedFormat,
    SelectionUnknown,
    DynamicValue,
    InvalidHeaderValue,
    LimitExceeded,
    ProjectLayerUnconfirmed,
}

impl From<NativeHeaderCaptureGap> for NativeHeaderGap {
    fn from(value: NativeHeaderCaptureGap) -> Self {
        match value {
            NativeHeaderCaptureGap::UnsupportedFormat => Self::UnsupportedFormat,
            NativeHeaderCaptureGap::SelectionUnknown => Self::SelectionUnknown,
            NativeHeaderCaptureGap::DynamicValue => Self::DynamicValue,
            NativeHeaderCaptureGap::InvalidHeaderValue => Self::InvalidHeaderValue,
            NativeHeaderCaptureGap::LimitExceeded => Self::LimitExceeded,
        }
    }
}

/// One attempt's safe facts. Empty gaps require an actual source observation;
/// old channels with no observer return None, not an invented empty reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeHeaderObservation {
    pub initial_gaps: Vec<NativeHeaderGap>,
    pub gaps: Vec<NativeHeaderGap>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_layers: Vec<NativeHeaderProjectLayer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeHeaderLayerRead {
    Absent,
    Read,
    Unread,
    NotObserved,
}

/// Each layer is the fixed .codex/config.toml at this distance from the actual
/// launch cwd. No absolute source path, source bytes or configured values leak.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeHeaderProjectLayer {
    pub distance_from_cwd: u32,
    pub read: NativeHeaderLayerRead,
    pub gaps: Vec<NativeHeaderGap>,
}
impl NativeHeaderObservation {
    pub fn new(mut gaps: Vec<NativeHeaderGap>) -> Self {
        gaps.sort();
        gaps.dedup();
        Self {
            initial_gaps: gaps.clone(),
            gaps,
            project_layers: Vec::new(),
        }
    }
    pub fn incomplete(&self) -> bool {
        !self.gaps.is_empty()
    }
}

/// No serialization or value getter: both the source bytes and extracted
/// material stay inside the authorized process owner.
pub struct NativeHeaderInputs {
    pub secrets: Vec<NativeHeaderSecrets>,
    pub observation: NativeHeaderObservation,
    pub pending: Option<NativeHeaderPendingRead>,
}
impl NativeHeaderInputs {
    /// Capture only explicitly supplied native sources before process spawn.
    /// New observation failures remain safe gaps on existing native launches.
    /// The source bytes never leave this opaque, process-local consumer.
    pub fn from_native_sources(
        context: NativeHeaderContext<'_>,
        selection_known: bool,
        working_directory: &Path,
    ) -> Self {
        if let Err(error) = validate_native_header_scope(context) {
            return Self {
                secrets: Vec::new(),
                observation: NativeHeaderObservation::new(vec![match error {
                    AgentConfigError::InvalidInput(_) => NativeHeaderGap::UnsupportedFormat,
                    _ => NativeHeaderGap::Unread,
                }]),
                pending: None,
            };
        }
        let mut gaps = Vec::new();
        let primary = read_native_header_source(context, context.target_path);
        let secondary = context
            .secondary_path
            .map(|path| read_native_header_source(context, path))
            .unwrap_or(Ok(None));
        let read_available = primary.is_ok() && secondary.is_ok();
        let read_gap = |error: &AgentConfigError| match error {
            AgentConfigError::InvalidNativeConfiguration => NativeHeaderGap::LimitExceeded,
            AgentConfigError::InvalidInput(_) => NativeHeaderGap::UnsupportedFormat,
            _ => NativeHeaderGap::Unread,
        };
        if let Err(error) = &primary {
            gaps.push(read_gap(error));
        }
        if let Err(error) = &secondary {
            gaps.push(read_gap(error));
        }
        // None reaches the parser only for sources the no-link reader checked
        // and found absent. An unread source is never reported as absence.
        let (primary, secondary) = match (primary, secondary) {
            (Ok(primary), Ok(secondary)) => (primary, secondary),
            _ => (None, None),
        };
        if !selection_known {
            gaps.push(NativeHeaderGap::SelectionUnknown);
        }
        let mut secrets = Vec::new();
        if read_available && selection_known {
            match native_header_secrets_from_read(context, primary.as_deref(), secondary.as_deref())
            {
                Ok(native) if native.matches_context(context) => {
                    gaps.extend(native.gaps().iter().copied().map(NativeHeaderGap::from));
                    secrets.push(native);
                }
                _ => gaps.push(NativeHeaderGap::UnsupportedFormat),
            }
        }
        let project_layers = if context.runtime == ConfigRuntime::Codex {
            codex::observe_project_layers(
                context,
                working_directory,
                primary.as_deref(),
                read_available,
                &mut gaps,
            )
        } else {
            Vec::new()
        };
        let pending = (context.runtime == ConfigRuntime::Codex && read_available)
            .then(|| NativeHeaderPendingRead::new(context, primary, secondary));
        let mut observation = NativeHeaderObservation::new(gaps);
        observation.project_layers = project_layers;
        Self {
            secrets,
            observation,
            pending,
        }
    }
}
impl fmt::Debug for NativeHeaderInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeHeaderInputs(<redacted>)")
    }
}

/// Codex can report the restored thread's provider only after thread/resume.
/// Hold just the same pre-spawn read, never fetch another file or channel.
pub struct NativeHeaderPendingRead {
    runtime: ConfigRuntime,
    target: PathBuf,
    secondary_target: Option<PathBuf>,
    model: Option<String>,
    profile: Option<String>,
    primary: Option<Vec<u8>>,
    secondary: Option<Vec<u8>>,
}
impl fmt::Debug for NativeHeaderPendingRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeHeaderPendingRead(<redacted>)")
    }
}
impl NativeHeaderPendingRead {
    pub fn new(
        context: NativeHeaderContext<'_>,
        primary: Option<Vec<u8>>,
        secondary: Option<Vec<u8>>,
    ) -> Self {
        Self {
            runtime: context.runtime,
            target: context.target_path.into(),
            secondary_target: context.secondary_path.map(PathBuf::from),
            model: context.model.map(str::to_owned),
            profile: context.profile.map(str::to_owned),
            primary,
            secondary,
        }
    }

    pub(crate) fn resolve(
        self,
        report: &NativeModelReport,
    ) -> Result<NativeHeaderSecrets, NativeHeaderGap> {
        let provider = report
            .provider
            .as_deref()
            .filter(|provider| !provider.trim().is_empty())
            .ok_or(NativeHeaderGap::SelectionUnknown)?;
        native_header_secrets_from_read(
            NativeHeaderContext {
                runtime: self.runtime,
                target_path: &self.target,
                secondary_path: self.secondary_target.as_deref(),
                provider: Some(provider),
                model: report.model.as_deref().or(self.model.as_deref()),
                profile: self.profile.as_deref(),
            },
            self.primary.as_deref(),
            self.secondary.as_deref(),
        )
        .map_err(|_| NativeHeaderGap::UnsupportedFormat)
    }
}
