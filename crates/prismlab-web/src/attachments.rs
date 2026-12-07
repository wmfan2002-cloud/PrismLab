//! Files the user attaches to a message. They are saved in the Project's
//! shared workspace under `attachments/<date>/`, where every Agent of the
//! Project can read them with its own tools, and the message names the path.
//! No runtime-specific upload protocol is involved.
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::Write,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    routing::post,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

/// The largest attachment accepted. The admission fence buffers a body
/// before entering, so it applies the same bound to this route.
pub(crate) const MAX_ATTACHMENT: usize = 25 * 1024 * 1024;
const DIRECTORY: &str = "attachments";

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/attachments", post(upload))
        .layer(DefaultBodyLimit::max(MAX_ATTACHMENT))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    name: String,
}

async fn upload(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<Upload>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    if body.is_empty() || body.len() > MAX_ATTACHMENT {
        return Err(ApiError::invalid());
    }
    let name = file_name(&query.name).ok_or_else(ApiError::invalid)?;
    tokio::task::spawn_blocking(move || {
        let workspace = manager
            .registry
            .lock()
            .map_err(|_| ApiError::storage())?
            .project(&project)?
            .workspace;
        let day = today();
        let directory = attachment_directory(&workspace, &day).map_err(|_| ApiError::storage())?;
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => {
                (stem.to_owned(), format!(".{extension}"))
            }
            _ => (name.clone(), String::new()),
        };
        // Never overwrite: an existing name gets a numbered sibling.
        for number in 1..1000 {
            let candidate = if number == 1 {
                format!("{stem}{extension}")
            } else {
                format!("{stem}-{number}{extension}")
            };
            let path = directory.path.join(&candidate);
            match directory.create_new(&candidate) {
                Ok(mut file) => {
                    let written = file.write_all(&body).and_then(|()| file.sync_all());
                    if written.is_err() {
                        drop(file);
                        let _ = fs::remove_file(&path);
                        return Err(ApiError::storage());
                    }
                    return Ok(Json(json!({
                        "path": format!("{DIRECTORY}/{day}/{candidate}"),
                        "bytes": body.len(),
                    })));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(ApiError::storage()),
            }
        }
        Err(ApiError::storage())
    })
    .await
    .map_err(|_| ApiError::storage())?
}

fn ordinary(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x0400 != 0 {
            return false;
        }
    }
    true
}

fn unsafe_path() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "attachment path is not an ordinary workspace directory",
    )
}

fn nofollow(options: &mut OpenOptions, directory: bool) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .share_mode(0x0001 | 0x0002)
            .custom_flags(0x0020_0000 | if directory { 0x0200_0000 } else { 0 });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        const NOFOLLOW: i32 = 0x20000;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        const NOFOLLOW: i32 = 0x100;
        let _ = directory;
        options.custom_flags(NOFOLLOW).mode(0o600);
    }
    #[cfg(not(any(unix, windows)))]
    let _ = (options, directory);
}

pub(crate) struct AttachmentDirectory {
    pub(crate) path: PathBuf,
    workspace: PathBuf,
    // Windows handles deny deletion/rename for the entire checked directory chain.
    guards: Vec<File>,
}

