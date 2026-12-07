//! Non-Git workspace snapshots with guarded, revision-locked restores.
//!
//! Snapshot data lives in a Lab-private directory outside the workspace. Only
//! small, ordinary files are captured; credentials, generated trees, and links
//! are reported in each entry's `skipped_paths` list.

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, PoisonError, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

const DEFAULT_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SNAPSHOT_FILES: usize = 5_000;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum number of automatic pre-turn snapshots retained per workspace.
/// Manual snapshots and pre-restore backups are never auto-pruned.
pub const MAX_AUTO_SNAPSHOTS: usize = 40;
/// Default label for automatic pre-turn snapshots on non-Git workspaces.
pub const AUTO_PRE_TURN_LABEL: &str = "轮次前自动快照";
/// Wall-clock budget for automatic pre-turn snapshots so opening a large
/// non-Git folder (such as `Desktop`) never stalls turn start or starves HTTP
/// requests waiting on the project lock. Manual snapshots keep the full limits.
const AUTO_PRE_TURN_TIME_BUDGET: Duration = Duration::from_millis(1_200);
/// Total eligible bytes cap for automatic pre-turn snapshots (32 MiB).
const AUTO_PRE_TURN_MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum directory/file entries visited during an automatic pre-turn scan.
const AUTO_PRE_TURN_MAX_VISITED_ENTRIES: usize = 8_000;
/// How long a restore waits for another restore or for in-flight turn starts.
const RESTORE_HOLD_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy)]
struct ScanBudget {
    deadline: Instant,
    max_total_bytes: u64,
    max_visited_entries: usize,
    visited_entries: usize,
    accumulated_bytes: u64,
}

impl ScanBudget {
    fn auto_pre_turn() -> Self {
        Self::new(
            AUTO_PRE_TURN_TIME_BUDGET,
            AUTO_PRE_TURN_MAX_TOTAL_BYTES,
            AUTO_PRE_TURN_MAX_VISITED_ENTRIES,
        )
    }

    fn new(time_budget: Duration, max_total_bytes: u64, max_visited_entries: usize) -> Self {
        let now = Instant::now();
        Self {
            deadline: now.checked_add(time_budget).unwrap_or(now),
            max_total_bytes,
            max_visited_entries,
            visited_entries: 0,
            accumulated_bytes: 0,
        }
    }

    fn check_deadline(&self) -> Result<(), TimeTravelError> {
        if Instant::now() >= self.deadline {
            return Err(TimeTravelError::SnapshotLimitExceeded);
        }
        Ok(())
    }

    fn visit_entry(&mut self) -> Result<(), TimeTravelError> {
        self.visited_entries = self.visited_entries.saturating_add(1);
        if self.visited_entries > self.max_visited_entries {
            return Err(TimeTravelError::SnapshotLimitExceeded);
        }
        if self.visited_entries.is_multiple_of(32) {
            self.check_deadline()?;
        }
        Ok(())
    }

    fn reserve_bytes(&mut self, bytes: u64) -> Result<(), TimeTravelError> {
        self.accumulated_bytes = self.accumulated_bytes.saturating_add(bytes);
        if self.accumulated_bytes > self.max_total_bytes {
            return Err(TimeTravelError::SnapshotLimitExceeded);
        }
        self.check_deadline()
    }
}

// Separate projects have independent timelines, while handles for the same
// snapshot root must serialize their in-process manifest operations.
// Weak references prevent closed/deleted snapshot roots from leaking lock entries.
static STORE_OPERATIONS: Mutex<BTreeMap<PathBuf, Weak<Mutex<()>>>> = Mutex::new(BTreeMap::new());
// Restores and the turn starts of every conversation in the same Project meet
// here, keyed by snapshot root like `STORE_OPERATIONS`.
static RESTORE_GATES: Mutex<BTreeMap<PathBuf, Weak<RestoreGate>>> = Mutex::new(BTreeMap::new());
static NEXT_RESTORE_HOLD: AtomicU64 = AtomicU64::new(1);

/// Capture limits. `max_files` can be lowered for a workspace; values above
/// 5,000 are clamped to the hard safety ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotLimits {
    pub max_file_bytes: u64,
    pub max_files: usize,
}

impl Default for SnapshotLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_files: MAX_SNAPSHOT_FILES,
        }
    }
}

impl SnapshotLimits {
    fn effective(self) -> Self {
        Self {
            max_file_bytes: self.max_file_bytes,
            max_files: self.max_files.min(MAX_SNAPSHOT_FILES),
        }
    }
}

/// Caller-provided context for a normal snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotMeta {
    pub conversation_id: String,
    pub turn_id: String,
    pub label: String,
}

impl Default for SnapshotMeta {
    fn default() -> Self {
        Self {
            conversation_id: String::from("local"),
            turn_id: String::new(),
            label: String::from("工作区快照"),
        }
    }
}

/// A content-addressed file stored in the snapshot's manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDigestEntry {
    pub sha256: String,
    pub size_bytes: u64,
}

/// How a snapshot was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotTrigger {
    #[default]
    Manual,
    AutoPreTurn,
    PreRestoreBackup,
}

/// One immutable point in the workspace timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeTravelEntry {
    pub id: String,
    pub revision: u64,
    pub conversation_id: String,
    pub turn_id: String,
    pub label: String,
    pub created_at_ms: u64,
    pub file_count: usize,
    pub total_bytes: u64,
    pub skipped_count: usize,
    /// Paths omitted from this snapshot, including excluded, oversized,
    /// linked, unreadable, and over-count entries.
    pub skipped_paths: Vec<String>,
    pub is_pre_restore_backup: bool,
    /// How this snapshot was created (`manual`, `auto_pre_turn`, or
    /// `pre_restore_backup`). Defaults cleanly for legacy manifests.
    #[serde(default)]
    pub trigger: SnapshotTrigger,
    pub files: BTreeMap<String, FileDigestEntry>,
}

impl TimeTravelEntry {
    /// Resolved trigger, treating legacy pre-restore backups saved before
    /// `trigger` existed as [`SnapshotTrigger::PreRestoreBackup`].
    pub fn effective_trigger(&self) -> SnapshotTrigger {
        if self.is_pre_restore_backup {
            SnapshotTrigger::PreRestoreBackup
        } else {
            self.trigger
        }
    }
}

/// A preview compares the live workspace with a selected historical snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestorePreview {
    pub target_snapshot_id: String,
    pub target_revision: u64,
    pub current_revision: u64,
    /// Active conversation IDs sharing the workspace, including the current one.
    #[serde(default)]
    pub active_conversations: Vec<String>,
    /// Deterministic fingerprint of the live workspace inventory used by this preview.
    #[serde(default)]
    pub workspace_fingerprint: String,
    /// Existing files whose contents differ from the target snapshot.
    pub to_restore: Vec<String>,
    /// Target files that are absent from the live workspace.
    pub to_create: Vec<String>,
    /// Live files absent from the target snapshot. Restore removes these only
    /// when `RestoreRequest::delete_extra_files` is explicitly enabled.
    pub to_delete: Vec<String>,
    pub unchanged_count: usize,
    /// Live paths that could not be safely compared, including links and
    /// files omitted by the configured limits.
    pub skipped_paths: Vec<String>,
    pub concurrent_activity_warning: Option<String>,
}

/// Revision-locked restore request. Extra-file deletion and restoring while
/// another conversation is active are both opt-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RestoreRequest {
    pub target_snapshot_id: String,
    pub expected_revision: u64,
    /// Active conversation IDs sharing the workspace, including the current one.
    #[serde(default)]
    pub active_other_conversations: Vec<String>,
    #[serde(default)]
    pub allow_with_active_conversations: bool,
    #[serde(default)]
    pub delete_extra_files: bool,
    /// When supplied, the workspace must still match the inventory the user previewed.
    #[serde(default)]
    pub expected_workspace_fingerprint: Option<String>,
}

/// Result of applying a historical snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreReceipt {
    pub backup_snapshot_id: String,
    pub restored_files: Vec<String>,
    pub created_files: Vec<String>,
    pub deleted_files: Vec<String>,
    pub new_revision: u64,
}

/// Failures returned by workspace time-travel operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeTravelError {
    InvalidWorkspaceRoot,
    InvalidSnapshotRoot,
    SnapshotRootOverlapsWorkspace,
    InvalidRelativePath(String),
    UnsafePath(String),
    SnapshotNotFound(String),
    RevisionConflict {
        expected: u64,
        actual: u64,
    },
    ActiveConversationsBlocked,
    WorkspaceChangedSincePreview,
    WorkspaceChanged(String),
    SnapshotLimitExceeded,
    BlobIntegrity(String),
    CorruptManifest,
    RevisionOverflow,
    /// Another restore, or a turn start already admitted, kept the workspace
    /// busy past the restore's wait budget. Nothing was changed.
    RestoreBusy,
    Storage(String),
}

impl fmt::Display for TimeTravelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWorkspaceRoot => write!(f, "工作区目录不存在或不可用。"),
            Self::InvalidSnapshotRoot => write!(f, "快照存储目录不安全或不可用。"),
            Self::SnapshotRootOverlapsWorkspace => {
                write!(f, "快照存储目录必须与工作区分开。")
            }
            Self::InvalidRelativePath(path) => write!(f, "工作区路径无效：{path}"),
            Self::UnsafePath(path) => write!(f, "路径不安全或已被排除：{path}"),
            Self::SnapshotNotFound(id) => write!(f, "未找到快照：{id}"),
            Self::RevisionConflict { expected, actual } => write!(
                f,
                "快照时间线已变化（预期修订 {expected}，当前 {actual}），请重新预览后再恢复。"
            ),
            Self::ActiveConversationsBlocked => {
                write!(f, "共享工作区中有对话正在运行，需要确认后才能恢复。")
            }
            Self::WorkspaceChangedSincePreview => write!(
                f,
                "预览后工作区文件已发生变化，请重新预览差异后再确认恢复。"
            ),
            Self::WorkspaceChanged(path) => write!(f, "恢复过程中文件被改动：{path}"),
            Self::SnapshotLimitExceeded => write!(f, "快照超出了设定的采集上限。"),
            Self::BlobIntegrity(path) => write!(f, "快照内容校验失败：{path}"),
            Self::CorruptManifest => write!(f, "快照清单已损坏或不安全。"),
            Self::RevisionOverflow => write!(f, "快照时间线的修订号已达上限。"),
            Self::RestoreBusy => write!(f, "工作区正忙：另一项恢复或新一轮正在进行，请稍后重试。"),
            Self::Storage(message) => write!(f, "快照存储出错：{message}"),
        }
    }
}

impl Error for TimeTravelError {}

/// The Project's timeline directory inside its Lab-private state. The web
/// routes and the engine's turn starts both key the restore gate by it.
pub fn snapshot_root(private_state: &Path) -> PathBuf {
    private_state.join("time-travel")
}

#[derive(Debug, Default)]
struct RestoreGate {
    state: Mutex<RestoreGateState>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct RestoreGateState {
    /// Set while a restore owns the workspace; unique per restore.
    holder: Option<String>,
    /// Turn starts that passed the gate and have not yet been recorded.
    starting: usize,
}

/// Returned instead of a permit while a restore owns the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreInProgress {
    /// Unique per restore, so a deferral notice can be shown once per restore.
    pub hold_id: String,
}

/// Admits one turn start. A restore waits until every outstanding permit is
/// dropped, so keep it until the turn is visible as active.
#[derive(Debug)]
#[must_use]
pub struct TurnStartPermit(Arc<RestoreGate>);

/// Stops new turns of the Project from starting while a restore runs.
#[derive(Debug)]
#[must_use]
pub struct RestoreHold(Arc<RestoreGate>);

impl TurnStartPermit {
    /// Never blocks: while a restore holds the gate the caller defers the turn.
    pub fn try_acquire(snapshot_root: &Path) -> Result<Self, RestoreInProgress> {
        let gate = restore_gate(snapshot_root);
        let mut state = gate.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(hold_id) = &state.holder {
            return Err(RestoreInProgress {
                hold_id: hold_id.clone(),
            });
        }
        state.starting += 1;
        drop(state);
        Ok(Self(gate))
    }

    /// Best-effort automatic pre-turn incremental snapshot executed under this
    /// already-admitted turn-start permit so it shares the same restore-gate
    /// admission and cannot race with a [`RestoreHold`] waiting on this permit.
    ///
    /// - Returns `Ok(None)` immediately for Git workspaces (`.git` directory,
    ///   worktree gitfile, or link checked via `symlink_metadata`, never
    ///   following symlinks) with zero snapshot-store overhead.
    /// - Returns `Ok(None)` when the eligible workspace manifest (relative
    ///   paths, sizes, and SHA-256 digests) matches the latest stored snapshot.
    /// - Enforces [`MAX_AUTO_SNAPSHOTS`] retention by pruning only the oldest
    ///   `auto_pre_turn` entries while preserving manual snapshots and
    ///   pre-restore backups.
    ///
    /// Non-fatal for turn execution: callers should log or ignore `Err(_)`
    /// rather than blocking a user turn on transient disk or permission errors.
    pub fn capture_auto_pre_turn_snapshot(
        &self,
        workspace_root: &Path,
        snapshot_root: &Path,
        conversation_id: &str,
        turn_id: &str,
    ) -> Result<Option<TimeTravelEntry>, TimeTravelError> {
        let workspace_meta = fs::symlink_metadata(workspace_root)
            .map_err(|_| TimeTravelError::InvalidWorkspaceRoot)?;
        if linked(&workspace_meta) || !workspace_meta.is_dir() {
            return Err(TimeTravelError::InvalidWorkspaceRoot);
        }
        if has_git_marker(workspace_root)? {
            return Ok(None);
        }
        let _extra_permit = if Arc::ptr_eq(&self.0, &restore_gate(snapshot_root)) {
            None
        } else {
            Some(
                TurnStartPermit::try_acquire(snapshot_root)
                    .map_err(|_| TimeTravelError::RestoreBusy)?,
            )
        };
        let store = TimeTravelStore::open(workspace_root, snapshot_root)?;
        store.capture_auto_pre_turn_snapshot_under_permit(
            auto_pre_turn_meta(conversation_id, turn_id),
            MAX_AUTO_SNAPSHOTS,
        )
    }
}

/// Snapshot capture is opportunistic: a storage or workspace error cannot
/// revoke a turn that passed admission and already owns the restore permit.
pub(crate) fn capture_auto_pre_turn_snapshot_fail_soft(
    permit: &TurnStartPermit,
    workspace_root: &Path,
    snapshot_root: &Path,
    conversation_id: &str,
    turn_id: &str,
) {
    if let Err(error) = permit.capture_auto_pre_turn_snapshot(
        workspace_root,
        snapshot_root,
        conversation_id,
        turn_id,
    ) {
        eprintln!("PrismLab 轮前快照未保存：{error}");
    }
}

/// Best-effort automatic pre-turn incremental snapshot for a non-Git workspace.
///
/// Designed to be called right after [`TurnStartPermit::try_acquire`] succeeds
/// (via [`TurnStartPermit::capture_auto_pre_turn_snapshot`]) or directly when
/// no permit is held yet:
/// - **Non-Git workspaces only**: inspects `workspace_root.join(".git")` via
///   `symlink_metadata` (never following symlinks) and returns `Ok(None)`
///   immediately on Git repositories or worktrees with zero store overhead.
/// - **Honors [`RestoreHold`]**: acquires a [`TurnStartPermit`] before opening
///   the store, returning [`TimeTravelError::RestoreBusy`] while a restore owns
///   the project.
/// - **Deduplicated no-op skip**: skips creating a duplicate entry (`Ok(None)`)
///   when the eligible workspace manifest (relative paths, sizes, and SHA-256
///   digests) is identical to the latest stored snapshot.
/// - **Bounded retention**: retains at most [`MAX_AUTO_SNAPSHOTS`] automatic
///   pre-turn snapshots per workspace, pruning only the oldest `auto_pre_turn`
///   entries (never manual or pre-restore backup snapshots) and removing newly
///   unreferenced blobs after persisting the updated manifest.
/// - **Fail-soft for turn execution**: callers should log/ignore non-fatal
///   errors rather than blocking user turns if disk or permissions glitch.
pub fn capture_auto_pre_turn_snapshot(
    workspace_root: &Path,
    snapshot_root: &Path,
    conversation_id: &str,
    turn_id: &str,
) -> Result<Option<TimeTravelEntry>, TimeTravelError> {
    let workspace_meta =
        fs::symlink_metadata(workspace_root).map_err(|_| TimeTravelError::InvalidWorkspaceRoot)?;
    if linked(&workspace_meta) || !workspace_meta.is_dir() {
        return Err(TimeTravelError::InvalidWorkspaceRoot);
    }
    if has_git_marker(workspace_root)? {
        return Ok(None);
    }
    let permit =
        TurnStartPermit::try_acquire(snapshot_root).map_err(|_| TimeTravelError::RestoreBusy)?;
    permit.capture_auto_pre_turn_snapshot(workspace_root, snapshot_root, conversation_id, turn_id)
}

fn auto_pre_turn_meta(conversation_id: &str, turn_id: &str) -> SnapshotMeta {
    let conversation_id = if conversation_id.trim().is_empty() {
        String::from("local")
    } else {
        conversation_id.to_owned()
    };
    SnapshotMeta {
        conversation_id,
        turn_id: turn_id.to_owned(),
        label: String::from(AUTO_PRE_TURN_LABEL),
    }
}

/// Returns `true` when `workspace` has a `.git` entry (repository directory,
/// worktree/submodule gitfile, or link) without following symlinks.
fn has_git_marker(workspace: &Path) -> Result<bool, TimeTravelError> {
    match fs::symlink_metadata(workspace.join(".git")) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(storage_error(error)),
    }
}

impl Drop for TurnStartPermit {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.starting = state.starting.saturating_sub(1);
        drop(state);
        self.0.changed.notify_all();
    }
}

impl RestoreHold {
    /// Blocks: waits for any other restore, closes the gate to new turn starts,
    /// then waits for turn starts already admitted to finish recording.
    pub fn acquire(snapshot_root: &Path) -> Result<Self, TimeTravelError> {
        Self::acquire_within(snapshot_root, RESTORE_HOLD_WAIT)
    }

