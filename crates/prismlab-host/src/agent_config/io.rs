//! Bounded file I/O for trusted, explicitly supplied configuration paths.
//!
//! No home lookup or Agent execution occurs here. Windows ACL changes use a
//! fixed system PowerShell script, with paths supplied only via environment.

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use super::{AgentConfigError, AgentConfigPaths};

const MAX_BYTES: u64 = 4 * 1024 * 1024;
const LOCK_FILE: &str = ".agent-config.lock";

/// Narrow security boundary for caller-injected configuration storage.
///
/// Directory setup also normalizes recognized legacy Lab entries. File copies
/// preserve owner, group and DACL. Windows copies across different parent
/// directories freeze inherited ACEs into a protected copy so the destination
/// parent cannot widen permissions; same-parent copies preserve the original
/// protection flag and exact descriptor. A failed verification is an error.
pub trait AclBackend: Send + Sync {
    fn secure_private_directory(&self, path: &Path) -> Result<(), AgentConfigError>;
    fn copy_acl(&self, source: &Path, destination: &Path) -> Result<(), AgentConfigError>;
}

/// Production filesystem ACL backend. It never discovers user configuration.
#[derive(Debug, Default)]
pub struct SystemAclBackend;

impl SystemAclBackend {
    /// Protect one existing ordinary directory without inventorying its contents.
    pub fn secure_private_directory_only(&self, path: &Path) -> Result<(), AgentConfigError> {
        let path = resolve(path)?;
        if !check_existing_directory(&path)? {
            return Err(AgentConfigError::UnsafePath);
        }
        #[cfg(windows)]
        {
            run_acl(&powershell()?, "private_directory", &path, None)
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            Ok(())
        }
        #[cfg(not(any(windows, unix)))]
        {
            Err(AgentConfigError::StorageUnavailable)
        }
    }

    /// Protect one existing ordinary single-link file before publication.
    pub fn secure_private_file(&self, path: &Path) -> Result<(), AgentConfigError> {
        let path = resolve(path)?;
        if !check_existing_file(&path)? {
            return Err(AgentConfigError::UnsafePath);
        }
        #[cfg(windows)]
        {
            run_acl(&powershell()?, "private_file", &path, None)
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            Ok(())
        }
        #[cfg(not(any(windows, unix)))]
        {
            Err(AgentConfigError::StorageUnavailable)
        }
    }
}

impl AclBackend for SystemAclBackend {
    fn secure_private_directory(&self, path: &Path) -> Result<(), AgentConfigError> {
        let path = resolve(path)?;
        if !check_existing_directory(&path)? {
            return Err(AgentConfigError::UnsafePath);
        }
        let children = private_items(&path)?;
        #[cfg(windows)]
        {
            let _ = children;
            run_acl(&powershell()?, "private", &path, None)
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for item in std::iter::once(&path).chain(children.iter()) {
                let mode = if item.is_dir() { 0o700 } else { 0o600 };
                fs::set_permissions(item, fs::Permissions::from_mode(mode))?;
            }
            Ok(())
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = children;
            Err(AgentConfigError::StorageUnavailable)
        }
    }

    fn copy_acl(&self, source: &Path, destination: &Path) -> Result<(), AgentConfigError> {
        let source = resolve(source)?;
        let destination = resolve(destination)?;
        if !check_existing_file(&source)? || !check_existing_file(&destination)? {
            return Err(AgentConfigError::UnsafePath);
        }
        #[cfg(windows)]
        {
            run_acl(&powershell()?, "copy", &destination, Some(&source))
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = fs::metadata(&source)?;
            std::os::unix::fs::chown(&destination, Some(metadata.uid()), Some(metadata.gid()))?;
            fs::set_permissions(destination, metadata.permissions())?;
            Ok(())
        }
        #[cfg(not(any(windows, unix)))]
        {
            Err(AgentConfigError::StorageUnavailable)
        }
    }
}

#[cfg(windows)]
static ACL_HELPER: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
const ACL_HELPER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub(super) fn initialize(
    paths: &AgentConfigPaths,
    acl: &dyn AclBackend,
) -> Result<AgentConfigPaths, AgentConfigError> {
    let result = AgentConfigPaths {
        private_root: resolve(&paths.private_root)?,
        claude_settings: resolve(&paths.claude_settings)?,
        codex_config: resolve(&paths.codex_config)?,
        forbidden_roots: paths
            .forbidden_roots
            .iter()
            .map(|path| resolve(path))
            .collect::<Result<_, _>>()?,
    };
    let targets = [&result.claude_settings, &result.codex_config];
    for target in targets {
        if overlap(&result.private_root, target) {
            return Err(AgentConfigError::PathOverlap);
        }
        check_existing_file(target)?;
    }
    if same_path(&result.claude_settings, &result.codex_config) {
        return Err(AgentConfigError::PathOverlap);
    }
    for forbidden in &result.forbidden_roots {
        for candidate in [&result.private_root, targets[0], targets[1]] {
            if overlap(candidate, forbidden) {
                return Err(AgentConfigError::PathOverlap);
            }
        }
    }
    // Validate every recognized existing Lab entry before changing any ACL.
    private_items(&result.private_root)?;
    ensure_directory(&result.private_root)?;
    acl.secure_private_directory(&result.private_root)?;
    let backups = result.private_root.join("backups");
    ensure_directory(&backups)?;
    ensure_directory(&result.private_root.join("checks"))?;
    Ok(result)
}

fn try_lock_nowait(file: &File) -> Result<(), AgentConfigError> {
    match file.try_lock() {
        Ok(()) => Ok(()),
        Err(fs::TryLockError::WouldBlock) => Err(AgentConfigError::Busy),
        Err(fs::TryLockError::Error(_)) => Err(AgentConfigError::StorageUnavailable),
    }
}

