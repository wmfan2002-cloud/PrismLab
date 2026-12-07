//! Read-only metadata and immutable content from registered private storage.
//! No directory, database, migration or native session is created here.

use std::{
    collections::BTreeSet,
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read},
    ops::Deref,
    path::{Component, Path, PathBuf, Prefix},
    time::{Duration, SystemTime},
};

use rusqlite::{Connection, OpenFlags};

use crate::{
    CollaborationError as E, ConversationRegistration, DEFAULT_CONVERSATION, LabState,
    ProjectController, ProjectRegistration,
    material_files::{linked, normalized_relative, protected_path},
};

const SQLITE_SUFFIXES: [&str; 4] = ["", "-wal", "-shm", "-journal"];
const SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
const NATIVE_CONFIGURATION_ENV: [&str; 7] = [
    "CODEX_HOME",
    "CODEX_SQLITE_HOME",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_TMPDIR",
    "PI_CODING_AGENT_DIR",
    "OPENCODE_CONFIG_DIR",
    "OPENCODE_CONFIG",
];

/// The connection closes before its checked files and directory guards drop.
/// Content may change under SQLite's read transaction; filesystem aliases may not.
pub struct ReadOnlyPrivateDatabase {
    connection: Connection,
    directory: GuardedDirectory,
    basename: String,
    files: Vec<CheckedFile>,
}

impl fmt::Debug for ReadOnlyPrivateDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadOnlyPrivateDatabase")
            .finish_non_exhaustive()
    }
}

impl Deref for ReadOnlyPrivateDatabase {
    type Target = Connection;

    fn deref(&self) -> &Self::Target {
        &self.connection
    }
}

impl ReadOnlyPrivateDatabase {
    /// Recheck identities after extracting a result, before using it. Ordinary
    /// SQLite writes do not change a file's identity and remain permitted.
    pub fn verify_paths(&self) -> Result<(), E> {
        self.directory.verify()?;
        for file in &self.files {
            file.verify(&self.directory)?;
        }
        for suffix in SQLITE_SUFFIXES {
            let path = self
                .directory
                .path
                .join(format!("{}{suffix}", self.basename));
            if self.files.iter().all(|file| file.path != path) {
                let _ = checked_file(&self.directory, &path, true)?;
            }
        }
        Ok(())
    }
}

/// None is an observed absent database, not an unreadable or unsafe one.
/// Existing SQLite sidecars are guarded too; READ_ONLY never creates a main DB.
pub fn read_private_database(
    directory: &Path,
    basename: &str,
) -> Result<Option<ReadOnlyPrivateDatabase>, E> {
    let name = normalized_relative(basename).map_err(|_| E::InvalidInput)?;
    if name.contains('/') || !name.to_ascii_lowercase().ends_with(".sqlite") {
        return Err(E::InvalidInput);
    }
    let Some(directory) = GuardedDirectory::open(directory)? else {
        return Ok(None);
    };
    let mut files = vec![];
    for suffix in SQLITE_SUFFIXES {
        if let Some(file) = checked_file(
            &directory,
            &directory.path.join(format!("{name}{suffix}")),
            true,
        )? {
            files.push(file);
        }
    }
    let main = directory.path.join(&name);
    if files.iter().all(|file| file.path != main) {
        directory.verify()?;
        return if files.is_empty() {
            Ok(None)
        } else {
            Err(E::CorruptStore)
        };
    }
    let connection = Connection::open_with_flags(
        &main,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(Duration::from_millis(150))?;
    connection.pragma_update(None, "query_only", true)?;
    // SQLite or another active connection may have opened a sidecar meanwhile.
    // Retain every sidecar present at this boundary before returning the reader.
    for suffix in SQLITE_SUFFIXES {
        let path = directory.path.join(format!("{name}{suffix}"));
        if files.iter().all(|file| file.path != path)
            && let Some(file) = checked_file(&directory, &path, true)?
        {
            files.push(file);
        }
    }
    let reader = ReadOnlyPrivateDatabase {
        connection,
        directory,
        basename: name,
        files,
    };
    reader.verify_paths()?;
    Ok(Some(reader))
}

/// Reads the complete snapshot within both the caller's budget and 16 MiB.
/// A partial, changed or unavailable snapshot returns an error.
pub fn read_private_snapshot(directory: &Path, name: &str, budget: usize) -> Result<Vec<u8>, E> {
    if !name.starts_with("content-")
        || name.len() == "content-".len()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(E::InvalidInput);
    }
    let Some(directory) = GuardedDirectory::open(&directory.join("material-content"))? else {
        return Err(E::MaterialContentUnavailable);
    };
    let Some(mut source) = checked_file(&directory, &directory.path.join(name), false)? else {
        return Err(E::MaterialContentUnavailable);
    };
    let before = content_stamp(&source.file)?;
    let limit = budget.min(SNAPSHOT_BYTES);
    if before.length > limit as u64 {
        return Err(E::MaterialContentUnavailable);
    }
    let mut bytes = Vec::with_capacity(before.length as usize);
    (&mut source.file)
        .take(limit as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| E::MaterialContentUnavailable)?;
    if bytes.len() as u64 != before.length || content_stamp(&source.file)? != before {
        return Err(E::MaterialSourceChanged);
    }
    source.verify(&directory).map_err(snapshot_changed)?;
    let current = file_options(false)
        .open(&source.path)
        .map_err(|_| E::MaterialSourceChanged)?;
    if content_stamp(&current).map_err(snapshot_changed)? != before {
        return Err(E::MaterialSourceChanged);
    }
    directory.verify().map_err(snapshot_changed)?;
    Ok(bytes)
}