    fn acquire_within(snapshot_root: &Path, wait: Duration) -> Result<Self, TimeTravelError> {
        let gate = restore_gate(snapshot_root);
        let deadline = Instant::now() + wait;
        let state = gate.state.lock().unwrap_or_else(PoisonError::into_inner);
        let left = deadline.saturating_duration_since(Instant::now());
        let (mut state, waited) = gate
            .changed
            .wait_timeout_while(state, left, |state| state.holder.is_some())
            .unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            return Err(TimeTravelError::RestoreBusy);
        }
        let hold = NEXT_RESTORE_HOLD.fetch_add(1, Ordering::Relaxed);
        state.holder = Some(format!("{}-{hold}", now_ms()));
        let left = deadline.saturating_duration_since(Instant::now());
        let (mut state, waited) = gate
            .changed
            .wait_timeout_while(state, left, |state| state.starting > 0)
            .unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            state.holder = None;
            drop(state);
            gate.changed.notify_all();
            return Err(TimeTravelError::RestoreBusy);
        }
        drop(state);
        Ok(Self(gate))
    }
}

impl Drop for RestoreHold {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.holder = None;
        drop(state);
        self.0.changed.notify_all();
    }
}

fn restore_gate(snapshot_root: &Path) -> Arc<RestoreGate> {
    let key = restore_gate_key(snapshot_root);
    let mut gates = RESTORE_GATES.lock().unwrap_or_else(PoisonError::into_inner);
    gates.retain(|_, gate| gate.strong_count() > 0);
    if let Some(existing) = gates.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(RestoreGate::default());
    gates.insert(key, Arc::downgrade(&created));
    created
}

/// Callers derive the root from the same Project registration; this only
/// evens out spelling (separators, `.`/`..`, and case where paths ignore it).
fn restore_gate_key(snapshot_root: &Path) -> PathBuf {
    let absolute = absolute_lexical_path(snapshot_root).unwrap_or_else(|_| snapshot_root.into());
    #[cfg(windows)]
    {
        PathBuf::from(absolute.to_string_lossy().replace('/', "\\").to_lowercase())
    }
    #[cfg(not(windows))]
    {
        absolute
    }
}

/// Store for a workspace's non-Git timeline.
#[derive(Debug, Clone)]
pub struct TimeTravelStore {
    workspace_root: PathBuf,
    snapshot_root: PathBuf,
    limits: SnapshotLimits,
}

impl TimeTravelStore {
    /// Open a store with the default 2 MiB per-file and 5,000-file limits.
    pub fn open(
        workspace_root: impl AsRef<Path>,
        snapshot_root: impl AsRef<Path>,
    ) -> Result<Self, TimeTravelError> {
        Self::open_with_limits(workspace_root, snapshot_root, SnapshotLimits::default())
    }

    /// Open a store with caller-selected limits. The file-count ceiling can be
    /// lowered, never raised above 5,000.
    pub fn open_with_limits(
        workspace_root: impl AsRef<Path>,
        snapshot_root: impl AsRef<Path>,
        limits: SnapshotLimits,
    ) -> Result<Self, TimeTravelError> {
        let workspace_root = canonical_workspace_root(workspace_root.as_ref())?;
        let snapshot_root = prepare_snapshot_root(snapshot_root.as_ref(), &workspace_root)?;
        let operation = operation_lock(&snapshot_root);
        let _guard = operation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let store = Self {
            workspace_root,
            snapshot_root,
            limits: limits.effective(),
        };
        store.ensure_store_directories()?;
        let _manifest_guard = store.lock_manifest()?;
        match store.read_manifest_optional()? {
            Some(manifest) => validate_manifest(&manifest)?,
            None => store.write_manifest(&TimeTravelManifest::default())?,
        }
        Ok(store)
    }

    /// Capture the current eligible workspace files and advance the timeline.
    pub fn capture_snapshot(&self, meta: SnapshotMeta) -> Result<TimeTravelEntry, TimeTravelError> {
        let operation = operation_lock(&self.snapshot_root);
        let _guard = operation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _manifest_guard = self.lock_manifest()?;
        self.capture_snapshot_locked(meta, SnapshotTrigger::Manual)
    }

    /// Capture an automatic pre-turn incremental snapshot when this workspace is
    /// non-Git and its eligible files changed since the latest snapshot.
    ///
    /// Honors [`RestoreHold`] (returning [`TimeTravelError::RestoreBusy`] while
    /// a restore owns this snapshot root) and enforces [`MAX_AUTO_SNAPSHOTS`].
    pub fn capture_auto_pre_turn_snapshot(
        &self,
        meta: SnapshotMeta,
    ) -> Result<Option<TimeTravelEntry>, TimeTravelError> {
        if has_git_marker(&self.workspace_root)? {
            return Ok(None);
        }
        let _permit = TurnStartPermit::try_acquire(&self.snapshot_root)
            .map_err(|_| TimeTravelError::RestoreBusy)?;
        self.capture_auto_pre_turn_snapshot_under_permit(meta, MAX_AUTO_SNAPSHOTS)
    }

    fn capture_auto_pre_turn_snapshot_under_permit(
        &self,
        meta: SnapshotMeta,
        max_auto_snapshots: usize,
    ) -> Result<Option<TimeTravelEntry>, TimeTravelError> {
        let mut budget = ScanBudget::auto_pre_turn();
        self.capture_auto_pre_turn_snapshot_under_permit_with_budget(
            meta,
            max_auto_snapshots,
            &mut budget,
        )
    }

    fn capture_auto_pre_turn_snapshot_under_permit_with_budget(
        &self,
        mut meta: SnapshotMeta,
        max_auto_snapshots: usize,
        budget: &mut ScanBudget,
    ) -> Result<Option<TimeTravelEntry>, TimeTravelError> {
        if meta.conversation_id.trim().is_empty() {
            meta.conversation_id = String::from("local");
        }
        if meta.label.trim().is_empty() {
            meta.label = String::from(AUTO_PRE_TURN_LABEL);
        }
        budget.check_deadline()?;
        let operation = operation_lock(&self.snapshot_root);
        let _guard = operation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _manifest_guard = self.lock_manifest()?;
        let manifest = self.read_manifest()?;
        // Only run the read-only dedup probe when a previous snapshot exists.
        // On the very first turn in a new non-Git folder, skip the probe and
        // capture in a single pass instead of hashing every file twice.
        if let Some(latest) = manifest.entries.last() {
            let probe = scan_workspace_with_budget(
                &self.workspace_root,
                self.limits,
                false,
                &self.snapshot_root,
                Some(budget),
            )?;
            if latest.files == probe.files {
                return Ok(None);
            }
            // Reset per-pass entry/byte counters while preserving the shared wall-clock deadline.
            budget.visited_entries = 0;
            budget.accumulated_bytes = 0;
        }
        let entry = self.capture_snapshot_candidate_locked_with_budget(
            meta,
            SnapshotTrigger::AutoPreTurn,
            Some(budget),
        )?;
        if manifest
            .entries
            .last()
            .is_some_and(|latest| latest.files == entry.files)
        {
            return Ok(None);
        }
        self.persist_snapshot_entry_with_auto_retention(&entry, Some(max_auto_snapshots))?;
        Ok(Some(entry))
    }

    /// Compare live files with a historical target without changing either
    /// the workspace or manifest.
    pub fn preview_restore(
        &self,
        target_snapshot_id: &str,
        active_other_conversations: &[String],
    ) -> Result<RestorePreview, TimeTravelError> {
        let operation = operation_lock(&self.snapshot_root);
        let _guard = operation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _manifest_guard = self.lock_manifest()?;
        let manifest = self.read_manifest()?;
        let target = manifest
            .entries
            .iter()
            .find(|entry| entry.id == target_snapshot_id)
            .ok_or_else(|| TimeTravelError::SnapshotNotFound(target_snapshot_id.to_owned()))?;
        validate_snapshot_entry(target)?;
        let current = scan_workspace(
            &self.workspace_root,
            self.limits,
            false,
            &self.snapshot_root,
        )?;
        Ok(compare_workspace(
            target,
            &current,
            manifest.revision,
            active_other_conversations,
        ))
    }

    /// Restore a previously captured point after a revision check. A verified
    /// pre-restore snapshot is persisted before any workspace file is changed.
    pub fn apply_restore(
        &self,
        request: RestoreRequest,
    ) -> Result<RestoreReceipt, TimeTravelError> {
        let operation = operation_lock(&self.snapshot_root);
        let _guard = operation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _manifest_guard = self.lock_manifest()?;
        let manifest = self.read_manifest()?;
        if manifest.revision != request.expected_revision {
            return Err(TimeTravelError::RevisionConflict {
                expected: request.expected_revision,
                actual: manifest.revision,
            });
        }
        if let Some(expected) = &request.expected_workspace_fingerprint {
            let live = scan_workspace(
                &self.workspace_root,
                self.limits,
                false,
                &self.snapshot_root,
            )?;
            if workspace_fingerprint(&live) != *expected {
                return Err(TimeTravelError::WorkspaceChangedSincePreview);
            }
        }
        if !request.active_other_conversations.is_empty()
            && !request.allow_with_active_conversations
        {
            return Err(TimeTravelError::ActiveConversationsBlocked);
        }
        let target = manifest
            .entries
            .iter()
            .find(|entry| entry.id == request.target_snapshot_id)
            .cloned()
            .ok_or_else(|| TimeTravelError::SnapshotNotFound(request.target_snapshot_id.clone()))?;
        validate_entry_for_restore(&target, self.limits)?;

        // Verify and stage every target blob before touching the user's tree.
        let (staged_blobs, _staging_cleanup) = self.stage_target_blobs(&target)?;

        // Build the pre-restore snapshot first, but leave it out of the
        // timeline until every path and skipped-file check has passed.
        let backup = self.capture_snapshot_candidate_locked(
            SnapshotMeta {
                conversation_id: String::from("system"),
                turn_id: format!("restore-{}", target.id),
                label: format!("恢复前自动备份：{}", target.label),
            },
            SnapshotTrigger::PreRestoreBackup,
        )?;
        let comparison = compare_workspace(
            &target,
            &snapshot_as_scan(&backup),
            backup.revision,
            &request.active_other_conversations,
        );
        let case_only_renames = self.case_only_renames(&comparison.to_create, &backup.files)?;
        let mut scheduled_removals = if request.delete_extra_files {
            comparison.to_delete.clone()
        } else {
            Vec::new()
        };
        scheduled_removals.extend(case_only_renames.iter().map(|(old, _)| old.clone()));
        scheduled_removals.sort();
        scheduled_removals.dedup();

        // A path omitted by the backup could be a symlink, hard link, oversized
        // file, or over-limit candidate. Never treat it as absent and overwrite
        // it. These checks run before the backup entry changes the timeline.
        for target_path in target.files.keys() {
            if comparison
                .skipped_paths
                .iter()
                .any(|path| workspace_paths_overlap(path, target_path))
            {
                return Err(TimeTravelError::UnsafePath(target_path.clone()));
            }
            self.preflight_workspace_path(
                target_path,
                &scheduled_removals,
                &comparison.skipped_paths,
                request.delete_extra_files,
            )?;
        }
        for extra_path in &scheduled_removals {
            self.preflight_workspace_path(
                extra_path,
                &scheduled_removals,
                &comparison.skipped_paths,
                request.delete_extra_files,
            )?;
        }

        // Persist the verified backup before the first workspace change.
        self.persist_snapshot_entry(&backup)?;

        let mut restored_files = Vec::with_capacity(comparison.to_restore.len());
        let mut created_files = Vec::with_capacity(comparison.to_create.len());
        let mut deleted_files = Vec::with_capacity(scheduled_removals.len());
        // Delete extras first so file/directory replacements and case-only
        // renames can create their target paths without colliding.
        for relative in &scheduled_removals {
            let expected = backup
                .files
                .get(relative)
                .ok_or(TimeTravelError::CorruptManifest)?;
            self.ensure_live_file_matches(relative, Some(expected))?;
            self.remove_workspace_file(relative)?;
            deleted_files.push(relative.clone());
            self.prune_empty_workspace_parents(relative)?;
        }
        if request.delete_extra_files {
            for relative in &comparison.to_create {
                self.remove_empty_directory_obstruction(
                    relative,
                    &scheduled_removals,
                    &comparison.skipped_paths,
                )?;
            }
        }

        for relative in comparison
            .to_restore
            .iter()
            .chain(comparison.to_create.iter())
        {
            let expected_before = backup.files.get(relative);
            self.ensure_live_file_matches(relative, expected_before)?;
            let file_entry = target
                .files
                .get(relative)
                .ok_or(TimeTravelError::CorruptManifest)?;
            let staged_path = staged_blobs
                .get(&file_entry.sha256)
                .ok_or(TimeTravelError::CorruptManifest)?;
            let bytes = read_regular_file(staged_path, file_entry.size_bytes)
                .map_err(|_| TimeTravelError::BlobIntegrity(relative.clone()))?;
            if sha256_hex(&bytes) != file_entry.sha256 {
                return Err(TimeTravelError::BlobIntegrity(relative.clone()));
            }
            self.write_workspace_file(relative, &bytes, expected_before.is_some())?;
            if expected_before.is_some() {
                restored_files.push(relative.clone());
            } else {
                created_files.push(relative.clone());
            }
        }

        Ok(RestoreReceipt {
            backup_snapshot_id: backup.id,
            restored_files,
            created_files,
            deleted_files,
            new_revision: backup.revision,
        })
    }

    /// Current manifest revision, read from disk so separately opened store
    /// handles observe the same timeline.
    pub fn current_revision(&self) -> Result<u64, TimeTravelError> {
        let operation = operation_lock(&self.snapshot_root);
        let _guard = operation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _manifest_guard = self.lock_manifest()?;
        Ok(self.read_manifest()?.revision)
    }

    /// Read the ordered timeline from the current on-disk manifest.
    pub fn list_entries(&self) -> Result<Vec<TimeTravelEntry>, TimeTravelError> {
        let operation = operation_lock(&self.snapshot_root);
        let _guard = operation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _manifest_guard = self.lock_manifest()?;
        Ok(self.read_manifest()?.entries)
    }

    fn capture_snapshot_locked(
        &self,
        meta: SnapshotMeta,
        trigger: SnapshotTrigger,
    ) -> Result<TimeTravelEntry, TimeTravelError> {
        let entry = self.capture_snapshot_candidate_locked(meta, trigger)?;
        self.persist_snapshot_entry(&entry)?;
        Ok(entry)
    }

    fn capture_snapshot_candidate_locked(
        &self,
        meta: SnapshotMeta,
        trigger: SnapshotTrigger,
    ) -> Result<TimeTravelEntry, TimeTravelError> {
        self.capture_snapshot_candidate_locked_with_budget(meta, trigger, None)
    }

    fn capture_snapshot_candidate_locked_with_budget(
        &self,
        meta: SnapshotMeta,
        trigger: SnapshotTrigger,
        budget: Option<&mut ScanBudget>,
    ) -> Result<TimeTravelEntry, TimeTravelError> {
        let manifest = self.read_manifest()?;
        let revision = manifest
            .revision
            .checked_add(1)
            .ok_or(TimeTravelError::RevisionOverflow)?;
        let mut snapshot = scan_workspace_with_budget(
            &self.workspace_root,
            self.limits,
            true,
            &self.snapshot_root,
            budget,
        )?;
        let entry = TimeTravelEntry {
            id: super::fresh_id("snapshot_")
                .map_err(|error| TimeTravelError::Storage(error.to_string()))?,
            revision,
            conversation_id: meta.conversation_id,
            turn_id: meta.turn_id,
            label: meta.label,
            created_at_ms: now_ms(),
            file_count: snapshot.files.len(),
            total_bytes: snapshot
                .files
                .values()
                .fold(0u64, |total, file| total.saturating_add(file.size_bytes)),
            skipped_count: snapshot.skipped_paths.len(),
            skipped_paths: std::mem::take(&mut snapshot.skipped_paths),
            is_pre_restore_backup: trigger == SnapshotTrigger::PreRestoreBackup,
            trigger,
            files: snapshot.files,
        };
        validate_snapshot_entry(&entry)?;
        Ok(entry)
    }

    fn persist_snapshot_entry(&self, entry: &TimeTravelEntry) -> Result<(), TimeTravelError> {
        self.persist_snapshot_entry_with_auto_retention(entry, None)
    }

    fn persist_snapshot_entry_with_auto_retention(
        &self,
        entry: &TimeTravelEntry,
        max_auto_snapshots: Option<usize>,
    ) -> Result<(), TimeTravelError> {
        let mut manifest = self.read_manifest()?;
        let expected_revision = manifest
            .revision
            .checked_add(1)
            .ok_or(TimeTravelError::RevisionOverflow)?;
        if entry.revision != expected_revision {
            return Err(TimeTravelError::RevisionConflict {
                expected: entry.revision,
                actual: manifest.revision,
            });
        }
        manifest.revision = entry.revision;
        manifest.entries.push(entry.clone());
        let pruned_digests = match max_auto_snapshots {
            Some(cap) => prune_excess_auto_snapshots(&mut manifest.entries, cap),
            None => BTreeSet::new(),
        };
        // Durability ordering:
        // 1. Sync `blobs/` so newly renamed blob entries are durable before
        //    `manifest.json` can reference them.
        // 2. Atomically replace `manifest.json` and sync its parent directory
        //    (inside `atomic_replace_file`) so the updated manifest is durable
        //    before GC can remove any unreferenced blobs.
        // 3. Delete blobs no longer referenced by the synced manifest.
        sync_dir(&self.snapshot_root.join("blobs"))?;
        self.write_manifest(&manifest)?;
        if !pruned_digests.is_empty() {
            self.gc_unreferenced_blobs(&manifest, &pruned_digests);
        }
        Ok(())
    }

    fn gc_unreferenced_blobs(
        &self,
        manifest: &TimeTravelManifest,
        candidate_digests: &BTreeSet<String>,
    ) {
        let referenced: BTreeSet<&str> = manifest
            .entries
            .iter()
            .flat_map(|entry| entry.files.values().map(|file| file.sha256.as_str()))
            .collect();
        let blobs_dir = self.snapshot_root.join("blobs");
        for digest in candidate_digests {
            if referenced.contains(digest.as_str()) || !valid_digest(digest) {
                continue;
            }
            let path = blobs_dir.join(digest);
            if let Ok(metadata) = fs::symlink_metadata(&path)
                && !linked(&metadata)
                && metadata.is_file()
            {
                let _ = fs::remove_file(&path);
            }
        }
    }

    fn ensure_store_directories(&self) -> Result<(), TimeTravelError> {
        ensure_private_directory(&self.snapshot_root)?;
        let blobs = self.snapshot_root.join("blobs");
        ensure_private_directory(&blobs)?;
        Ok(())
    }