fn try_lock_file(file: &File) -> Result<(), AgentConfigError> {
    #[cfg(unix)]
    {
        // On Unix, a sibling thread spawning a child process briefly inherits
        // open O_CLOEXEC file descriptions during the fork()->execve() window,
        // which can keep an already-dropped flock alive for a few milliseconds.
        for delay_ms in [0_u64, 1, 2, 4, 8, 12] {
            if delay_ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            match try_lock_nowait(file) {
                Ok(()) => return Ok(()),
                Err(AgentConfigError::Busy) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(AgentConfigError::Busy)
    }
    #[cfg(not(unix))]
    {
        try_lock_nowait(file)
    }
}

fn open_lock_file(root: &Path) -> Result<File, AgentConfigError> {
    let root = resolve(root)?;
    if !root.is_dir() {
        return Err(AgentConfigError::UnsafePath);
    }
    let path = root.join(LOCK_FILE);
    check_existing_file(&path)?;
    let mut options = file_options();
    options.read(true).write(true).create(true).truncate(false);
    let file = options.open(&path)?;
    check_file(&file)?;
    Ok(file)
}

/// Releases the advisory OS lock explicitly before closing the descriptor so
/// a sibling thread's concurrent Unix `fork()->execve()` cannot briefly keep a
/// dropped `flock(2)` alive through an inherited `O_CLOEXEC` handle.
#[derive(Debug)]
pub(super) struct LockGuard(File);

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(super) fn lock(root: &Path) -> Result<LockGuard, AgentConfigError> {
    let file = open_lock_file(root)?;
    try_lock_file(&file)?;
    Ok(LockGuard(file))
}

pub(super) fn lock_nowait(root: &Path) -> Result<LockGuard, AgentConfigError> {
    let file = open_lock_file(root)?;
    try_lock_nowait(&file)?;
    Ok(LockGuard(file))
}

pub(super) fn validate_target_files(
    paths: &AgentConfigPaths,
    targets: super::AdditionalConfigTargets,
    secondary_targets: &super::AdditionalConfigTargets,
) -> Result<super::AdditionalConfigTargets, AgentConfigError> {
    let mut result = super::AdditionalConfigTargets::new();
    let mut all = vec![paths.claude_settings.clone(), paths.codex_config.clone()];
    for (runtime, target) in targets {
        if matches!(
            runtime,
            super::ConfigRuntime::Claude | super::ConfigRuntime::Codex
        ) {
            return Err(AgentConfigError::InvalidInput("已有配置路径不能重复定义。"));
        }
        let target = resolve(&target)?;
        let mut files = vec![target.clone()];
        if let Some(secondary_name) = runtime.secondary_file() {
            let expected_primary = runtime.primary_file();
            if target
                .file_name()
                .is_none_or(|name| name != expected_primary)
            {
                return Err(AgentConfigError::InvalidInput(
                    if runtime == super::ConfigRuntime::Dsh {
                        "此 Agent 的主配置位置必须指向 cordis.patch.yml。"
                    } else {
                        "此 Agent 的主配置位置必须指向 settings.json。"
                    },
                ));
            }
            files.push(resolve(
                &secondary_targets
                    .get(&runtime)
                    .cloned()
                    .unwrap_or_else(|| target.with_file_name(secondary_name)),
            )?);
        }
        for file in files {
            if overlap(&paths.private_root, &file)
                || paths
                    .forbidden_roots
                    .iter()
                    .any(|root| overlap(root, &file))
                || all.iter().any(|existing| same_path(existing, &file))
            {
                return Err(AgentConfigError::PathOverlap);
            }
            check_existing_file(&file)?;
            all.push(file);
        }
        result.insert(runtime, target);
    }
    Ok(result)
}

/// An empty, private per-operation lease, held across external I/O. It is not
/// the short configuration mutex and cannot block unrelated configuration.
pub(super) fn operation_lease(root: &Path, id: &str) -> Result<LockGuard, AgentConfigError> {
    super::validation::identifier(id)?;
    let path = root.join("checks").join(format!("{id}.lease"));
    check_existing_file(&path)?;
    let mut options = file_options();
    let file = options
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    check_file(&file)?;
    try_lock_file(&file)?;
    Ok(LockGuard(file))
}

pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>, AgentConfigError> {
    read_with_limit(path, MAX_BYTES)
}

/// Read one explicitly supplied native configuration file with a caller-chosen
/// hard bound. Write/configuration operations keep their existing 4 MiB cap.
pub(super) fn read_with_limit(
    path: &Path,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, AgentConfigError> {
    let path = resolve(path)?;
    if !check_existing_file(&path)? {
        return Ok(None);
    }
    let mut options = file_options();
    let file = options.read(true).open(path)?;
    check_file(&file)?;
    if file.metadata()?.len() > max_bytes {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    let mut bytes = Vec::new();
    let read_limit = max_bytes
        .checked_add(1)
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    file.take(read_limit).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(AgentConfigError::InvalidNativeConfiguration);
    }
    Ok(Some(bytes))
}

pub(super) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), AgentConfigError> {
    replace(path, bytes, None)
}

pub(super) fn create_private(path: &Path, bytes: &[u8]) -> Result<(), AgentConfigError> {
    check_size(bytes)?;
    let path = resolve(path)?;
    check_existing_file(&path)?;
    ensure_directory(path.parent().ok_or(AgentConfigError::UnsafePath)?)?;
    let mut options = file_options();
    let mut file = options.write(true).create_new(true).open(&path)?;
    let result = (|| {
        check_file(&file)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result
}

pub(super) fn replace_native(
    path: &Path,
    bytes: &[u8],
    private_root: &Path,
    acl: &dyn AclBackend,
    expected_before: Option<&[u8]>,
) -> Result<(), AgentConfigError> {
    replace(path, bytes, Some((private_root, acl, expected_before)))
}

pub(super) fn remove(path: &Path) -> Result<(), AgentConfigError> {
    let path = resolve(path)?;
    if check_existing_file(&path)? {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub(super) fn random_id() -> Result<String, AgentConfigError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn replace(
    path: &Path,
    bytes: &[u8],
    native: Option<(&Path, &dyn AclBackend, Option<&[u8]>)>,
) -> Result<(), AgentConfigError> {
    replace_with_publisher(path, bytes, native, |temporary, target| {
        publish_native(temporary, target, native)
    })
}

fn publish_native(
    temporary: &Path,
    target: &Path,
    native: Option<(&Path, &dyn AclBackend, Option<&[u8]>)>,
) -> Result<(), AgentConfigError> {
    match native.map(|(_, _, expected_before)| expected_before) {
        Some(None) => publish_new_native(temporary, target),
        Some(Some(expected_before)) => publish_existing_native(temporary, target, expected_before),
        None => fs::rename(temporary, target).map_err(AgentConfigError::from),
    }
}

/// Publish a native file whose preview observed absence. A hard link is an
/// atomic create-if-absent on the same-volume temporary and target paths.
fn publish_new_native(temporary: &Path, target: &Path) -> Result<(), AgentConfigError> {
    publish_create_if_absent(temporary, target)
}

fn publish_create_if_absent(temporary: &Path, target: &Path) -> Result<(), AgentConfigError> {
    match fs::hard_link(temporary, target) {
        Ok(()) => {
            cleanup_temporary(temporary);
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(AgentConfigError::PreviewStale)
        }
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
            match fs::symlink_metadata(target) {
                Ok(_) => Err(AgentConfigError::PreviewStale),
                Err(meta_error) if meta_error.kind() == std::io::ErrorKind::NotFound => {
                    fs::rename(temporary, target).map_err(AgentConfigError::from)
                }
                Err(_) => Err(AgentConfigError::StorageUnavailable),
            }
        }
        Err(error) => Err(error.into()),
    }
}

/// Compare-and-swap publish for an existing native file: move the live target
/// aside to a unique sibling, verify the moved bytes still equal
/// `expected_before`, publish the replacement without overwriting, and remove
/// the aside copy only after publication succeeds.
fn publish_existing_native(
    temporary: &Path,
    target: &Path,
    expected_before: &[u8],
) -> Result<(), AgentConfigError> {
    publish_existing_native_with(temporary, target, expected_before, publish_create_if_absent)
}

fn publish_existing_native_with(
    temporary: &Path,
    target: &Path,
    expected_before: &[u8],
    publish_new: impl FnOnce(&Path, &Path) -> Result<(), AgentConfigError>,
) -> Result<(), AgentConfigError> {
    if !check_existing_file(target)? {
        return Err(AgentConfigError::PreviewStale);
    }
    #[cfg(windows)]
    if fs::metadata(target)?.permissions().readonly() {
        return Err(AgentConfigError::StorageUnavailable);
    }
    let parent = target.parent().ok_or(AgentConfigError::UnsafePath)?;
    let aside = parent.join(format!(".prismlab-config-aside-{}.tmp", random_id()?));
    if let Err(error) = fs::rename(target, &aside) {
        return Err(if error.kind() == std::io::ErrorKind::NotFound {
            AgentConfigError::PreviewStale
        } else {
            error.into()
        });
    }
    #[cfg(windows)]
    if fs::metadata(&aside).is_ok_and(|metadata| metadata.permissions().readonly()) {
        if matches!(fs::symlink_metadata(target), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            let _ = fs::rename(&aside, target);
        }
        return Err(AgentConfigError::StorageUnavailable);
    }
    let actual = match read(&aside) {
        Ok(actual) => actual,
        Err(error) => {
            let _ = restore_aside(&aside, target);
            return Err(error);
        }
    };
    if actual.as_deref().map(content_hash) != Some(content_hash(expected_before)) {
        return match restore_aside(&aside, target) {
            Ok(()) => Err(AgentConfigError::PreviewStale),
            Err(error) => Err(error),
        };
    }
    match publish_new(temporary, target) {
        Ok(()) => {
            cleanup_temporary(&aside);
            Ok(())
        }
        Err(error) => {
            // Keep any concurrently created target untouched; restore the aside copy only if absent.
            let _ = restore_aside(&aside, target);
            Err(error)
        }
    }
}

fn restore_aside(aside: &Path, target: &Path) -> Result<(), AgentConfigError> {
    match fs::hard_link(aside, target) {
        Ok(()) => {
            cleanup_temporary(aside);
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(AgentConfigError::PreviewStale)
        }
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
            match fs::symlink_metadata(target) {
                Ok(_) => Err(AgentConfigError::PreviewStale),
                Err(meta_error) if meta_error.kind() == std::io::ErrorKind::NotFound => {
                    fs::rename(aside, target).map_err(AgentConfigError::from)
                }
                Err(_) => Err(AgentConfigError::StorageUnavailable),
            }
        }
        Err(error) => Err(error.into()),
    }
}

/// Keep the publication boundary separately testable after complete write/sync.
fn replace_with_publisher(
    path: &Path,
    bytes: &[u8],
    native: Option<(&Path, &dyn AclBackend, Option<&[u8]>)>,
    publish: impl FnOnce(&Path, &Path) -> Result<(), AgentConfigError>,
) -> Result<(), AgentConfigError> {
    check_size(bytes)?;
    let path = resolve(path)?;
    let existing = check_existing_file(&path)?;
    let security = if let Some((private_root, acl, _)) = native {
        let source = if existing {
            path.clone()
        } else {
            resolve(private_root)?.join(LOCK_FILE)
        };
        // The caller holds this already-created lock for a new native target.
        // Never create or weaken the native parent to obtain a private ACL.
        if !check_existing_file(&source)? {
            return Err(AgentConfigError::UnsafePath);
        }
        Some((source, acl))
    } else {
        None
    };
    let parent = path.parent().ok_or(AgentConfigError::UnsafePath)?;
    ensure_directory(parent)?;
    let temporary = parent.join(format!(".prismlab-config-{}.tmp", random_id()?));
    let mut options = file_options();
    let mut file = options.write(true).create_new(true).open(&temporary)?;
    let mut first_write_absent_marker = None;
    let mut target_published = false;
    let result = (|| {
        check_file(&file)?;
        if let Some((source, acl)) = &security {
            // The temporary file is empty until its verified ACL is installed.
            acl.copy_acl(source, &temporary)?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        if native.is_some() && existing {
            let metadata = fs::metadata(&path).map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    AgentConfigError::PreviewStale
                } else {
                    AgentConfigError::from(error)
                }
            })?;
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut permissions = metadata.permissions();
            #[cfg(windows)]
            if permissions.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
            }
            fs::set_permissions(&temporary, permissions)?;
        }
        Ok(())
    })();
    drop(file);
    let result = result.and_then(|()| {
        check_existing_file(&path)?;
        check_existing_file(&temporary)?;
        // ACL helpers can be slow. Compare only after the temporary file is
        // fully prepared, including absence as an expected state. This narrows
        // the editor race. New native targets use a create-if-absent publisher
        // below; replacing an existing file remains a read-and-rename check.
        if let Some((private_root, _, expected_before)) = native {
            let expected_hash = expected_before.map(content_hash);
            if read(&path)?.as_deref().map(content_hash) != expected_hash {
                return Err(AgentConfigError::PreviewStale);
            }
            first_write_absent_marker =
                ensure_first_write_backup(private_root, &path, expected_before)?;
            // Backup creation can take time. Re-read after it so an external
            // editor's changes are detected immediately before publication.
            if read(&path)?.as_deref().map(content_hash) != expected_hash {
                return Err(AgentConfigError::PreviewStale);
            }
        }
        let published = publish(&temporary, &path);
        target_published = published.is_ok();
        published
    });
    if result.is_err() {
        cleanup_temporary(&temporary);
        if !target_published && let Some(marker) = first_write_absent_marker {
            let _ = fs::remove_file(marker);
        }
    }
    result
}

fn content_hash(bytes: &[u8]) -> [u8; 32] {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut hash = [0; 32];
    hash.copy_from_slice(digest.as_ref());
    hash
}

fn ensure_first_write_backup(
    private_root: &Path,
    target: &Path,
    original: Option<&[u8]>,
) -> Result<Option<PathBuf>, AgentConfigError> {
    let parent = target.parent().ok_or(AgentConfigError::UnsafePath)?;
    let parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    let file_name = target.file_name().ok_or(AgentConfigError::UnsafePath)?;
    let identity = parent.join(file_name).to_string_lossy().into_owned();
    #[cfg(windows)]
    let identity = identity.to_lowercase();
    let name = content_hash(identity.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();

    let backup_root = private_root.join("backups");
    let backup = backup_root.join(format!("native-first-write-{name}.bin"));
    let absent = backup_root.join(format!("native-first-write-{name}.absent"));
    if read(&backup)?.is_some() || read(&absent)?.is_some() {
        return Ok(None);
    }

    let (path, bytes, is_absent_marker) = match original {
        Some(original) => (backup.clone(), original, false),
        None => (absent.clone(), &[][..], true),
    };
    match create_private(&path, bytes) {
        Ok(()) => Ok(is_absent_marker.then_some(absent)),
        Err(_) if read(&backup)?.is_some() || read(&absent)?.is_some() => Ok(None),
        Err(error) => Err(error),
    }
}

fn cleanup_temporary(path: &Path) {
    #[cfg(windows)]
    if let Ok(metadata) = fs::symlink_metadata(path)
        && metadata.is_file()
        && !linked(&metadata)
    {
        let mut permissions = metadata.permissions();
        // This branch is Windows-only: clear the DOS readonly attribute on our
        // own temporary file, not Unix read/write permission bits.
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        let _ = fs::set_permissions(path, permissions);
    }
    let _ = fs::remove_file(path);
}

fn check_size(bytes: &[u8]) -> Result<(), AgentConfigError> {
    if bytes.len() as u64 > MAX_BYTES {
        Err(AgentConfigError::InvalidNativeConfiguration)
    } else {
        Ok(())
    }
}

fn file_options() -> OpenOptions {
    #[allow(unused_mut)] // The options are customized only on supported platforms.
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Sharing does not permit replacing an opened lock file. Open the leaf
        // reparse point itself so its metadata can be rejected, not followed.
        options.share_mode(0x0000_0001 | 0x0000_0002);
        options.custom_flags(0x0020_0000);
    }
    options
}

fn check_file(file: &File) -> Result<(), AgentConfigError> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || linked(&metadata) {
        return Err(AgentConfigError::UnsafePath);
    }
    #[cfg(windows)]
    let links = winapi_util::file::information(file)?.number_of_links();
    #[cfg(unix)]
    let links = {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink()
    };
    #[cfg(not(any(windows, unix)))]
    let links = 1;
    if links != 1 {
        return Err(AgentConfigError::UnsafePath);
    }
    Ok(())
}

