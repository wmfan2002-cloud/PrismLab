//! A cooperating Lab owner lock, not a sandbox or a lock on task files.

use std::{
    collections::BTreeSet,
    error::Error,
    fmt,
    fs::{self, File, Metadata, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

use prismlab_domain::{ProjectId, SessionId};
use serde::{Deserialize, Serialize};

const OWNER_FILE: &str = ".prismlab-owner.lock";
const OWNER_BINDING: &str = ".prismlab-owner.json";
const WORKSPACE_OWNER_FILE: &str = "owner.lock";
const WORKSPACE_OWNER_BINDING: &str = "owner.json";
const PRIVATE_BINDING: &str = ".prismlab-private.json";
const CONVERSATION_BINDING: &str = ".prismlab-conversation.json";
const WORKSPACE_LOCKS_DIR_ENV: &str = "PRISMLAB_WORKSPACE_LOCKS_DIR";
const MAX_BINDING_BYTES: u64 = 64 * 1024;

static SECURED_LOCK_ROOTS: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();

mod rebind;
pub use rebind::{WorkspaceRebindGuard, WorkspaceRebindPlan};

/// Resolves the shared private directory storing per-workspace ownership locks
/// and bindings so PrismLab never pollutes user workspace folders with dotfiles.
pub fn default_workspace_locks_root() -> PathBuf {
    if let Some(value) = std::env::var_os(WORKSPACE_LOCKS_DIR_ENV)
        && !value.is_empty()
    {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            return path;
        }
    }
    #[cfg(windows)]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA")
            && !local_app_data.is_empty()
        {
            let path = PathBuf::from(local_app_data);
            if path.is_absolute() {
                return path.join("PrismLab").join("workspace-locks");
            }
        }
        canonical_temp_locks_fallback()
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME")
            && !home.is_empty()
        {
            let path = PathBuf::from(home);
            if path.is_absolute() {
                return path
                    .join("Library")
                    .join("Application Support")
                    .join("PrismLab")
                    .join("workspace-locks");
            }
        }
        canonical_temp_locks_fallback()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
            && !xdg.is_empty()
        {
            let path = PathBuf::from(xdg);
            if path.is_absolute() {
                return path.join("prismlab").join("workspace-locks");
            }
        }
        if let Some(home) = std::env::var_os("HOME")
            && !home.is_empty()
        {
            let path = PathBuf::from(home);
            if path.is_absolute() {
                return path
                    .join(".local")
                    .join("share")
                    .join("prismlab")
                    .join("workspace-locks");
            }
        }
        canonical_temp_locks_fallback()
    }
}

fn canonical_temp_locks_fallback() -> PathBuf {
    let temp = std::env::temp_dir();
    fs::canonicalize(&temp)
        .unwrap_or(temp)
        .join("prismlab-workspace-locks")
}

/// Computes `<lock_root>/<sha256_hex>` for a workspace path without creating
/// any directories on disk.
pub fn workspace_lock_dir(workspace: &Path) -> Result<PathBuf, WorkspaceError> {
    workspace_lock_dir_in(&default_workspace_locks_root(), workspace)
}

/// Computes `<lock_root>/<sha256_hex>` under an explicit lock root without
/// creating any directories on disk.
pub fn workspace_lock_dir_in(
    lock_root: &Path,
    workspace: &Path,
) -> Result<PathBuf, WorkspaceError> {
    if !lock_root.is_absolute() || !workspace.is_absolute() {
        return Err(WorkspaceError::AbsoluteDirectoryRequired);
    }
    let hash = workspace_lock_hash(workspace)?;
    Ok(lock_root.join(hash))
}

/// Creates and secures `<lock_root>` and `<lock_root>/<sha256_hex>` with
/// private owner-only permissions.
pub fn ensure_workspace_lock_dir(workspace: &Path) -> Result<PathBuf, WorkspaceError> {
    ensure_workspace_lock_dir_in(&default_workspace_locks_root(), workspace)
}