    fn lock_manifest(&self) -> Result<ManifestOperationGuard, TimeTravelError> {
        let path = self.snapshot_root.join("manifest.lock");
        let file = open_lock_file(&path)?;
        file.lock().map_err(storage_error)?;
        Ok(ManifestOperationGuard(file))
    }

    fn read_manifest_optional(&self) -> Result<Option<TimeTravelManifest>, TimeTravelError> {
        let path = self.snapshot_root.join("manifest.json");
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(storage_error(error)),
        };
        if linked(&metadata) || !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
            return Err(TimeTravelError::CorruptManifest);
        }
        let bytes = read_regular_file(&path, MAX_MANIFEST_BYTES)
            .map_err(|_| TimeTravelError::CorruptManifest)?;
        let mut manifest: TimeTravelManifest =
            serde_json::from_slice(&bytes).map_err(|_| TimeTravelError::CorruptManifest)?;
        for entry in &mut manifest.entries {
            if entry.is_pre_restore_backup && entry.trigger == SnapshotTrigger::Manual {
                entry.trigger = SnapshotTrigger::PreRestoreBackup;
            }
        }
        Ok(Some(manifest))
    }

    fn read_manifest(&self) -> Result<TimeTravelManifest, TimeTravelError> {
        let manifest = self
            .read_manifest_optional()?
            .ok_or(TimeTravelError::CorruptManifest)?;
        validate_manifest(&manifest)?;
        Ok(manifest)
    }

    fn write_manifest(&self, manifest: &TimeTravelManifest) -> Result<(), TimeTravelError> {
        validate_manifest(manifest)?;
        let path = self.snapshot_root.join("manifest.json");
        if let Ok(metadata) = fs::symlink_metadata(&path)
            && (linked(&metadata) || !metadata.is_file())
        {
            return Err(TimeTravelError::CorruptManifest);
        }
        let bytes = serde_json::to_vec(manifest)
            .map_err(|error| TimeTravelError::Storage(error.to_string()))?;
        if bytes.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(TimeTravelError::SnapshotLimitExceeded);
        }
        atomic_replace_file(&path, &bytes)
    }

    fn stage_target_blobs(
        &self,
        target: &TimeTravelEntry,
    ) -> Result<(BTreeMap<String, PathBuf>, RemoveDirectoryOnDrop), TimeTravelError> {
        let staging_root = self.snapshot_root.join(format!(
            "staging-{}",
            super::fresh_id("run_").map_err(|error| TimeTravelError::Storage(error.to_string()))?
        ));
        ensure_private_directory(&staging_root)?;
        let cleanup = RemoveDirectoryOnDrop(staging_root.clone());
        let mut staged = BTreeMap::new();
        for file in target.files.values() {
            if staged.contains_key(&file.sha256) {
                continue;
            }
            let bytes = self.read_verified_blob(file)?;
            let path = staging_root.join(&file.sha256);
            write_new_file(&path, &bytes)?;
            staged.insert(file.sha256.clone(), path);
        }
        Ok((staged, cleanup))
    }

    fn read_verified_blob(&self, entry: &FileDigestEntry) -> Result<Vec<u8>, TimeTravelError> {
        if !valid_digest(&entry.sha256) || entry.size_bytes > self.limits.max_file_bytes {
            return Err(TimeTravelError::SnapshotLimitExceeded);
        }
        let path = self.snapshot_root.join("blobs").join(&entry.sha256);
        let bytes = read_regular_file(&path, entry.size_bytes)
            .map_err(|_| TimeTravelError::BlobIntegrity(entry.sha256.clone()))?;
        if bytes.len() as u64 != entry.size_bytes || sha256_hex(&bytes) != entry.sha256 {
            return Err(TimeTravelError::BlobIntegrity(entry.sha256.clone()));
        }
        Ok(bytes)
    }

    fn case_only_renames(
        &self,
        to_create: &[String],
        backup_files: &BTreeMap<String, FileDigestEntry>,
    ) -> Result<Vec<(String, String)>, TimeTravelError> {
        let mut renames = Vec::new();
        for target in to_create {
            let target_key = target.to_lowercase();
            for existing in backup_files.keys() {
                if existing == target || existing.to_lowercase() != target_key {
                    continue;
                }
                if self.workspace_paths_refer_to_same_file(existing, target)? {
                    renames.push((existing.clone(), target.clone()));
                    break;
                }
            }
        }
        Ok(renames)
    }

    fn workspace_paths_refer_to_same_file(
        &self,
        left: &str,
        right: &str,
    ) -> Result<bool, TimeTravelError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let Some(left_file) = unix_dirfd::open_workspace_file_read(&self.workspace_root, left)?
            else {
                return Ok(false);
            };
            let Some(right_file) =
                unix_dirfd::open_workspace_file_read(&self.workspace_root, right)?
            else {
                return Ok(false);
            };
            let left_metadata = left_file.metadata().map_err(storage_error)?;
            let right_metadata = right_file.metadata().map_err(storage_error)?;
            if linked(&left_metadata)
                || linked(&right_metadata)
                || !left_metadata.is_file()
                || !right_metadata.is_file()
            {
                return Err(TimeTravelError::UnsafePath(left.to_owned()));
            }
            ensure_single_link(&left_file, &left_metadata, left)?;
            ensure_single_link(&right_file, &right_metadata, right)?;
            Ok(left_metadata.dev() == right_metadata.dev()
                && left_metadata.ino() == right_metadata.ino())
        }
        #[cfg(not(unix))]
        {
            let left_path = workspace_path(&self.workspace_root, left)?;
            let right_path = workspace_path(&self.workspace_root, right)?;
            let _left_directory_guards =
                crate::material_files::guard_directories(&self.workspace_root, left)
                    .map_err(|_| TimeTravelError::UnsafePath(left.to_owned()))?;
            let _right_directory_guards =
                crate::material_files::guard_directories(&self.workspace_root, right)
                    .map_err(|_| TimeTravelError::UnsafePath(right.to_owned()))?;
            let left_file = match open_read_nofollow(&left_path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(storage_error(error)),
            };
            let right_file = match open_read_nofollow(&right_path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(storage_error(error)),
            };
            let left_metadata = left_file.metadata().map_err(storage_error)?;
            let right_metadata = right_file.metadata().map_err(storage_error)?;
            if linked(&left_metadata)
                || linked(&right_metadata)
                || !left_metadata.is_file()
                || !right_metadata.is_file()
            {
                return Err(TimeTravelError::UnsafePath(left.to_owned()));
            }
            ensure_single_link(&left_file, &left_metadata, left)?;
            ensure_single_link(&right_file, &right_metadata, right)?;
            #[cfg(windows)]
            {
                let left_info =
                    winapi_util::file::information(&left_file).map_err(storage_error)?;
                let right_info =
                    winapi_util::file::information(&right_file).map_err(storage_error)?;
                Ok(
                    left_info.volume_serial_number() == right_info.volume_serial_number()
                        && left_info.file_index() == right_info.file_index(),
                )
            }
            #[cfg(not(windows))]
            {
                let left = fs::canonicalize(left_path).map_err(storage_error)?;
                let right = fs::canonicalize(right_path).map_err(storage_error)?;
                Ok(left == right)
            }
        }
    }

    fn scheduled_removal_matches(
        &self,
        relative: &str,
        scheduled_removals: &[String],
    ) -> Result<bool, TimeTravelError> {
        if scheduled_removals.iter().any(|path| path == relative) {
            return Ok(true);
        }
        for scheduled in scheduled_removals {
            if scheduled.to_lowercase() == relative.to_lowercase()
                && self.workspace_paths_refer_to_same_file(scheduled, relative)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn directory_will_be_empty_after_removals(
        &self,
        relative: &str,
        scheduled_removals: &[String],
        skipped_paths: &[String],
        allow_empty_directory_removal: bool,
    ) -> Result<bool, TimeTravelError> {
        if skipped_paths
            .iter()
            .any(|skipped| workspace_paths_overlap(skipped, relative))
        {
            return Ok(false);
        }
        let directory = workspace_path(&self.workspace_root, relative)?;
        let guard_relative = join_relative(relative, ".prismlab-time-travel-directory-guard");
        let _directory_guards =
            crate::material_files::guard_directories(&self.workspace_root, &guard_relative)
                .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?;
        let prefix = format!("{}/", relative.to_lowercase());
        let has_scheduled_descendant = scheduled_removals
            .iter()
            .any(|path| path.to_lowercase().starts_with(&prefix));
        let children = match fs::read_dir(&directory) {
            Ok(children) => children
                .collect::<Result<Vec<_>, _>>()
                .map_err(storage_error)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => return Err(storage_error(error)),
        };
        let mut has_removable_child = false;
        for child in &children {
            let child_name = match child.file_name().to_str() {
                Some(name) => name.to_owned(),
                None => return Ok(false),
            };
            let child_relative = join_relative(relative, &child_name);
            let metadata = match fs::symlink_metadata(child.path()) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(storage_error(error)),
            };
            if linked(&metadata) {
                return Ok(false);
            }
            if metadata.is_dir() {
                if !self.directory_will_be_empty_after_removals(
                    &child_relative,
                    scheduled_removals,
                    skipped_paths,
                    allow_empty_directory_removal,
                )? {
                    return Ok(false);
                }
                has_removable_child = true;
            } else if metadata.is_file() {
                if !self.scheduled_removal_matches(&child_relative, scheduled_removals)? {
                    return Ok(false);
                }
                let file = open_read_nofollow(&child.path()).map_err(storage_error)?;
                let opened = file.metadata().map_err(storage_error)?;
                ensure_single_link(&file, &opened, &child_relative)?;
                has_removable_child = true;
            } else {
                return Ok(false);
            }
        }
        Ok(has_removable_child
            || has_scheduled_descendant
            || (children.is_empty() && allow_empty_directory_removal))
    }

    fn preflight_workspace_path(
        &self,
        relative: &str,
        scheduled_removals: &[String],
        skipped_paths: &[String],
        allow_empty_directory_removal: bool,
    ) -> Result<(), TimeTravelError> {
        validate_restorable_path(relative)?;
        if skipped_paths
            .iter()
            .any(|skipped| workspace_paths_overlap(skipped, relative))
        {
            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
        }
        let components = relative.split('/').collect::<Vec<_>>();
        let mut current = self.workspace_root.clone();
        let mut current_relative = String::new();
        let mut scheduled_file_ancestor = false;
        for component in &components[..components.len().saturating_sub(1)] {
            current.push(component);
            current_relative = join_relative(&current_relative, component);
            match fs::symlink_metadata(&current) {
                Ok(metadata) if !linked(&metadata) && metadata.is_dir() => {}
                Ok(metadata)
                    if !linked(&metadata)
                        && metadata.is_file()
                        && self
                            .scheduled_removal_matches(&current_relative, scheduled_removals)? =>
                {
                    #[cfg(unix)]
                    {
                        let file = unix_dirfd::open_workspace_file_read(
                            &self.workspace_root,
                            &current_relative,
                        )
                        .map_err(|error| match error {
                            TimeTravelError::UnsafePath(_) => {
                                TimeTravelError::UnsafePath(relative.to_owned())
                            }
                            other => other,
                        })?
                        .ok_or_else(|| {
                            storage_error(std::io::Error::from(std::io::ErrorKind::NotFound))
                        })?;
                        let opened = file.metadata().map_err(storage_error)?;
                        if linked(&opened) || !opened.is_file() {
                            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                        }
                        ensure_single_link(&file, &opened, relative)?;
                    }
                    #[cfg(not(unix))]
                    {
                        let file = open_read_nofollow(&current).map_err(storage_error)?;
                        let opened = file.metadata().map_err(storage_error)?;
                        ensure_single_link(&file, &opened, relative)?;
                    }
                    scheduled_file_ancestor = true;
                    break;
                }
                Ok(_) => return Err(TimeTravelError::UnsafePath(relative.to_owned())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => return Err(storage_error(error)),
            }
        }
        if scheduled_file_ancestor {
            return Ok(());
        }
        current = self.workspace_root.clone();
        for component in components {
            current.push(component);
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if linked(&metadata) => {
                Err(TimeTravelError::UnsafePath(relative.to_owned()))
            }
            Ok(metadata) if metadata.is_file() => {
                #[cfg(unix)]
                {
                    let file =
                        unix_dirfd::open_workspace_file_read(&self.workspace_root, relative)?
                            .ok_or_else(|| {
                                storage_error(std::io::Error::from(std::io::ErrorKind::NotFound))
                            })?;
                    let opened = file.metadata().map_err(storage_error)?;
                    if linked(&opened) || !opened.is_file() {
                        return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                    }
                    ensure_single_link(&file, &opened, relative)
                }
                #[cfg(not(unix))]
                {
                    let file = open_read_nofollow(&current).map_err(storage_error)?;
                    let opened = file.metadata().map_err(storage_error)?;
                    ensure_single_link(&file, &opened, relative)
                }
            }
            Ok(metadata) if metadata.is_dir() => {
                if self.directory_will_be_empty_after_removals(
                    relative,
                    scheduled_removals,
                    skipped_paths,
                    allow_empty_directory_removal,
                )? {
                    Ok(())
                } else {
                    Err(TimeTravelError::UnsafePath(relative.to_owned()))
                }
            }
            Ok(_) => Err(TimeTravelError::UnsafePath(relative.to_owned())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(storage_error(error)),
        }
    }

    fn ensure_live_file_matches(
        &self,
        relative: &str,
        expected: Option<&FileDigestEntry>,
    ) -> Result<(), TimeTravelError> {
        match expected {
            None => {
                #[cfg(unix)]
                {
                    match unix_dirfd::open_workspace_file_read(&self.workspace_root, relative)? {
                        None => Ok(()),
                        Some(file) => {
                            let metadata = file.metadata().map_err(storage_error)?;
                            if linked(&metadata) || !metadata.is_file() {
                                Err(TimeTravelError::UnsafePath(relative.to_owned()))
                            } else {
                                Err(TimeTravelError::WorkspaceChanged(relative.to_owned()))
                            }
                        }
                    }
                }
                #[cfg(not(unix))]
                {
                    match fs::symlink_metadata(workspace_path(&self.workspace_root, relative)?) {
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                        Ok(metadata) if linked(&metadata) || !metadata.is_file() => {
                            Err(TimeTravelError::UnsafePath(relative.to_owned()))
                        }
                        Ok(_) => Err(TimeTravelError::WorkspaceChanged(relative.to_owned())),
                        Err(error) => Err(storage_error(error)),
                    }
                }
            }
            Some(expected) => {
                let actual = safe_workspace_read(
                    &self.workspace_root,
                    relative,
                    self.limits.max_file_bytes,
                )?;
                let matches = actual.is_some_and(|bytes| {
                    expected.size_bytes == bytes.len() as u64
                        && expected.sha256 == sha256_hex(&bytes)
                });
                if matches {
                    Ok(())
                } else {
                    Err(TimeTravelError::WorkspaceChanged(relative.to_owned()))
                }
            }
        }
    }

    fn write_workspace_file(
        &self,
        relative: &str,
        bytes: &[u8],
        replace_existing: bool,
    ) -> Result<(), TimeTravelError> {
        #[cfg(unix)]
        {
            let (parent_fd, leaf) =
                unix_dirfd::ensure_parent_dirfd(&self.workspace_root, relative)?;
            let current = match unix_dirfd::open_file_read_at(&parent_fd, leaf) {
                Ok(file) => {
                    let opened = file.metadata().map_err(storage_error)?;
                    if linked(&opened) || !opened.is_file() {
                        return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                    }
                    if !replace_existing {
                        return Err(TimeTravelError::WorkspaceChanged(relative.to_owned()));
                    }
                    ensure_single_link(&file, &opened, relative)?;
                    true
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) if unix_dirfd::is_nofollow_violation_error(&error) => {
                    return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                }
                Err(error) => return Err(storage_error(error)),
            };
            if current != replace_existing {
                return Err(TimeTravelError::WorkspaceChanged(relative.to_owned()));
            }
            let temp_name = format!(
                ".prismlab-restore-{}.tmp",
                super::fresh_id("file_")
                    .map_err(|error| TimeTravelError::Storage(error.to_string()))?
            );
            unix_dirfd::write_new_file_at(&parent_fd, &temp_name, bytes).map_err(storage_error)?;
            if current {
                let recheck = match unix_dirfd::open_file_read_at(&parent_fd, leaf) {
                    Ok(file) => file,
                    Err(error) if unix_dirfd::is_nofollow_violation_error(&error) => {
                        let _ = unix_dirfd::unlink_at(&parent_fd, &temp_name, false);
                        return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        let _ = unix_dirfd::unlink_at(&parent_fd, &temp_name, false);
                        return Err(TimeTravelError::WorkspaceChanged(relative.to_owned()));
                    }
                    Err(error) => {
                        let _ = unix_dirfd::unlink_at(&parent_fd, &temp_name, false);
                        return Err(storage_error(error));
                    }
                };
                let recheck_meta = match recheck.metadata() {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        let _ = unix_dirfd::unlink_at(&parent_fd, &temp_name, false);
                        return Err(storage_error(error));
                    }
                };
                if linked(&recheck_meta)
                    || !recheck_meta.is_file()
                    || ensure_single_link(&recheck, &recheck_meta, relative).is_err()
                {
                    let _ = unix_dirfd::unlink_at(&parent_fd, &temp_name, false);
                    return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                }
                drop(recheck);
                if let Err(error) = unix_dirfd::rename_at(&parent_fd, &temp_name, &parent_fd, leaf)
                {
                    let _ = unix_dirfd::unlink_at(&parent_fd, &temp_name, false);
                    return Err(storage_error(error));
                }
            } else {
                match unix_dirfd::link_at(&parent_fd, &temp_name, &parent_fd, leaf) {
                    Ok(()) => {
                        unix_dirfd::unlink_at(&parent_fd, &temp_name, false)
                            .map_err(storage_error)?;
                    }
                    Err(error) => {
                        if error.kind() == std::io::ErrorKind::AlreadyExists {
                            let _ = unix_dirfd::unlink_at(&parent_fd, &temp_name, false);
                            return Err(TimeTravelError::WorkspaceChanged(relative.to_owned()));
                        }
                        // Some user workspaces live on filesystems without hard
                        // links. `O_CREAT | O_EXCL | O_NOFOLLOW` still prevents
                        // replacing a file or following a symlink.
                        match unix_dirfd::write_new_file_at(&parent_fd, leaf, bytes) {
                            Ok(()) => {
                                unix_dirfd::unlink_at(&parent_fd, &temp_name, false)
                                    .map_err(storage_error)?;
                            }
                            Err(write_error) => {
                                let _ = unix_dirfd::unlink_at(&parent_fd, &temp_name, false);
                                if write_error.kind() == std::io::ErrorKind::AlreadyExists {
                                    return Err(TimeTravelError::WorkspaceChanged(
                                        relative.to_owned(),
                                    ));
                                }
                                return Err(storage_error(write_error));
                            }
                        }
                    }
                }
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let target = ensure_workspace_parent(&self.workspace_root, relative)?;
            let _directory_guards =
                crate::material_files::guard_directories(&self.workspace_root, relative)
                    .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?;
            let current = match fs::symlink_metadata(&target) {
                Ok(metadata) if !linked(&metadata) && metadata.is_file() => true,
                Ok(_) => return Err(TimeTravelError::UnsafePath(relative.to_owned())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(error) => return Err(storage_error(error)),
            };
            if current != replace_existing {
                return Err(TimeTravelError::WorkspaceChanged(relative.to_owned()));
            }
            if current {
                let file = open_read_nofollow(&target).map_err(storage_error)?;
                let opened = file.metadata().map_err(storage_error)?;
                ensure_single_link(&file, &opened, relative)?;
            }
            let parent = target
                .parent()
                .ok_or_else(|| TimeTravelError::UnsafePath(relative.to_owned()))?;
            let temp = parent.join(format!(
                ".prismlab-restore-{}.tmp",
                super::fresh_id("file_")
                    .map_err(|error| TimeTravelError::Storage(error.to_string()))?
            ));
            write_new_file(&temp, bytes)?;
            if current {
                let metadata = fs::symlink_metadata(&target).map_err(storage_error)?;
                if linked(&metadata) || !metadata.is_file() {
                    let _ = fs::remove_file(&temp);
                    return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                }
                if let Err(error) = atomic_replace_path(&temp, &target) {
                    let _ = fs::remove_file(&temp);
                    return Err(error);
                }
            } else {
                match fs::hard_link(&temp, &target) {
                    Ok(()) => {
                        fs::remove_file(&temp).map_err(storage_error)?;
                    }
                    Err(error) => {
                        if error.kind() == std::io::ErrorKind::AlreadyExists {
                            let _ = fs::remove_file(&temp);
                            return Err(TimeTravelError::WorkspaceChanged(relative.to_owned()));
                        }
                        // Some user workspaces live on filesystems without hard
                        // links. `create_new` still prevents replacing a file.
                        match write_create_new_file(&target, bytes) {
                            Ok(()) => {
                                fs::remove_file(&temp).map_err(storage_error)?;
                            }
                            Err(write_error) => {
                                let _ = fs::remove_file(&temp);
                                if write_error.kind() == std::io::ErrorKind::AlreadyExists {
                                    return Err(TimeTravelError::WorkspaceChanged(
                                        relative.to_owned(),
                                    ));
                                }
                                return Err(storage_error(write_error));
                            }
                        }
                    }
                }
            }
            Ok(())
        }
    }

    fn remove_workspace_file(&self, relative: &str) -> Result<(), TimeTravelError> {
        #[cfg(unix)]
        {
            let Some((parent_fd, leaf)) =
                unix_dirfd::open_parent_dirfd(&self.workspace_root, relative)?
            else {
                return Err(storage_error(std::io::Error::from(
                    std::io::ErrorKind::NotFound,
                )));
            };
            let file = match unix_dirfd::open_file_read_at(&parent_fd, leaf) {
                Ok(file) => file,
                Err(error) if unix_dirfd::is_nofollow_violation_error(&error) => {
                    return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                }
                Err(error) => return Err(storage_error(error)),
            };
            let opened = file.metadata().map_err(storage_error)?;
            if linked(&opened) || !opened.is_file() {
                return Err(TimeTravelError::UnsafePath(relative.to_owned()));
            }
            ensure_single_link(&file, &opened, relative)?;
            drop(file);
            unix_dirfd::unlink_at(&parent_fd, leaf, false).map_err(storage_error)
        }
        #[cfg(not(unix))]
        {
            validate_restorable_path(relative)?;
            let _directory_guards =
                crate::material_files::guard_directories(&self.workspace_root, relative)
                    .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?;
            let target = workspace_path(&self.workspace_root, relative)?;
            let metadata = fs::symlink_metadata(&target).map_err(storage_error)?;
            if linked(&metadata) || !metadata.is_file() {
                return Err(TimeTravelError::UnsafePath(relative.to_owned()));
            }
            let file = open_read_nofollow(&target).map_err(storage_error)?;
            let opened = file.metadata().map_err(storage_error)?;
            ensure_single_link(&file, &opened, relative)?;
            drop(file);
            fs::remove_file(target).map_err(storage_error)
        }
    }

    fn prune_empty_workspace_parents(&self, relative: &str) -> Result<(), TimeTravelError> {
        #[cfg(unix)]
        {
            validate_restorable_path(relative)?;
            let mut current_relative = match relative.rsplit_once('/') {
                Some((parent, _)) => parent,
                None => return Ok(()),
            };
            loop {
                let Some((parent_fd, leaf)) =
                    unix_dirfd::open_parent_dirfd(&self.workspace_root, current_relative).map_err(
                        |error| match error {
                            TimeTravelError::UnsafePath(_) => {
                                TimeTravelError::UnsafePath(relative.to_owned())
                            }
                            other => other,
                        },
                    )?
                else {
                    break;
                };
                match unix_dirfd::open_child_dir(&parent_fd, leaf) {
                    Ok(dir_fd) => {
                        drop(dir_fd);
                        match unix_dirfd::unlink_at(&parent_fd, leaf, true) {
                            Ok(()) => {}
                            Err(error)
                                if matches!(
                                    error.kind(),
                                    std::io::ErrorKind::DirectoryNotEmpty
                                        | std::io::ErrorKind::AlreadyExists
                                ) =>
                            {
                                break;
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(error) if unix_dirfd::is_nofollow_violation_error(&error) => {
                                return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                            }
                            Err(error) => return Err(storage_error(error)),
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) if unix_dirfd::is_nofollow_violation_error(&error) => {
                        return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                    }
                    Err(error) => return Err(storage_error(error)),
                }
                match current_relative.rsplit_once('/') {
                    Some((parent, _)) => current_relative = parent,
                    None => break,
                }
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let mut current = workspace_path(&self.workspace_root, relative)?;
            let Some(parent) = current.parent() else {
                return Ok(());
            };
            current = parent.to_owned();
            while current != self.workspace_root && current.starts_with(&self.workspace_root) {
                let current_relative = current
                    .strip_prefix(&self.workspace_root)
                    .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?
                    .to_string_lossy()
                    .replace('\\', "/");
                let _directory_guards = crate::material_files::guard_directories(
                    &self.workspace_root,
                    &current_relative,
                )
                .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?;
                match fs::symlink_metadata(&current) {
                    Ok(metadata) if linked(&metadata) || !metadata.is_dir() => {
                        return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                    }
                    Ok(_) => match fs::remove_dir(&current) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                            break;
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(storage_error(error)),
                    },
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(storage_error(error)),
                }
                let Some(parent) = current.parent() else {
                    break;
                };
                current = parent.to_owned();
            }
            Ok(())
        }
    }

    fn remove_empty_directory_obstruction(
        &self,
        relative: &str,
        scheduled_removals: &[String],
        skipped_paths: &[String],
    ) -> Result<(), TimeTravelError> {
        let path = workspace_path(&self.workspace_root, relative)?;
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(storage_error(error)),
        };
        if linked(&metadata) || !metadata.is_dir() {
            return Ok(());
        }
        if !self.directory_will_be_empty_after_removals(
            relative,
            scheduled_removals,
            skipped_paths,
            true,
        )? {
            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
        }
        self.remove_empty_workspace_directory_tree(relative)
    }

    fn remove_empty_workspace_directory_tree(&self, relative: &str) -> Result<(), TimeTravelError> {
        let path = workspace_path(&self.workspace_root, relative)?;
        let child_guard_path = join_relative(relative, ".prismlab-time-travel-directory-guard");
        let _child_directory_guards =
            crate::material_files::guard_directories(&self.workspace_root, &child_guard_path)
                .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?;
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(storage_error(error)),
        };
        if linked(&metadata) || !metadata.is_dir() {
            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
        }
        let children = fs::read_dir(&path)
            .map_err(storage_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage_error)?;
        for child in children {
            let name = child
                .file_name()
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| TimeTravelError::UnsafePath(relative.to_owned()))?;
            let child_relative = join_relative(relative, &name);
            let child_metadata = fs::symlink_metadata(child.path()).map_err(storage_error)?;
            if linked(&child_metadata) || !child_metadata.is_dir() {
                return Err(TimeTravelError::WorkspaceChanged(child_relative));
            }
            self.remove_empty_workspace_directory_tree(&child_relative)?;
        }
        drop(_child_directory_guards);
        #[cfg(unix)]
        {
            let Some((parent_fd, leaf)) =
                unix_dirfd::open_parent_dirfd(&self.workspace_root, relative)?
            else {
                return Ok(());
            };
            match unix_dirfd::open_child_dir(&parent_fd, leaf) {
                Ok(dir_fd) => {
                    drop(dir_fd);
                    match unix_dirfd::unlink_at(&parent_fd, leaf, true) {
                        Ok(()) => Ok(()),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                        Err(error)
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::DirectoryNotEmpty
                                    | std::io::ErrorKind::AlreadyExists
                            ) =>
                        {
                            Err(TimeTravelError::WorkspaceChanged(relative.to_owned()))
                        }
                        Err(error) if unix_dirfd::is_nofollow_violation_error(&error) => {
                            Err(TimeTravelError::UnsafePath(relative.to_owned()))
                        }
                        Err(error) => Err(storage_error(error)),
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) if unix_dirfd::is_nofollow_violation_error(&error) => {
                    Err(TimeTravelError::UnsafePath(relative.to_owned()))
                }
                Err(error) => Err(storage_error(error)),
            }
        }
        #[cfg(not(unix))]
        {
            let _directory_guards =
                crate::material_files::guard_directories(&self.workspace_root, relative)
                    .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?;
            match fs::remove_dir(&path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                    Err(TimeTravelError::WorkspaceChanged(relative.to_owned()))
                }
                Err(error) => Err(storage_error(error)),
            }
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TimeTravelManifest {
    revision: u64,
    entries: Vec<TimeTravelEntry>,
}

#[derive(Debug, Default)]
struct WorkspaceScan {
    files: BTreeMap<String, FileDigestEntry>,
    skipped_paths: Vec<String>,
}

struct RemoveDirectoryOnDrop(PathBuf);

impl Drop for RemoveDirectoryOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ManifestOperationGuard(File);

impl Drop for ManifestOperationGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn operation_lock(snapshot_root: &Path) -> Arc<Mutex<()>> {
    let mut operations = STORE_OPERATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    operations.retain(|_, lock| lock.strong_count() > 0);
    if let Some(existing) = operations.get(snapshot_root).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(Mutex::new(()));
    operations.insert(snapshot_root.to_owned(), Arc::downgrade(&created));
    created
}

fn open_lock_file(path: &Path) -> Result<File, TimeTravelError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if linked(&metadata) || !metadata.is_file() => {
            return Err(TimeTravelError::InvalidSnapshotRoot);
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match write_new_file(path, &[]) {
                Ok(()) => {}
                Err(error) => match fs::symlink_metadata(path) {
                    Ok(metadata) if !linked(&metadata) && metadata.is_file() => {}
                    _ => return Err(error),
                },
            }
        }
        Err(error) => return Err(storage_error(error)),
    }
    let metadata = fs::symlink_metadata(path).map_err(storage_error)?;
    if linked(&metadata) || !metadata.is_file() {
        return Err(TimeTravelError::InvalidSnapshotRoot);
    }
    #[cfg(unix)]
    let file =
        unix_dirfd::open_path_nofollow(path, nix::fcntl::OFlag::O_RDWR).map_err(storage_error)?;
    #[cfg(not(unix))]
    let file = {
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options
                .share_mode(0x0000_0001 | 0x0000_0002 | 0x0000_0004)
                .custom_flags(0x0020_0000);
        }
        options.open(path).map_err(storage_error)?
    };
    let opened = file.metadata().map_err(storage_error)?;
    if linked(&opened) || !opened.is_file() {
        return Err(TimeTravelError::InvalidSnapshotRoot);
    }
    Ok(file)
}

fn canonical_workspace_root(path: &Path) -> Result<PathBuf, TimeTravelError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| TimeTravelError::InvalidWorkspaceRoot)?;
    if linked(&metadata) || !metadata.is_dir() {
        return Err(TimeTravelError::InvalidWorkspaceRoot);
    }
    let canonical = fs::canonicalize(path).map_err(|_| TimeTravelError::InvalidWorkspaceRoot)?;
    if !fs::symlink_metadata(&canonical)
        .map(|metadata| metadata.is_dir() && !linked(&metadata))
        .unwrap_or(false)
    {
        return Err(TimeTravelError::InvalidWorkspaceRoot);
    }
    Ok(canonical)
}