pub(super) fn check_existing_file(path: &Path) -> Result<bool, AgentConfigError> {
    check_ancestors(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() || linked(&metadata) {
                return Err(AgentConfigError::UnsafePath);
            }
            let mut options = file_options();
            let file = options.read(true).open(path)?;
            check_file(&file)?;
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(AgentConfigError::StorageUnavailable),
    }
}

pub(super) fn check_existing_directory(path: &Path) -> Result<bool, AgentConfigError> {
    check_ancestors(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !linked(&metadata) => Ok(true),
        Ok(_) => Err(AgentConfigError::UnsafePath),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(AgentConfigError::StorageUnavailable),
    }
}

fn private_items(root: &Path) -> Result<Vec<PathBuf>, AgentConfigError> {
    let mut items = Vec::new();
    if !check_existing_directory(root)? {
        return Ok(items);
    }
    for directory in [
        root.join("backups"),
        root.join("checks"),
        root.join("resource-operations"),
        root.join("resource-snapshots"),
    ] {
        if !check_existing_directory(&directory)? {
            continue;
        }
        // Normalize the backup parent before its direct files. Nothing outside
        // these fixed Lab entries, and no native directory, is inventoried.
        items.push(directory.clone());
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            check_existing_file(&path)?;
            items.push(path);
        }
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path)?;
        if linked(&metadata) {
            return Err(AgentConfigError::UnsafePath);
        }
        if metadata.is_file() && check_existing_file(&path)? {
            items.push(path);
        }
    }
    Ok(items)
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