/// Creates and secures `<lock_root>` and `<lock_root>/<sha256_hex>` under an
/// explicit lock root with private owner-only permissions.
pub fn ensure_workspace_lock_dir_in(
    lock_root: &Path,
    workspace: &Path,
) -> Result<PathBuf, WorkspaceError> {
    if !lock_root.is_absolute() || !workspace.is_absolute() {
        return Err(WorkspaceError::AbsoluteDirectoryRequired);
    }
    let hash = workspace_lock_hash(workspace)?;
    let existed = match fs::symlink_metadata(lock_root) {
        Ok(metadata) => {
            if linked(&metadata) {
                return Err(WorkspaceError::LinkedMetadata);
            }
            if !metadata.is_dir() {
                return Err(WorkspaceError::NotDirectory);
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(lock_root)?;
            false
        }
        Err(error) => return Err(error.into()),
    };
    let metadata = fs::symlink_metadata(lock_root)?;
    if linked(&metadata) {
        return Err(WorkspaceError::LinkedMetadata);
    }
    if !metadata.is_dir() {
        return Err(WorkspaceError::NotDirectory);
    }
    let canonical_root = fs::canonicalize(lock_root)?;
    secure_lock_root(&canonical_root, !existed)?;
    let bucket = owned_directory(&canonical_root, &hash)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bucket, fs::Permissions::from_mode(0o700))?;
    }
    Ok(bucket)
}

fn secure_lock_root(canonical_root: &Path, newly_created: bool) -> Result<(), WorkspaceError> {
    let cache = SECURED_LOCK_ROOTS.get_or_init(|| Mutex::new(BTreeSet::new()));
    let mut secured = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !newly_created && secured.contains(canonical_root) {
        return Ok(());
    }
    crate::agent_config::SystemAclBackend
        .secure_private_directory_only(canonical_root)
        .map_err(|error| match error {
            crate::agent_config::AgentConfigError::UnsafePath => WorkspaceError::LinkedMetadata,
            _ => WorkspaceError::Io(io::ErrorKind::Other),
        })?;
    secured.insert(canonical_root.to_path_buf());
    Ok(())
}

fn workspace_lock_hash(workspace: &Path) -> Result<String, WorkspaceError> {
    let canonical = canonicalize_workspace_for_lock(workspace)?;
    let key = workspace_hash_key(&canonical);
    Ok(sha256_hex(&key))
}

fn canonicalize_workspace_for_lock(workspace: &Path) -> Result<PathBuf, WorkspaceError> {
    if !workspace.is_absolute() {
        return Err(WorkspaceError::AbsoluteDirectoryRequired);
    }
    match fs::canonicalize(workspace) {
        Ok(canonical) => Ok(canonical),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut tail = Vec::new();
            let mut cursor = workspace;
            while let Err(err) = fs::symlink_metadata(cursor) {
                if err.kind() != io::ErrorKind::NotFound {
                    return Err(err.into());
                }
                let Some(name) = cursor.file_name() else {
                    return Ok(workspace.to_path_buf());
                };
                tail.push(name.to_os_string());
                let Some(parent) = cursor.parent() else {
                    return Ok(workspace.to_path_buf());
                };
                cursor = parent;
            }
            let mut resolved = fs::canonicalize(cursor)?;
            for segment in tail.into_iter().rev() {
                resolved.push(segment);
            }
            Ok(resolved)
        }
        Err(error) => Err(error.into()),
    }
}

fn workspace_hash_key(canonical: &Path) -> Vec<u8> {
    #[cfg(windows)]
    {
        let mut text = canonical.as_os_str().to_string_lossy().replace('/', "\\");
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            text = format!(r"\\{rest}");
        } else if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            text = rest.to_owned();
        }
        while text.len() > 3 && text.ends_with('\\') {
            text.pop();
        }
        let mut bytes = text.into_bytes();
        bytes.make_ascii_lowercase();
        bytes
    }
    #[cfg(not(windows))]
    {
        let mut bytes = canonical.as_os_str().as_encoded_bytes().to_vec();
        while bytes.len() > 1 && bytes.last() == Some(&b'/') {
            bytes.pop();
        }
        bytes
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut hex = String::with_capacity(64);
    use fmt::Write as _;
    for byte in digest.as_ref() {
        write!(hex, "{byte:02x}").expect("formatting into String cannot fail");
    }
    hex
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceError {
    AbsoluteDirectoryRequired,
    NotDirectory,
    PrivateDirectoryOverlapsWorkspace,
    AlreadyOwned,
    LinkedMetadata,
    InvalidBinding,
    UnsupportedBinding,
    BindingMismatch,
    DirectoryRoleConflict,
    OriginalWorkspaceExists,
    RebindPreviewChanged,
    RebindOperationConflict,
    RebindBackupIncomplete,
    Io(io::ErrorKind),
}

impl fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AbsoluteDirectoryRequired => "workspace and private directories must be absolute",
            Self::NotDirectory => "workspace and private state must be existing directories",
            Self::PrivateDirectoryOverlapsWorkspace => {
                "private state must not overlap the shared workspace"
            }
            Self::AlreadyOwned => "another Lab owner already holds this workspace",
            Self::LinkedMetadata => "Lab ownership or session metadata must not use linked paths",
            Self::InvalidBinding => "workspace ownership metadata requires reconciliation",
            Self::UnsupportedBinding => "workspace ownership format is not supported",
            Self::BindingMismatch => {
                "workspace is bound to a different project or private directory"
            }
            Self::DirectoryRoleConflict => "directory is already bound to a different Lab role",
            Self::OriginalWorkspaceExists => {
                "the original workspace still exists; close and move it before rebinding"
            }
            Self::RebindPreviewChanged => "Lab bindings changed after the workspace rebind preview",
            Self::RebindOperationConflict => "this rebind backup belongs to another operation",
            Self::RebindBackupIncomplete => {
                "workspace rebind originals or manifest require reconciliation"
            }
            Self::Io(_) => "workspace ownership operation failed",
        })
    }
}