/// The registered configurations of the entire Project, including closed
/// conversations and immutable old instance versions. Only path metadata is read.
pub fn project_configuration_roots(
    registration: &ProjectRegistration,
    identities: &[ConversationRegistration],
) -> Result<Vec<PathBuf>, E> {
    let mut conversations = BTreeSet::from([DEFAULT_CONVERSATION.to_owned()]);
    for identity in identities {
        if identity.project_id != registration.project_id {
            return Err(E::Forbidden);
        }
        if identity.conversation_id != DEFAULT_CONVERSATION
            && (identity.conversation_id.is_empty()
                || identity.conversation_id.len() > 128
                || !identity
                    .conversation_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
        {
            return Err(E::CorruptStore);
        }
        conversations.insert(identity.conversation_id.clone());
    }
    let mut roots = BTreeSet::new();
    for conversation in conversations {
        let directory = if conversation == DEFAULT_CONVERSATION {
            registration.private_state.clone()
        } else {
            registration
                .private_state
                .join("conversations")
                .join(conversation)
        };
        let Some(database) = read_private_database(&directory, "collaboration.sqlite")? else {
            continue;
        };
        let transaction = database.unchecked_transaction()?;
        let (project, state_project, instances, versions): (
            String,
            String,
            String,
            Option<String>,
        ) = transaction
            .query_row(
                "SELECT project,
                        json_extract(state,'$.project_id'),
                        json_type(state,'$.instances'),
                        json_type(state,'$.instance_versions')
                 FROM lab_state WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(|_| E::CorruptStore)?;
        if project != registration.project_id
            || state_project != registration.project_id
            || instances != "object"
            || versions.as_deref().is_some_and(|kind| kind != "object")
        {
            return Err(E::CorruptStore);
        }
        let invalid: u64 = transaction
            .query_row(
                "SELECT
                    (SELECT count(*) FROM lab_state s,json_each(s.state,'$.instances') i
                     WHERE s.singleton=1 AND i.type!='object') +
                    (SELECT count(*) FROM lab_state s,json_each(s.state,'$.instance_versions') i
                     WHERE s.singleton=1 AND i.type!='object') +
                    (SELECT count(*) FROM lab_state s,json_each(s.state,'$.instance_versions') i,
                                          json_each(i.value) v
                     WHERE s.singleton=1 AND v.type!='object')",
                [],
                |row| row.get(0),
            )
            .map_err(|_| E::CorruptStore)?;
        if invalid != 0 {
            return Err(E::CorruptStore);
        }
        let mut query = transaction
            .prepare(
                "WITH instances AS (
                    SELECT i.value AS record FROM lab_state s,json_each(s.state,'$.instances') i
                    WHERE s.singleton=1
                    UNION ALL
                    SELECT v.value AS record FROM lab_state s,json_each(s.state,'$.instance_versions') i,
                                               json_each(i.value) v
                    WHERE s.singleton=1
                 )
                 SELECT json_type(record,'$.profile.selection.source.source_root'),
                        json_extract(record,'$.profile.selection.source.source_root'),
                        json_type(record,'$.profile.selection.source.global_config_file'),
                        json_extract(record,'$.profile.selection.source.global_config_file')
                 FROM instances",
            )
            .map_err(|_| E::CorruptStore)?;
        for row in query.query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })? {
            let (kind, root, global_kind, global) = row.map_err(|_| E::CorruptStore)?;
            add_root(&mut roots, kind.as_deref(), root.as_deref())?;
            add_root(&mut roots, global_kind.as_deref(), global.as_deref())?;
        }
        drop(query);
        transaction.commit()?;
        database.verify_paths()?;
    }
    add_environment_roots(&mut roots);
    Ok(roots.into_iter().collect())
}