fn check_ancestors(path: &Path) -> Result<(), AgentConfigError> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if linked(&metadata) => return Err(AgentConfigError::UnsafePath),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(AgentConfigError::StorageUnavailable),
        }
    }
    Ok(())
}

fn resolve(path: &Path) -> Result<PathBuf, AgentConfigError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(AgentConfigError::UnsafePath);
    }
    check_ancestors(path)?;
    let mut missing = Vec::new();
    let mut ancestor = path;
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if !missing.is_empty() && !metadata.is_dir() {
                    return Err(AgentConfigError::UnsafePath);
                }
                let mut resolved = fs::canonicalize(ancestor)?;
                for name in missing.iter().rev() {
                    resolved.push(name);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(ancestor.file_name().ok_or(AgentConfigError::UnsafePath)?);
                ancestor = ancestor.parent().ok_or(AgentConfigError::UnsafePath)?;
            }
            Err(_) => return Err(AgentConfigError::StorageUnavailable),
        }
    }
}

pub(super) fn same_path(left: &Path, right: &Path) -> bool {
    #[cfg(windows)]
    {
        left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

fn overlap(left: &Path, right: &Path) -> bool {
    left.ancestors().any(|path| same_path(path, right))
        || right.ancestors().any(|path| same_path(path, left))
}

fn ensure_directory(path: &Path) -> Result<(), AgentConfigError> {
    check_ancestors(path)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !linked(&metadata) => Ok(()),
        Ok(_) => Err(AgentConfigError::UnsafePath),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            ensure_directory(path.parent().ok_or(AgentConfigError::UnsafePath)?)?;
            let builder = fs::DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match builder.create(path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !linked(&meta))
                    {
                        Ok(())
                    } else {
                        Err(AgentConfigError::UnsafePath)
                    }
                }
                Err(_) => Err(AgentConfigError::StorageUnavailable),
            }
        }
        Err(_) => Err(AgentConfigError::StorageUnavailable),
    }
}