impl Error for WorkspaceError {}

impl From<io::Error> for WorkspaceError {
    fn from(value: io::Error) -> Self {
        Self::Io(value.kind())
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    format: u32,
    project: String,
    workspace: PathBuf,
    private_directory: PathBuf,
}

/// Identity read from an existing workspace marker without acquiring a Lab
/// owner or creating private state. Paths are the recorded binding, including
/// the original workspace when the user has moved its directory.
#[derive(Clone, PartialEq, Eq)]
pub struct WorkspaceBindingIdentity {
    project: ProjectId,
    workspace: PathBuf,
    private_directory: PathBuf,
}

impl fmt::Debug for WorkspaceBindingIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceBindingIdentity")
            .field("project", &self.project)
            .finish_non_exhaustive()
    }
}

impl WorkspaceBindingIdentity {
    pub fn project(&self) -> &ProjectId {
        &self.project
    }
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }
    pub fn private_directory(&self) -> &Path {
        &self.private_directory
    }
}

/// Releases the advisory OS lock explicitly before closing the descriptor so
/// a sibling thread's concurrent Unix `fork()->execve()` cannot briefly keep a
/// dropped `flock(2)` alive through an inherited `O_CLOEXEC` handle.
#[derive(Debug)]
pub(super) struct OwnerLock(File);

impl Drop for OwnerLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Holds the OS lock for the entire host lifetime. The persistent lock file is
/// never unlinked: deleting an unlocked file is not a way to recover an owner.
/// Canonical paths coalesce ordinary aliases; this is not a hostile-process
/// filesystem sandbox and does not protect against arbitrary directory mutation.
pub struct WorkspaceLease {
    _owners: [OwnerLock; 2],
    project: ProjectId,
    workspace: PathBuf,
    private_directory: PathBuf,
}

/// A conversation shares its Project's workspace lease, but owns a distinct
/// private state directory and binding. It never takes a second workspace lock.
pub struct ConversationLease {
    _owner: OwnerLock,
    _project: Arc<WorkspaceLease>,
    private_directory: PathBuf,
}

impl fmt::Debug for ConversationLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConversationLease").finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct ConversationBinding {
    format: u32,
    project: String,
    conversation: String,
    workspace: PathBuf,
    private_directory: PathBuf,
}

