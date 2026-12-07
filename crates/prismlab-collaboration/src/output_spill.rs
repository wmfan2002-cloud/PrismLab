//! Private output spill storage and deterministic pre-compaction pruning.
//!
//! A spilled tool result stays paired with its original tool call: pruning
//! replaces only the old result body with a small locator and previews. Recent
//! turns and the newest user/assistant exchange remain untouched.

use std::{
    collections::{BTreeMap, HashSet},
    error::Error,
    fmt,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

use crate::fresh_id;

pub const SPILL_DIRECTORY_NAME: &str = "spills";
pub const MAX_SPILL_PREVIEW_BYTES: usize = 16 * 1024;
const SPILL_ID_RANDOM_BYTES_HEX: usize = 32;
const SPILL_ID_TIMESTAMP_DIGITS: usize = 20;
const MAX_SPILL_ID_ATTEMPTS: usize = 16;

/// Apply the existing credential-context and activity redactors to a complete
/// observed tool output before storing a redacted projection. No credential
/// configuration is read. Spill lengths and digests then describe this result.
pub fn redact_observed_output(text: &str) -> String {
    let text =
        prismlab_host::agent_config::ConfigBackupCapture::redact_credential_context(text);
    let mut redactor = crate::activity::Redactor::default();
    text.split_inclusive('\n')
        .map(|line| {
            let (body, ending) = if let Some(body) = line.strip_suffix("\r\n") {
                (body, "\r\n")
            } else if let Some(body) = line.strip_suffix('\n') {
                (body, "\n")
            } else {
                (line, "")
            };
            let mut redacted = redactor.line(body);
            redacted.push_str(ending);
            redacted
        })
        .collect()
}

/// Per-store size, total-retention and preview bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpillLimits {
    pub max_spill_bytes: u64,
    pub max_retained_bytes: u64,
    pub max_retained_entries: usize,
    pub preview_bytes: usize,
}

impl Default for SpillLimits {
    fn default() -> Self {
        Self {
            max_spill_bytes: 16 * 1024 * 1024,
            max_retained_bytes: 256 * 1024 * 1024,
            max_retained_entries: 1_024,
            preview_bytes: 512,
        }
    }
}

/// A stable reference to an output file stored outside the project workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpillLocator {
    pub spill_id: String,
    pub byte_len: u64,
    pub sha256: String,
    pub preview_head: String,
    pub preview_tail: String,
    pub retrieval_hint: String,
}

/// Owns the private `private_state/spills/` directory.
#[derive(Debug, Clone)]
pub struct SpillStore {
    spill_root: PathBuf,
    limits: SpillLimits,
    write_lock: Arc<Mutex<()>>,
}