/// Same sensitive-path policy as material capture; worktree exceptions remain.
pub fn workspace_path_protected(relative: &str) -> bool {
    protected_path(relative)
}

impl ProjectController {
    pub(crate) fn material_configuration_roots(&self) -> Result<Vec<PathBuf>, E> {
        if let Some(catalog) = &self.shared_catalog {
            let identities = {
                let catalog = catalog.lock().map_err(|_| E::Storage)?;
                let registered = catalog.project(&self.registration.project_id)?;
                if registered.workspace != self.registration.workspace
                    || registered.private_state != self.registration.private_state
                {
                    return Err(E::ProjectWorkspaceConflict);
                }
                catalog.conversations(&self.registration.project_id)?
            };
            project_configuration_roots(&self.registration, &identities)
        } else {
            configuration_roots_from_state(&self.state()?)
        }
    }
}

fn configuration_roots_from_state(state: &LabState) -> Result<Vec<PathBuf>, E> {
    let mut roots = BTreeSet::new();
    for instance in state.instances.values().chain(
        state
            .instance_versions
            .values()
            .flat_map(|versions| versions.values()),
    ) {
        if let Some(profile) = &instance.profile {
            for key in ["source_root", "global_config_file"] {
                if let Some(value) = profile.pointer(&format!("/selection/source/{key}")) {
                    if value.is_null() {
                        continue;
                    }
                    add_root(
                        &mut roots,
                        Some("text"),
                        Some(value.as_str().ok_or(E::CorruptStore)?),
                    )?;
                }
            }
        }
    }
    add_environment_roots(&mut roots);
    Ok(roots.into_iter().collect())
}

fn add_environment_roots(roots: &mut BTreeSet<PathBuf>) {
    for variable in NATIVE_CONFIGURATION_ENV {
        if let Some(value) = std::env::var_os(variable) {
            roots.insert(PathBuf::from(value));
        }
    }
}

fn add_root(
    roots: &mut BTreeSet<PathBuf>,
    kind: Option<&str>,
    value: Option<&str>,
) -> Result<(), E> {
    if matches!(kind, None | Some("null")) && value.is_none() {
        return Ok(());
    }
    let value = value
        .filter(|value| !value.is_empty() && !value.chars().any(char::is_control))
        .ok_or(E::CorruptStore)?;
    let path = PathBuf::from(value);
    if kind != Some("text") {
        return Err(E::CorruptStore);
    }
    roots.insert(path);
    Ok(())
}

struct GuardedDirectory {
    path: PathBuf,
    canonical: PathBuf,
    guards: Vec<DirectoryGuard>,
}

struct DirectoryGuard {
    path: PathBuf,
    file: File,
    identity: FileIdentity,
}

impl GuardedDirectory {
    fn open(path: &Path) -> Result<Option<Self>, E> {
        if !path.is_absolute()
            || path
                .components()
                .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
        {
            return Err(E::InvalidInput);
        }
        let mut current = PathBuf::new();
        let mut guards = vec![];
        for component in path.components() {
            current.push(component);
            // Windows treats a verbatim drive prefix (\\?\C:) as having an
            // implicit root. It is not an openable directory until RootDir
            // adds the separator; canonical Project paths use this spelling.
            if matches!(component, Component::Prefix(prefix)
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            {
                continue;
            }
            if !current.has_root() {
                continue;
            }
            let metadata = match fs::symlink_metadata(&current) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    for guard in &guards {
                        verify_directory(guard)?;
                    }
                    return Ok(None);
                }
                Err(_) => return Err(E::Storage),
            };
            if linked(&metadata) || !metadata.is_dir() {
                return Err(E::Forbidden);
            }
            #[cfg_attr(not(windows), allow(unused_mut))]
            let mut options = file_options(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.custom_flags(0x0200_0000 | 0x0020_0000);
            }
            let file = options.open(&current).map_err(|_| E::Storage)?;
            let identity = file_identity(&file, true)?;
            let guard = DirectoryGuard {
                path: current.clone(),
                file,
                identity,
            };
            verify_directory(&guard)?;
            guards.push(guard);
        }
        let canonical = fs::canonicalize(path).map_err(|_| E::Storage)?;
        let directory = Self {
            path: path.into(),
            canonical,
            guards,
        };
        directory.verify()?;
        Ok(Some(directory))
    }

    fn verify(&self) -> Result<(), E> {
        for guard in &self.guards {
            verify_directory(guard)?;
        }
        if fs::canonicalize(&self.path).map_err(|_| E::Storage)? != self.canonical {
            return Err(E::Forbidden);
        }
        Ok(())
    }
}