impl ConversationLease {
    pub fn acquire(
        project: Arc<WorkspaceLease>,
        conversation: &str,
    ) -> Result<Self, WorkspaceError> {
        validate_conversation_id(conversation)?;
        let root = owned_directory(project.private_directory(), "conversations")?;
        let private_directory = owned_directory(&root, conversation)?;
        let as_workspace_dir = workspace_lock_dir(&private_directory)?;
        let _as_workspace_lock =
            try_lock_existing_owner(&as_workspace_dir.join(WORKSPACE_OWNER_FILE))?;
        match fs::symlink_metadata(as_workspace_dir.join(WORKSPACE_OWNER_BINDING)) {
            Ok(_) => return Err(WorkspaceError::DirectoryRoleConflict),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let owner = lock_owner(&private_directory.join(OWNER_FILE))?;
        for binding in [OWNER_BINDING, PRIVATE_BINDING] {
            match fs::symlink_metadata(private_directory.join(binding)) {
                Ok(_) => return Err(WorkspaceError::DirectoryRoleConflict),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        check_app_database(&private_directory)?;
        let binding = ConversationBinding {
            format: 1,
            project: project.project().as_str().into(),
            conversation: conversation.into(),
            workspace: project.workspace().into(),
            private_directory: private_directory.clone(),
        };
        let path = private_directory.join(CONVERSATION_BINDING);
        match open_existing(&path)? {
            Some(file) => {
                if file.metadata()?.len() > MAX_BINDING_BYTES {
                    return Err(WorkspaceError::InvalidBinding);
                }
                let mut bytes = Vec::new();
                file.take(MAX_BINDING_BYTES + 1).read_to_end(&mut bytes)?;
                let existing: ConversationBinding =
                    serde_json::from_slice(&bytes).map_err(|_| WorkspaceError::InvalidBinding)?;
                if existing != binding {
                    return Err(WorkspaceError::BindingMismatch);
                }
            }
            None => publish_binding(
                &path,
                &serde_json::to_vec(&binding).map_err(|_| WorkspaceError::InvalidBinding)?,
            )?,
        }
        Ok(Self {
            _owner: owner,
            _project: project,
            private_directory,
        })
    }

    pub fn private_directory(&self) -> &Path {
        &self.private_directory
    }
}

impl fmt::Debug for WorkspaceLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceLease").finish_non_exhaustive()
    }
}

impl WorkspaceLease {
    /// Reads only the existing workspace owner marker, checking the private
    /// lock store first and falling back to a legacy in-workspace marker. A
    /// missing marker is unregistered; an invalid or linked marker requires
    /// reconciliation.
    pub fn read_workspace_binding(
        workspace: &Path,
    ) -> Result<Option<WorkspaceBindingIdentity>, WorkspaceError> {
        if !workspace.is_absolute() {
            return Err(WorkspaceError::AbsoluteDirectoryRequired);
        }
        let bucket_binding = workspace_lock_dir(workspace)?.join(WORKSPACE_OWNER_BINDING);
        let binding = match read_binding(&bucket_binding)? {
            Some(binding) => Some(binding),
            None => read_binding(&workspace.join(OWNER_BINDING))?,
        };
        let Some(binding) = binding else {
            return Ok(None);
        };
        if !binding.workspace.is_absolute() || !binding.private_directory.is_absolute() {
            return Err(WorkspaceError::InvalidBinding);
        }
        if binding.private_directory.starts_with(&binding.workspace)
            || binding.workspace.starts_with(&binding.private_directory)
        {
            return Err(WorkspaceError::PrivateDirectoryOverlapsWorkspace);
        }
        Ok(Some(WorkspaceBindingIdentity {
            project: ProjectId::new(binding.project).map_err(|_| WorkspaceError::InvalidBinding)?,
            workspace: binding.workspace,
            private_directory: binding.private_directory,
        }))
    }