impl SpillStore {
    /// Open this registered session's private spill store. Retention is scoped
    /// to the session, so independent channel owners never evict one another's
    /// in-flight spill batches. Resuming the session reuses the same directory.
    pub fn for_session(
        private_state_root: impl AsRef<Path>,
        workspace_root: impl AsRef<Path>,
        session_id: &str,
        limits: SpillLimits,
    ) -> Result<Self, SpillError> {
        let suffix = session_id
            .strip_prefix("session-")
            .ok_or(SpillError::InvalidConfiguration)?;
        if suffix.len() != 32
            || !suffix
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(SpillError::InvalidConfiguration);
        }
        let workspace = canonical_directory(workspace_root.as_ref())?;
        let metadata = fs::symlink_metadata(private_state_root.as_ref())?;
        if linked(&metadata) || !metadata.is_dir() {
            return Err(SpillError::PrivateStateNotDirectory);
        }
        let private = fs::canonicalize(private_state_root.as_ref())?;
        if private.starts_with(&workspace) {
            return Err(SpillError::WorkspaceOverlap);
        }
        let sessions = private_child_directory(&private, "context-output", &workspace)?;
        let session = private_child_directory(&sessions, session_id, &workspace)?;
        Self::new(session, workspace, limits)
    }

    /// Open or create a private spill directory below an existing private-state
    /// root, and verify that it is separate from the project workspace.
    pub fn new(
        private_state_root: impl AsRef<Path>,
        workspace_root: impl AsRef<Path>,
        limits: SpillLimits,
    ) -> Result<Self, SpillError> {
        if limits.max_spill_bytes == 0
            || limits.max_retained_bytes == 0
            || limits.max_retained_entries == 0
            || limits.preview_bytes > MAX_SPILL_PREVIEW_BYTES
        {
            return Err(SpillError::InvalidConfiguration);
        }

        let workspace_root = canonical_directory(workspace_root.as_ref())?;
        let private_state_root = private_state_root.as_ref();
        let private_meta = fs::symlink_metadata(private_state_root)?;
        if linked(&private_meta) || !private_meta.is_dir() {
            return Err(SpillError::PrivateStateNotDirectory);
        }
        let private_state_root = fs::canonicalize(private_state_root)?;
        if private_state_root.starts_with(&workspace_root) {
            return Err(SpillError::WorkspaceOverlap);
        }

        let requested_spill_root = private_state_root.join(SPILL_DIRECTORY_NAME);
        match fs::symlink_metadata(&requested_spill_root) {
            Ok(meta) if linked(&meta) || !meta.is_dir() => {
                return Err(SpillError::SpillDirectoryUnsafe);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                #[cfg(unix)]
                let builder = {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut builder = DirBuilder::new();
                    builder.mode(0o700);
                    builder
                };
                #[cfg(not(unix))]
                let builder = DirBuilder::new();
                builder.create(&requested_spill_root)?;
            }
            Err(error) => return Err(SpillError::Io(error)),
        }

        let spill_meta = fs::symlink_metadata(&requested_spill_root)?;
        if linked(&spill_meta) || !spill_meta.is_dir() {
            return Err(SpillError::SpillDirectoryUnsafe);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&requested_spill_root, fs::Permissions::from_mode(0o700))?;
        }

        let spill_root = fs::canonicalize(&requested_spill_root)?;
        if spill_root.starts_with(&workspace_root) || workspace_root.starts_with(&spill_root) {
            return Err(SpillError::WorkspaceOverlap);
        }

        Ok(Self {
            spill_root,
            limits,
            write_lock: Arc::new(Mutex::new(())),
        })
    }

    /// Store a UTF-8 tool output with exclusive creation and bounded retention.
    pub fn store_text(&self, output: &str) -> Result<SpillLocator, SpillError> {
        let _write_guard = self
            .write_lock
            .lock()
            .map_err(|_| SpillError::LockPoisoned)?;
        self.store_text_unlocked(output, &HashSet::new())
    }

    /// Read and verify a spill against its returned locator.
    pub fn read(&self, locator: &SpillLocator) -> Result<Vec<u8>, SpillError> {
        let bytes = self.read_id(&locator.spill_id)?;
        if bytes.len() as u64 != locator.byte_len || sha256_hex(&bytes) != locator.sha256 {
            return Err(SpillError::SpillIntegrityMismatch);
        }
        Ok(bytes)
    }

    /// Read a spill by identifier when the caller does not have its full
    /// locator. Use `read` when digest and length verification are required.
    pub fn read_id(&self, spill_id: &str) -> Result<Vec<u8>, SpillError> {
        if !valid_spill_id(spill_id) {
            return Err(SpillError::InvalidSpillId);
        }
        self.check_spill_directory()?;
        let path = self.spill_root.join(spill_id);
        let metadata = fs::symlink_metadata(&path).map_err(map_not_found)?;
        if linked(&metadata) || !metadata.is_file() {
            return Err(SpillError::SpillFileUnsafe);
        }
        if metadata.len() > self.limits.max_spill_bytes {
            return Err(SpillError::SpillFileTooLarge);
        }
        let bytes = fs::read(path).map_err(map_not_found)?;
        if bytes.len() as u64 != metadata.len() {
            return Err(SpillError::SpillIntegrityMismatch);
        }
        Ok(bytes)
    }

    /// The canonical location is exposed for service wiring and diagnostics.
    pub fn directory(&self) -> &Path {
        &self.spill_root
    }

    fn store_text_unlocked(
        &self,
        output: &str,
        protected_ids: &HashSet<String>,
    ) -> Result<SpillLocator, SpillError> {
        let bytes = output.as_bytes();
        if bytes.len() as u64 > self.limits.max_spill_bytes {
            return Err(SpillError::OutputTooLarge);
        }
        if bytes.len() as u64 > self.limits.max_retained_bytes {
            return Err(SpillError::RetentionCapacity);
        }
        for _ in 0..MAX_SPILL_ID_ATTEMPTS {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| SpillError::ClockUnavailable)?
                .as_millis();
            let nonce = fresh_id("").map_err(|_| SpillError::RandomIdUnavailable)?;
            let spill_id = format!("{timestamp:020}-{nonce}");
            let mut protected = protected_ids.clone();
            protected.insert(spill_id.clone());
            match self.write_spill_with_id(&spill_id, bytes, &protected) {
                Ok(locator) => return Ok(locator),
                Err(SpillError::AlreadyExists) => continue,
                Err(error) => return Err(error),
            }
        }
        Err(SpillError::IdCollisionLimit)
    }

    fn write_spill_with_id(
        &self,
        spill_id: &str,
        bytes: &[u8],
        protected_ids: &HashSet<String>,
    ) -> Result<SpillLocator, SpillError> {
        if !valid_spill_id(spill_id) {
            return Err(SpillError::InvalidSpillId);
        }
        if bytes.len() as u64 > self.limits.max_spill_bytes {
            return Err(SpillError::OutputTooLarge);
        }
        if bytes.len() as u64 > self.limits.max_retained_bytes {
            return Err(SpillError::RetentionCapacity);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| SpillError::OutputNotUtf8)?;

        self.check_spill_directory()?;
        let path = self.spill_root.join(spill_id);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                SpillError::AlreadyExists
            } else {
                SpillError::Io(error)
            }
        })?;

        if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(SpillError::Io(error));
        }
        drop(file);

        if let Err(error) = self.enforce_retention(protected_ids) {
            let _ = fs::remove_file(&path);
            return Err(error);
        }

        let preview_head = utf8_head(text, self.limits.preview_bytes).to_owned();
        let preview_tail = utf8_tail(text, self.limits.preview_bytes).to_owned();
        Ok(SpillLocator {
            spill_id: spill_id.to_owned(),
            byte_len: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            preview_head,
            preview_tail,
            retrieval_hint:
                "Pass this SpillLocator to SpillStore::read to retrieve the complete output."
                    .to_owned(),
        })
    }

    fn enforce_retention(&self, protected_ids: &HashSet<String>) -> Result<(), SpillError> {
        self.check_spill_directory()?;
        let mut spills = Vec::new();
        for entry in fs::read_dir(&self.spill_root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(spill_id) = name.to_str() else {
                continue;
            };
            if !valid_spill_id(spill_id) {
                continue;
            }
            let metadata = fs::symlink_metadata(entry.path())?;
            if linked(&metadata) || !metadata.is_file() {
                continue;
            }
            spills.push((spill_id.to_owned(), metadata.len()));
        }
        spills.sort_by(|left, right| left.0.cmp(&right.0));

        let total_bytes = spills
            .iter()
            .try_fold(0_u64, |sum, (_, size)| sum.checked_add(*size))
            .ok_or(SpillError::RetentionCapacity)?;
        let mut total_bytes = total_bytes;
        let mut count = spills.len();
        while count > self.limits.max_retained_entries
            || total_bytes > self.limits.max_retained_bytes
        {
            let Some(position) = spills
                .iter()
                .position(|(spill_id, _)| !protected_ids.contains(spill_id))
            else {
                return Err(SpillError::RetentionCapacity);
            };
            let (spill_id, byte_len) = spills.remove(position);
            fs::remove_file(self.spill_root.join(spill_id))?;
            count -= 1;
            total_bytes = total_bytes.saturating_sub(byte_len);
        }
        Ok(())
    }

    fn remove_spill(&self, spill_id: &str) {
        if valid_spill_id(spill_id) && self.check_spill_directory().is_ok() {
            let _ = fs::remove_file(self.spill_root.join(spill_id));
        }
    }

    /// Refuse a directory or ancestor redirected after this store was opened.
    fn check_spill_directory(&self) -> Result<(), SpillError> {
        let metadata = fs::symlink_metadata(&self.spill_root)?;
        if linked(&metadata)
            || !metadata.is_dir()
            || fs::canonicalize(&self.spill_root)? != self.spill_root
        {
            return Err(SpillError::SpillDirectoryUnsafe);
        }
        Ok(())
    }
}

