//! DSH's process-local permission plugin. The original native home, models,
//! credentials and profile remain in use. Only a fresh private overlay is added.
//! Source: deepseek-ai/deepseek-harness@fcc0ad462172522aaf5c93a7b2e01f6b9f0b0159
//! apps/cli/README.md and packages/interaction/permission-presets/src/index.ts.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

use serde_json::json;

use super::{CatalogLaunchError, ordinary_directory};

const PLUGIN: &str = include_str!("dsh_permission.mjs");
const PREFIX: &str = "dsh-permission-";

pub(super) fn paths(root: &Path) -> Result<PathBuf, CatalogLaunchError> {
    let mut nonce = [0_u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| CatalogLaunchError::PrivateStateUnavailable)?;
    let id: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(ordinary_directory(root).join(format!("{PREFIX}{id}.json")))
}

pub(super) fn plugin_path(patch: &Path) -> PathBuf {
    patch.with_extension("mjs")
}

pub(super) fn valid_path(root: &Path, patch: &Path) -> bool {
    patch.is_absolute()
        && patch.parent() == Some(ordinary_directory(root).as_path())
        && patch
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.strip_prefix(PREFIX)
                    .and_then(|name| name.strip_suffix(".json"))
                    .is_some_and(|id| {
                        id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            })
}

fn file_url(path: &Path) -> Result<String, CatalogLaunchError> {
    let path = path
        .to_str()
        .ok_or(CatalogLaunchError::InvalidLaunch)?;
    // Node's URL parser does not treat Windows verbatim filesystem paths as
    // file URLs. Convert them to their ordinary drive/UNC spelling first.
    let path = path
        .strip_prefix("\\\\?\\UNC\\")
        .map(|rest| format!("\\\\{rest}"))
        .or_else(|| path.strip_prefix("\\\\?\\").map(str::to_owned))
        .unwrap_or_else(|| path.to_owned())
        .replace('\\', "/");
    let encoded: String = path
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric()
                || matches!(byte, b'/' | b':' | b'-' | b'_' | b'.' | b'~')
            {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect();
    Ok(if encoded.starts_with("//") {
        format!("file:{encoded}")
    } else if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    })
}

fn patch_contents(patch: &Path) -> Result<String, CatalogLaunchError> {
    Ok(
        json!([{"insert":[{"id":"prismlab-permission","name":file_url(&plugin_path(patch))?}]}])
            .to_string(),
    )
}

pub(super) fn prepare(root: &Path, patch: &Path) -> Result<(), CatalogLaunchError> {
    if !valid_path(root, patch) {
        return Err(CatalogLaunchError::InvalidLaunch);
    }
    let contents = patch_contents(patch)?;
    let plugin = plugin_path(patch);
    crate::channel::write_private_launch_file(root, &plugin, PLUGIN.as_bytes())
        .map_err(|_| CatalogLaunchError::PrivateStateUnavailable)?;
    if crate::channel::write_private_launch_file(root, patch, contents.as_bytes()).is_err() {
        let _ = fs::remove_file(plugin);
        return Err(CatalogLaunchError::PrivateStateUnavailable);
    }
    Ok(())
}

fn exact_file(path: &Path, expected: &str) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() != expected.len() as u64 {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x0000_0400 != 0 {
            return false;
        }
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    file.by_ref()
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)
        .is_ok()
        && bytes == expected.as_bytes()
}

pub(super) fn prepared(root: &Path, patch: &Path) -> bool {
    valid_path(root, patch)
        && patch_contents(patch).is_ok_and(|contents| exact_file(patch, &contents))
        && exact_file(&plugin_path(patch), PLUGIN)
}

#[cfg(test)]
#[path = "../tests/catalog_launch_dsh.rs"]
mod tests;