fn prepare_snapshot_root(path: &Path, workspace: &Path) -> Result<PathBuf, TimeTravelError> {
    let requested = absolute_lexical_path(path)?;
    let prospective = resolve_existing_ancestor(&requested)?;
    if paths_overlap(workspace, &prospective) {
        return Err(TimeTravelError::SnapshotRootOverlapsWorkspace);
    }
    fs::create_dir_all(&requested).map_err(storage_error)?;
    let metadata = fs::symlink_metadata(&requested).map_err(storage_error)?;
    if linked(&metadata) || !metadata.is_dir() {
        return Err(TimeTravelError::InvalidSnapshotRoot);
    }
    let canonical = fs::canonicalize(&requested).map_err(storage_error)?;
    if paths_overlap(workspace, &canonical) {
        return Err(TimeTravelError::SnapshotRootOverlapsWorkspace);
    }
    Ok(canonical)
}

fn absolute_lexical_path(path: &Path) -> Result<PathBuf, TimeTravelError> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().map_err(storage_error)?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(value) => normalized.push(value),
        }
    }
    if normalized.is_absolute() {
        Ok(normalized)
    } else {
        Err(TimeTravelError::InvalidSnapshotRoot)
    }
}

fn resolve_existing_ancestor(path: &Path) -> Result<PathBuf, TimeTravelError> {
    let mut missing = Vec::new();
    let mut ancestor = path;
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if linked(&metadata) {
                    return Err(TimeTravelError::InvalidSnapshotRoot);
                }
                if !metadata.is_dir() {
                    return Err(TimeTravelError::InvalidSnapshotRoot);
                }
                let mut resolved = fs::canonicalize(ancestor).map_err(storage_error)?;
                for component in missing.into_iter().rev() {
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = ancestor
                    .file_name()
                    .ok_or(TimeTravelError::InvalidSnapshotRoot)?
                    .to_owned();
                missing.push(name);
                ancestor = ancestor
                    .parent()
                    .ok_or(TimeTravelError::InvalidSnapshotRoot)?;
            }
            Err(error) => return Err(storage_error(error)),
        }
    }
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    path_starts_with(left, right) || path_starts_with(right, left)
}

fn path_starts_with(path: &Path, base: &Path) -> bool {
    #[cfg(windows)]
    {
        let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
        let base = base
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase();
        path == base
            || path
                .strip_prefix(&base)
                .is_some_and(|suffix| suffix.starts_with('\\'))
    }
    #[cfg(not(windows))]
    {
        path == base || path.starts_with(base)
    }
}

fn ensure_private_directory(path: &Path) -> Result<(), TimeTravelError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if linked(&metadata) || !metadata.is_dir() => {
            return Err(TimeTravelError::InvalidSnapshotRoot);
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match fs::create_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(storage_error(error)),
        },
        Err(error) => return Err(storage_error(error)),
    }
    let metadata = fs::symlink_metadata(path).map_err(storage_error)?;
    if linked(&metadata) || !metadata.is_dir() {
        return Err(TimeTravelError::InvalidSnapshotRoot);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(storage_error)?;
    }
    Ok(())
}

fn scan_workspace(
    root: &Path,
    limits: SnapshotLimits,
    write_blobs: bool,
    snapshot_root: &Path,
) -> Result<WorkspaceScan, TimeTravelError> {
    scan_workspace_with_budget(root, limits, write_blobs, snapshot_root, None)
}

fn scan_workspace_with_budget(
    root: &Path,
    limits: SnapshotLimits,
    write_blobs: bool,
    snapshot_root: &Path,
    budget: Option<&mut ScanBudget>,
) -> Result<WorkspaceScan, TimeTravelError> {
    let mut scan = WorkspaceScan::default();
    scan_directory(
        root,
        root,
        "",
        limits,
        write_blobs,
        snapshot_root,
        &mut scan,
        true,
        budget,
    )?;
    Ok(scan)
}