#[cfg(windows)]
fn powershell() -> Result<PathBuf, AgentConfigError> {
    let system = std::env::var_os("SystemRoot").ok_or(AgentConfigError::StorageUnavailable)?;
    let executable = PathBuf::from(system).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    if !executable.is_absolute() {
        return Err(AgentConfigError::StorageUnavailable);
    }
    Ok(executable)
}

#[cfg(windows)]
fn acl_permit() -> Result<std::sync::MutexGuard<'static, ()>, AgentConfigError> {
    ACL_HELPER
        .lock()
        .map_err(|_| AgentConfigError::StorageUnavailable)
}

#[cfg(windows)]
fn run_acl(
    executable: &Path,
    mode: &str,
    path: &Path,
    source: Option<&Path>,
) -> Result<(), AgentConfigError> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    // Bound process-local PowerShell fan-out, not file transactions. Waiting
    // for this permit does not consume the helper's execution timeout.
    let _permit = acl_permit()?;
    let mut command = Command::new(executable);
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        ACL_SCRIPT,
    ]);
    command.env("PRISMLAB_CONFIG_ACL_MODE", mode);
    command.env("PRISMLAB_CONFIG_ACL_PATH", shell_path(path)?);
    if let Some(source) = source {
        command.env("PRISMLAB_CONFIG_ACL_SOURCE", shell_path(source)?);
        let same_parent = source
            .parent()
            .zip(path.parent())
            .is_some_and(|(left, right)| same_path(left, right));
        command.env(
            "PRISMLAB_CONFIG_ACL_FREEZE",
            if same_parent { "0" } else { "1" },
        );
    } else {
        command.env_remove("PRISMLAB_CONFIG_ACL_SOURCE");
        command.env_remove("PRISMLAB_CONFIG_ACL_FREEZE");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.creation_flags(0x0800_0000);
    let mut child = command
        .spawn()
        .map_err(|_| AgentConfigError::StorageUnavailable)?;
    let deadline = Instant::now() + ACL_HELPER_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(AgentConfigError::StorageUnavailable),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                // Only the ACL helper created above is stopped, never an Agent.
                let _ = child.kill();
                let _ = child.wait();
                return Err(AgentConfigError::StorageUnavailable);
            }
        }
    }
}

