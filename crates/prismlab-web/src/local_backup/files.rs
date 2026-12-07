//! Fixed-path, no-link I/O used by the local backup and offline transaction.

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use prismlab_host::agent_config::{AclBackend, SystemAclBackend};
use ring::digest;
use serde::{Serialize, de::DeserializeOwned};

use super::{failure, stale, storage};
use crate::error::ApiError;

pub(super) fn linked(metadata: &Metadata) -> bool {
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

pub(super) fn same_path(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        fn text(path: &Path) -> String {
            path.to_string_lossy()
                .replace('/', "\\")
                .trim_start_matches(r"\\?\")
                .to_lowercase()
        }
        text(left) == text(right)
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

pub(super) fn checked_path(path: &Path) -> Result<PathBuf, ApiError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(failure(
            "backup_unsafe_path",
            "备份及恢复路径需为无链接的本机绝对路径。",
        ));
    }
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if linked(&metadata) => {
                return Err(failure(
                    "backup_unsafe_path",
                    "备份及恢复路径含链接或重解析点，未继续操作。",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(storage()),
        }
    }
    let mut suffix = vec![];
    let mut ancestor = path;
    while !ancestor.exists() {
        suffix.push(ancestor.file_name().ok_or_else(storage)?.to_owned());
        ancestor = ancestor.parent().ok_or_else(storage)?;
    }
    let mut resolved = fs::canonicalize(ancestor).map_err(|_| storage())?;
    for name in suffix.into_iter().rev() {
        resolved.push(name);
    }
    Ok(resolved)
}

pub(super) fn directory(path: &Path) -> Result<bool, ApiError> {
    checked_path(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !linked(&metadata) => Ok(true),
        Ok(_) => Err(storage()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(storage()),
    }
}

pub(super) fn ensure_directory(path: &Path) -> Result<(), ApiError> {
    checked_path(path)?;
    fs::create_dir_all(path).map_err(|_| storage())?;
    if !directory(path)? {
        return Err(storage());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|_| storage())?;
    }
    Ok(())
}

pub(super) fn ensure_private_root(path: &Path) -> Result<(), ApiError> {
    ensure_directory(path)?;
    SystemAclBackend
        .secure_private_directory(path)
        .map_err(|_| storage())
}

fn options() -> OpenOptions {
    #[allow(unused_mut)]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0x1 | 0x2).custom_flags(0x0020_0000);
    }
    options
}

pub(super) fn check_file(file: &File) -> Result<(), ApiError> {
    let metadata = file.metadata().map_err(|_| storage())?;
    if !metadata.is_file() || linked(&metadata) {
        return Err(storage());
    }
    #[cfg(windows)]
    let links = winapi_util::file::information(file)
        .map_err(|_| storage())?
        .number_of_links();
    #[cfg(unix)]
    let links = {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink()
    };
    #[cfg(not(any(windows, unix)))]
    let links = 1;
    if links != 1 {
        return Err(failure(
            "backup_unsafe_path",
            "备份及恢复文件不能使用硬链接。",
        ));
    }
    Ok(())
}

pub(super) fn existing(path: &Path) -> Result<Option<File>, ApiError> {
    checked_path(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() || linked(&metadata) => return Err(storage()),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(storage()),
    }
    let file = options().read(true).open(path).map_err(|_| storage())?;
    check_file(&file)?;
    Ok(Some(file))
}

#[derive(Debug)]
pub(crate) struct OwnerLock(File);

impl Drop for OwnerLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(super) fn owner(path: &Path) -> Result<OwnerLock, ApiError> {
    checked_path(path)?;
    if let Some(file) = existing(path)?
        && file.metadata().map_err(|_| storage())?.len() != 0
    {
        return Err(storage());
    }
    let file = options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| storage())?;
    check_file(&file)?;
    match file.try_lock() {
        Ok(()) => Ok(OwnerLock(file)),
        Err(fs::TryLockError::WouldBlock) => Err(failure(
            "backup_owner_active",
            "此数据仍由 Lab 服务或另一项恢复操作使用。请正常退出对应服务后再恢复。",
        )),
        Err(_) => Err(storage()),
    }
}

pub(super) fn read(path: &Path, maximum: usize) -> Result<Option<Vec<u8>>, ApiError> {
    let Some(mut file) = existing(path)? else {
        return Ok(None);
    };
    let metadata = file.metadata().map_err(|_| storage())?;
    if metadata.len() > maximum as u64 {
        return Err(failure(
            "backup_capacity",
            "所选 Lab 数据超过本机备份容量，请减少范围后重新预览。",
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    (&mut file)
        .take(maximum as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| storage())?;
    let after = file.metadata().map_err(|_| storage())?;
    if bytes.len() as u64 != metadata.len()
        || after.len() != metadata.len()
        || after.modified().ok() != metadata.modified().ok()
    {
        return Err(stale());
    }
    let Some(current) = existing(path)? else {
        return Err(stale());
    };
    let current = current.metadata().map_err(|_| storage())?;
    if current.len() != after.len() || current.modified().ok() != after.modified().ok() {
        return Err(stale());
    }
    Ok(Some(bytes))
}

pub(super) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, ApiError> {
    read(path, super::MAX_DOCUMENT_BYTES)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| storage()))
        .transpose()
}

pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), ApiError> {
    ensure_directory(path.parent().ok_or_else(storage)?)?;
    if existing(path)?.is_some() {
        return Err(stale());
    }
    let mut file = options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| storage())?;
    check_file(&file)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|_| storage())
}

pub(super) fn write_json_new(path: &Path, value: &impl Serialize) -> Result<(), ApiError> {
    write_new(path, &json_bytes(value)?)
}

fn json_bytes(value: &impl Serialize) -> Result<Vec<u8>, ApiError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| storage())?;
    if bytes.len() > super::MAX_DOCUMENT_BYTES {
        return Err(failure(
            "backup_capacity",
            "本机备份清单或恢复回执超过 16 MiB 上限，请减少范围后重新预览。",
        ));
    }
    Ok(bytes)
}

/// Digests are used once for bundle integrity and once at each actual restore
/// conflict boundary. They are not routine source-read verification.
pub(super) fn digest_bytes(bytes: &[u8]) -> String {
    digest::digest(&digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn digest_file(path: &Path) -> Result<Option<String>, ApiError> {
    let Some(mut file) = existing(path)? else {
        return Ok(None);
    };
    let mut context = digest::Context::new(&digest::SHA256);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|_| storage())?;
        if count == 0 {
            break;
        }
        context.update(&buffer[..count]);
    }
    Ok(Some(
        context
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    ))
}

pub(super) fn replace_json(path: &Path, value: &impl Serialize) -> Result<(), ApiError> {
    // The lifecycle helper retains the current private parent and replaces
    // only this exact checked file; it never constructs a shell command.
    checked_path(path)?;
    json_bytes(value)?;
    crate::service::atomic_json(path, value)
}
