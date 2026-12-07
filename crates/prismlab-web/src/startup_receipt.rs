//! One failed launch's bounded, non-secret receipt. The launcher names the
//! ready file; this sibling never replaces a ready file or service record.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

use prismlab_web::{Config, StartupError};
use serde::Serialize;

const MAX_RECEIPT_BYTES: usize = 16 * 1024;
const SUFFIX: &str = ".startup-error.json";

#[derive(Serialize)]
struct Receipt<'a> {
    schema_version: u32,
    ready_file: &'a Path,
    workspace: &'a Path,
    project_id: &'a str,
    error: Failure,
}

#[derive(Serialize)]
struct Failure {
    code: &'static str,
    message: String,
}

/// Only StartupError's fixed diagnostics are serialized, never stderr, argv,
/// launch links, Agent output or provider configuration.
fn failure(error: StartupError) -> Failure {
    use StartupError as E;
    let code = match error {
        E::InvalidArguments => "invalid_arguments",
        E::InvalidWebDirectory => "invalid_web_directory",
        E::WebDirectoryOverlapsPrivateState => "web_directory_overlaps_private_state",
        E::InvalidReadyFile => "invalid_ready_file",
        E::ReadyFileExists => "ready_file_exists",
        E::ReadyFileWrite => "ready_file_write_failed",
        E::RandomUnavailable => "random_unavailable",
        E::Listen => "listen_failed",
        E::Serve => "serve_failed",
        E::ShutdownSignal => "shutdown_signal_failed",
        E::NativeShutdown => "native_shutdown_unconfirmed",
        E::Workspace(_) => "workspace_error",
        E::Storage(_) => "storage_error",
        E::ProjectRegistration { code, message } => {
            return Failure {
                code,
                message: message.into(),
            };
        }
    };
    Failure {
        code,
        message: error.to_string(),
    }
}

fn invalid_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "unsupported startup receipt path",
    )
}

fn ordinary_absolute(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
}

fn linked(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Check each existing ancestor instead of following a linked parent into a
/// different directory. No directory is created on this diagnostic path.
fn ordinary_directory(path: &Path) -> io::Result<PathBuf> {
    if !ordinary_absolute(path) {
        return Err(invalid_path());
    }
    let ancestors = path.ancestors().collect::<Vec<_>>();
    for directory in ancestors.into_iter().rev() {
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || linked(&metadata) {
            return Err(invalid_path());
        }
    }
    fs::canonicalize(path)
}

fn destination(config: &Config, ready: &Path) -> io::Result<PathBuf> {
    if !ordinary_absolute(ready) || !ordinary_absolute(&config.workspace) {
        return Err(invalid_path());
    }
    let private = ordinary_directory(&config.private_state)?;
    let parent = ordinary_directory(ready.parent().ok_or_else(invalid_path)?)?;
    if !parent.starts_with(&private) {
        return Err(invalid_path());
    }
    let name = ready.file_name().ok_or_else(invalid_path)?;
    // In particular, a Windows alternate data stream is not a receipt file.
    if name.to_str().is_none_or(|name| name.contains(':')) {
        return Err(invalid_path());
    }
    match fs::symlink_metadata(ready) {
        Ok(metadata) if linked(&metadata) || !metadata.is_file() => return Err(invalid_path()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file_name = name.to_os_string();
    file_name.push(SUFFIX);
    Ok(parent.join(file_name))
}

/// A missing explicit --ready-file means the CLI has no authorized receipt
/// destination. Failure to save a receipt never replaces the original error.
pub(super) fn write(config: &Config, error: StartupError) -> io::Result<Option<PathBuf>> {
    let Some(ready) = config.ready_file.as_deref() else {
        return Ok(None);
    };
    let path = destination(config, ready)?;
    let bytes = serde_json::to_vec(&Receipt {
        schema_version: 1,
        ready_file: ready,
        workspace: &config.workspace,
        project_id: config.project.as_str(),
        error: failure(error),
    })
    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid startup receipt"))?;
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "startup receipt too large",
        ));
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Windows inherits the selected private directory's ACL. create_new
    // refuses any existing file, including a link or another launch's data.
    let mut file = options.open(&path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(Some(path))
}

#[cfg(test)]
#[path = "tests/startup_receipt.rs"]
mod tests;