#[cfg(windows)]
fn shell_path(path: &Path) -> Result<String, AgentConfigError> {
    let text = path.to_str().ok_or(AgentConfigError::UnsafePath)?;
    Ok(if let Some(tail) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{tail}")
    } else {
        text.strip_prefix(r"\\?\").unwrap_or(text).to_owned()
    })
}

#[cfg(windows)]
const ACL_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
try {
  Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1')) -ErrorAction Stop
  $path = [Environment]::GetEnvironmentVariable('PRISMLAB_CONFIG_ACL_PATH')
  $sections = [System.Security.AccessControl.AccessControlSections]::Access -bor [System.Security.AccessControl.AccessControlSections]::Owner -bor [System.Security.AccessControl.AccessControlSections]::Group
  function Get-OrdinaryAcl([string]$item, [bool]$directory) {
    $attributes = [System.IO.File]::GetAttributes($item)
    if (($attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) { throw 'Unsafe item' }
    if ((($attributes -band [System.IO.FileAttributes]::Directory) -ne 0) -ne $directory) { throw 'Wrong item type' }
    return (Get-Acl -LiteralPath $item)
  }
  function Set-ItemAcl([string]$item, $acl, [bool]$directory) {
    if ($directory) { [System.IO.Directory]::SetAccessControl($item, $acl) }
    else { [System.IO.File]::SetAccessControl($item, $acl) }
  }
  function Assert-PrivateAcl([string]$item, [bool]$directory, [bool]$root) {
    $actual = Get-OrdinaryAcl $item $directory
    if ($actual.AreAccessRulesProtected -ne $root -or $actual.GetOwner([System.Security.Principal.SecurityIdentifier]) -ne $sid) { throw 'Private ACL mismatch' }
    $inherit = [System.Security.AccessControl.InheritanceFlags]::None
    if ($directory) { $inherit = [System.Security.AccessControl.InheritanceFlags]::ContainerInherit -bor [System.Security.AccessControl.InheritanceFlags]::ObjectInherit }
    $rules = @($actual.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier]))
    if ($rules.Count -ne 2) { throw 'Private rule count mismatch' }
    $seenCurrent = $false
    $seenSystem = $false
    foreach ($rule in $rules) {
      if ($rule.IdentityReference -eq $sid) { $seenCurrent = $true }
      elseif ($rule.IdentityReference -eq $system) { $seenSystem = $true }
      else { throw 'Unexpected private principal' }
      if ($rule.AccessControlType -ne [System.Security.AccessControl.AccessControlType]::Allow -or $rule.FileSystemRights -ne [System.Security.AccessControl.FileSystemRights]::FullControl -or $rule.InheritanceFlags -ne $inherit -or $rule.PropagationFlags -ne [System.Security.AccessControl.PropagationFlags]::None -or $rule.IsInherited -ne (-not $root)) { throw 'Private rule mismatch' }
    }
    if (-not $seenCurrent -or -not $seenSystem) { throw 'Missing private principal' }
  }
  if ($env:PRISMLAB_CONFIG_ACL_MODE -eq 'copy') {
    $source = [Environment]::GetEnvironmentVariable('PRISMLAB_CONFIG_ACL_SOURCE')
    $acl = Get-OrdinaryAcl $source $false
    $null = Get-OrdinaryAcl $path $false
    $copy = [System.Security.AccessControl.FileSecurity]::new()
    $copy.SetSecurityDescriptorBinaryForm($acl.GetSecurityDescriptorBinaryForm(), $sections)
    if ($env:PRISMLAB_CONFIG_ACL_FREEZE -eq '1') {
      # PS5/.NET retains inherited ACE flags in memory with preserve=true,
      # while Windows clears them on write. Materialize before SDDL comparison.
      $inherited = @($copy.GetAccessRules($false, $true, [System.Security.Principal.SecurityIdentifier]))
      $copy.SetAccessRuleProtection($true, $false)
      foreach ($rule in $inherited) {
        $explicit = [System.Security.AccessControl.FileSystemAccessRule]::new($rule.IdentityReference, $rule.FileSystemRights, $rule.InheritanceFlags, $rule.PropagationFlags, $rule.AccessControlType)
        $copy.AddAccessRule($explicit)
      }
    }
    $expected = $copy.GetSecurityDescriptorSddlForm($sections)
    [System.IO.File]::SetAccessControl($path, $copy)
    $actual = Get-OrdinaryAcl $path $false
    if ($actual.GetSecurityDescriptorSddlForm($sections) -ne $expected) { exit 1 }
  } elseif ($env:PRISMLAB_CONFIG_ACL_MODE -in @('private_directory', 'private_file')) {
    $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
    $system = [System.Security.Principal.SecurityIdentifier]::new('S-1-5-18')
    $directory = $env:PRISMLAB_CONFIG_ACL_MODE -eq 'private_directory'
    $acl = Get-OrdinaryAcl $path $directory
    $acl.SetOwner($sid)
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($rule in @($acl.GetAccessRules($true, $false, [System.Security.Principal.SecurityIdentifier]))) { $acl.RemoveAccessRuleSpecific($rule) }
    $inherit = [System.Security.AccessControl.InheritanceFlags]::None
    if ($directory) { $inherit = [System.Security.AccessControl.InheritanceFlags]::ContainerInherit -bor [System.Security.AccessControl.InheritanceFlags]::ObjectInherit }
    foreach ($identity in @($sid, $system)) {
      $acl.AddAccessRule([System.Security.AccessControl.FileSystemAccessRule]::new($identity, [System.Security.AccessControl.FileSystemRights]::FullControl, $inherit, [System.Security.AccessControl.PropagationFlags]::None, [System.Security.AccessControl.AccessControlType]::Allow))
    }
    Set-ItemAcl $path $acl $directory
    Assert-PrivateAcl $path $directory $true
  } elseif ($env:PRISMLAB_CONFIG_ACL_MODE -eq 'private') {
    $sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User
    $system = [System.Security.Principal.SecurityIdentifier]::new('S-1-5-18')
    $acl = Get-OrdinaryAcl $path $true
    $children = @()
    foreach ($directoryName in @('backups', 'checks', 'resource-operations', 'resource-snapshots')) {
      $directory = [System.IO.Path]::Combine($path, $directoryName)
      if (-not ([System.IO.File]::Exists($directory) -or [System.IO.Directory]::Exists($directory))) { continue }
      $null = Get-OrdinaryAcl $directory $true
      $children += @{ Path = $directory; Directory = $true }
      foreach ($child in [System.IO.Directory]::GetFileSystemEntries($directory)) {
        $null = Get-OrdinaryAcl $child $false
        $children += @{ Path = $child; Directory = $false }
      }
    }
    foreach ($child in [System.IO.Directory]::GetFileSystemEntries($path)) {
      $attributes = [System.IO.File]::GetAttributes($child)
      if (($attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) { throw 'Unsafe item' }
      if (($attributes -band [System.IO.FileAttributes]::Directory) -eq 0) {
        $null = Get-OrdinaryAcl $child $false
        $children += @{ Path = $child; Directory = $false }
      }
    }
    if ($acl.GetOwner([System.Security.Principal.SecurityIdentifier]) -ne $sid) { $acl.SetOwner($sid) }
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($rule in @($acl.GetAccessRules($true, $false, [System.Security.Principal.SecurityIdentifier]))) { $acl.RemoveAccessRuleSpecific($rule) }
    $inherit = [System.Security.AccessControl.InheritanceFlags]::ContainerInherit -bor [System.Security.AccessControl.InheritanceFlags]::ObjectInherit
    foreach ($identity in @($sid, $system)) {
      $rule = [System.Security.AccessControl.FileSystemAccessRule]::new($identity, [System.Security.AccessControl.FileSystemRights]::FullControl, $inherit, [System.Security.AccessControl.PropagationFlags]::None, [System.Security.AccessControl.AccessControlType]::Allow)
      $acl.AddAccessRule($rule)
    }
    Set-ItemAcl $path $acl $true
    Assert-PrivateAcl $path $true $true
    foreach ($child in $children) {
      $acl = Get-OrdinaryAcl $child.Path $child.Directory
      if ($acl.GetOwner([System.Security.Principal.SecurityIdentifier]) -ne $sid) { $acl.SetOwner($sid) }
      $acl.SetAccessRuleProtection($true, $false)
      foreach ($rule in @($acl.GetAccessRules($true, $false, [System.Security.Principal.SecurityIdentifier]))) { $acl.RemoveAccessRuleSpecific($rule) }
      $acl.SetAccessRuleProtection($false, $false)
      Set-ItemAcl $child.Path $acl $child.Directory
      Assert-PrivateAcl $child.Path $child.Directory $false
    }
  } else { exit 1 }
  exit 0
} catch { exit 1 }
"#;