/// An entry in the model-visible conversation projection used for pruning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneEntry {
    pub turn_index: u64,
    pub kind: PruneEntryKind,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PruneEntryKind {
    User,
    Assistant,
    ToolCall { call_id: String },
    ToolResult { call_id: String },
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneConfig {
    /// Target is measured as the sum of UTF-8 message-content bytes.
    pub target_context_bytes: u64,
    /// Keep all content in the newest distinct turn indices.
    pub preserve_recent_turns: usize,
}

/// Factual changes made by deterministic pre-compaction pruning.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PruneReport {
    pub pruned_entries: usize,
    pub bytes_saved: u64,
    pub target_reached: bool,
    /// Locators for the result bodies replaced in this call.
    pub spills: Vec<SpillLocator>,
}

/// Errors from storage or from malformed tool-pair history.
#[derive(Debug)]
pub enum PruneError {
    Spill(SpillError),
    InvalidToolPair { call_id: String },
    ContextSizeOverflow,
}

impl fmt::Display for PruneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spill(error) => write!(f, "{error}"),
            Self::InvalidToolPair { call_id } => {
                write!(
                    f,
                    "tool_call/tool_result pair is incomplete or duplicated: {call_id}"
                )
            }
            Self::ContextSizeOverflow => f.write_str("context byte total overflow"),
        }
    }
}

