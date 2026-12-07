//! Explicit workspace-file reads for the chat reader. The bytes live only in
//! this response; reading a working file does not create a material revision.

use std::{
    io::Read,
    path::{Path, PathBuf},
};

use crate::material_files::{MaterialFileError, open_workspace_material};

pub const MAX_WORKSPACE_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceFileReadError {
    InvalidPath,
    Forbidden,
    NotFound,
    NotFile,
    Changed,
    Unreadable,
    TooLarge,
}

pub struct WorkspaceFileBytes {
    pub path: String,
    pub file_name: String,
    pub media_type: String,
    pub read_at_ms: u64,
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for WorkspaceFileBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceFileBytes")
            .field("byte_length", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl crate::ProjectController {
    /// Includes current and historical native configuration roots of every
    /// registered Project conversation, plus the source opener's fixed rules.
    pub fn workspace_file_read_path(&self, path: &str) -> Result<String, WorkspaceFileReadError> {
        let relative = workspace_relative(&self.registration.workspace, path)?;
        self.check_material_configuration_path(&relative)
            .map_err(|error| {
                if error == crate::CollaborationError::MaterialPathForbidden {
                    WorkspaceFileReadError::Forbidden
                } else {
                    WorkspaceFileReadError::Unreadable
                }
            })?;
        Ok(relative)
    }
}

impl From<MaterialFileError> for WorkspaceFileReadError {
    fn from(value: MaterialFileError) -> Self {
        match value {
            MaterialFileError::InvalidPath => Self::InvalidPath,
            MaterialFileError::Forbidden => Self::Forbidden,
            MaterialFileError::NotFound => Self::NotFound,
            MaterialFileError::NotFile => Self::NotFile,
            MaterialFileError::Changed => Self::Changed,
            MaterialFileError::Unreadable => Self::Unreadable,
        }
    }
}

/// Resolves an existing working file for an editor without reading its body.
/// The checked source opener retains the same protected-path, link and file
/// identity rules as the chat reader; the reader's byte limit does not apply.
pub fn resolve_workspace_file(
    workspace: &Path,
    private_state: &Path,
    path: &str,
) -> Result<PathBuf, WorkspaceFileReadError> {
    let relative = workspace_relative(workspace, path)?;
    let source = open_workspace_material(workspace, private_state, &relative)?;
    source.verify_unchanged()?;
    Ok(workspace.join(source.relative_path))
}

/// Reuse the material source's protected-path, directory, link, identity and
/// concurrent-write checks without registering or persisting a material.
pub fn read_workspace_file(
    workspace: &Path,
    private_state: &Path,
    path: &str,
) -> Result<WorkspaceFileBytes, WorkspaceFileReadError> {
    let relative = workspace_relative(workspace, path)?;
    let mut source = open_workspace_material(workspace, private_state, &relative)?;
    if source.byte_length > MAX_WORKSPACE_FILE_BYTES {
        return Err(WorkspaceFileReadError::TooLarge);
    }
    let mut bytes = Vec::with_capacity(source.byte_length as usize);
    (&mut source.file)
        .take(MAX_WORKSPACE_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| WorkspaceFileReadError::Unreadable)?;
    if bytes.len() as u64 != source.byte_length {
        return Err(WorkspaceFileReadError::Changed);
    }
    source.verify_unchanged()?;
    Ok(WorkspaceFileBytes {
        path: source.relative_path,
        file_name: source.file_name,
        media_type: source.media_type,
        read_at_ms: crate::materials::now_ms().map_err(|_| WorkspaceFileReadError::Unreadable)?,
        bytes,
    })
}

/// Absolute references must name this workspace before any source is opened.
/// The existing checked source opener validates every remaining component.
fn workspace_relative(workspace: &Path, path: &str) -> Result<String, WorkspaceFileReadError> {
    if path.is_empty() || path.chars().any(char::is_control) {
        return Err(WorkspaceFileReadError::InvalidPath);
    }
    let path = path_text(path);
    if path == "~" || path.starts_with("~/") {
        return Err(WorkspaceFileReadError::Forbidden);
    }
    let absolute = path.starts_with('/')
        || (path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && path.as_bytes().get(1..3) == Some(b":/"));
    let relative = if absolute {
        let root = path_text(
            workspace
                .to_str()
                .ok_or(WorkspaceFileReadError::InvalidPath)?,
        );
        let root = root.trim_end_matches('/');
        let prefix = path
            .get(..root.len())
            .ok_or(WorkspaceFileReadError::Forbidden)?;
        let same = if cfg!(windows) {
            prefix.eq_ignore_ascii_case(root)
        } else {
            prefix == root
        };
        if !same || path.as_bytes().get(root.len()) != Some(&b'/') {
            return Err(WorkspaceFileReadError::Forbidden);
        }
        &path[root.len() + 1..]
    } else {
        &path
    };
    let mut parts = Vec::new();
    for part in relative.split('/') {
        if part == ".." {
            return Err(WorkspaceFileReadError::Forbidden);
        }
        if part != "." && !part.is_empty() {
            parts.push(part);
        }
    }
    if parts.is_empty() {
        return Err(WorkspaceFileReadError::NotFile);
    }
    Ok(parts.join("/"))
}

fn path_text(path: &str) -> String {
    let path = path.replace('\\', "/");
    if cfg!(windows) {
        if let Some(rest) = path.strip_prefix("//?/UNC/") {
            return format!("//{rest}");
        }
        if let Some(rest) = path.strip_prefix("//?/") {
            return rest.to_owned();
        }
    }
    path
}