#[cfg(test)]
#[path = "../../tests/agent_config_io/tests.rs"]
mod tests;

#[cfg(test)]
mod private_permission_tests {
    use super::*;

    #[test]
    fn private_inventory_includes_new_regular_configuration_files() {
        let root = std::env::temp_dir().join(format!(
            "prismlab-private-permissions-{}",
            random_id().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        for name in [
            "resource-routing.json",
            "team-preferences.json",
            "conversation-team-preferences.json",
        ] {
            fs::write(root.join(name), b"{}").unwrap();
        }
        let items = private_items(&root).unwrap();
        assert_eq!(items.len(), 3);
        for item in &items {
            assert!(item.starts_with(&root));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            SystemAclBackend.secure_private_directory(&root).unwrap();
            assert_eq!(
                fs::metadata(&root).unwrap().permissions().mode() & 0o777,
                0o700
            );
            for item in &items {
                assert_eq!(
                    fs::metadata(item).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
        for item in items {
            fs::remove_file(item).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn standalone_private_file_rejects_hard_links_before_changing_permissions() {
        let root =
            std::env::temp_dir().join(format!("prismlab-private-file-{}", random_id().unwrap()));
        fs::create_dir(&root).unwrap();
        let original = root.join("original");
        let linked = root.join("linked");
        fs::write(&original, b"unchanged").unwrap();
        fs::hard_link(&original, &linked).unwrap();
        assert_eq!(
            SystemAclBackend.secure_private_file(&linked).unwrap_err(),
            AgentConfigError::UnsafePath
        );
        assert_eq!(fs::read(&original).unwrap(), b"unchanged");
        fs::remove_file(linked).unwrap();
        fs::remove_file(original).unwrap();
        fs::remove_dir(root).unwrap();
    }
}

#[cfg(test)]
mod optimistic_native_write_tests {
    use super::*;

    struct TestAcl {
        drift_target: Option<PathBuf>,
    }

    impl AclBackend for TestAcl {
        fn secure_private_directory(&self, _path: &Path) -> Result<(), AgentConfigError> {
            Ok(())
        }

        fn copy_acl(&self, _source: &Path, _destination: &Path) -> Result<(), AgentConfigError> {
            if let Some(path) = &self.drift_target {
                fs::write(path, b"external edit")?;
            }
            Ok(())
        }
    }

    fn scratch() -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("prismlab-native-write-{}", random_id().unwrap()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn first_write_backup_preserves_original_bytes_across_later_writes() {
        let root = scratch();
        let private = root.join("private");
        let backups = private.join("backups");
        let target = root.join("settings.json");
        fs::create_dir_all(&backups).unwrap();
        fs::write(&target, b"original\r\n").unwrap();
        let acl = TestAcl { drift_target: None };

        replace_native(
            &target,
            b"first edit",
            &private,
            &acl,
            Some(b"original\r\n"),
        )
        .unwrap();
        let backup = fs::read_dir(&backups)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("native-first-write-")
            })
            .unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"original\r\n");

        replace_native(&target, b"second edit", &private, &acl, Some(b"first edit")).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"original\r\n");
        assert_eq!(fs::read(&target).unwrap(), b"second edit");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn absent_first_write_marker_prevents_archiving_prismlabs_first_write() {
        let root = scratch();
        let private = root.join("private");
        let backups = private.join("backups");
        let target = root.join("settings.json");
        fs::create_dir_all(&backups).unwrap();
        fs::write(private.join(LOCK_FILE), b"").unwrap();
        let acl = TestAcl { drift_target: None };

        replace_native(&target, b"first PrismLab write", &private, &acl, None).unwrap();
        let files = fs::read_dir(&backups)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].extension().and_then(|value| value.to_str()),
            Some("absent")
        );
        assert_eq!(fs::read(&files[0]).unwrap(), b"");

        replace_native(
            &target,
            b"second PrismLab write",
            &private,
            &acl,
            Some(b"first PrismLab write"),
        )
        .unwrap();

        let files = fs::read_dir(&backups)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].extension().and_then(|value| value.to_str()),
            Some("absent")
        );
        assert_eq!(fs::read(&target).unwrap(), b"second PrismLab write");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn absent_native_publish_does_not_replace_a_concurrently_created_file() {
        let root = scratch();
        let private = root.join("private");
        fs::create_dir_all(private.join("backups")).unwrap();
        fs::write(private.join(LOCK_FILE), b"").unwrap();
        let target = root.join("settings.json");
        let acl = TestAcl { drift_target: None };

        let result = replace_with_publisher(
            &target,
            b"PrismLab config",
            Some((&private, &acl, None)),
            |temporary, target| {
                fs::write(target, b"external config")?;
                publish_native(temporary, target, Some((&private, &acl, None)))
            },
        );

        assert!(matches!(result, Err(AgentConfigError::PreviewStale)));
        assert_eq!(fs::read(&target).unwrap(), b"external config");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hash_drift_during_staging_rejects_publication() {
        let root = scratch();
        let private = root.join("private");
        fs::create_dir_all(private.join("backups")).unwrap();
        let target = root.join("settings.json");
        fs::write(&target, b"original").unwrap();
        let acl = TestAcl {
            drift_target: Some(target.clone()),
        };

        let result = replace_native(&target, b"prism edit", &private, &acl, Some(b"original"));
        assert!(matches!(result, Err(AgentConfigError::PreviewStale)));
        assert_eq!(fs::read(&target).unwrap(), b"external edit");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_native_cas_detects_late_external_edit_and_preserves_it() {
        let root = scratch();
        let private = root.join("private");
        fs::create_dir_all(private.join("backups")).unwrap();
        let target = root.join("settings.json");
        fs::write(&target, b"original").unwrap();
        let acl = TestAcl { drift_target: None };

        let result = replace_with_publisher(
            &target,
            b"prism edit",
            Some((&private, &acl, Some(b"original"))),
            |temporary, target| {
                fs::write(target, b"late external edit")?;
                publish_native(temporary, target, Some((&private, &acl, Some(b"original"))))
            },
        );

        assert!(matches!(result, Err(AgentConfigError::PreviewStale)));
        assert_eq!(fs::read(&target).unwrap(), b"late external edit");
        let left_tmp = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".prismlab-config-")
            });
        assert!(!left_tmp);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_native_cas_restores_original_file_when_publish_fails() {
        let root = scratch();
        let private = root.join("private");
        fs::create_dir_all(private.join("backups")).unwrap();
        let target = root.join("settings.json");
        fs::write(&target, b"original").unwrap();
        let acl = TestAcl { drift_target: None };

        let result = replace_with_publisher(
            &target,
            b"prism edit",
            Some((&private, &acl, Some(b"original"))),
            |temporary, target| {
                publish_existing_native_with(temporary, target, b"original", |_, _| {
                    Err(AgentConfigError::StorageUnavailable)
                })
            },
        );

        assert!(matches!(result, Err(AgentConfigError::StorageUnavailable)));
        assert_eq!(fs::read(&target).unwrap(), b"original");
        let left_tmp = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".prismlab-config-")
            });
        assert!(!left_tmp);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_native_cas_preserves_both_files_if_concurrent_target_appears_during_swap() {
        let root = scratch();
        let private = root.join("private");
        fs::create_dir_all(private.join("backups")).unwrap();
        let target = root.join("settings.json");
        fs::write(&target, b"original").unwrap();
        let acl = TestAcl { drift_target: None };

        let result = replace_with_publisher(
            &target,
            b"prism edit",
            Some((&private, &acl, Some(b"original"))),
            |temporary, target| {
                publish_existing_native_with(temporary, target, b"original", |temporary, target| {
                    fs::write(target, b"concurrent new file")?;
                    publish_create_if_absent(temporary, target)
                })
            },
        );

        assert!(matches!(result, Err(AgentConfigError::PreviewStale)));
        assert_eq!(fs::read(&target).unwrap(), b"concurrent new file");
        let aside = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".prismlab-config-aside-")
            })
            .expect("aside copy keeps the displaced original file");
        assert_eq!(fs::read(aside).unwrap(), b"original");
        fs::remove_dir_all(root).unwrap();
    }
}
