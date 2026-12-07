//! User-owned API channels, native edits and explicitly confirmed API checks.
//!
//! Paths and discovery environment are supplied by a trusted caller. Loading,
//! discovery and configuration never execute an Agent or send provider requests;
//! a separate explicit version probe uses bounded managed process capture.
//! Checks send provider requests only after their own preview and confirmation.
//! Channel views contain masks only. Native edits require a short-lived preview
//! and compare-and-swap.
//!
//! Mechanism reference: Magpie (MIT), commit
//! 5774c790bdd62533179b705a1dba8c19cff5d481, internal/agent/applied.go and
//! internal/edit. This is an independent implementation for PrismLab objects.

pub mod catalog;
mod channel_headers;
pub mod checks;
pub mod custom;
pub mod discovery;
mod droid;
mod dsh_yaml;
mod io;
pub mod magpie_local;
mod model;
mod native_channels;
mod native_edit;
mod native_header_secrets;
pub mod native_mcp;
pub mod native_models;
mod paired_targets;
pub(crate) mod pe_version;
pub mod provider_accounts;
pub mod resources;
mod search_path;
mod store;
pub mod update_check;
pub(crate) mod validation;

pub use catalog::*;
pub use checks::*;
pub use custom::*;
pub use discovery::*;
pub use droid::{droid_config_path, droid_project_override};
pub use io::{AclBackend, SystemAclBackend};
pub use magpie_local::{MagpieDetection, MagpieImportRequest, MagpieImportResult, detect_magpie};
pub use model::*;
pub use native_channels::{NativeChannelDraft, NativeChannelDrafts};
pub use native_header_secrets::{
    NativeHeaderCaptureGap, NativeHeaderContext, NativeHeaderSecrets,
    native_header_secrets_from_read,
};
pub use paired_targets::{codebuddy_custom_layout, paired_config_paths, paired_project_override};
pub use provider_accounts::{
    AgentModelSource, ModelSourceMode, ProviderAccount, ProviderAccountAuthKind,
    ProviderAccountStatus,
};
pub use search_path::{FreshSearchPath, fresh_search_path};
pub use store::{
    AgentConfigService, ConfigBackupCapture, ConfigRestoreItem, ConfigRestoreSummary,
    PreparedConfigRestore, PublicConfigBackup, PublicResourceBackup, prepare_local_config_restore,
};
pub use update_check::*;

use std::{error::Error, fmt};

pub(crate) fn validate_native_header_scope(
    context: NativeHeaderContext<'_>,
) -> Result<(), AgentConfigError> {
    context.validate()
}

/// The process-local header observer uses the same absolute, no-link reader as
/// native configuration management. Validate the exact scope before opening a
/// source; neither an invalid scope nor a refused path is retried elsewhere.
pub(crate) fn read_native_header_source(
    context: NativeHeaderContext<'_>,
    path: &std::path::Path,
) -> Result<Option<Vec<u8>>, AgentConfigError> {
    validate_native_header_scope(context)?;
    if !io::same_path(context.target_path, path)
        && context
            .secondary_path
            .is_none_or(|secondary| !io::same_path(secondary, path))
    {
        return Err(AgentConfigError::UnsafePath);
    }
    io::read(path)
}

/// Stable, non-sensitive failures suitable for a future HTTP error mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentConfigError {
    InvalidInput(&'static str),
    InvalidNativeConfiguration,
    UnsupportedProtocol,
    ProviderIdConflict,
    ConfigDrift(Vec<String>),
    StorageUnavailable,
    UnsafePath,
    PathOverlap,
    VersionConflict,
    PreviewExpired,
    PreviewStale,
    ConfirmationRequired,
    CommandConflict,
    ActiveChannel,
    NotFound,
    Busy,
    UnsupportedSchema,
}

impl fmt::Display for AgentConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidInput(reason) => reason,
            Self::InvalidNativeConfiguration => "原生配置损坏、类型不符或语法不受支持。",
            Self::UnsupportedProtocol => "此运行时不支持所选协议或认证方式。",
            Self::ProviderIdConflict => "原生配置已有非 Lab 管理的同名提供方或模型。",
            Self::ConfigDrift(_) => "Lab 所属字段已在外部修改，未覆盖。",
            Self::StorageUnavailable => "配置存储不可用，未确认操作完成。",
            Self::UnsafePath => "配置路径必须是无链接的可信绝对路径。",
            Self::PathOverlap => "密钥配置不能放在项目或重叠目录中。",
            Self::VersionConflict => "配置版本已变化，请重新预览。",
            Self::PreviewExpired => "预览已过期或不存在，请重新预览。",
            Self::PreviewStale => "目标文件已变化，请重新预览。",
            Self::ConfirmationRequired => "需要明确确认本机配置写入。",
            Self::CommandConflict => "此命令编号已用于其他对象或操作。",
            Self::ActiveChannel => "渠道仍在使用，请先切换、恢复或停止管理。",
            Self::NotFound => "配置对象不存在。",
            Self::Busy => "另一项 Lab 配置操作正在进行，请稍后重试。",
            Self::UnsupportedSchema => "配置文件格式版本不受支持，未修改原文件。",
        };
        f.write_str(message)
    }
}

impl Error for AgentConfigError {}

impl From<std::io::Error> for AgentConfigError {
    fn from(_: std::io::Error) -> Self {
        Self::StorageUnavailable
    }
}
