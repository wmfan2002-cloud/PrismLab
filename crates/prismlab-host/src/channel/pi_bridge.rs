//! Per-launch Pi MCP registration. The caller owns the private directory and
//! supplies every path; this module never looks up a user or project directory.
//!
//! The bridge reads its URL and capability token from the process environment,
//! as in the Claude/Codex launch path. Only environment references are written
//! to the extension, never their values. Pi resolves those references when its
//! stdio MCP transport starts the bridge.

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use serde_json::{Value, json};

use crate::NativeProfileError;

const MAX_MCP_BYTES: u64 = 4 * 1024 * 1024;

/// Produces a small JavaScript/TypeScript extension without filesystem I/O.
///
/// The trusted launch resolver validates the actual bridge executable and puts
/// `PRISMLAB_BRIDGE_URL` and `PRISMLAB_BRIDGE_TOKEN` in the Agent environment.
/// The extension has no import dependency on a particular Pi package name.
pub fn pi_bridge_extension(bridge_executable: &Path) -> Result<String, NativeProfileError> {
    absolute(bridge_executable)?;
    let command = bridge_executable
        .to_str()
        .filter(|text| !text.chars().any(char::is_control))
        .ok_or(NativeProfileError::InvalidBridge)?;
    let config = json!({
        "command": command,
        "args": [],
        "env": {
            "PRISMLAB_BRIDGE_URL": "${PRISMLAB_BRIDGE_URL}",
            "PRISMLAB_BRIDGE_TOKEN": "${PRISMLAB_BRIDGE_TOKEN}"
        },
        "exposure": "direct",
        "description": "PrismLab collaboration tools for this Lab session"
    });
    Ok(format!(
        "export default function (pi) {{\n  pi.registerMcpServer(\"prismlab\", {config});\n}}\n"
    ))
}

/// Creates a fresh extension inside an existing, caller-owned private root.
///
/// Existing files are never replaced, including files from a previous launch.
/// Both the root and destination parent must already exist and must not use
/// links/reparse points. Windows files inherit the caller-established root ACL;
/// on Unix the new file is additionally created with mode 0600.
pub fn write_pi_bridge_extension(
    private_root: &Path,
    extension_path: &Path,
    bridge_executable: &Path,
) -> Result<(), NativeProfileError> {
    let text = pi_bridge_extension(bridge_executable)?;
    write_private_launch_file(private_root, extension_path, text.as_bytes())
}

/// Shared creation rules for generated per-launch adapters. No existing file
/// is replaced, and every ancestor stays within the caller's private root.
pub(crate) fn write_private_launch_file(
    private_root: &Path,
    extension_path: &Path,
    contents: &[u8],
) -> Result<(), NativeProfileError> {
    absolute(private_root)?;
    absolute(extension_path)?;
    check_ancestors(private_root)?;
    let root = fs::canonicalize(private_root)?;
    if !root.is_dir() {
        return Err(NativeProfileError::NotDirectory);
    }
    check_ancestors(extension_path)?;
    let parent = fs::canonicalize(
        extension_path
            .parent()
            .ok_or(NativeProfileError::InvalidBridge)?,
    )?;
    if !parent.is_dir() {
        return Err(NativeProfileError::NotDirectory);
    }
    if !parent.starts_with(&root) {
        return Err(NativeProfileError::PathOverlap);
    }
    let mut file = options()
        .write(true)
        .create_new(true)
        .open(extension_path)?;
    let result = (|| {
        check_file(&file)?;
        file.write_all(contents)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if result.is_err() {
        // create_new succeeded above, so this is this call's own partial file.
        let _ = fs::remove_file(extension_path);
    }
    result
}

/// Rejects the reserved `prismlab` name in each explicitly supplied mcp.json.
///
/// Pass both the chosen user-level and project-level paths when the runtime may
/// read both. Missing files are allowed. A definition blocks even when disabled
/// or malformed: Pi configuration takes precedence over extension registration.
/// Reads are bounded and reject links, reparse points and hard-linked files.
pub fn check_pi_bridge_conflicts(mcp_paths: &[PathBuf]) -> Result<(), NativeProfileError> {
    for path in mcp_paths {
        absolute(path)?;
        let Some(value) = read_mcp(path)? else {
            continue;
        };
        if let Some(servers) = value.get("mcpServers") {
            let servers = servers
                .as_object()
                .ok_or(NativeProfileError::InvalidConfiguration)?;
            if servers.contains_key("prismlab") {
                return Err(NativeProfileError::BridgeNameConflict);
            }
        }
    }
    Ok(())
}

fn absolute(path: &Path) -> Result<(), NativeProfileError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(NativeProfileError::AbsolutePathRequired);
    }
    Ok(())
}

fn linked(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0000_0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn check_ancestors(path: &Path) -> Result<(), NativeProfileError> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if linked(&metadata) => return Err(NativeProfileError::LinkedPath),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => {
                return Err(NativeProfileError::NotDirectory);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the leaf itself and deny replacement while validating/reading it.
        options.share_mode(0x0000_0001).custom_flags(0x0020_0000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

fn check_file(file: &File) -> Result<(), NativeProfileError> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || linked(&metadata) {
        return Err(NativeProfileError::LinkedPath);
    }
    #[cfg(windows)]
    let links = winapi_util::file::information(file)?.number_of_links();
    #[cfg(unix)]
    let links = {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink()
    };
    #[cfg(any(windows, unix))]
    if links != 1 {
        return Err(NativeProfileError::LinkedPath);
    }
    Ok(())
}

fn read_mcp(path: &Path) -> Result<Option<Value>, NativeProfileError> {
    let Some(bytes) = read_private_launch_file(path, MAX_MCP_BYTES)? else {
        return Ok(None);
    };
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| NativeProfileError::InvalidConfiguration)?;
    if !value.is_object() {
        return Err(NativeProfileError::InvalidConfiguration);
    }
    Ok(Some(value))
}

/// Bounded reading with the same link/ACL assumptions as generated files.
pub(crate) fn read_private_launch_file(
    path: &Path,
    limit: u64,
) -> Result<Option<Vec<u8>>, NativeProfileError> {
    check_ancestors(path)?;
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(metadata) if !metadata.is_file() || linked(&metadata) => {
            return Err(NativeProfileError::LinkedPath);
        }
        Ok(_) => {}
    }
    let file = options().read(true).open(path)?;
    check_file(&file)?;
    if file.metadata()?.len() > limit {
        return Err(NativeProfileError::ConfigurationTooLarge);
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(NativeProfileError::ConfigurationTooLarge);
    }
    Ok(Some(bytes))
}