    /// Both directories must exist. A private directory cannot contain, or be
    /// contained by, the workspace. Existing bindings are checked, never replaced.
    pub fn acquire(
        workspace: &Path,
        private_directory: &Path,
        project: ProjectId,
    ) -> Result<Self, WorkspaceError> {
        let workspace = canonical_directory(workspace)?;
        let private_directory = canonical_directory(private_directory)?;
        if private_directory.starts_with(&workspace) || workspace.starts_with(&private_directory) {
            return Err(WorkspaceError::PrivateDirectoryOverlapsWorkspace);
        }
        let expected = Binding {
            format: 1,
            project: project.as_str().into(),
            workspace: workspace.clone(),
            private_directory: private_directory.clone(),
        };
        let encoded = serde_json::to_vec(&expected).map_err(|_| WorkspaceError::InvalidBinding)?;
        if encoded.len() as u64 > MAX_BINDING_BYTES {
            return Err(WorkspaceError::InvalidBinding);
        }
        // Empty, persistent lock files have no initialization payload. A contender
        // winning the first-create/first-lock race can initialize valid bindings.
        let lock_dir = ensure_workspace_lock_dir(&workspace)?;
        let workspace_owner = lock_owner(&lock_dir.join(WORKSPACE_OWNER_FILE))?;
        // Check any legacy in-workspace lock without creating or following links.
        // An older PrismLab binary (or a private-state role using this directory)
        // holding `.prismlab-owner.lock` still collides with AlreadyOwned.
        let legacy_lock_path = workspace.join(OWNER_FILE);
        let legacy_workspace_lock = try_lock_existing_owner(&legacy_lock_path)?;
        // Ensure `private_directory` is not currently held or bound as a shared
        // workspace before creating `.prismlab-owner.lock` inside it.
        let private_as_workspace_dir = workspace_lock_dir(&private_directory)?;
        let _private_as_workspace_lock =
            try_lock_existing_owner(&private_as_workspace_dir.join(WORKSPACE_OWNER_FILE))?;
        match fs::symlink_metadata(private_as_workspace_dir.join(WORKSPACE_OWNER_BINDING)) {
            Ok(_) => return Err(WorkspaceError::DirectoryRoleConflict),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        match fs::symlink_metadata(private_directory.join(OWNER_BINDING)) {
            Ok(_) => {
                let _ = try_lock_existing_owner(&private_directory.join(OWNER_FILE))?;
                return Err(WorkspaceError::DirectoryRoleConflict);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let private_owner = lock_owner(&private_directory.join(OWNER_FILE))?;
        for conflicting in [
            workspace.join(PRIVATE_BINDING),
            private_directory.join(OWNER_BINDING),
            workspace.join(CONVERSATION_BINDING),
            private_directory.join(CONVERSATION_BINDING),
        ] {
            match fs::symlink_metadata(conflicting) {
                Ok(_) => return Err(WorkspaceError::DirectoryRoleConflict),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        check_app_database(&private_directory)?;
        let workspace_binding = lock_dir.join(WORKSPACE_OWNER_BINDING);
        let legacy_binding = workspace.join(OWNER_BINDING);
        let private_binding = private_directory.join(PRIVATE_BINDING);
        // Validate every binding before writing or deleting anything. A failed
        // attempt cannot permanently bind a new workspace or delete legacy data.
        let workspace_exists = validate_binding(&workspace_binding, &expected)?;
        let legacy_binding_exists = validate_binding(&legacy_binding, &expected)?;
        let private_exists = validate_binding(&private_binding, &expected)?;
        if !workspace_exists {
            publish_binding(&workspace_binding, &encoded)?;
        }
        if !private_exists {
            publish_binding(&private_binding, &encoded)?;
        }
        // Clean up validated legacy files from the workspace only after the new
        // private binding is durably synced and while holding the new lock.
        if legacy_binding_exists {
            remove_safe_legacy_file(&legacy_binding)?;
        }
        if let Some(legacy_lock) = legacy_workspace_lock {
            drop(legacy_lock);
            remove_safe_legacy_file(&legacy_lock_path)?;
        }
        Ok(Self {
            _owners: [workspace_owner, private_owner],
            project,
            workspace,
            private_directory,
        })
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }
    pub fn private_directory(&self) -> &Path {
        &self.private_directory
    }
    pub fn project(&self) -> &ProjectId {
        &self.project
    }
    pub fn database_path(&self) -> PathBuf {
        self.private_directory.join("lab.sqlite")
    }

    /// Uses reversible byte encoding, not an ID interpreted as a filesystem path.
    /// Existing session directories remain in place; links/reparse points fail.
    pub fn session_directory(&self, session: &SessionId) -> Result<PathBuf, WorkspaceError> {
        let root = owned_directory(&self.private_directory, "sessions")?;
        let mut name = String::from("session-");
        use fmt::Write as _;
        for byte in session.as_str().as_bytes() {
            write!(name, "{byte:02x}").expect("formatting into String cannot fail");
        }
        owned_directory(&root, &name)
    }
}

fn validate_conversation_id(conversation: &str) -> Result<(), WorkspaceError> {
    if conversation.is_empty()
        || conversation == "default"
        || conversation.len() > 128
        || !conversation
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(WorkspaceError::InvalidBinding);
    }
    Ok(())
}

fn canonical_directory(path: &Path) -> Result<PathBuf, WorkspaceError> {
    if !path.is_absolute() {
        return Err(WorkspaceError::AbsoluteDirectoryRequired);
    }
    let canonical = fs::canonicalize(path)?;
    if !canonical.is_dir() {
        return Err(WorkspaceError::NotDirectory);
    }
    Ok(canonical)
}

fn linked(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT covers junctions as well as symlinks.
        metadata.file_attributes() & 0x0000_0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn check_regular_metadata(metadata: &Metadata) -> Result<(), WorkspaceError> {
    if linked(metadata) {
        return Err(WorkspaceError::LinkedMetadata);
    }
    if !metadata.is_file() {
        return Err(WorkspaceError::InvalidBinding);
    }
    Ok(())
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Share read/write, not deletion; inspect rather than follow reparse leafs.
        options
            .share_mode(0x0000_0001 | 0x0000_0002)
            .custom_flags(0x0020_0000);
    }
    options
}

fn check_file(file: &File) -> Result<(), WorkspaceError> {
    let metadata = file.metadata()?;
    check_regular_metadata(&metadata)?;
    #[cfg(windows)]
    let links = winapi_util::file::information(file)?.number_of_links();
    #[cfg(unix)]
    let links = {
        use std::os::unix::fs::MetadataExt;
        metadata.nlink()
    };
    if links != 1 {
        return Err(WorkspaceError::LinkedMetadata);
    }
    Ok(())
}

fn open_existing(path: &Path) -> Result<Option<File>, WorkspaceError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => check_regular_metadata(&metadata)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let file = options().open(path)?;
    check_file(&file)?;
    Ok(Some(file))
}

fn check_app_database(private: &Path) -> Result<(), WorkspaceError> {
    for name in [
        "lab.sqlite",
        "lab.sqlite-wal",
        "lab.sqlite-shm",
        "lab.sqlite-journal",
    ] {
        drop(open_existing(&private.join(name))?);
    }
    Ok(())
}

fn try_lock_existing_owner(path: &Path) -> Result<Option<OwnerLock>, WorkspaceError> {
    let Some(file) = open_existing(path)? else {
        return Ok(None);
    };
    if file.metadata()?.len() != 0 {
        return Err(WorkspaceError::InvalidBinding);
    }
    match file.try_lock() {
        Ok(()) => Ok(Some(OwnerLock(file))),
        Err(TryLockError::WouldBlock) => Err(WorkspaceError::AlreadyOwned),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn remove_safe_legacy_file(path: &Path) -> Result<(), WorkspaceError> {
    let Some(file) = open_existing(path)? else {
        return Ok(());
    };
    drop(file);
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn lock_owner(path: &Path) -> Result<OwnerLock, WorkspaceError> {
    // Also reject a pre-existing linked leaf before opening it for write access.
    drop(open_existing(path)?);
    let file = options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    check_file(&file)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(WorkspaceError::AlreadyOwned),
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    let guard = OwnerLock(file);
    if guard.0.metadata()?.len() != 0 {
        return Err(WorkspaceError::InvalidBinding);
    }
    Ok(guard)
}

fn validate_binding(path: &Path, expected: &Binding) -> Result<bool, WorkspaceError> {
    let Some(existing) = read_binding(path)? else {
        return Ok(false);
    };
    if &existing != expected {
        return Err(WorkspaceError::BindingMismatch);
    }
    Ok(true)
}

fn read_binding(path: &Path) -> Result<Option<Binding>, WorkspaceError> {
    let Some(file) = open_existing(path)? else {
        return Ok(None);
    };
    if file.metadata()?.len() > MAX_BINDING_BYTES {
        return Err(WorkspaceError::InvalidBinding);
    }
    let mut bytes = Vec::new();
    file.take(MAX_BINDING_BYTES + 1).read_to_end(&mut bytes)?;
    parse_binding(&bytes).map(Some)
}

fn parse_binding(bytes: &[u8]) -> Result<Binding, WorkspaceError> {
    if bytes.len() as u64 > MAX_BINDING_BYTES {
        return Err(WorkspaceError::InvalidBinding);
    }
    let binding: Binding =
        serde_json::from_slice(bytes).map_err(|_| WorkspaceError::InvalidBinding)?;
    if binding.format != 1 {
        return Err(WorkspaceError::UnsupportedBinding);
    }
    Ok(binding)
}

fn publish_binding(path: &Path, bytes: &[u8]) -> Result<(), WorkspaceError> {
    let mut file = options().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn owned_directory(parent: &Path, name: &str) -> Result<PathBuf, WorkspaceError> {
    let path = parent.join(name);
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(&path)?;
    if linked(&metadata) {
        return Err(WorkspaceError::LinkedMetadata);
    }
    if !metadata.is_dir() {
        return Err(WorkspaceError::NotDirectory);
    }
    let canonical = fs::canonicalize(path)?;
    if canonical.parent() != Some(parent) {
        return Err(WorkspaceError::LinkedMetadata);
    }
    Ok(canonical)
}
