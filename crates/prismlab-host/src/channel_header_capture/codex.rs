//! Source-layer observation, not a reconstruction of Codex's effective merge.
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use super::{NativeHeaderGap as Gap, NativeHeaderLayerRead as Read, NativeHeaderProjectLayer};
use crate::agent_config::{AgentConfigError, NativeHeaderContext, read_native_header_source};

const MAX_LAYERS: usize = 64;
const MAX_LAYER_BYTES: usize = 4 * 1024 * 1024;

fn document(bytes: &[u8]) -> Result<toml::Value, Gap> {
    let text = std::str::from_utf8(bytes).map_err(|_| Gap::UnsupportedFormat)?;
    toml::from_str(text).map_err(|_| Gap::UnsupportedFormat)
}

fn markers(primary: Option<&[u8]>, read_available: bool, gaps: &mut Vec<Gap>) -> Vec<PathBuf> {
    let default = || vec![PathBuf::from(".git")];
    if !read_available {
        gaps.push(Gap::ProjectLayerUnconfirmed);
        return default();
    }
    let Some(bytes) = primary else {
        return default();
    };
    let doc = match document(bytes) {
        Ok(doc) => doc,
        Err(gap) => {
            gaps.extend([gap, Gap::ProjectLayerUnconfirmed]);
            return default();
        }
    };
    let Some(value) = doc.get("project_root_markers") else {
        return default();
    };
    let Some(values) = value.as_array().filter(|values| values.len() <= MAX_LAYERS) else {
        gaps.push(Gap::ProjectLayerUnconfirmed);
        return default();
    };
    let mut markers = Vec::new();
    for value in values {
        let Some(text) = value.as_str() else {
            gaps.push(Gap::ProjectLayerUnconfirmed);
            return default();
        };
        let path = PathBuf::from(text);
        if text.is_empty()
            || text.len() > 512
            || text.chars().any(char::is_control)
            || path.is_absolute()
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            gaps.push(Gap::ProjectLayerUnconfirmed);
            return default();
        }
        markers.push(path);
    }
    markers
}

fn root_marker(folder: &Path, marker: &Path) -> Result<bool, Gap> {
    let path = folder.join(marker);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if marker == Path::new(".git") && metadata.is_dir() => {
            match fs::symlink_metadata(path.join("HEAD")) {
                Ok(_) => Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(_) => Err(Gap::Unread),
            }
        }
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Gap::Unread),
    }
}

pub(super) fn observe_project_layers(
    context: NativeHeaderContext<'_>,
    cwd: &Path,
    primary: Option<&[u8]>,
    read_available: bool,
    gaps: &mut Vec<Gap>,
) -> Vec<NativeHeaderProjectLayer> {
    if !cwd.is_absolute()
        || cwd
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        gaps.extend([Gap::Unread, Gap::ProjectLayerUnconfirmed]);
        return Vec::new();
    }
    // Same bounded root-marker / root-to-cwd order as native_profile/readiness.
    // Markers come only from this launch's already-read native file; metadata
    // inspection never opens a linked marker or reads its target contents.
    let markers = markers(primary, read_available, gaps);
    let folders = cwd.ancestors().take(MAX_LAYERS).collect::<Vec<_>>();
    let mut root = None;
    'folders: for (distance, folder) in folders.iter().enumerate() {
        for marker in &markers {
            match root_marker(folder, marker) {
                Ok(true) => {
                    root = Some(distance);
                    break 'folders;
                }
                Ok(false) => {}
                Err(gap) => gaps.extend([gap, Gap::ProjectLayerUnconfirmed]),
            }
        }
    }
    let root = match root {
        Some(root) => root,
        None => {
            if cwd.ancestors().nth(MAX_LAYERS).is_some() {
                gaps.push(Gap::LimitExceeded);
            }
            0
        }
    };
    let mut remaining = MAX_LAYER_BYTES;
    let mut layers = Vec::new();
    for distance in (0..=root).rev() {
        let target = folders[distance].join(".codex/config.toml");
        // The native root itself was already read in this capture. Do not
        // recast that same source as a second, unconfirmed project layer.
        if same_path(&target, context.target_path) {
            continue;
        }
        let mut layer = NativeHeaderProjectLayer {
            distance_from_cwd: distance as u32,
            read: Read::NotObserved,
            gaps: Vec::new(),
        };
        if remaining == 0 {
            layer.gaps.push(Gap::LimitExceeded);
        } else {
            let scope = NativeHeaderContext {
                target_path: &target,
                ..context
            };
            match read_native_header_source(scope, &target) {
                Ok(None) => layer.read = Read::Absent,
                Ok(Some(bytes)) => {
                    layer.read = Read::Read;
                    // The audited loader denies project provider/profile keys.
                    // Without this installed process's effective-layer receipt,
                    // these source bytes cannot establish an effective header
                    // override. Keep the exact layer gap; do not merge them or
                    // promote their provider to thread/start or thread/resume.
                    layer.gaps.push(Gap::ProjectLayerUnconfirmed);
                    if bytes.len() > remaining {
                        layer.gaps.push(Gap::LimitExceeded);
                    } else if let Err(gap) = document(&bytes) {
                        layer.gaps.push(gap);
                    }
                    remaining = remaining.saturating_sub(bytes.len());
                }
                Err(error) => {
                    layer.read = Read::Unread;
                    layer.gaps.push(match error {
                        AgentConfigError::InvalidNativeConfiguration => Gap::LimitExceeded,
                        AgentConfigError::InvalidInput(_) => Gap::UnsupportedFormat,
                        _ => Gap::Unread,
                    });
                    layer.gaps.push(Gap::ProjectLayerUnconfirmed);
                }
            }
        }
        gaps.extend(layer.gaps.iter().copied());
        layers.push(layer);
    }
    layers
}

fn same_path(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}