fn verify_directory(guard: &DirectoryGuard) -> Result<(), E> {
    if file_identity(&guard.file, true)? != guard.identity {
        return Err(E::Forbidden);
    }
    let metadata = fs::symlink_metadata(&guard.path).map_err(|_| E::Storage)?;
    if linked(&metadata) || !metadata.is_dir() {
        return Err(E::Forbidden);
    }
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut options = file_options(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0200_0000 | 0x0020_0000);
    }
    let file = options.open(&guard.path).map_err(|_| E::Storage)?;
    if file_identity(&file, true)? != guard.identity {
        return Err(E::Forbidden);
    }
    Ok(())
}

struct CheckedFile {
    file: File,
    path: PathBuf,
    identity: FileIdentity,
    share_writes: bool,
}

impl CheckedFile {
    fn verify(&self, directory: &GuardedDirectory) -> Result<(), E> {
        directory.verify()?;
        check_containment(directory, &self.path)?;
        if file_identity(&self.file, false)? != self.identity {
            return Err(E::Forbidden);
        }
        let current = file_options(self.share_writes)
            .open(&self.path)
            .map_err(|_| E::Storage)?;
        if file_identity(&current, false)? != self.identity {
            return Err(E::Forbidden);
        }
        Ok(())
    }
}

fn checked_file(
    directory: &GuardedDirectory,
    path: &Path,
    share_writes: bool,
) -> Result<Option<CheckedFile>, E> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if linked(&metadata) || !metadata.is_file() {
                return Err(E::Forbidden);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(E::Storage),
    }
    check_containment(directory, path)?;
    let file = file_options(share_writes)
        .open(path)
        .map_err(|_| E::Storage)?;
    let identity = file_identity(&file, false)?;
    let checked = CheckedFile {
        file,
        path: path.into(),
        identity,
        share_writes,
    };
    checked.verify(directory)?;
    Ok(Some(checked))
}

fn check_containment(directory: &GuardedDirectory, path: &Path) -> Result<(), E> {
    let metadata = fs::symlink_metadata(path).map_err(|_| E::Storage)?;
    if linked(&metadata) || !metadata.is_file() {
        return Err(E::Forbidden);
    }
    if !fs::canonicalize(path)
        .map_err(|_| E::Storage)?
        .starts_with(&directory.canonical)
    {
        return Err(E::Forbidden);
    }
    Ok(())
}

fn file_options(share_writes: bool) -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .share_mode(0x0000_0001 | if share_writes { 0x0000_0002 } else { 0 })
            .custom_flags(0x0020_0000);
    }
    #[cfg(not(windows))]
    let _ = share_writes;
    options
}

#[derive(PartialEq, Eq)]
struct FileIdentity {
    #[cfg(windows)]
    volume: u64,
    #[cfg(windows)]
    index: u64,
    #[cfg(windows)]
    created: Option<u64>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(any(windows, unix)))]
    created: SystemTime,
}

fn file_identity(file: &File, directory: bool) -> Result<FileIdentity, E> {
    let metadata = file.metadata().map_err(|_| E::Storage)?;
    if linked(&metadata)
        || (if directory {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        })
    {
        return Err(E::Forbidden);
    }
    #[cfg(windows)]
    let info = winapi_util::file::information(file).map_err(|_| E::Storage)?;
    #[cfg(windows)]
    if info.number_of_links() != 1 {
        return Err(E::Forbidden);
    }
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(unix)]
    if !directory && metadata.nlink() != 1 {
        return Err(E::Forbidden);
    }
    Ok(FileIdentity {
        #[cfg(windows)]
        volume: info.volume_serial_number(),
        #[cfg(windows)]
        index: info.file_index(),
        #[cfg(windows)]
        created: info.creation_time(),
        #[cfg(unix)]
        device: metadata.dev(),
        #[cfg(unix)]
        inode: metadata.ino(),
        #[cfg(not(any(windows, unix)))]
        created: metadata.created().map_err(|_| E::Storage)?,
    })
}

#[derive(PartialEq, Eq)]
struct ContentStamp {
    identity: FileIdentity,
    length: u64,
    modified: SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

fn content_stamp(file: &File) -> Result<ContentStamp, E> {
    let metadata: Metadata = file.metadata().map_err(|_| E::Storage)?;
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Ok(ContentStamp {
        identity: file_identity(file, false)?,
        length: metadata.len(),
        modified: metadata.modified().map_err(|_| E::Storage)?,
        #[cfg(unix)]
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    })
}

fn snapshot_changed(error: E) -> E {
    if error == E::Storage {
        error
    } else {
        E::MaterialSourceChanged
    }
}