#[allow(clippy::too_many_arguments)]
fn scan_directory(
    root: &Path,
    directory: &Path,
    relative_directory: &str,
    limits: SnapshotLimits,
    write_blobs: bool,
    snapshot_root: &Path,
    scan: &mut WorkspaceScan,
    is_root: bool,
    mut budget: Option<&mut ScanBudget>,
) -> Result<(), TimeTravelError> {
    if let Some(budget) = budget.as_deref() {
        budget.check_deadline()?;
    }
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if !is_root => {
            scan.skipped_paths.push(display_path(relative_directory));
            let _ = error;
            return Ok(());
        }
        Err(error) => return Err(storage_error(error)),
    };
    if linked(&metadata) || !metadata.is_dir() {
        if is_root {
            return Err(TimeTravelError::InvalidWorkspaceRoot);
        }
        scan.skipped_paths.push(display_path(relative_directory));
        return Ok(());
    }

    let mut children = match fs::read_dir(directory) {
        Ok(children) => children
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage_error)?,
        Err(error) if !is_root => {
            scan.skipped_paths.push(display_path(relative_directory));
            let _ = error;
            return Ok(());
        }
        Err(error) => return Err(storage_error(error)),
    };
    children.sort_by_key(|entry| entry.file_name());

    for child in children {
        if let Some(budget) = budget.as_deref_mut() {
            budget.visit_entry()?;
        }
        let name = child.file_name();
        let name_text = match name.to_str() {
            Some(name) => name.to_owned(),
            None => {
                let raw = join_relative(relative_directory, &name.to_string_lossy());
                scan.skipped_paths.push(display_path(&raw));
                continue;
            }
        };
        let relative = join_relative(relative_directory, &name_text);
        if validate_relative_path(&relative).is_err() {
            scan.skipped_paths.push(display_path(&relative));
            continue;
        }
        if is_excluded_path(&relative) || is_sensitive_path(&relative) {
            scan.skipped_paths.push(relative);
            continue;
        }

        let path = child.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => {
                scan.skipped_paths.push(relative);
                continue;
            }
        };
        if linked(&metadata) {
            scan.skipped_paths.push(relative);
            continue;
        }
        if metadata.is_dir() {
            scan_directory(
                root,
                &path,
                &relative,
                limits,
                write_blobs,
                snapshot_root,
                scan,
                false,
                budget.as_deref_mut(),
            )?;
            continue;
        }
        if !metadata.is_file() || is_sensitive_file(&relative) {
            scan.skipped_paths.push(relative);
            continue;
        }
        if metadata.len() > limits.max_file_bytes || scan.files.len() >= limits.max_files {
            scan.skipped_paths.push(relative);
            continue;
        }
        if let Some(budget) = budget.as_deref_mut() {
            budget.reserve_bytes(metadata.len())?;
        }
        let bytes = match safe_workspace_read(root, &relative, limits.max_file_bytes) {
            Ok(Some(bytes)) => bytes,
            Ok(None) | Err(_) => {
                scan.skipped_paths.push(relative);
                continue;
            }
        };
        if bytes.len() as u64 > limits.max_file_bytes {
            scan.skipped_paths.push(relative);
            continue;
        }
        let sha256 = sha256_hex(&bytes);
        if write_blobs {
            if let Some(budget) = budget.as_deref() {
                budget.check_deadline()?;
            }
            write_blob_if_missing(snapshot_root, &sha256, &bytes)?;
        }
        scan.files.insert(
            relative,
            FileDigestEntry {
                sha256,
                size_bytes: bytes.len() as u64,
            },
        );
    }
    Ok(())
}

fn compare_workspace(
    target: &TimeTravelEntry,
    current: &WorkspaceScan,
    current_revision: u64,
    active_other_conversations: &[String],
) -> RestorePreview {
    let mut to_restore = Vec::new();
    let mut to_create = Vec::new();
    let mut unchanged_count = 0;
    for (path, target_file) in &target.files {
        match current.files.get(path) {
            Some(current_file) if current_file == target_file => unchanged_count += 1,
            Some(_) => to_restore.push(path.clone()),
            None if current
                .skipped_paths
                .iter()
                .any(|skipped| skipped_path_covers(skipped, path)) => {}
            None => to_create.push(path.clone()),
        }
    }
    let to_delete = current
        .files
        .keys()
        .filter(|path| !target.files.contains_key(*path))
        .cloned()
        .collect();
    let mut skipped_paths = current.skipped_paths.clone();
    skipped_paths.sort();
    skipped_paths.dedup();
    let active_conversations = active_other_conversations
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    RestorePreview {
        target_snapshot_id: target.id.clone(),
        target_revision: target.revision,
        current_revision,
        active_conversations: active_conversations.clone(),
        workspace_fingerprint: workspace_fingerprint(current),
        to_restore,
        to_create,
        to_delete,
        unchanged_count,
        skipped_paths,
        concurrent_activity_warning: (!active_conversations.is_empty()).then(|| {
            format!(
                "共享工作区中有 {} 个对话正在运行，恢复可能覆盖它们正在写入的文件。",
                active_conversations.len()
            )
        }),
    }
}

fn workspace_fingerprint(scan: &WorkspaceScan) -> String {
    let mut inventory = Vec::new();
    inventory.extend_from_slice(b"prismlab-workspace-inventory-v1\0");
    for (relative_path, file) in &scan.files {
        append_fingerprint_field(&mut inventory, b'f', relative_path.as_bytes());
        inventory.extend_from_slice(&file.size_bytes.to_be_bytes());
        append_fingerprint_field(&mut inventory, b'h', file.sha256.as_bytes());
    }
    let mut skipped_paths = scan.skipped_paths.clone();
    skipped_paths.sort();
    skipped_paths.dedup();
    for relative_path in skipped_paths {
        append_fingerprint_field(&mut inventory, b's', relative_path.as_bytes());
    }
    sha256_hex(&inventory)
}

fn append_fingerprint_field(inventory: &mut Vec<u8>, tag: u8, value: &[u8]) {
    inventory.push(tag);
    inventory.extend_from_slice(&(value.len() as u64).to_be_bytes());
    inventory.extend_from_slice(value);
}

fn snapshot_as_scan(entry: &TimeTravelEntry) -> WorkspaceScan {
    WorkspaceScan {
        files: entry.files.clone(),
        skipped_paths: entry.skipped_paths.clone(),
    }
}

fn skipped_path_covers(skipped: &str, path: &str) -> bool {
    skipped == path
        || path
            .strip_prefix(skipped)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn path_comparison_key(path: &str) -> String {
    #[cfg(windows)]
    {
        path.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_owned()
    }
}

fn workspace_paths_overlap(left: &str, right: &str) -> bool {
    let left = path_comparison_key(left.trim_end_matches('/'));
    let right = path_comparison_key(right.trim_end_matches('/'));
    left == right
        || left
            .strip_prefix(&right)
            .is_some_and(|suffix| suffix.starts_with('/'))
        || right
            .strip_prefix(&left)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn prune_excess_auto_snapshots(
    entries: &mut Vec<TimeTravelEntry>,
    max_auto_snapshots: usize,
) -> BTreeSet<String> {
    let cap = max_auto_snapshots.max(1);
    let auto_count = entries
        .iter()
        .filter(|entry| entry.effective_trigger() == SnapshotTrigger::AutoPreTurn)
        .count();
    let excess = auto_count.saturating_sub(cap);
    if excess == 0 {
        return BTreeSet::new();
    }
    let mut remaining_to_prune = excess;
    let mut pruned_digests = BTreeSet::new();
    entries.retain(|entry| {
        if remaining_to_prune > 0 && entry.effective_trigger() == SnapshotTrigger::AutoPreTurn {
            remaining_to_prune -= 1;
            for file in entry.files.values() {
                pruned_digests.insert(file.sha256.clone());
            }
            false
        } else {
            true
        }
    });
    pruned_digests
}

fn validate_manifest(manifest: &TimeTravelManifest) -> Result<(), TimeTravelError> {
    let mut previous_revision = 0;
    let mut ids = BTreeSet::new();
    for entry in &manifest.entries {
        validate_snapshot_entry(entry)?;
        if entry.revision <= previous_revision || !ids.insert(entry.id.as_str()) {
            return Err(TimeTravelError::CorruptManifest);
        }
        previous_revision = entry.revision;
    }
    let expected_revision = manifest.entries.last().map_or(0, |entry| entry.revision);
    if manifest.revision != expected_revision {
        return Err(TimeTravelError::CorruptManifest);
    }
    Ok(())
}

fn validate_snapshot_entry(entry: &TimeTravelEntry) -> Result<(), TimeTravelError> {
    if entry.id.is_empty()
        || entry.revision == 0
        || (entry.is_pre_restore_backup && entry.trigger != SnapshotTrigger::PreRestoreBackup)
        || (!entry.is_pre_restore_backup && entry.trigger == SnapshotTrigger::PreRestoreBackup)
        || entry.file_count != entry.files.len()
        || entry.skipped_count != entry.skipped_paths.len()
        || entry.total_bytes
            != entry
                .files
                .values()
                .fold(0u64, |total, file| total.saturating_add(file.size_bytes))
    {
        return Err(TimeTravelError::CorruptManifest);
    }
    let mut digest_sizes = BTreeMap::new();
    let mut normalized_paths = BTreeSet::new();
    for (path, file) in &entry.files {
        validate_restorable_path(path).map_err(|_| TimeTravelError::CorruptManifest)?;
        // Reject case-insensitive duplicates on every OS so manifests stay portable
        // between Linux, macOS, and Windows filesystems.
        if !normalized_paths.insert(path.to_lowercase()) {
            return Err(TimeTravelError::CorruptManifest);
        }
        if !valid_digest(&file.sha256) {
            return Err(TimeTravelError::CorruptManifest);
        }
        if digest_sizes
            .insert(file.sha256.as_str(), file.size_bytes)
            .is_some_and(|previous| previous != file.size_bytes)
        {
            return Err(TimeTravelError::CorruptManifest);
        }
    }
    let normalized_paths = normalized_paths.into_iter().collect::<Vec<_>>();
    if normalized_paths.iter().any(|path| {
        path.match_indices('/').any(|(index, _)| {
            normalized_paths
                .binary_search_by(|candidate| candidate.as_str().cmp(&path[..index]))
                .is_ok()
        })
    }) {
        return Err(TimeTravelError::CorruptManifest);
    }
    Ok(())
}

fn validate_entry_for_restore(
    entry: &TimeTravelEntry,
    limits: SnapshotLimits,
) -> Result<(), TimeTravelError> {
    validate_snapshot_entry(entry)?;
    if entry.file_count > limits.max_files
        || entry
            .files
            .values()
            .any(|file| file.size_bytes > limits.max_file_bytes)
    {
        return Err(TimeTravelError::SnapshotLimitExceeded);
    }
    Ok(())
}

fn validate_relative_path(path: &str) -> Result<(), TimeTravelError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.contains('\\')
        || path.contains('~')
        || path.contains(':')
        || path
            .chars()
            .any(|character| character.is_control() || "*?\"<>|".contains(character))
    {
        return Err(TimeTravelError::InvalidRelativePath(path.to_owned()));
    }
    let components = path.split('/').collect::<Vec<_>>();
    if components.iter().any(|part| {
        part.is_empty()
            || *part == "."
            || *part == ".."
            || part.ends_with(['.', ' '])
            || windows_device_name(part)
    }) {
        return Err(TimeTravelError::InvalidRelativePath(path.to_owned()));
    }
    let parsed = Path::new(path);
    if parsed.is_absolute()
        || parsed
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(TimeTravelError::InvalidRelativePath(path.to_owned()));
    }
    Ok(())
}

fn validate_restorable_path(path: &str) -> Result<(), TimeTravelError> {
    validate_relative_path(path)?;
    if is_excluded_path(path) || is_sensitive_path(path) {
        return Err(TimeTravelError::UnsafePath(path.to_owned()));
    }
    Ok(())
}

fn is_excluded_path(path: &str) -> bool {
    (!is_safe_env_template_path(path) && crate::material_files::protected_path(path))
        || path.split('/').any(|component| {
            matches!(
                component.to_ascii_lowercase().as_str(),
                ".git"
                    | ".hg"
                    | ".svn"
                    | "node_modules"
                    | "target"
                    | ".venv"
                    | "__pycache__"
                    | ".prismlab"
                    | ".prismlab-owner.json"
                    | ".prismlab-owner.lock"
            )
        })
}

fn is_sensitive_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if is_safe_env_template_path(path) {
        return false;
    }
    if crate::material_files::protected_path(path)
        || name == ".env"
        || name == ".envrc"
        || name.ends_with(".env")
        || name.starts_with(".env.")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".p12")
        || name.ends_with(".pfx")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_dsa")
        || name.starts_with("id_ed25519")
        || name == ".npmrc"
        || name == ".netrc"
        || name == "credentials.json"
        || name.starts_with("secrets.")
    {
        return true;
    }
    false
}

fn is_sensitive_path(path: &str) -> bool {
    path.split('/').any(is_sensitive_file)
}

fn is_safe_env_template_path(path: &str) -> bool {
    matches!(
        path.rsplit('/')
            .next()
            .unwrap_or(path)
            .to_ascii_lowercase()
            .as_str(),
        ".env.example" | ".env.sample" | ".env.template"
    )
}

