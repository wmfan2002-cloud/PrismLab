//! Native drag-and-drop bridge for the local Tauri workbench page.
//!
//! - React pushes drop context via `desktop_set_drop_context` (zero JS eval on drop).
//! - Single directory drop -> canonicalize and emit `desktop:drop-folder`.
//! - File drops (max 8 files, <= 25 MiB each, symlinks & Windows reparse points rejected) ->
//!   worker thread classifies workspace files into relative paths, uploads external files
//!   via authenticated backend API, and emits `desktop:drop-files`.

use std::{
    fmt, fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tauri::{DragDropEvent, Emitter, WebviewWindow};

use crate::{
    config::valid_id,
    connection::{Connection, is_symlink_or_reparse, open_regular_file_nofollow},
};

const MAX_DROP_PATHS: usize = 8;
const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_CONCURRENT_DROPS: usize = 2;
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DropContext {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub can_attach_files: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DropFileError {
    pub name: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DropFilesPayload {
    pub workspace_files: Vec<String>,
    pub uploaded: Vec<String>,
    pub errors: Vec<DropFileError>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DropHoverPayload {
    active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DropFolderPayload {
    path: String,
}

struct WorkerSlot {
    counter: Arc<AtomicUsize>,
}

impl WorkerSlot {
    fn try_acquire(counter: &Arc<AtomicUsize>) -> Option<Self> {
        let mut current = counter.load(Ordering::SeqCst);
        loop {
            if current >= MAX_CONCURRENT_DROPS {
                return None;
            }
            match counter.compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => {
                    return Some(Self {
                        counter: Arc::clone(counter),
                    });
                }
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct DragDropHandler {
    generation: Arc<AtomicU64>,
    connection: Arc<Mutex<Option<Connection>>>,
    exiting: Arc<AtomicBool>,
    context: Arc<Mutex<Option<DropContext>>>,
    active_workers: Arc<AtomicUsize>,
}

impl fmt::Debug for DragDropHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DragDropHandler")
            .field(
                "active_workers",
                &self.active_workers.load(Ordering::SeqCst),
            )
            .finish_non_exhaustive()
    }
}

impl DragDropHandler {
    pub fn new(
        generation: Arc<AtomicU64>,
        connection: Arc<Mutex<Option<Connection>>>,
        exiting: Arc<AtomicBool>,
    ) -> Self {
        Self {
            generation,
            connection,
            exiting,
            context: Arc::new(Mutex::new(None)),
            active_workers: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn set_context(&self, context: Option<DropContext>) {
        if let Ok(mut guard) = self.context.lock() {
            *guard = context;
        }
    }

    pub fn handle(&self, window: &WebviewWindow, event: &DragDropEvent) {
        let captured = self.generation.load(Ordering::SeqCst);
        if !is_verified(
            window,
            &self.connection,
            &self.exiting,
            &self.generation,
            captured,
        ) {
            return;
        }

        match event {
            DragDropEvent::Enter { paths, .. } => {
                if paths.is_empty() {
                    return;
                }
                let is_single_folder = paths.len() == 1
                    && fs::symlink_metadata(&paths[0])
                        .is_ok_and(|meta| !is_symlink_or_reparse(&meta) && meta.is_dir());
                let (kind, count) = if is_single_folder {
                    ("folder", 1usize)
                } else {
                    ("files", paths.len().min(MAX_DROP_PATHS))
                };
                let _ = window.emit(
                    "desktop:drop-hover",
                    DropHoverPayload {
                        active: true,
                        kind: Some(kind),
                        count: Some(count),
                    },
                );
            }
            DragDropEvent::Leave => {
                let _ = window.emit(
                    "desktop:drop-hover",
                    DropHoverPayload {
                        active: false,
                        kind: None,
                        count: None,
                    },
                );
            }
            DragDropEvent::Drop { paths, .. } => {
                let _ = window.emit(
                    "desktop:drop-hover",
                    DropHoverPayload {
                        active: false,
                        kind: None,
                        count: None,
                    },
                );
                if paths.is_empty() {
                    return;
                }
                let Some(slot) = WorkerSlot::try_acquire(&self.active_workers) else {
                    let busy = DropFilesPayload {
                        errors: vec![DropFileError {
                            name: String::new(),
                            message: "上一个拖放操作仍在处理中，请稍后再试。".to_owned(),
                        }],
                        ..DropFilesPayload::default()
                    };
                    let _ = window.emit("desktop:drop-files", busy);
                    return;
                };

                let worker_window = window.clone();
                let worker_paths = paths.clone();
                let worker_generation = self.generation.clone();
                let worker_exiting = self.exiting.clone();
                let worker_connection = self.connection.clone();
                let worker_context = self.context.lock().ok().and_then(|guard| guard.clone());
                thread::spawn(move || {
                    let _slot = slot;
                    process_drop(
                        worker_window,
                        worker_paths,
                        worker_generation,
                        captured,
                        worker_exiting,
                        worker_connection,
                        worker_context,
                    );
                });
            }
            DragDropEvent::Over { .. } => {}
            _ => {}
        }
    }
}

fn process_drop(
    window: WebviewWindow,
    paths: Vec<PathBuf>,
    generation: Arc<AtomicU64>,
    captured: u64,
    exiting: Arc<AtomicBool>,
    connection: Arc<Mutex<Option<Connection>>>,
    context: Option<DropContext>,
) {
    let still_valid = || is_verified(&window, &connection, &exiting, &generation, captured);
    if !still_valid() {
        return;
    }

    if paths.len() == 1 {
        let path = &paths[0];
        let name = display_name(path);
        match fs::symlink_metadata(path) {
            Ok(meta) if is_symlink_or_reparse(&meta) => {
                let payload = DropFilesPayload {
                    errors: vec![DropFileError {
                        name,
                        message: "不支持拖入符号链接。".to_owned(),
                    }],
                    ..DropFilesPayload::default()
                };
                if still_valid() {
                    let _ = window.emit("desktop:drop-files", payload);
                }
                return;
            }
            Ok(meta) if meta.is_dir() => {
                let canonical = fs::canonicalize(path)
                    .ok()
                    .and_then(|p| display_canonical(&p));
                if !still_valid() {
                    return;
                }
                if let Some(canonical_path) = canonical {
                    let _ = window.emit(
                        "desktop:drop-folder",
                        DropFolderPayload {
                            path: canonical_path,
                        },
                    );
                } else {
                    let payload = DropFilesPayload {
                        errors: vec![DropFileError {
                            name,
                            message: "无法解析文件夹路径。".to_owned(),
                        }],
                        ..DropFilesPayload::default()
                    };
                    let _ = window.emit("desktop:drop-files", payload);
                }
                return;
            }
            _ => {}
        }
    }

    let mut result = DropFilesPayload::default();
    if paths.len() > MAX_DROP_PATHS {
        result.errors.push(DropFileError {
            name: String::new(),
            message: format!(
                "一次最多拖入 {MAX_DROP_PATHS} 个文件，已忽略其余 {} 个。",
                paths.len() - MAX_DROP_PATHS
            ),
        });
    }

    let Some(context) = context.filter(|ctx| ctx.can_attach_files) else {
        result.errors.push(DropFileError {
            name: String::new(),
            message: "当前页面暂不支持直接拖入文件，请先进入项目对话。".to_owned(),
        });
        if still_valid() {
            let _ = window.emit("desktop:drop-files", result);
        }
        return;
    };

    let canonical_workspace = context
        .workspace
        .as_deref()
        .filter(|value| !value.is_empty())
        .and_then(|value| fs::canonicalize(value).ok());
    let project_id = context
        .project_id
        .as_deref()
        .filter(|id| valid_id(id, 128))
        .map(ToOwned::to_owned);
    let conn = connection.lock().ok().and_then(|guard| guard.clone());

    for path in paths.into_iter().take(MAX_DROP_PATHS) {
        if !still_valid() {
            return;
        }
        let name = display_name(&path);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => {
                result.errors.push(DropFileError {
                    name,
                    message: "无法读取文件信息。".to_owned(),
                });
                continue;
            }
        };
        if is_symlink_or_reparse(&meta) {
            result.errors.push(DropFileError {
                name,
                message: "不支持拖入符号链接。".to_owned(),
            });
            continue;
        }
        if meta.is_dir() {
            result.errors.push(DropFileError {
                name,
                message: "同时拖入多项时仅支持文件；打开工作区请单独拖入一个文件夹。".to_owned(),
            });
            continue;
        }
        if !meta.is_file() {
            result.errors.push(DropFileError {
                name,
                message: "仅支持常规文件。".to_owned(),
            });
            continue;
        }
        if meta.len() > MAX_FILE_BYTES {
            result.errors.push(DropFileError {
                name,
                message: "文件超过 25 MiB 大小限制。".to_owned(),
            });
            continue;
        }

        let Ok(canon_file) = fs::canonicalize(&path) else {
            result.errors.push(DropFileError {
                name,
                message: "无法解析文件路径。".to_owned(),
            });
            continue;
        };

        if let Some(workspace_root) = canonical_workspace.as_deref()
            && let Some(relative) = workspace_relative_path(&canon_file, workspace_root)
        {
            result.workspace_files.push(relative);
            continue;
        }

        if meta.len() == 0 {
            result.errors.push(DropFileError {
                name,
                message: "不支持上传空文件。".to_owned(),
            });
            continue;
        }
        let mut bytes = Vec::new();
        let read_ok = open_regular_file_nofollow(&canon_file)
            .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes))
            .is_ok();
        if !read_ok {
            result.errors.push(DropFileError {
                name,
                message: "无法读取文件内容。".to_owned(),
            });
            continue;
        }
        if bytes.is_empty() {
            result.errors.push(DropFileError {
                name,
                message: "不支持上传空文件。".to_owned(),
            });
            continue;
        }
        if bytes.len() as u64 > MAX_FILE_BYTES {
            result.errors.push(DropFileError {
                name,
                message: "文件超过 25 MiB 大小限制。".to_owned(),
            });
            continue;
        }

        let (Some(project_id), Some(conn)) = (project_id.as_deref(), conn.as_ref()) else {
            result.errors.push(DropFileError {
                name,
                message: "本地服务或当前 Project 尚未就绪，无法上传附件。".to_owned(),
            });
            continue;
        };

        let upload_name = if name.is_empty() {
            "attachment".to_owned()
        } else {
            name.clone()
        };
        match conn.upload_attachment(project_id, &upload_name, &bytes, UPLOAD_TIMEOUT) {
            Ok(uploaded_path) => result.uploaded.push(uploaded_path),
            Err(message) => result.errors.push(DropFileError { name, message }),
        }
    }

    if still_valid() {
        let _ = window.emit("desktop:drop-files", result);
    }
}

fn is_verified(
    window: &WebviewWindow,
    connection: &Arc<Mutex<Option<Connection>>>,
    exiting: &AtomicBool,
    generation: &AtomicU64,
    captured: u64,
) -> bool {
    !exiting.load(Ordering::SeqCst)
        && generation.load(Ordering::SeqCst) == captured
        && window.label() == "main"
        && window
            .url()
            .is_ok_and(|url| crate::is_local_tauri_url(&url))
        && connection.lock().is_ok_and(|conn| conn.is_some())
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn display_canonical(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    #[cfg(windows)]
    let clean = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(raw).to_owned()
    };
    #[cfg(not(windows))]
    let clean = raw.to_owned();
    Some(clean)
}

fn workspace_relative_path(canon_file: &Path, canon_workspace: &Path) -> Option<String> {
    if let Ok(rel) = canon_file.strip_prefix(canon_workspace) {
        return format_relative_components(rel.components());
    }

    #[cfg(windows)]
    {
        let file_parts: Vec<Component<'_>> = canon_file.components().collect();
        let ws_parts: Vec<Component<'_>> = canon_workspace.components().collect();
        if file_parts.len() <= ws_parts.len() {
            return None;
        }
        for (file_comp, ws_comp) in file_parts.iter().zip(ws_parts.iter()) {
            match (file_comp, ws_comp) {
                (Component::Prefix(left), Component::Prefix(right)) => {
                    let left = left.as_os_str().to_str()?.to_ascii_lowercase();
                    let right = right.as_os_str().to_str()?.to_ascii_lowercase();
                    if left != right {
                        return None;
                    }
                }
                (Component::RootDir, Component::RootDir) => {}
                (Component::Normal(left), Component::Normal(right)) => {
                    let left = left.to_str()?.to_lowercase();
                    let right = right.to_str()?.to_lowercase();
                    if left != right {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        format_relative_components(file_parts[ws_parts.len()..].iter().copied())
    }

    #[cfg(not(windows))]
    {
        None
    }
}

fn format_relative_components<'a>(
    components: impl IntoIterator<Item = Component<'a>>,
) -> Option<String> {
    let mut parts = Vec::new();
    for component in components {
        match component {
            Component::Normal(segment) => {
                let text = segment.to_str()?;
                if text.is_empty() {
                    return None;
                }
                parts.push(text);
            }
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