impl Error for PruneError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Spill(error) => Some(error),
            Self::InvalidToolPair { .. } | Self::ContextSizeOverflow => None,
        }
    }
}

impl From<SpillError> for PruneError {
    fn from(error: SpillError) -> Self {
        Self::Spill(error)
    }
}

/// Replace eligible older tool-result bodies with private spill locators until
/// the byte target is met or all safe candidates have been considered.
///
/// This transformation never removes entries. It validates every call/result
/// pair before writing anything, protects all content in recent turns and the
/// newest user/assistant exchange, and only publishes replacements after each
/// corresponding spill has been stored successfully.
pub fn prune_tool_outputs_before_compaction(
    entries: &mut [PruneEntry],
    config: PruneConfig,
    spill_store: &SpillStore,
) -> Result<PruneReport, PruneError> {
    validate_tool_pairs(entries)?;
    let total_bytes = context_bytes(entries)?;
    if total_bytes <= config.target_context_bytes {
        return Ok(PruneReport {
            target_reached: true,
            ..PruneReport::default()
        });
    }

    let protected_turns = protected_turns(entries, config.preserve_recent_turns);
    let mut candidates: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| match &entry.kind {
            PruneEntryKind::ToolResult { .. } if !protected_turns.contains(&entry.turn_index) => {
                Some(index)
            }
            _ => None,
        })
        .collect();
    candidates.sort_by_key(|index| (entries[*index].turn_index, *index));

    let mut predicted_total = total_bytes;
    let mut planned_bytes = 0_u64;
    let mut planned = Vec::new();
    for index in candidates {
        if predicted_total <= config.target_context_bytes
            || planned.len() == spill_store.limits.max_retained_entries
        {
            break;
        }
        let entry_bytes = entries[index].content.len() as u64;
        if entry_bytes > spill_store.limits.max_spill_bytes
            || entry_bytes > spill_store.limits.max_retained_bytes
        {
            continue;
        }
        let Some(next_planned_bytes) = planned_bytes.checked_add(entry_bytes) else {
            return Err(PruneError::ContextSizeOverflow);
        };
        if next_planned_bytes > spill_store.limits.max_retained_bytes {
            continue;
        }

        let placeholder = spill_placeholder(&dummy_locator(
            entries[index].content.as_str(),
            spill_store.limits.preview_bytes,
        ));
        let placeholder_bytes = placeholder.len() as u64;
        if placeholder_bytes >= entry_bytes {
            continue;
        }

        predicted_total = predicted_total.saturating_sub(entry_bytes - placeholder_bytes);
        planned_bytes = next_planned_bytes;
        planned.push(index);
    }

    let mut staged = Vec::with_capacity(planned.len());
    let mut protected_spills = HashSet::new();
    let mut report = PruneReport::default();
    let _write_guard = spill_store
        .write_lock
        .lock()
        .map_err(|_| SpillError::LockPoisoned)?;
    for index in planned {
        let original = entries[index].content.clone();
        match spill_store.store_text_unlocked(&original, &protected_spills) {
            Ok(locator) => {
                let replacement = spill_placeholder(&locator);
                if replacement.len() >= original.len() {
                    spill_store.remove_spill(&locator.spill_id);
                    continue;
                }
                report.bytes_saved = report
                    .bytes_saved
                    .checked_add((original.len() - replacement.len()) as u64)
                    .ok_or(PruneError::ContextSizeOverflow)?;
                protected_spills.insert(locator.spill_id.clone());
                report.spills.push(locator);
                staged.push((index, replacement));
            }
            Err(error) => {
                for locator in &report.spills {
                    spill_store.remove_spill(&locator.spill_id);
                }
                return Err(error.into());
            }
        }
    }

    for (index, replacement) in staged {
        entries[index].content = replacement;
        report.pruned_entries += 1;
    }
    let after_bytes = context_bytes(entries)?;
    report.bytes_saved = total_bytes.saturating_sub(after_bytes);
    report.target_reached = after_bytes <= config.target_context_bytes;
    Ok(report)
}