fn windows_device_name(part: &str) -> bool {
    let stem = part
        .split('.')
        .next()
        .unwrap_or(part)
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(*prefix).is_some_and(|number| {
            matches!(
                number,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

fn workspace_path(root: &Path, relative: &str) -> Result<PathBuf, TimeTravelError> {
    validate_restorable_path(relative)?;
    let mut path = root.to_owned();
    for component in relative.split('/') {
        path.push(component);
    }
    Ok(path)
}

#[cfg(not(unix))]
fn ensure_workspace_parent(root: &Path, relative: &str) -> Result<PathBuf, TimeTravelError> {
    validate_restorable_path(relative)?;
    let components = relative.split('/').collect::<Vec<_>>();
    let mut current = root.to_owned();
    let mut current_relative = String::new();
    for component in &components[..components.len() - 1] {
        current.push(component);
        current_relative = join_relative(&current_relative, component);
        let _directory_guards = crate::material_files::guard_directories(root, &current_relative)
            .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?;
        match fs::symlink_metadata(&current) {
            Ok(metadata) if !linked(&metadata) && metadata.is_dir() => {}
            Ok(_) => return Err(TimeTravelError::UnsafePath(relative.to_owned())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match fs::create_dir(&current) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(storage_error(error)),
                }
                let metadata = fs::symlink_metadata(&current).map_err(storage_error)?;
                if linked(&metadata) || !metadata.is_dir() {
                    return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                }
            }
            Err(error) => return Err(storage_error(error)),
        }
    }
    current.push(components[components.len() - 1]);
    Ok(current)
}

fn safe_workspace_read(
    root: &Path,
    relative: &str,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, TimeTravelError> {
    #[cfg(unix)]
    {
        let Some(mut file) = unix_dirfd::open_workspace_file_read(root, relative)? else {
            return Ok(None);
        };
        let opened = file.metadata().map_err(storage_error)?;
        if linked(&opened) || !opened.is_file() {
            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
        }
        if opened.len() > max_bytes {
            return Ok(None);
        }
        ensure_single_link(&file, &opened, relative)?;
        let mut bytes = Vec::new();
        let read_limit = max_bytes.saturating_add(1);
        (&mut file)
            .take(read_limit)
            .read_to_end(&mut bytes)
            .map_err(storage_error)?;
        if bytes.len() as u64 > max_bytes {
            return Ok(None);
        }
        Ok(Some(bytes))
    }
    #[cfg(not(unix))]
    {
        let path = workspace_path(root, relative)?;
        let components = relative.split('/').collect::<Vec<_>>();
        let mut current = root.to_owned();
        for component in &components[..components.len() - 1] {
            current.push(component);
            let metadata = match fs::symlink_metadata(&current) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(storage_error(error)),
            };
            if linked(&metadata) || !metadata.is_dir() {
                return Err(TimeTravelError::UnsafePath(relative.to_owned()));
            }
        }
        let _directory_guards = crate::material_files::guard_directories(root, relative)
            .map_err(|_| TimeTravelError::UnsafePath(relative.to_owned()))?;
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(storage_error(error)),
        };
        if linked(&metadata) || !metadata.is_file() {
            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
        }
        if metadata.len() > max_bytes {
            return Ok(None);
        }
        let mut file = open_read_nofollow(&path).map_err(storage_error)?;
        let opened = file.metadata().map_err(storage_error)?;
        if linked(&opened) || !opened.is_file() || opened.len() > max_bytes {
            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
        }
        ensure_single_link(&file, &opened, relative)?;
        let mut bytes = Vec::new();
        let read_limit = max_bytes.saturating_add(1);
        (&mut file)
            .take(read_limit)
            .read_to_end(&mut bytes)
            .map_err(storage_error)?;
        if bytes.len() as u64 > max_bytes {
            return Ok(None);
        }
        Ok(Some(bytes))
    }
}

fn read_regular_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>, TimeTravelError> {
    let metadata = fs::symlink_metadata(path).map_err(storage_error)?;
    if linked(&metadata) || !metadata.is_file() || metadata.len() > max_bytes {
        return Err(TimeTravelError::UnsafePath(path.display().to_string()));
    }
    let mut file = open_read_nofollow(path).map_err(storage_error)?;
    let opened = file.metadata().map_err(storage_error)?;
    if linked(&opened) || !opened.is_file() || opened.len() > max_bytes {
        return Err(TimeTravelError::UnsafePath(path.display().to_string()));
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(storage_error)?;
    if bytes.len() as u64 > max_bytes {
        return Err(TimeTravelError::SnapshotLimitExceeded);
    }
    Ok(bytes)
}

fn open_read_nofollow(path: &Path) -> std::io::Result<File> {
    #[cfg(unix)]
    {
        unix_dirfd::open_path_nofollow(path, nix::fcntl::OFlag::O_RDONLY)
    }
    #[cfg(not(unix))]
    {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // OPEN_REPARSE_POINT makes the handle refer to a reparse point itself;
            // the metadata check after open rejects it rather than following it.
            options.share_mode(0x0000_0001).custom_flags(0x0020_0000);
        }
        options.open(path)
    }
}

/// Pinned directory-fd (`*at`) filesystem helpers for Unix workspaces.
///
/// Walks paths relative to pinned directory descriptors with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`,
/// then performs leaf reads, creates, atomic renames, hard links, and unlinks against the pinned parent.
#[cfg(unix)]
mod unix_dirfd {
    use std::{
        fs::File,
        io::{self, Write},
        path::Path,
    };

    #[cfg(not(target_os = "redox"))]
    use std::os::fd::OwnedFd;

    use nix::{
        errno::Errno,
        fcntl::{OFlag, open},
        sys::stat::Mode,
    };
    #[cfg(not(target_os = "redox"))]
    use nix::{
        fcntl::{AtFlags, openat, renameat},
        sys::stat::mkdirat,
        unistd::{UnlinkatFlags, linkat, unlinkat},
    };

    use super::{TimeTravelError, linked, storage_error, validate_restorable_path};

    #[cfg(not(target_os = "redox"))]
    type DirFd = OwnedFd;
    #[cfg(target_os = "redox")]
    type DirFd = File;

    #[cfg(not(target_os = "redox"))]
    fn validate_component(name: &str) -> io::Result<()> {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid single path component",
            ));
        }
        Ok(())
    }

    fn open_path_retry(path: &Path, flags: OFlag, mode: Mode) -> io::Result<DirFd> {
        loop {
            match open(path, flags, mode) {
                Ok(fd) => {
                    #[cfg(not(target_os = "redox"))]
                    return Ok(fd);
                    #[cfg(target_os = "redox")]
                    return Ok(File::from(fd));
                }
                Err(Errno::EINTR) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }

    pub(super) fn open_path_nofollow(path: &Path, flags: OFlag) -> io::Result<File> {
        let fd = open_path_retry(
            path,
            flags | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )?;
        #[cfg(not(target_os = "redox"))]
        return Ok(File::from(fd));
        #[cfg(target_os = "redox")]
        Ok(fd)
    }

    pub(super) fn is_nofollow_violation_error(error: &io::Error) -> bool {
        if matches!(
            error.kind(),
            io::ErrorKind::NotADirectory | io::ErrorKind::IsADirectory
        ) {
            return true;
        }
        match error.raw_os_error() {
            Some(code) if code == Errno::ELOOP as i32 => true,
            #[cfg(target_os = "freebsd")]
            Some(code) if code == Errno::EMLINK as i32 => true,
            #[cfg(target_os = "netbsd")]
            Some(code) if code == Errno::EFTYPE as i32 => true,
            _ => false,
        }
    }

    fn open_root_dir(root: &Path) -> Result<DirFd, TimeTravelError> {
        let file = match open_path_nofollow(root, OFlag::O_RDONLY | OFlag::O_DIRECTORY) {
            Ok(file) => file,
            Err(error) if is_nofollow_violation_error(&error) => {
                return Err(TimeTravelError::InvalidWorkspaceRoot);
            }
            Err(error) => return Err(storage_error(error)),
        };
        let metadata = file.metadata().map_err(storage_error)?;
        if linked(&metadata) || !metadata.is_dir() {
            return Err(TimeTravelError::InvalidWorkspaceRoot);
        }
        #[cfg(not(target_os = "redox"))]
        return Ok(DirFd::from(file));
        #[cfg(target_os = "redox")]
        Ok(file)
    }

    #[cfg(not(target_os = "redox"))]
    fn open_at_retry(parent: &DirFd, name: &str, flags: OFlag, mode: Mode) -> io::Result<OwnedFd> {
        validate_component(name)?;
        loop {
            match openat(parent, name, flags, mode) {
                Ok(fd) => return Ok(fd),
                Err(Errno::EINTR) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }

    #[cfg(not(target_os = "redox"))]
    pub(super) fn open_child_dir(parent: &DirFd, name: &str) -> io::Result<DirFd> {
        open_at_retry(
            parent,
            name,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        )
    }

    #[cfg(target_os = "redox")]
    pub(super) fn open_child_dir(_parent: &DirFd, _name: &str) -> io::Result<DirFd> {
        Err(directory_relative_operation_error())
    }

    #[cfg(not(target_os = "redox"))]
    pub(super) fn open_file_read_at(parent: &DirFd, name: &str) -> io::Result<File> {
        let fd = open_at_retry(
            parent,
            name,
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK,
            Mode::empty(),
        )?;
        Ok(File::from(fd))
    }

    #[cfg(target_os = "redox")]
    pub(super) fn open_file_read_at(_parent: &DirFd, _name: &str) -> io::Result<File> {
        Err(directory_relative_operation_error())
    }

    #[cfg(not(target_os = "redox"))]
    pub(super) fn write_new_file_at(parent: &DirFd, name: &str, bytes: &[u8]) -> io::Result<()> {
        let mode = Mode::S_IRUSR | Mode::S_IWUSR;
        let fd = open_at_retry(
            parent,
            name,
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            mode,
        )?;
        let mut file = File::from(fd);
        if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = unlink_at(parent, name, false);
            return Err(error);
        }
        Ok(())
    }

    #[cfg(target_os = "redox")]
    pub(super) fn write_new_file_at(_parent: &DirFd, _name: &str, _bytes: &[u8]) -> io::Result<()> {
        Err(directory_relative_operation_error())
    }

    #[cfg(not(target_os = "redox"))]
    fn mkdir_at(parent: &DirFd, name: &str, mode: Mode) -> io::Result<()> {
        validate_component(name)?;
        mkdirat(parent, name, mode).map_err(Into::into)
    }

    #[cfg(target_os = "redox")]
    fn mkdir_at(_parent: &DirFd, _name: &str, _mode: Mode) -> io::Result<()> {
        Err(directory_relative_operation_error())
    }

    pub(super) fn unlink_at(parent: &DirFd, name: &str, remove_dir: bool) -> io::Result<()> {
        #[cfg(not(target_os = "redox"))]
        {
            validate_component(name)?;
            let flags = if remove_dir {
                UnlinkatFlags::RemoveDir
            } else {
                UnlinkatFlags::NoRemoveDir
            };
            unlinkat(parent, name, flags).map_err(Into::into)
        }
        #[cfg(target_os = "redox")]
        {
            let _ = (parent, name, remove_dir);
            Err(directory_relative_operation_error())
        }
    }

    pub(super) fn rename_at(
        old_parent: &DirFd,
        old_name: &str,
        new_parent: &DirFd,
        new_name: &str,
    ) -> io::Result<()> {
        #[cfg(not(target_os = "redox"))]
        {
            validate_component(old_name)?;
            validate_component(new_name)?;
            renameat(old_parent, old_name, new_parent, new_name).map_err(Into::into)
        }
        #[cfg(target_os = "redox")]
        {
            let _ = (old_parent, old_name, new_parent, new_name);
            Err(directory_relative_operation_error())
        }
    }

    pub(super) fn link_at(
        old_parent: &DirFd,
        old_name: &str,
        new_parent: &DirFd,
        new_name: &str,
    ) -> io::Result<()> {
        #[cfg(not(target_os = "redox"))]
        {
            validate_component(old_name)?;
            validate_component(new_name)?;
            linkat(old_parent, old_name, new_parent, new_name, AtFlags::empty()).map_err(Into::into)
        }
        #[cfg(target_os = "redox")]
        {
            let _ = (old_parent, old_name, new_parent, new_name);
            Err(directory_relative_operation_error())
        }
    }

    pub(super) fn open_parent_dirfd<'a>(
        root: &Path,
        relative: &'a str,
    ) -> Result<Option<(DirFd, &'a str)>, TimeTravelError> {
        validate_restorable_path(relative)?;
        let (parents, leaf) = match relative.rsplit_once('/') {
            Some((parent, leaf)) => (Some(parent), leaf),
            None => (None, relative),
        };
        let mut dir_fd = open_root_dir(root)?;
        for component in parents.into_iter().flat_map(|path| path.split('/')) {
            match open_child_dir(&dir_fd, component) {
                Ok(next) => dir_fd = next,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) if is_nofollow_violation_error(&error) => {
                    return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                }
                Err(error) => return Err(storage_error(error)),
            }
        }
        Ok(Some((dir_fd, leaf)))
    }

    pub(super) fn ensure_parent_dirfd<'a>(
        root: &Path,
        relative: &'a str,
    ) -> Result<(DirFd, &'a str), TimeTravelError> {
        validate_restorable_path(relative)?;
        let (parents, leaf) = match relative.rsplit_once('/') {
            Some((parent, leaf)) => (Some(parent), leaf),
            None => (None, relative),
        };
        let mut dir_fd = open_root_dir(root)?;
        for component in parents.into_iter().flat_map(|path| path.split('/')) {
            match open_child_dir(&dir_fd, component) {
                Ok(next) => dir_fd = next,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let mode = Mode::S_IRWXU | Mode::S_IRWXG | Mode::S_IRWXO;
                    match mkdir_at(&dir_fd, component, mode) {
                        Ok(()) => {}
                        Err(mkdir_error) if mkdir_error.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(mkdir_error) => return Err(storage_error(mkdir_error)),
                    }
                    dir_fd = match open_child_dir(&dir_fd, component) {
                        Ok(next) => next,
                        Err(open_error) if is_nofollow_violation_error(&open_error) => {
                            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                        }
                        Err(open_error) => return Err(storage_error(open_error)),
                    };
                }
                Err(error) if is_nofollow_violation_error(&error) => {
                    return Err(TimeTravelError::UnsafePath(relative.to_owned()));
                }
                Err(error) => return Err(storage_error(error)),
            }
        }
        Ok((dir_fd, leaf))
    }

    pub(super) fn open_workspace_file_read(
        root: &Path,
        relative: &str,
    ) -> Result<Option<File>, TimeTravelError> {
        let Some((parent_fd, leaf)) = open_parent_dirfd(root, relative)? else {
            return Ok(None);
        };
        match open_file_read_at(&parent_fd, leaf) {
            Ok(file) => Ok(Some(file)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if is_nofollow_violation_error(&error) => {
                Err(TimeTravelError::UnsafePath(relative.to_owned()))
            }
            Err(error) => Err(storage_error(error)),
        }
    }

    // nix 0.31.3 omits the required directory-relative APIs on Redox; fail closed rather than use path-based mutations.
    #[cfg(target_os = "redox")]
    fn directory_relative_operation_error() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "当前平台不支持安全的目录相对文件操作。",
        )
    }
}
fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), TimeTravelError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(storage_error)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(storage_error)
}