impl AttachmentDirectory {
    pub(crate) fn create_new(&self, name: &str) -> std::io::Result<File> {
        if FsPath::new(name).components().count() != 1
            || name.contains(['/', '\\', ':'])
            || !matches!(
                FsPath::new(name).components().next(),
                Some(std::path::Component::Normal(_))
            )
        {
            return Err(unsafe_path());
        }
        for directory in [&self.workspace, &self.workspace.join(DIRECTORY), &self.path] {
            let metadata = fs::symlink_metadata(directory)?;
            if !metadata.is_dir() || !ordinary(&metadata) {
                return Err(unsafe_path());
            }
        }
        if !fs::canonicalize(&self.path)?.starts_with(&self.workspace) {
            return Err(unsafe_path());
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let path = {
            use std::os::fd::AsRawFd;
            let directory = PathBuf::from(format!(
                "/proc/self/fd/{}",
                self.guards.last().ok_or_else(unsafe_path)?.as_raw_fd()
            ));
            if fs::canonicalize(&directory)? != self.path {
                return Err(unsafe_path());
            }
            directory.join(name)
        };
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let path = {
            let _ = &self.guards;
            self.path.join(name)
        };
        let mut options = OpenOptions::new();
        nofollow(&mut options, false);
        let file = options.write(true).create_new(true).open(path)?;
        let metadata = file.metadata()?;
        #[cfg(windows)]
        let links = winapi_util::file::information(&file)?.number_of_links();
        #[cfg(unix)]
        let links = {
            use std::os::unix::fs::MetadataExt;
            metadata.nlink()
        };
        #[cfg(not(any(unix, windows)))]
        let links = 1;
        if !metadata.is_file() || !ordinary(&metadata) || links != 1 {
            return Err(unsafe_path());
        }
        Ok(file)
    }
}

/// Create only checked immediate children; never traverse an existing link or junction.
pub(crate) fn attachment_directory(
    workspace: &FsPath,
    day: &str,
) -> std::io::Result<AttachmentDirectory> {
    if day.is_empty()
        || !day
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'-')
    {
        return Err(unsafe_path());
    }
    let workspace = fs::canonicalize(workspace)?;
    let mut guards = Vec::new();
    let mut path = workspace.clone();
    for component in [None, Some(DIRECTORY), Some(day)] {
        if let Some(component) = component {
            path.push(component);
        }
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && ordinary(&metadata) => {}
            Ok(_) => return Err(unsafe_path()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && component.is_some() => {
                match fs::create_dir(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
                let metadata = fs::symlink_metadata(&path)?;
                if !metadata.is_dir() || !ordinary(&metadata) {
                    return Err(unsafe_path());
                }
            }
            Err(error) => return Err(error),
        }
        let mut options = OpenOptions::new();
        nofollow(&mut options, true);
        let handle = options.read(true).open(&path)?;
        let metadata = handle.metadata()?;
        if !metadata.is_dir() || !ordinary(&metadata) {
            return Err(unsafe_path());
        }
        guards.push(handle);
    }
    let path = fs::canonicalize(path)?;
    if !path.starts_with(&workspace) {
        return Err(unsafe_path());
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        let anchor = format!(
            "/proc/self/fd/{}",
            guards.last().ok_or_else(unsafe_path)?.as_raw_fd()
        );
        if fs::canonicalize(anchor)? != path {
            return Err(unsafe_path());
        }
    }
    Ok(AttachmentDirectory {
        path,
        workspace,
        guards,
    })
}

/// The last component of what the browser called the file, kept readable:
/// no separators, control characters, reserved Windows characters or
/// leading dots; at most 120 characters. `None` when nothing is left.
fn file_name(raw: &str) -> Option<String> {
    let last = FsPath::new(raw.trim())
        .file_name()?
        .to_string_lossy()
        .rsplit(['/', '\\'])
        .next()?
        .to_owned();
    let cleaned: String = last
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    let cleaned: String = cleaned
        .chars()
        .rev()
        .take(120)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let stem = cleaned
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    (!cleaned.is_empty() && !reserved).then_some(cleaned)
}

/// The local calendar day is not known without a time zone library; UTC
/// keeps the folder name stable and sortable.
fn today() -> String {
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() / 86_400)
        .unwrap_or(0) as i64;
    // Howard Hinnant's days-to-civil conversion.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod path_tests {
    use super::*;

    fn scratch() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "prismlab-attachment-path-{}",
            prismlab_collaboration::fresh_id("test-").unwrap()
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    #[cfg(unix)]
    fn link_directory(source: &FsPath, destination: &FsPath) {
        std::os::unix::fs::symlink(source, destination).unwrap();
    }

    #[cfg(windows)]
    fn link_directory(source: &FsPath, destination: &FsPath) {
        use std::os::windows::process::CommandExt;
        let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let status = std::process::Command::new(powershell)
            .args(["-NoProfile", "-NonInteractive", "-Command", "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:PRISMLAB_TEST_LINK -Target $env:PRISMLAB_TEST_TARGET | Out-Null"])
            .env("PRISMLAB_TEST_LINK", destination).env("PRISMLAB_TEST_TARGET", source)
            .creation_flags(0x0800_0000).status().unwrap();
        assert!(status.success());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn upload_and_screenshot_refuse_links_before_creating_day_directory() {
        let root = scratch();
        let workspace = root.join("workspace");
        let outside = root.join("outside");
        fs::create_dir(&workspace).unwrap();
        fs::create_dir(&outside).unwrap();
        let link = workspace.join("attachments");
        link_directory(&outside, &link);
        assert!(attachment_directory(&workspace, "2026-12-06").is_err());
        assert!(crate::browser::hub::save_png_attachment(&workspace, None, b"png").is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        #[cfg(windows)]
        fs::remove_dir(&link).unwrap();
        #[cfg(unix)]
        fs::remove_file(&link).unwrap();
        fs::create_dir(&link).unwrap();
        let day = link.join("2026-12-06");
        link_directory(&outside, &day);
        assert!(attachment_directory(&workspace, "2026-12-06").is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        #[cfg(windows)]
        fs::remove_dir(&day).unwrap();
        #[cfg(unix)]
        fs::remove_file(&day).unwrap();
        fs::remove_dir(link).unwrap();
        fs::remove_dir(workspace).unwrap();
        fs::remove_dir(outside).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn new_attachments_are_single_link_and_never_overwrite_existing_files() {
        let root = scratch();
        let directory = attachment_directory(&root, "2026-12-06").unwrap();
        let mut file = directory.create_new("note.txt").unwrap();
        file.write_all(b"saved").unwrap();
        drop(file);
        assert_eq!(
            directory.create_new("note.txt").unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert!(directory.create_new("../escape.txt").is_err());
        assert_eq!(fs::read(directory.path.join("note.txt")).unwrap(), b"saved");
        let path = directory.path.clone();
        drop(directory);
        fs::remove_file(path.join("note.txt")).unwrap();
        fs::remove_dir(path).unwrap();
        fs::remove_dir(root.join("attachments")).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