fn validate_tool_pairs(entries: &[PruneEntry]) -> Result<(), PruneError> {
    let mut pairs: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for entry in entries {
        match &entry.kind {
            PruneEntryKind::ToolCall { call_id } => {
                pairs.entry(call_id).or_default().0 += 1;
            }
            PruneEntryKind::ToolResult { call_id } => {
                pairs.entry(call_id).or_default().1 += 1;
            }
            _ => {}
        }
    }
    for (call_id, (calls, results)) in pairs {
        if call_id.trim().is_empty() || calls != 1 || results != 1 {
            return Err(PruneError::InvalidToolPair {
                call_id: call_id.to_owned(),
            });
        }
    }
    Ok(())
}

fn protected_turns(entries: &[PruneEntry], preserve_recent_turns: usize) -> HashSet<u64> {
    let mut turns: Vec<u64> = entries.iter().map(|entry| entry.turn_index).collect();
    turns.sort_unstable();
    turns.dedup();
    let mut protected: HashSet<u64> = turns
        .iter()
        .rev()
        .take(preserve_recent_turns)
        .copied()
        .collect();
    if let Some(latest_exchange) = entries
        .iter()
        .filter(|entry| {
            matches!(
                &entry.kind,
                PruneEntryKind::User | PruneEntryKind::Assistant
            )
        })
        .map(|entry| entry.turn_index)
        .max()
    {
        protected.insert(latest_exchange);
    }
    protected
}

fn context_bytes(entries: &[PruneEntry]) -> Result<u64, PruneError> {
    entries.iter().try_fold(0_u64, |sum, entry| {
        sum.checked_add(entry.content.len() as u64)
            .ok_or(PruneError::ContextSizeOverflow)
    })
}

fn spill_placeholder(locator: &SpillLocator) -> String {
    let mut placeholder = format!(
        "[Tool output spilled: {}; {} bytes; sha256 {}]",
        locator.spill_id,
        locator.byte_len,
        locator.sha256,
    );
    if !locator.preview_head.is_empty() {
        placeholder.push_str("\nPreview head:\n");
        placeholder.push_str(&locator.preview_head);
    }
    if !locator.preview_tail.is_empty() {
        placeholder.push_str("\nPreview tail:\n");
        placeholder.push_str(&locator.preview_tail);
    }
    placeholder.push('\n');
    placeholder.push_str(&locator.retrieval_hint);
    placeholder
}

fn dummy_locator(text: &str, preview_bytes: usize) -> SpillLocator {
    let spill_id = format!(
        "{}-{}",
        "0".repeat(SPILL_ID_TIMESTAMP_DIGITS),
        "0".repeat(SPILL_ID_RANDOM_BYTES_HEX)
    );
    SpillLocator {
        spill_id: spill_id.clone(),
        byte_len: text.len() as u64,
        sha256: "0".repeat(64),
        preview_head: utf8_head(text, preview_bytes).to_owned(),
        preview_tail: utf8_tail(text, preview_bytes).to_owned(),
        retrieval_hint:
            "Pass this SpillLocator to SpillStore::read to retrieve the complete output.".to_owned(),
    }
}