#[cfg(not(unix))]
fn write_create_new_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    let mut file = options.open(path)?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn atomic_replace_file(path: &Path, bytes: &[u8]) -> Result<(), TimeTravelError> {
    let parent = path.parent().ok_or(TimeTravelError::InvalidSnapshotRoot)?;
    let temp = parent.join(format!(
        ".manifest-{}.tmp",
        super::fresh_id("write_").map_err(|error| TimeTravelError::Storage(error.to_string()))?
    ));
    write_new_file(&temp, bytes)?;
    if let Err(error) = atomic_replace_path(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    sync_dir(parent)?;
    Ok(())
}

fn atomic_replace_path(from: &Path, to: &Path) -> Result<(), TimeTravelError> {
    fs::rename(from, to).map_err(storage_error)
}

#[cfg(unix)]
fn sync_dir(path: &Path) -> Result<(), TimeTravelError> {
    let dir = unix_dirfd::open_path_nofollow(
        path,
        nix::fcntl::OFlag::O_RDONLY | nix::fcntl::OFlag::O_DIRECTORY,
    )
    .map_err(storage_error)?;
    dir.sync_all().map_err(storage_error)
}

#[cfg(not(unix))]
fn sync_dir(_path: &Path) -> Result<(), TimeTravelError> {
    // On Windows, standard `File::open` cannot open a directory handle and NTFS
    // metadata commits on rename/FlushFileBuffers without a POSIX `fsync(dirfd)`
    // equivalent; individual blob and manifest files are already flushed via
    // `File::sync_all()` before rename.
    Ok(())
}

fn write_blob_if_missing(
    snapshot_root: &Path,
    sha256: &str,
    bytes: &[u8],
) -> Result<(), TimeTravelError> {
    if !valid_digest(sha256) {
        return Err(TimeTravelError::CorruptManifest);
    }
    let blobs = snapshot_root.join("blobs");
    ensure_private_directory(&blobs)?;
    let target = blobs.join(sha256);
    match fs::symlink_metadata(&target) {
        Ok(metadata) => {
            if linked(&metadata) || !metadata.is_file() {
                return Err(TimeTravelError::BlobIntegrity(sha256.to_owned()));
            }
            let existing = read_regular_file(&target, bytes.len() as u64)
                .map_err(|_| TimeTravelError::BlobIntegrity(sha256.to_owned()))?;
            if existing != bytes || sha256_hex(&existing) != sha256 {
                return Err(TimeTravelError::BlobIntegrity(sha256.to_owned()));
            }
            return Ok(());
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(storage_error(error)),
    }
    let temp = blobs.join(format!(
        ".blob-{}.tmp",
        super::fresh_id("write_").map_err(|error| TimeTravelError::Storage(error.to_string()))?
    ));
    write_new_file(&temp, bytes)?;
    // Both paths are in the Lab-private blob directory; rename publishes the
    // completed, synced blob atomically without requiring filesystem links.
    if let Err(error) = fs::rename(&temp, &target) {
        let _ = fs::remove_file(&temp);
        return Err(storage_error(error));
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

fn ensure_single_link(
    file: &File,
    metadata: &Metadata,
    relative: &str,
) -> Result<(), TimeTravelError> {
    let _ = (file, metadata, relative);
    #[cfg(windows)]
    {
        let info = winapi_util::file::information(file).map_err(storage_error)?;
        if info.number_of_links() != 1 {
            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(TimeTravelError::UnsafePath(relative.to_owned()));
        }
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use fmt::Write as _;
    let hash = digest(&SHA256, bytes);
    let mut output = String::with_capacity(64);
    for byte in hash.as_ref() {
        let _ = write!(output, "{byte:02x}");
    }
    output
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn join_relative(parent: &str, child: &str) -> String {
    if parent.is_empty() {
        child.to_owned()
    } else {
        format!("{parent}/{child}")
    }
}

fn display_path(path: &str) -> String {
    path.chars().flat_map(char::escape_default).collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
        .unwrap_or(0)
}

fn storage_error(error: std::io::Error) -> TimeTravelError {
    TimeTravelError::Storage(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let unique = super::super::fresh_id("prismlab-time-travel-")
                .expect("generate unique test directory name");
            let path = std::env::temp_dir().join(format!(
                "{unique}-{}",
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).expect("create unique test root");
            Self(path)
        }

        fn workspace(&self) -> PathBuf {
            let path = self.0.join("workspace");
            fs::create_dir_all(&path).expect("create workspace");
            path
        }

        fn store(&self, workspace: &Path) -> TimeTravelStore {
            TimeTravelStore::open(workspace, self.0.join("private-snapshots"))
                .expect("open time travel store")
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn meta(turn_id: &str) -> SnapshotMeta {
        SnapshotMeta {
            conversation_id: String::from("conversation-a"),
            turn_id: turn_id.to_owned(),
            label: format!("Snapshot {turn_id}"),
        }
    }

    fn request(target: &TimeTravelEntry, revision: u64) -> RestoreRequest {
        RestoreRequest {
            target_snapshot_id: target.id.clone(),
            expected_revision: revision,
            ..RestoreRequest::default()
        }
    }

    fn entry_with_paths(paths: &[&str]) -> TimeTravelEntry {
        let files = paths
            .iter()
            .map(|path| {
                (
                    (*path).to_owned(),
                    FileDigestEntry {
                        sha256: "a".repeat(64),
                        size_bytes: 1,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        TimeTravelEntry {
            id: String::from("snapshot-test"),
            revision: 1,
            conversation_id: String::from("conversation-test"),
            turn_id: String::from("turn-test"),
            label: String::from("Test snapshot"),
            created_at_ms: 1,
            file_count: files.len(),
            total_bytes: files.values().map(|file| file.size_bytes).sum(),
            skipped_count: 0,
            skipped_paths: Vec::new(),
            is_pre_restore_backup: false,
            trigger: SnapshotTrigger::Manual,
            files,
        }
    }

    #[test]
    fn captures_non_git_workspace_and_deduplicates_blobs_across_turns() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("paper.txt"), "same contents").expect("write file");
        let store = temp.store(&workspace);

        let first = store
            .capture_snapshot(meta("turn-1"))
            .expect("first snapshot");
        let second = store
            .capture_snapshot(meta("turn-2"))
            .expect("second snapshot");

        assert_eq!(first.file_count, 1);
        assert_eq!(first.revision, 1);
        assert_eq!(second.revision, 2);
        assert_eq!(
            first.files["paper.txt"].sha256,
            second.files["paper.txt"].sha256
        );
        assert_eq!(
            store.list_entries().expect("ordered timeline"),
            vec![first, second]
        );
        let blob_files = fs::read_dir(temp.0.join("private-snapshots").join("blobs"))
            .expect("read blobs")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_type()
                    .map(|kind| kind.is_file())
                    .unwrap_or(false)
            })
            .count();
        assert_eq!(blob_files, 1, "identical content should have one blob");
        assert!(!workspace.join(".git").exists(), "the workspace is non-Git");
    }

    #[test]
    fn excludes_credentials_generated_trees_and_symlinks() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::create_dir_all(workspace.join(".git")).expect("create git folder");
        fs::create_dir_all(workspace.join("node_modules")).expect("create modules folder");
        fs::write(workspace.join(".env"), "secret").expect("write env");
        fs::write(workspace.join(".env.local"), "secret").expect("write env local");
        fs::write(workspace.join(".env.example"), "example").expect("write env example");
        fs::write(workspace.join(".env.sample"), "sample").expect("write env sample");
        fs::write(workspace.join(".env.template"), "template").expect("write env template");
        fs::write(workspace.join("private.key"), "secret").expect("write key");
        fs::write(workspace.join(".git").join("config"), "git").expect("write git");
        fs::write(workspace.join("node_modules").join("package.js"), "package")
            .expect("write package");
        fs::write(workspace.join("ordinary.txt"), "safe").expect("write ordinary");

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = temp.0.join("outside.txt");
            fs::write(&outside, "outside workspace").expect("write external file");
            symlink(&outside, workspace.join("linked.txt")).expect("create symlink");
        }

        let store = temp.store(&workspace);
        let entry = store.capture_snapshot(meta("secrets")).expect("capture");
        assert_eq!(
            entry.file_count, 4,
            "safe env templates and ordinary files are eligible"
        );
        assert!(entry.files.contains_key(".env.example"));
        assert!(entry.files.contains_key(".env.sample"));
        assert!(entry.files.contains_key(".env.template"));
        assert!(entry.files.contains_key("ordinary.txt"));
        for excluded in [".env", ".env.local", "private.key", ".git", "node_modules"] {
            assert!(entry.skipped_paths.iter().any(|path| path == excluded));
        }
        #[cfg(unix)]
        assert!(entry.skipped_paths.iter().any(|path| path == "linked.txt"));
    }

    #[test]
    fn preview_reports_modifications_creations_deletions_and_activity() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("modified.txt"), "before").expect("write modified");
        fs::write(workspace.join("deleted.txt"), "before").expect("write deleted");
        let store = temp.store(&workspace);
        let target = store.capture_snapshot(meta("before")).expect("snapshot");

        fs::write(workspace.join("modified.txt"), "after").expect("modify");
        fs::remove_file(workspace.join("deleted.txt")).expect("delete");
        fs::write(workspace.join("created.txt"), "new").expect("create");
        let active = vec![String::from("conversation-b")];
        let preview = store
            .preview_restore(&target.id, &active)
            .expect("preview restore");

        assert_eq!(preview.to_restore, vec![String::from("modified.txt")]);
        assert_eq!(preview.to_create, vec![String::from("deleted.txt")]);
        assert_eq!(preview.to_delete, vec![String::from("created.txt")]);
        assert_eq!(preview.active_conversations, active);
        assert_eq!(preview.unchanged_count, 0);
        assert_eq!(
            preview.concurrent_activity_warning.as_deref(),
            Some(
                format!(
                    "共享工作区中有 {} 个对话正在运行，恢复可能覆盖它们正在写入的文件。",
                    active.len()
                )
                .as_str()
            )
        );
        assert_eq!(preview.current_revision, target.revision);
        assert!(!preview.workspace_fingerprint.is_empty());
    }

    #[test]
    fn matching_workspace_fingerprint_allows_restore() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("note.txt"), "before preview").expect("write note");
        let store = temp.store(&workspace);
        let target = store.capture_snapshot(meta("before")).expect("snapshot");
        fs::write(workspace.join("note.txt"), "after preview").expect("modify note");
        let preview = store
            .preview_restore(&target.id, &[])
            .expect("preview restore");

        let mut restore = request(&target, preview.current_revision);
        restore.expected_workspace_fingerprint = Some(preview.workspace_fingerprint);
        store
            .apply_restore(restore)
            .expect("matching preview restore");

        assert_eq!(
            fs::read_to_string(workspace.join("note.txt")).unwrap(),
            "before preview"
        );
    }

    #[test]
    fn changed_workspace_since_preview_rejects_restore_without_side_effects() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("note.txt"), "before preview").expect("write note");
        let store = temp.store(&workspace);
        let target = store.capture_snapshot(meta("before")).expect("snapshot");
        let preview = store
            .preview_restore(&target.id, &[])
            .expect("preview restore");
        fs::write(workspace.join("note.txt"), "changed after preview")
            .expect("change note after preview");
        fs::write(workspace.join("new.txt"), "added after preview")
            .expect("add file after preview");

        let mut restore = request(&target, preview.current_revision);
        restore.expected_workspace_fingerprint = Some(preview.workspace_fingerprint);
        assert_eq!(
            store.apply_restore(restore),
            Err(TimeTravelError::WorkspaceChangedSincePreview)
        );

        assert_eq!(
            fs::read_to_string(workspace.join("note.txt")).unwrap(),
            "changed after preview"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("new.txt")).unwrap(),
            "added after preview"
        );
        assert_eq!(store.current_revision().unwrap(), target.revision);
        assert_eq!(store.list_entries().unwrap(), vec![target]);
    }

    #[test]
    fn restore_rejects_stale_revision_and_unacknowledged_activity() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("note.txt"), "before").expect("write note");
        let store = temp.store(&workspace);
        let target = store.capture_snapshot(meta("before")).expect("snapshot");
        let latest = store
            .capture_snapshot(meta("latest"))
            .expect("second snapshot");

        let stale = store.apply_restore(request(&target, target.revision));
        assert_eq!(
            stale,
            Err(TimeTravelError::RevisionConflict {
                expected: target.revision,
                actual: latest.revision,
            })
        );

        let mut active = request(&target, latest.revision);
        active.active_other_conversations = vec![String::from("conversation-b")];
        assert_eq!(
            store.apply_restore(active),
            Err(TimeTravelError::ActiveConversationsBlocked)
        );
    }

    #[test]
    fn restore_backups_then_restores_and_can_undo_without_deleting_extras_by_default() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("note.txt"), "original").expect("write note");
        fs::write(workspace.join("removed.txt"), "return me").expect("write removed");
        let store = temp.store(&workspace);
        let target = store.capture_snapshot(meta("original")).expect("snapshot");

        fs::write(workspace.join("note.txt"), "changed").expect("change note");
        fs::remove_file(workspace.join("removed.txt")).expect("remove historical file");
        fs::write(workspace.join("extra.txt"), "keep by default").expect("write extra");
        let current_revision = store.current_revision().expect("revision");
        let receipt = store
            .apply_restore(request(&target, current_revision))
            .expect("restore target");

        assert_eq!(
            fs::read_to_string(workspace.join("note.txt")).unwrap(),
            "original"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("removed.txt")).unwrap(),
            "return me"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("extra.txt")).unwrap(),
            "keep by default"
        );
        assert_eq!(receipt.restored_files, vec![String::from("note.txt")]);
        assert_eq!(receipt.created_files, vec![String::from("removed.txt")]);
        assert!(receipt.deleted_files.is_empty());

        let manifest = store.read_manifest().expect("manifest");
        let backup = manifest
            .entries
            .iter()
            .find(|entry| entry.id == receipt.backup_snapshot_id)
            .expect("pre-restore backup");
        assert!(backup.is_pre_restore_backup);
        assert!(
            backup.label.starts_with("恢复前自动备份："),
            "{}",
            backup.label
        );
        let mut undo = request(backup, receipt.new_revision);
        undo.delete_extra_files = true;
        let undo_receipt = store.apply_restore(undo).expect("undo restore");
        assert_eq!(
            fs::read_to_string(workspace.join("note.txt")).unwrap(),
            "changed"
        );
        assert!(!workspace.join("removed.txt").exists());
        assert_eq!(
            fs::read_to_string(workspace.join("extra.txt")).unwrap(),
            "keep by default"
        );
        assert_eq!(
            undo_receipt.deleted_files,
            vec![String::from("removed.txt")]
        );
    }

    #[test]
    fn delete_extra_files_is_opt_in() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("tracked.txt"), "target").expect("write tracked");
        let store = temp.store(&workspace);
        let target = store.capture_snapshot(meta("target")).expect("snapshot");
        fs::write(workspace.join("extra.txt"), "extra").expect("write extra");

        let mut restore = request(&target, store.current_revision().unwrap());
        restore.delete_extra_files = true;
        let receipt = store.apply_restore(restore).expect("restore with delete");
        assert!(!workspace.join("extra.txt").exists());
        assert_eq!(receipt.deleted_files, vec![String::from("extra.txt")]);
    }

    #[test]
    fn snapshot_root_inside_workspace_is_rejected_before_writing_there() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let result = TimeTravelStore::open(&workspace, workspace.join(".prismlab-time-travel"));
        assert!(matches!(
            result,
            Err(TimeTravelError::SnapshotRootOverlapsWorkspace)
        ));
        assert!(!workspace.join(".prismlab-time-travel").exists());
    }

    #[test]
    fn configured_limits_record_large_and_over_count_files_as_skipped() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("a-large.txt"), "four").expect("write large file");
        fs::write(workspace.join("b-small.txt"), "ok").expect("write small file");
        fs::write(workspace.join("c-small.txt"), "ok").expect("write over-count file");
        let store = TimeTravelStore::open_with_limits(
            &workspace,
            temp.0.join("private-snapshots"),
            SnapshotLimits {
                max_file_bytes: 3,
                max_files: 1,
            },
        )
        .expect("open limited store");

        let entry = store.capture_snapshot(meta("limited")).expect("capture");
        assert_eq!(entry.file_count, 1);
        assert!(entry.files.contains_key("b-small.txt"));
        assert!(entry.skipped_paths.contains(&String::from("a-large.txt")));
        assert!(entry.skipped_paths.contains(&String::from("c-small.txt")));
        assert_eq!(entry.skipped_count, 2);
    }

    #[test]
    fn relative_paths_reject_roots_traversal_drive_ads_and_controls() {
        for path in [
            "../outside.txt",
            "folder/../outside.txt",
            "C:/outside.txt",
            "file.txt:secret-stream",
            "/absolute.txt",
            "folder/line\nbreak.txt",
            "folder\\windows-path.txt",
            "short~1.txt",
            "wild*.txt",
            "wild?.txt",
            "quote\".txt",
            "angle<.txt",
            "pipe|.txt",
            "trailing.",
            "trailing ",
            "CON",
            "PRN.txt",
            "AUX.data",
            "NUL.md",
            "CONIN$",
            "CONOUT$.txt",
            "COM1",
            "COM9.log",
            "COM¹.txt",
            "COM².txt",
            "COM³.txt",
            "LPT1",
            "LPT9.txt",
            "LPT¹.txt",
            "LPT².txt",
            "LPT³.txt",
        ] {
            assert!(validate_relative_path(path).is_err(), "accepted {path:?}");
        }
        assert!(validate_restorable_path(".env.local").is_err());
        assert!(validate_restorable_path("private.pem").is_err());
        assert!(validate_restorable_path("notes/valid.txt").is_ok());
        assert!(validate_restorable_path("notes/version..txt").is_ok());
    }

    #[test]
    fn manifest_rejects_case_insensitive_duplicates_and_file_directory_collisions() {
        for paths in [
            vec!["README.md", "readme.md"],
            vec!["foo", "foo/bar"],
            vec!["foo", "foo.bar", "foo/bar"],
        ] {
            let entry = entry_with_paths(&paths);
            assert_eq!(
                validate_snapshot_entry(&entry),
                Err(TimeTravelError::CorruptManifest),
                "accepted conflicting paths {paths:?}"
            );
        }
    }

    #[test]
    fn protected_credentials_lab_bindings_and_agent_homes_are_excluded() {
        for path in [
            ".prismlab-private.json",
            ".prismlab-conversation.json",
            ".ssh/config",
            ".aws/credentials",
            ".azure/profile",
            ".gnupg/private-keys-v1.d/key",
            ".git-credentials",
            ".pypirc",
            "auth.json",
            ".credentials.json",
            ".claude.json",
            "id_ecdsa_work",
            "id_dsa_work",
            "archive.kdbx",
            "service.env",
            ".envrc",
            ".claude/settings.json",
            ".codex/config.toml",
            ".opencode/auth.json",
            ".pi/settings.json",
            ".gemini/settings.json",
            ".kimi/config.json",
            ".qwen/config.json",
            ".grok/config.json",
        ] {
            assert!(
                is_excluded_path(path) || is_sensitive_path(path),
                "did not exclude {path:?}"
            );
            assert!(
                validate_restorable_path(path).is_err(),
                "allowed restoring protected path {path:?}"
            );
        }
        for template in [".env.example", ".env.sample", ".env.template"] {
            assert!(validate_restorable_path(template).is_ok(), "{template}");
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn capture_skips_multi_link_files_and_restore_rejects_them_without_advancing_timeline() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let tracked = workspace.join("tracked.txt");
        let outside = temp.0.join("outside.txt");
        fs::write(&tracked, "historical contents").expect("write historical file");
        let store = temp.store(&workspace);
        let target = store
            .capture_snapshot(meta("single-link"))
            .expect("snapshot");

        fs::hard_link(&tracked, &outside).expect("create workspace hard link");
        assert!(matches!(
            store.write_workspace_file("tracked.txt", b"replacement", true),
            Err(TimeTravelError::UnsafePath(path)) if path == "tracked.txt"
        ));
        let linked_snapshot = store
            .capture_snapshot(meta("multi-link"))
            .expect("capture with linked file");
        assert!(!linked_snapshot.files.contains_key("tracked.txt"));
        assert!(
            linked_snapshot
                .skipped_paths
                .contains(&String::from("tracked.txt"))
        );

        let current_revision = store.current_revision().expect("current revision");
        assert_eq!(
            store.apply_restore(request(&target, current_revision)),
            Err(TimeTravelError::UnsafePath(String::from("tracked.txt")))
        );
        assert_eq!(
            store
                .current_revision()
                .expect("revision remains unchanged"),
            current_revision
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "historical contents");
    }

    #[cfg(windows)]
    #[test]
    fn restores_case_only_renames_with_target_casing() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let original = workspace.join("README.md");
        fs::write(&original, "historical").expect("write original");
        let store = temp.store(&workspace);
        let target = store.capture_snapshot(meta("uppercase")).expect("snapshot");

        let temporary_name = workspace.join("rename.tmp");
        fs::rename(&original, &temporary_name).expect("move to temporary name");
        fs::rename(&temporary_name, workspace.join("readme.md")).expect("change filename case");

        let restore = request(&target, store.current_revision().unwrap());
        let receipt = store.apply_restore(restore).expect("restore casing");
        let names = fs::read_dir(&workspace)
            .expect("read workspace")
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(names.contains(&String::from("README.md")));
        assert!(!names.contains(&String::from("readme.md")));
        assert_eq!(
            fs::read_to_string(workspace.join("README.md")).unwrap(),
            "historical"
        );
        assert_eq!(receipt.deleted_files, vec![String::from("readme.md")]);
        assert_eq!(receipt.created_files, vec![String::from("README.md")]);
    }

    #[test]
    fn delete_extra_files_replaces_files_and_directories_in_both_directions() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let store = temp.store(&workspace);

        fs::write(workspace.join("entry"), "file target").expect("write file target");
        let file_target = store
            .capture_snapshot(meta("file"))
            .expect("capture file target");
        fs::remove_file(workspace.join("entry")).expect("remove file target");
        fs::create_dir_all(workspace.join("entry")).expect("create replacement directory");
        fs::write(workspace.join("entry/child.txt"), "extra").expect("write child file");

        let before_blocked_restore = store.current_revision().unwrap();
        assert_eq!(
            store.apply_restore(request(&file_target, before_blocked_restore)),
            Err(TimeTravelError::UnsafePath(String::from("entry")))
        );
        assert_eq!(store.current_revision().unwrap(), before_blocked_restore);

        let mut restore_file = request(&file_target, store.current_revision().unwrap());
        restore_file.delete_extra_files = true;
        store
            .apply_restore(restore_file)
            .expect("replace directory with file");
        assert_eq!(
            fs::read_to_string(workspace.join("entry")).unwrap(),
            "file target"
        );

        fs::remove_file(workspace.join("entry")).expect("remove file before directory target");
        fs::create_dir_all(workspace.join("entry/nested")).expect("create target directory");
        fs::write(workspace.join("entry/nested/leaf.txt"), "directory target")
            .expect("write target child");
        let directory_target = store
            .capture_snapshot(meta("directory"))
            .expect("capture directory target");
        fs::remove_dir_all(workspace.join("entry")).expect("remove directory target");
        fs::write(workspace.join("entry"), "blocking file").expect("create blocking file");

        let mut restore_directory = request(&directory_target, store.current_revision().unwrap());
        restore_directory.delete_extra_files = true;
        store
            .apply_restore(restore_directory)
            .expect("replace file with directory");
        assert_eq!(
            fs::read_to_string(workspace.join("entry/nested/leaf.txt")).unwrap(),
            "directory target"
        );

        fs::write(workspace.join("blank"), "file target").expect("write empty-dir target");
        let empty_directory_target = store
            .capture_snapshot(meta("empty-directory"))
            .expect("capture empty-dir target");
        fs::remove_file(workspace.join("blank")).expect("remove empty-dir target file");
        fs::create_dir(workspace.join("blank")).expect("create empty blocking directory");
        let mut restore_empty_directory =
            request(&empty_directory_target, store.current_revision().unwrap());
        restore_empty_directory.delete_extra_files = true;
        store
            .apply_restore(restore_empty_directory)
            .expect("replace empty directory with file");
        assert_eq!(
            fs::read_to_string(workspace.join("blank")).unwrap(),
            "file target"
        );
    }

    #[test]
    fn operation_locks_are_shared_per_snapshot_root_only() {
        let first = operation_lock(Path::new("project-a"));
        let same = operation_lock(Path::new("project-a"));
        let other = operation_lock(Path::new("project-b"));
        assert!(Arc::ptr_eq(&first, &same));
        assert!(!Arc::ptr_eq(&first, &other));
    }

    #[test]
    fn turn_start_is_refused_while_a_restore_holds_the_project_gate() {
        let directory = TestDirectory::new();
        let root = snapshot_root(&directory.0.join("project-a"));
        let other = snapshot_root(&directory.0.join("project-b"));
        let hold = RestoreHold::acquire(&root).expect("idle gate admits a restore");
        let refused = TurnStartPermit::try_acquire(&root).expect_err("restore holds the gate");
        // The same root spelled differently still meets the same gate.
        let respelled = directory.0.join("project-a").join(".").join("time-travel");
        assert_eq!(
            TurnStartPermit::try_acquire(&respelled).expect_err("same gate"),
            refused
        );
        drop(TurnStartPermit::try_acquire(&other).expect("other Projects are unaffected"));
        drop(hold);
        drop(TurnStartPermit::try_acquire(&root).expect("released gate admits turns"));
        let next = RestoreHold::acquire(&root).expect("a later restore");
        let later = TurnStartPermit::try_acquire(&root).expect_err("held again");
        assert_ne!(
            later.hold_id, refused.hold_id,
            "each restore has its own id"
        );
        drop(next);
    }

    #[test]
    fn restore_hold_closes_the_gate_then_waits_for_admitted_turn_starts() {
        let directory = TestDirectory::new();
        let root = snapshot_root(&directory.0);
        let permit = TurnStartPermit::try_acquire(&root).expect("idle gate admits a turn");
        let (held, acquired) = std::sync::mpsc::channel();
        let waiting_root = root.clone();
        let restore = std::thread::spawn(move || {
            let hold = RestoreHold::acquire(&waiting_root).expect("restore gets the gate");
            held.send(()).expect("report the hold");
            hold
        });
        // The waiting restore refuses new turn starts before the old one ends.
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Ok(late) = TurnStartPermit::try_acquire(&root) {
            drop(late);
            assert!(Instant::now() < deadline, "restore never closed the gate");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            acquired.recv_timeout(Duration::from_millis(100)).is_err(),
            "restore must wait for the admitted turn start"
        );
        drop(permit);
        acquired
            .recv_timeout(Duration::from_secs(5))
            .expect("restore proceeds once the permit is dropped");
        let hold = restore.join().expect("restore thread");
        assert!(TurnStartPermit::try_acquire(&root).is_err());
        drop(hold);
        drop(TurnStartPermit::try_acquire(&root).expect("gate reopens"));
    }

    #[test]
    fn restore_hold_gives_up_after_its_wait_budget_and_reopens_the_gate() {
        let directory = TestDirectory::new();
        let root = snapshot_root(&directory.0);
        let permit = TurnStartPermit::try_acquire(&root).expect("idle gate admits a turn");
        assert_eq!(
            RestoreHold::acquire_within(&root, Duration::from_millis(30)).unwrap_err(),
            TimeTravelError::RestoreBusy
        );
        drop(TurnStartPermit::try_acquire(&root).expect("a timed-out restore reopens the gate"));
        drop(permit);
        let first = RestoreHold::acquire(&root).expect("idle gate admits a restore");
        assert_eq!(
            RestoreHold::acquire_within(&root, Duration::from_millis(30)).unwrap_err(),
            TimeTravelError::RestoreBusy,
            "restores of one Project run one at a time"
        );
        assert!(
            TurnStartPermit::try_acquire(&root).is_err(),
            "first hold stays"
        );
        drop(first);
    }

    #[test]
    fn windows_device_names_with_spaces_before_extension_are_rejected() {
        for bad in ["CON .txt", "NUL .md", "com1  .log", "nested/AUX .json"] {
            assert_eq!(
                validate_restorable_path(bad),
                Err(TimeTravelError::InvalidRelativePath(bad.to_owned())),
                "{bad} must be rejected as a Windows reserved device name"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn intermediate_directory_guards_prevent_replacement_during_workspace_access() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::create_dir(workspace.join("nested")).expect("create nested directory");
        fs::write(workspace.join("nested/file.txt"), "content").expect("write file");

        let guards = crate::material_files::guard_directories(&workspace, "nested/file.txt")
            .expect("guard the workspace path");
        let rename_while_guarded = fs::rename(workspace.join("nested"), workspace.join("moved"));
        assert!(rename_while_guarded.is_err());

        drop(guards);
        fs::rename(workspace.join("nested"), workspace.join("moved"))
            .expect("directory can move after guard release");
    }

    #[cfg(unix)]
    #[test]
    fn restore_will_not_replace_a_workspace_symlink() {
        use std::os::unix::fs::symlink;

        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        fs::write(workspace.join("linked.txt"), "historical").expect("write historical file");
        let store = temp.store(&workspace);
        let target = store
            .capture_snapshot(meta("before-link"))
            .expect("snapshot");

        fs::remove_file(workspace.join("linked.txt")).expect("remove historical file");
        let outside = temp.0.join("outside.txt");
        fs::write(&outside, "outside content").expect("write outside file");
        symlink(&outside, workspace.join("linked.txt")).expect("create symlink");

        let revision = store.current_revision().unwrap();
        let result = store.apply_restore(request(&target, revision));
        assert!(matches!(result, Err(TimeTravelError::UnsafePath(path)) if path == "linked.txt"));
        assert_eq!(store.current_revision().unwrap(), revision);
        assert_eq!(fs::read_to_string(outside).unwrap(), "outside content");
    }

    #[cfg(unix)]
    #[test]
    fn parent_directory_symlink_is_rejected_across_read_write_and_remove() {
        use std::os::unix::fs::symlink;

        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let outside_dir = temp.0.join("outside-dir");
        fs::create_dir(&outside_dir).expect("create outside directory");
        let outside_file = outside_dir.join("secret.txt");
        fs::write(&outside_file, "outside secret").expect("write outside secret");
        symlink(&outside_dir, workspace.join("escape")).expect("create parent symlink");

        assert_eq!(
            safe_workspace_read(&workspace, "escape/secret.txt", 1024),
            Err(TimeTravelError::UnsafePath(String::from(
                "escape/secret.txt"
            )))
        );

        let store = temp.store(&workspace);
        assert_eq!(
            store.write_workspace_file("escape/secret.txt", b"clobbered", true),
            Err(TimeTravelError::UnsafePath(String::from(
                "escape/secret.txt"
            )))
        );
        assert_eq!(
            store.write_workspace_file("escape/new.txt", b"created", false),
            Err(TimeTravelError::UnsafePath(String::from("escape/new.txt")))
        );
        assert_eq!(
            store.remove_workspace_file("escape/secret.txt"),
            Err(TimeTravelError::UnsafePath(String::from(
                "escape/secret.txt"
            )))
        );
        assert_eq!(fs::read_to_string(&outside_file).unwrap(), "outside secret");
        assert!(!outside_dir.join("new.txt").exists());
    }

    #[test]
    fn sync_dir_succeeds_for_existing_directory() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        sync_dir(&workspace).expect("sync existing directory");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = temp.0.join("dir-link");
            symlink(&workspace, &link).expect("create dir symlink");
            assert!(sync_dir(&link).is_err());
        }
    }

    #[test]
    fn auto_pre_turn_captures_non_git_workspace_and_records_turn_id_and_trigger() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let snap_root = temp.0.join("private-snapshots");
        let turn_id = crate::fresh_id("turn-").expect("turn id");
        fs::write(workspace.join("paper.md"), "draft v1").expect("write paper");

        let permit = TurnStartPermit::try_acquire(&snap_root).expect("acquire turn start permit");
        let captured = permit
            .capture_auto_pre_turn_snapshot(&workspace, &snap_root, "conv-research", &turn_id)
            .expect("capture auto pre-turn snapshot")
            .expect("initial non-git workspace should capture a snapshot");
        drop(permit);

        assert_eq!(captured.revision, 1);
        assert_eq!(captured.conversation_id, "conv-research");
        assert_eq!(captured.turn_id, turn_id);
        assert_eq!(captured.label, AUTO_PRE_TURN_LABEL);
        assert_eq!(captured.trigger, SnapshotTrigger::AutoPreTurn);
        assert_eq!(captured.effective_trigger(), SnapshotTrigger::AutoPreTurn);
        assert!(!captured.is_pre_restore_backup);
        assert_eq!(captured.file_count, 1);
        assert!(captured.files.contains_key("paper.md"));

        // Verify legacy stored manifests without a `trigger` field deserialize
        // cleanly and preserve manual vs pre-restore backup semantics.
        let legacy_manifest = serde_json::json!({
            "revision": 2,
            "entries": [
                {
                    "id": "snapshot_legacy_manual",
                    "revision": 1,
                    "conversation_id": "conv-legacy",
                    "turn_id": "",
                    "label": "旧版手动快照",
                    "created_at_ms": 1000,
                    "file_count": 1,
                    "total_bytes": 8,
                    "skipped_count": 0,
                    "skipped_paths": [],
                    "is_pre_restore_backup": false,
                    "files": {
                        "paper.md": {
                            "sha256": captured.files["paper.md"].sha256,
                            "size_bytes": captured.files["paper.md"].size_bytes
                        }
                    }
                },
                {
                    "id": "snapshot_legacy_backup",
                    "revision": 2,
                    "conversation_id": "system",
                    "turn_id": "restore-snapshot_legacy_manual",
                    "label": "恢复前自动备份：旧版手动快照",
                    "created_at_ms": 2000,
                    "file_count": 1,
                    "total_bytes": 8,
                    "skipped_count": 0,
                    "skipped_paths": [],
                    "is_pre_restore_backup": true,
                    "files": {
                        "paper.md": {
                            "sha256": captured.files["paper.md"].sha256,
                            "size_bytes": captured.files["paper.md"].size_bytes
                        }
                    }
                }
            ]
        });
        fs::write(
            snap_root.join("manifest.json"),
            serde_json::to_vec(&legacy_manifest).unwrap(),
        )
        .expect("write legacy manifest");
        let reopened = TimeTravelStore::open(&workspace, &snap_root).expect("reopen legacy store");
        let entries = reopened.list_entries().expect("list legacy entries");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].trigger, SnapshotTrigger::Manual);
        assert_eq!(entries[1].trigger, SnapshotTrigger::PreRestoreBackup);
        assert_eq!(
            entries[1].effective_trigger(),
            SnapshotTrigger::PreRestoreBackup
        );
    }

    #[test]
    fn failed_auto_pre_turn_snapshot_does_not_block_the_admitted_turn() {
        let temp = TestDirectory::new();
        let snapshot_root = temp.0.join("private-snapshots");
        let missing_workspace = temp.0.join("workspace-does-not-exist");
        let turn_id = crate::fresh_id("turn-").expect("turn id");
        let permit = TurnStartPermit::try_acquire(&snapshot_root).expect("permit");

        let native_turn_started = {
            capture_auto_pre_turn_snapshot_fail_soft(
                &permit,
                &missing_workspace,
                &snapshot_root,
                "conv-research",
                &turn_id,
            );
            true
        };
        assert!(native_turn_started);
    }

    #[test]
    fn auto_pre_turn_skips_git_directory_and_worktree_gitfile_and_honors_restore_hold() {
        // 1. Standard Git repository (.git directory) skips with zero store creation.
        let git_dir_temp = TestDirectory::new();
        let git_workspace = git_dir_temp.workspace();
        fs::create_dir(git_workspace.join(".git")).expect("create .git directory");
        fs::write(git_workspace.join("README.md"), "repo").expect("write readme");
        let git_snap_root = git_dir_temp.0.join("private-git");
        let skipped = capture_auto_pre_turn_snapshot(
            &git_workspace,
            &git_snap_root,
            "conv-git",
            "turn-git-dir",
        )
        .expect("git directory should skip cleanly");
        assert!(skipped.is_none());
        assert!(
            !git_snap_root.exists(),
            "Git workspace must incur zero snapshot-store overhead"
        );

        // 2. Git worktree / submodule (.git regular file) also skips cleanly.
        let worktree_temp = TestDirectory::new();
        let worktree_workspace = worktree_temp.workspace();
        fs::write(
            worktree_workspace.join(".git"),
            "gitdir: /path/to/main/.git/worktrees/feature\n",
        )
        .expect("write .git worktree file");
        fs::write(worktree_workspace.join("main.rs"), "fn main() {}").expect("write source");
        let worktree_snap_root = worktree_temp.0.join("private-worktree");
        let skipped_wt = capture_auto_pre_turn_snapshot(
            &worktree_workspace,
            &worktree_snap_root,
            "conv-wt",
            "turn-wt",
        )
        .expect("git worktree file should skip cleanly");
        assert!(skipped_wt.is_none());
        assert!(
            !worktree_snap_root.exists(),
            "Git worktree must not create snapshot storage"
        );

        // 3. Non-Git workspace honors active RestoreHold (returns RestoreBusy).
        let nongit_temp = TestDirectory::new();
        let nongit_workspace = nongit_temp.workspace();
        fs::write(nongit_workspace.join("notes.md"), "hello").expect("write notes");
        let nongit_snap_root = nongit_temp.0.join("private-nongit");
        let hold = RestoreHold::acquire(&nongit_snap_root).expect("acquire restore hold");
        assert_eq!(
            capture_auto_pre_turn_snapshot(
                &nongit_workspace,
                &nongit_snap_root,
                "conv-hold",
                "turn-blocked",
            ),
            Err(TimeTravelError::RestoreBusy)
        );
        drop(hold);
        let after_release = capture_auto_pre_turn_snapshot(
            &nongit_workspace,
            &nongit_snap_root,
            "conv-hold",
            "turn-after-release",
        )
        .expect("capture after RestoreHold drops");
        assert!(after_release.is_some());
    }

    #[test]
    fn auto_pre_turn_skips_duplicate_when_workspace_manifest_is_unchanged() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let snap_root = temp.0.join("private-snapshots");
        fs::write(workspace.join("data.csv"), "a,b\n1,2\n").expect("write csv");

        let first = capture_auto_pre_turn_snapshot(&workspace, &snap_root, "conv-1", "turn-1")
            .expect("first auto capture")
            .expect("first turn creates snapshot");
        assert_eq!(first.revision, 1);

        let second = capture_auto_pre_turn_snapshot(&workspace, &snap_root, "conv-1", "turn-2")
            .expect("unchanged auto capture");
        assert!(
            second.is_none(),
            "read-only turn with unchanged files must not spam timeline"
        );

        let store = TimeTravelStore::open(&workspace, &snap_root).expect("open store");
        assert_eq!(store.current_revision().expect("revision"), 1);
        assert_eq!(store.list_entries().expect("entries"), vec![first]);
    }

    #[test]
    fn auto_pre_turn_captures_incremental_snapshot_and_deduplicates_unchanged_blobs() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let snap_root = temp.0.join("private-snapshots");
        fs::write(workspace.join("unchanged.txt"), "constant content").expect("write unchanged");
        fs::write(workspace.join("changing.txt"), "version 1").expect("write v1");

        let first = capture_auto_pre_turn_snapshot(&workspace, &snap_root, "conv-1", "turn-1")
            .expect("first capture")
            .expect("first entry");
        assert_eq!(first.revision, 1);

        fs::write(workspace.join("changing.txt"), "version 2").expect("write v2");
        let second = capture_auto_pre_turn_snapshot(&workspace, &snap_root, "conv-1", "turn-2")
            .expect("second capture")
            .expect("second entry");
        assert_eq!(second.revision, 2);
        assert_eq!(second.trigger, SnapshotTrigger::AutoPreTurn);
        assert_eq!(second.turn_id, "turn-2");
        assert_eq!(
            first.files["unchanged.txt"].sha256,
            second.files["unchanged.txt"].sha256
        );
        assert_ne!(
            first.files["changing.txt"].sha256,
            second.files["changing.txt"].sha256
        );

        let blob_count = fs::read_dir(snap_root.join("blobs"))
            .expect("read blobs dir")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_type()
                    .map(|kind| kind.is_file())
                    .unwrap_or(false)
            })
            .count();
        assert_eq!(
            blob_count, 3,
            "unchanged.txt must be deduplicated across incremental snapshots"
        );
    }

    #[test]
    fn auto_pre_turn_retention_prunes_oldest_auto_and_preserves_manual_and_backups() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let snap_root = temp.0.join("private-snapshots");
        fs::write(workspace.join("shared.txt"), "shared across all snapshots")
            .expect("write shared");
        fs::write(workspace.join("step.txt"), "manual baseline").expect("write manual baseline");

        let store = TimeTravelStore::open(&workspace, &snap_root).expect("open store");
        let manual = store
            .capture_snapshot(SnapshotMeta {
                conversation_id: String::from("conv-1"),
                turn_id: String::new(),
                label: String::from("手动基线"),
            })
            .expect("capture manual snapshot");
        assert_eq!(manual.trigger, SnapshotTrigger::Manual);

        // Mutate and restore once to create a pre-restore backup snapshot.
        fs::write(workspace.join("step.txt"), "before restore state")
            .expect("mutate before restore");
        let receipt = store
            .apply_restore(request(&manual, store.current_revision().unwrap()))
            .expect("restore to manual baseline");
        let backup_id = receipt.backup_snapshot_id;

        // Now capture MAX_AUTO_SNAPSHOTS + 3 distinct auto pre-turn snapshots.
        let total_auto = MAX_AUTO_SNAPSHOTS + 3;
        let mut auto_entries = Vec::with_capacity(total_auto);
        for index in 0..total_auto {
            fs::write(
                workspace.join("step.txt"),
                format!("auto turn content {index}"),
            )
            .expect("write turn content");
            let entry = store
                .capture_auto_pre_turn_snapshot(SnapshotMeta {
                    conversation_id: String::from("conv-1"),
                    turn_id: format!("turn-auto-{index}"),
                    label: String::new(),
                })
                .expect("capture auto snapshot")
                .expect("changed workspace must capture");
            assert_eq!(entry.label, AUTO_PRE_TURN_LABEL);
            assert_eq!(entry.trigger, SnapshotTrigger::AutoPreTurn);
            auto_entries.push(entry);
        }

        let surviving = store.list_entries().expect("list surviving entries");
        let surviving_auto: Vec<_> = surviving
            .iter()
            .filter(|entry| entry.effective_trigger() == SnapshotTrigger::AutoPreTurn)
            .collect();
        assert_eq!(
            surviving_auto.len(),
            MAX_AUTO_SNAPSHOTS,
            "auto pre-turn snapshots must be capped at MAX_AUTO_SNAPSHOTS"
        );
        assert_eq!(
            surviving.len(),
            MAX_AUTO_SNAPSHOTS + 2,
            "manual snapshot + pre-restore backup + capped auto snapshots"
        );

        // Manual and pre-restore backup snapshots are never pruned.
        assert!(surviving.iter().any(|entry| entry.id == manual.id));
        assert!(surviving.iter().any(|entry| entry.id == backup_id));

        // The oldest 3 auto snapshots were pruned; the newest 40 remain.
        for pruned in &auto_entries[..3] {
            assert!(
                !surviving.iter().any(|entry| entry.id == pruned.id),
                "expected oldest auto snapshot {} to be pruned",
                pruned.id
            );
            let unique_blob = snap_root
                .join("blobs")
                .join(&pruned.files["step.txt"].sha256);
            assert!(
                !unique_blob.exists(),
                "unreferenced blob for pruned auto snapshot should be garbage-collected"
            );
        }
        for kept in &auto_entries[3..] {
            assert!(surviving.iter().any(|entry| entry.id == kept.id));
            let kept_blob = snap_root.join("blobs").join(&kept.files["step.txt"].sha256);
            assert!(
                kept_blob.is_file(),
                "blob for surviving auto snapshot must stay"
            );
        }

        // Shared blob referenced by surviving snapshots, manual, and backup remains intact.
        let shared_blob = snap_root
            .join("blobs")
            .join(&manual.files["shared.txt"].sha256);
        assert!(shared_blob.is_file(), "shared blob must never be removed");
        assert_eq!(
            store.current_revision().unwrap(),
            surviving.last().unwrap().revision
        );
        // Reopening the store re-validates manifest integrity cleanly.
        let reopened = TimeTravelStore::open(&workspace, &snap_root).expect("reopen after prune");
        assert_eq!(reopened.list_entries().unwrap().len(), surviving.len());
    }

    #[test]
    fn auto_pre_turn_respects_budget_caps_without_mutating_manifest() {
        let temp = TestDirectory::new();
        let workspace = temp.workspace();
        let snap_root = temp.0.join("private-snapshots");
        fs::write(workspace.join("a.txt"), vec![b'a'; 1024]).expect("write a");
        fs::write(workspace.join("b.txt"), vec![b'b'; 1024]).expect("write b");

        let store = TimeTravelStore::open(&workspace, &snap_root).expect("open store");
        let meta = auto_pre_turn_meta("conv-budget", "turn-budget");

        // 1. Total-bytes cap triggers SnapshotLimitExceeded cleanly without saving a partial entry.
        let mut tight_bytes = ScanBudget::new(Duration::from_secs(5), 512, 100);
        let result = store.capture_auto_pre_turn_snapshot_under_permit_with_budget(
            meta.clone(),
            MAX_AUTO_SNAPSHOTS,
            &mut tight_bytes,
        );
        assert_eq!(result, Err(TimeTravelError::SnapshotLimitExceeded));
        assert!(store.list_entries().expect("entries").is_empty());

        // 2. Visited-entries cap triggers SnapshotLimitExceeded cleanly.
        let mut tight_entries = ScanBudget::new(Duration::from_secs(5), 1024 * 1024, 1);
        let result = store.capture_auto_pre_turn_snapshot_under_permit_with_budget(
            meta.clone(),
            MAX_AUTO_SNAPSHOTS,
            &mut tight_entries,
        );
        assert_eq!(result, Err(TimeTravelError::SnapshotLimitExceeded));
        assert!(store.list_entries().expect("entries").is_empty());

        // 3. Zero wall-clock deadline aborts immediately.
        let mut expired = ScanBudget::new(Duration::ZERO, 1024 * 1024, 100);
        let result = store.capture_auto_pre_turn_snapshot_under_permit_with_budget(
            meta,
            MAX_AUTO_SNAPSHOTS,
            &mut expired,
        );
        assert_eq!(result, Err(TimeTravelError::SnapshotLimitExceeded));
        assert!(store.list_entries().expect("entries").is_empty());
    }
}