fn canonical_directory(path: &Path) -> Result<PathBuf, SpillError> {
    let metadata = fs::symlink_metadata(path)?;
    if linked(&metadata) || !metadata.is_dir() {
        return Err(SpillError::WorkspaceNotDirectory);
    }
    Ok(fs::canonicalize(path)?)
}

/// Create only one fixed or validated component beneath a canonical parent.
fn private_child_directory(
    parent: &Path,
    component: &str,
    workspace: &Path,
) -> Result<PathBuf, SpillError> {
    let parent_metadata = fs::symlink_metadata(parent)?;
    if linked(&parent_metadata)
        || !parent_metadata.is_dir()
        || fs::canonicalize(parent)? != parent
    {
        return Err(SpillError::SpillDirectoryUnsafe);
    }
    let path = parent.join(component);
    if path.starts_with(workspace) || workspace.starts_with(&path) {
        return Err(SpillError::WorkspaceOverlap);
    }
    match fs::symlink_metadata(&path) {
        Ok(metadata) if linked(&metadata) || !metadata.is_dir() => {
            return Err(SpillError::SpillDirectoryUnsafe);
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = DirBuilder::new();
                builder.mode(0o700);
                builder
            };
            #[cfg(not(unix))]
            let builder = DirBuilder::new();
            match builder.create(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(&path)?;
    if linked(&metadata) || !metadata.is_dir() || fs::canonicalize(&path)? != path {
        return Err(SpillError::SpillDirectoryUnsafe);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(path)
}

fn linked(metadata: &fs::Metadata) -> bool {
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

fn valid_spill_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == SPILL_ID_TIMESTAMP_DIGITS + 1 + SPILL_ID_RANDOM_BYTES_HEX
        && bytes[..SPILL_ID_TIMESTAMP_DIGITS]
            .iter()
            .all(|byte| byte.is_ascii_digit())
        && bytes[SPILL_ID_TIMESTAMP_DIGITS] == b'-'
        && bytes[SPILL_ID_TIMESTAMP_DIGITS + 1..]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
}

fn utf8_head(text: &str, max_bytes: usize) -> &str {
    let mut end = text.len().min(max_bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn utf8_tail(text: &str, max_bytes: usize) -> &str {
    let mut start = text.len().saturating_sub(max_bytes);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

fn sha256_hex(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn map_not_found(error: io::Error) -> SpillError {
    if error.kind() == io::ErrorKind::NotFound {
        SpillError::SpillNotFound
    } else {
        SpillError::Io(error)
    }
}

#[derive(Debug)]
pub enum SpillError {
    Io(io::Error),
    InvalidConfiguration,
    PrivateStateNotDirectory,
    WorkspaceNotDirectory,
    WorkspaceOverlap,
    SpillDirectoryUnsafe,
    SpillFileUnsafe,
    InvalidSpillId,
    SpillNotFound,
    SpillFileTooLarge,
    SpillIntegrityMismatch,
    OutputTooLarge,
    OutputNotUtf8,
    RetentionCapacity,
    AlreadyExists,
    IdCollisionLimit,
    ClockUnavailable,
    RandomIdUnavailable,
    LockPoisoned,
}

impl SpillError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "output_spill_io_error",
            Self::InvalidConfiguration => "output_spill_configuration_invalid",
            Self::PrivateStateNotDirectory => "output_spill_private_state_invalid",
            Self::WorkspaceNotDirectory => "output_spill_workspace_invalid",
            Self::WorkspaceOverlap => "output_spill_workspace_overlap",
            Self::SpillDirectoryUnsafe => "output_spill_directory_unsafe",
            Self::SpillFileUnsafe => "output_spill_file_unsafe",
            Self::InvalidSpillId => "output_spill_id_invalid",
            Self::SpillNotFound => "output_spill_not_found",
            Self::SpillFileTooLarge => "output_spill_file_too_large",
            Self::SpillIntegrityMismatch => "output_spill_integrity_mismatch",
            Self::OutputTooLarge => "output_spill_output_too_large",
            Self::OutputNotUtf8 => "output_spill_output_not_utf8",
            Self::RetentionCapacity => "output_spill_retention_capacity",
            Self::AlreadyExists => "output_spill_id_exists",
            Self::IdCollisionLimit => "output_spill_id_collision_limit",
            Self::ClockUnavailable => "output_spill_clock_unavailable",
            Self::RandomIdUnavailable => "output_spill_random_id_unavailable",
            Self::LockPoisoned => "output_spill_lock_poisoned",
        }
    }
}

impl fmt::Display for SpillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{}: {error}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl Error for SpillError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for SpillError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    struct TestDirectories(PathBuf);

    impl TestDirectories {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "prismlab-output-spill-test-{}",
                fresh_id("").expect("test directory id")
            ));
            fs::create_dir_all(path.join("workspace")).expect("workspace directory");
            fs::create_dir_all(path.join("private_state")).expect("private state directory");
            Self(path)
        }

        fn store(&self, limits: SpillLimits) -> SpillStore {
            SpillStore::new(
                self.0.join("private_state"),
                self.0.join("workspace"),
                limits,
            )
            .expect("test SpillStore opens")
        }
    }

    impl Drop for TestDirectories {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn test_limits() -> SpillLimits {
        SpillLimits {
            max_spill_bytes: 8 * 1024,
            max_retained_bytes: 32 * 1024,
            max_retained_entries: 8,
            preview_bytes: 16,
        }
    }

    fn old_tool_pair(output: String) -> Vec<PruneEntry> {
        vec![
            PruneEntry {
                turn_index: 1,
                kind: PruneEntryKind::ToolCall {
                    call_id: "call-1".to_owned(),
                },
                content: "search papers".to_owned(),
            },
            PruneEntry {
                turn_index: 1,
                kind: PruneEntryKind::ToolResult {
                    call_id: "call-1".to_owned(),
                },
                content: output,
            },
            PruneEntry {
                turn_index: 2,
                kind: PruneEntryKind::User,
                content: "Continue the analysis".to_owned(),
            },
            PruneEntry {
                turn_index: 2,
                kind: PruneEntryKind::Assistant,
                content: "I will compare the findings.".to_owned(),
            },
        ]
    }

    #[test]
    fn exclusive_creation_refuses_an_existing_path() {
        let directories = TestDirectories::new();
        let store = directories.store(test_limits());
        let spill_id = format!(
            "{}-{}",
            "1".repeat(SPILL_ID_TIMESTAMP_DIGITS),
            "a".repeat(SPILL_ID_RANDOM_BYTES_HEX)
        );
        let path = store.directory().join(&spill_id);
        fs::write(&path, b"pre-existing").expect("pre-create spill path");
        let result = store.write_spill_with_id(&spill_id, b"replacement", &HashSet::new());
        assert!(matches!(result, Err(SpillError::AlreadyExists)));
        assert_eq!(
            fs::read(path).expect("existing file remains"),
            b"pre-existing"
        );
    }

    #[cfg(unix)]
    #[test]
    fn exclusive_creation_does_not_follow_a_symlink() {
        use std::os::unix::fs::symlink;

        let directories = TestDirectories::new();
        let store = directories.store(test_limits());
        let spill_id = format!(
            "{}-{}",
            "2".repeat(SPILL_ID_TIMESTAMP_DIGITS),
            "b".repeat(SPILL_ID_RANDOM_BYTES_HEX)
        );
        let target = directories.0.join("workspace").join("sentinel.txt");
        fs::write(&target, b"keep this data").expect("sentinel exists");
        symlink(&target, store.directory().join(&spill_id)).expect("spill symlink exists");

        let result = store.write_spill_with_id(&spill_id, b"overwrite", &HashSet::new());
        assert!(matches!(result, Err(SpillError::AlreadyExists)));
        assert_eq!(
            fs::read(target).expect("sentinel remains"),
            b"keep this data"
        );
    }

    #[test]
    fn preview_slicing_keeps_cjk_code_points_whole() {
        let text = "中文研究结果";
        assert_eq!(utf8_head(text, 4), "中");
        assert_eq!(utf8_tail(text, 4), "果");
        assert!(std::str::from_utf8(utf8_head(text, 5).as_bytes()).is_ok());
        assert!(std::str::from_utf8(utf8_tail(text, 5).as_bytes()).is_ok());
    }

    #[test]
    fn stored_spills_are_private_and_retention_is_bounded() {
        let directories = TestDirectories::new();
        let store = directories.store(SpillLimits {
            max_spill_bytes: 128,
            max_retained_bytes: 128,
            max_retained_entries: 1,
            preview_bytes: 4,
        });
        let first = store.store_text(&"a".repeat(80)).expect("first spill");
        let second = store.store_text(&"b".repeat(80)).expect("second spill");
        assert!(matches!(
            store.read_id(&first.spill_id),
            Err(SpillError::SpillNotFound)
        ));
        assert_eq!(
            store.read(&second).expect("latest retained"),
            b"b".repeat(80)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.directory().join(&second.spill_id))
                .expect("spill metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn pruning_preserves_tool_pair_and_newest_user_assistant_exchange() {
        let directories = TestDirectories::new();
        let store = directories.store(test_limits());
        let mut entries = old_tool_pair("old tool response ".repeat(200));
        let report = prune_tool_outputs_before_compaction(
            &mut entries,
            PruneConfig {
                target_context_bytes: 512,
                preserve_recent_turns: 1,
            },
            &store,
        )
        .expect("valid history is pruned");

        assert_eq!(report.pruned_entries, 1);
        assert!(report.bytes_saved > 0);
        assert!(report.target_reached);
        assert_eq!(entries.len(), 4);
        assert!(matches!(&entries[0].kind, PruneEntryKind::ToolCall { .. }));
        assert!(matches!(
            &entries[1].kind,
            PruneEntryKind::ToolResult { .. }
        ));
        assert!(entries[1].content.contains("Tool output spilled"));
        assert_eq!(entries[2].content, "Continue the analysis");
        assert_eq!(entries[3].content, "I will compare the findings.");
        assert_eq!(report.spills.len(), 1);
        assert!(store.read(&report.spills[0]).is_ok());
    }

    #[test]
    fn pruner_does_not_spill_recent_results_or_break_pairs() {
        let directories = TestDirectories::new();
        let store = directories.store(test_limits());
        let mut entries = old_tool_pair("older output ".repeat(100));
        entries.push(PruneEntry {
            turn_index: 2,
            kind: PruneEntryKind::ToolCall {
                call_id: "call-2".to_owned(),
            },
            content: "recent tool".to_owned(),
        });
        entries.push(PruneEntry {
            turn_index: 2,
            kind: PruneEntryKind::ToolResult {
                call_id: "call-2".to_owned(),
            },
            content: "recent result ".repeat(100),
        });
        let recent_result = entries[5].content.clone();

        let report = prune_tool_outputs_before_compaction(
            &mut entries,
            PruneConfig {
                target_context_bytes: 64,
                preserve_recent_turns: 1,
            },
            &store,
        )
        .expect("valid history is pruned");
        assert_eq!(report.pruned_entries, 1);
        assert_eq!(entries[5].content, recent_result);
        validate_tool_pairs(&entries).expect("all calls still have one result");
    }

    #[test]
    fn target_reached_short_circuits_without_spilling() {
        let directories = TestDirectories::new();
        let store = directories.store(test_limits());
        let mut entries = old_tool_pair("small output".to_owned());
        let report = prune_tool_outputs_before_compaction(
            &mut entries,
            PruneConfig {
                target_context_bytes: 1_024,
                preserve_recent_turns: 0,
            },
            &store,
        )
        .expect("already-in-budget history is unchanged");
        assert_eq!(report.pruned_entries, 0);
        assert_eq!(report.bytes_saved, 0);
        assert!(report.target_reached);
        assert!(report.spills.is_empty());
        assert_eq!(entries[1].content, "small output");
    }

    #[test]
    fn malformed_tool_pair_is_rejected_before_any_prune() {
        let directories = TestDirectories::new();
        let store = directories.store(test_limits());
        let mut entries = old_tool_pair("old tool response ".repeat(200));
        entries.remove(1);
        let original = entries.clone();
        let result = prune_tool_outputs_before_compaction(
            &mut entries,
            PruneConfig {
                target_context_bytes: 1,
                preserve_recent_turns: 0,
            },
            &store,
        );
        assert!(matches!(result, Err(PruneError::InvalidToolPair { .. })));
        assert_eq!(entries, original);
    }
}
