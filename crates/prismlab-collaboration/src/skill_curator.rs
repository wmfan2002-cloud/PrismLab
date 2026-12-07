//! Lab-owned, archive-never-delete storage for curated Skills and revisions.
//!
//! Every content revision is addressed by its SHA-256 digest and every state
//! transition is written as a new immutable record. The store exposes no API
//! that deletes a Skill or one of its revision snapshots.

use std::{
    collections::HashMap,
    error::Error,
    ffi::OsString,
    fmt,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

pub const MAX_SKILL_MD_BYTES: usize = 512 * 1024;
pub const MAX_SKILL_ID_BYTES: usize = 64;
pub const SKILL_CURATOR_FORMAT_VERSION: u32 = 1;
pub const DEFAULT_MAX_SKILLS: usize = 256;
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 8 * 1024 * 1024;
const MAX_SKILL_REVISIONS: usize = 16_384;
const SKILLS_DIRECTORY: &str = "skills";
const CONTENTS_DIRECTORY: &str = "contents";
const RECORDS_DIRECTORY: &str = "records";

static SKILL_CURATOR_OPERATIONS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> =
    OnceLock::new();

/// Per-project limits for retained curated Skill data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillCuratorLimits {
    /// Maximum number of Skill IDs, including archived Skills.
    pub max_skills: usize,
    /// Maximum bytes of retained `SKILL.md` snapshots, including archived
    /// Skills and historical revisions.
    pub max_total_bytes: u64,
}

impl Default for SkillCuratorLimits {
    fn default() -> Self {
        Self {
            max_skills: DEFAULT_MAX_SKILLS,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
        }
    }
}

/// The project quota that prevented a Skill write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillCuratorQuota {
    Skills,
    TotalBytes,
}

#[derive(Debug, Default)]
struct RetainedContentUsage {
    skill_count: usize,
    skill_exists: bool,
    total_content_bytes: u128,
    snapshot_exists: bool,
}

/// Current lifecycle state of a curated Skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CuratedSkillStatus {
    Active,
    Archived {
        archived_at_ms: u64,
        reason: String,
        archived_by: String,
    },
}

/// Immutable provenance metadata for a single `SKILL.md` revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRevisionRecord {
    pub revision: u32,
    pub sha256: String,
    pub created_at_ms: u64,
    pub actor: String,
    pub summary: String,
    pub content_bytes: u64,
    pub spdx_license: Option<String>,
    pub origin_run_id: Option<String>,
}

/// Append-only lifecycle history retained across archive and restore actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SkillStatusEvent {
    Registered {
        at_ms: u64,
        actor: String,
    },
    Revised {
        at_ms: u64,
        actor: String,
        revision: u32,
    },
    Archived {
        archived_at_ms: u64,
        reason: String,
        archived_by: String,
    },
    Restored {
        restored_at_ms: u64,
        restored_by: String,
    },
}

/// Current Skill state, including every immutable revision and status event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CuratedSkillRecord {
    pub format_version: u32,
    pub generation: u64,
    pub skill_id: String,
    pub current_revision: u32,
    pub status: CuratedSkillStatus,
    pub revisions: Vec<SkillRevisionRecord>,
    pub status_history: Vec<SkillStatusEvent>,
}

/// Input for registering a new Skill or proposing its next revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRevisionInput {
    pub skill_id: String,
    pub content: String,
    /// `None` or `Some(0)` creates a new Skill; an existing Skill requires its
    /// current revision. Replaying an identical committed input is idempotent.
    pub expected_revision: Option<u32>,
    pub created_at_ms: u64,
    pub actor: String,
    pub summary: String,
    pub spdx_license: Option<String>,
    pub origin_run_id: Option<String>,
}

/// Private store for Lab-curated Skills and their immutable revisions.
#[derive(Debug, Clone)]
pub struct SkillCuratorStore {
    root: PathBuf,
    skills_root: PathBuf,
    limits: SkillCuratorLimits,
    operation_lock: Arc<Mutex<()>>,
}

impl SkillCuratorStore {
    /// Create or open a private root that is canonically separate from the
    /// workspace and known native Agent configuration directories.
    pub fn new(
        private_curator_root: impl AsRef<Path>,
        workspace_root: impl AsRef<Path>,
    ) -> Result<Self, SkillCuratorError> {
        Self::new_with_limits(
            private_curator_root,
            workspace_root,
            SkillCuratorLimits::default(),
        )
    }

    /// Create or open a private root with caller-configured project quotas.
    pub fn new_with_limits(
        private_curator_root: impl AsRef<Path>,
        workspace_root: impl AsRef<Path>,
        limits: SkillCuratorLimits,
    ) -> Result<Self, SkillCuratorError> {
        let requested_root = absolute_path_without_traversal(private_curator_root.as_ref())?;
        if contains_secret_looking_path(&requested_root) {
            return Err(SkillCuratorError::SensitivePath);
        }
        if fs::symlink_metadata(&requested_root)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(SkillCuratorError::InvalidRoot);
        }

        let workspace_root = canonical_directory(workspace_root.as_ref())?;
        let prospective_root = resolve_prospective_directory(&requested_root)?;
        validate_root_boundary(&prospective_root, &workspace_root)?;
        reject_native_runtime_directory(&prospective_root)?;

        fs::create_dir_all(&prospective_root)?;
        let metadata = fs::symlink_metadata(&prospective_root)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(SkillCuratorError::InvalidRoot);
        }
        let root = fs::canonicalize(&prospective_root)?;
        validate_root_boundary(&root, &workspace_root)?;
        reject_native_runtime_directory(&root)?;
        ensure_private_directory_mode(&root)?;

        let skills_root = root.join(SKILLS_DIRECTORY);
        ensure_private_child_directory(&root, &skills_root)?;
        Ok(Self {
            operation_lock: operation_lock(&root),
            root,
            skills_root,
            limits,
        })
    }

    /// Register the first revision or append a new immutable revision.
    ///
    /// A matching latest revision with identical content and provenance is an
    /// idempotent replay and does not create another revision. All other
    /// updates must present the current `expected_revision`.
    pub fn register_or_revise(
        &self,
        input: SkillRevisionInput,
    ) -> Result<CuratedSkillRecord, SkillCuratorError> {
        validate_revision_input(&input)?;
        let _guard = self.lock()?;
        let current = match self.load_latest(&input.skill_id) {
            Ok(record) => Some(record),
            Err(SkillCuratorError::NotFound) => None,
            Err(error) => return Err(error),
        };
        let sha256 = sha256_hex(input.content.as_bytes());

        if let Some(record) = &current {
            if !matches!(&record.status, CuratedSkillStatus::Active) {
                return Err(SkillCuratorError::ArchivedSkill);
            }
            let latest = record
                .revisions
                .last()
                .ok_or(SkillCuratorError::CorruptRecord)?;
            if revision_matches_input(latest, &input, &sha256) {
                return Ok(record.clone());
            }
        }

        let actual_revision = current.as_ref().map(|record| record.current_revision);
        let expected_matches = match actual_revision {
            None => input.expected_revision.is_none_or(|revision| revision == 0),
            Some(actual) => input.expected_revision == Some(actual),
        };
        if !expected_matches {
            return Err(SkillCuratorError::RevisionConflict {
                expected: input.expected_revision,
                actual: actual_revision,
            });
        }
        let next_revision = actual_revision
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(SkillCuratorError::RevisionLimit)?;
        if current
            .as_ref()
            .is_some_and(|record| record.revisions.len() >= MAX_SKILL_REVISIONS)
        {
            return Err(SkillCuratorError::RevisionLimit);
        }

        self.check_write_quotas(&input.skill_id, &sha256, input.content.len() as u64)?;

        let skill_dir = self.skill_directory(&input.skill_id, true)?;
        self.write_content_if_missing(&skill_dir, &input.content, &sha256)?;
        let revision = SkillRevisionRecord {
            revision: next_revision,
            sha256,
            created_at_ms: input.created_at_ms,
            actor: input.actor.clone(),
            summary: input.summary.clone(),
            content_bytes: input.content.len() as u64,
            spdx_license: input.spdx_license.clone(),
            origin_run_id: input.origin_run_id.clone(),
        };

        let record = if let Some(record) = current {
            let mut record = record;
            record.generation = next_generation(record.generation)?;
            record.current_revision = next_revision;
            record.revisions.push(revision);
            record.status_history.push(SkillStatusEvent::Revised {
                at_ms: input.created_at_ms,
                actor: input.actor,
                revision: next_revision,
            });
            record
        } else {
            CuratedSkillRecord {
                format_version: SKILL_CURATOR_FORMAT_VERSION,
                generation: 1,
                skill_id: input.skill_id.clone(),
                current_revision: next_revision,
                status: CuratedSkillStatus::Active,
                revisions: vec![revision],
                status_history: vec![SkillStatusEvent::Registered {
                    at_ms: input.created_at_ms,
                    actor: input.actor,
                }],
            }
        };
        validate_record(&record)?;
        self.write_state(&skill_dir, &record)?;
        Ok(record)
    }

    /// Archive a Skill without removing its current content or any revision.
    pub fn archive(
        &self,
        skill_id: &str,
        actor: &str,
        reason: &str,
        now_ms: u64,
    ) -> Result<CuratedSkillRecord, SkillCuratorError> {
        validate_skill_id(skill_id)?;
        validate_actor(actor)?;
        validate_summary(reason)?;
        validate_timestamp(now_ms)?;
        let _guard = self.lock()?;
        let skill_dir = self.skill_directory(skill_id, false)?;
        let mut record = self.load_latest(skill_id)?;
        if let CuratedSkillStatus::Archived {
            archived_at_ms,
            reason: archived_reason,
            archived_by,
        } = &record.status
        {
            if *archived_at_ms == now_ms && archived_reason == reason && archived_by == actor {
                return Ok(record);
            }
            return Err(SkillCuratorError::AlreadyArchived);
        }

        record.generation = next_generation(record.generation)?;
        record.status = CuratedSkillStatus::Archived {
            archived_at_ms: now_ms,
            reason: reason.to_owned(),
            archived_by: actor.to_owned(),
        };
        record.status_history.push(SkillStatusEvent::Archived {
            archived_at_ms: now_ms,
            reason: reason.to_owned(),
            archived_by: actor.to_owned(),
        });
        validate_record(&record)?;
        self.write_state(&skill_dir, &record)?;
        Ok(record)
    }

    /// Restore an archived Skill while retaining the archive event in history.
    pub fn restore(
        &self,
        skill_id: &str,
        actor: &str,
        now_ms: u64,
    ) -> Result<CuratedSkillRecord, SkillCuratorError> {
        validate_skill_id(skill_id)?;
        validate_actor(actor)?;
        validate_timestamp(now_ms)?;
        let _guard = self.lock()?;
        let skill_dir = self.skill_directory(skill_id, false)?;
        let mut record = self.load_latest(skill_id)?;
        if matches!(&record.status, CuratedSkillStatus::Active) {
            return Ok(record);
        }

        record.generation = next_generation(record.generation)?;
        record.status = CuratedSkillStatus::Active;
        record.status_history.push(SkillStatusEvent::Restored {
            restored_at_ms: now_ms,
            restored_by: actor.to_owned(),
        });
        validate_record(&record)?;
        self.write_state(&skill_dir, &record)?;
        Ok(record)
    }

    /// Read the latest archived or active state for one Skill.
    pub fn get(&self, skill_id: &str) -> Result<CuratedSkillRecord, SkillCuratorError> {
        validate_skill_id(skill_id)?;
        let _guard = self.lock()?;
        self.load_latest(skill_id)
    }

    /// List current states in stable Skill-ID order.
    pub fn list(
        &self,
        include_archived: bool,
    ) -> Result<Vec<CuratedSkillRecord>, SkillCuratorError> {
        let _guard = self.lock()?;
        let metadata = fs::symlink_metadata(&self.skills_root)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(SkillCuratorError::InvalidRoot);
        }
        let mut skill_ids = Vec::new();
        for entry in fs::read_dir(&self.skills_root)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| SkillCuratorError::CorruptRecord)?;
            validate_skill_id(&name)?;
            let entry_metadata = fs::symlink_metadata(entry.path())?;
            if entry_metadata.file_type().is_symlink() || !entry_metadata.is_dir() {
                return Err(SkillCuratorError::PathBoundaryViolation);
            }
            skill_ids.push(name);
        }
        skill_ids.sort();

        let mut records = Vec::with_capacity(skill_ids.len());
        for skill_id in skill_ids {
            match self.load_latest(&skill_id) {
                Ok(record)
                    if include_archived || matches!(&record.status, CuratedSkillStatus::Active) =>
                {
                    records.push(record)
                }
                Ok(_) => {}
                Err(SkillCuratorError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(records)
    }

    /// Read historical Skill text and verify both its recorded length and hash.
    pub fn read_revision_content(
        &self,
        skill_id: &str,
        revision: u32,
    ) -> Result<String, SkillCuratorError> {
        validate_skill_id(skill_id)?;
        if revision == 0 {
            return Err(SkillCuratorError::RevisionNotFound);
        }
        let _guard = self.lock()?;
        let record = self.load_latest(skill_id)?;
        let revision_record = record
            .revisions
            .iter()
            .find(|entry| entry.revision == revision)
            .ok_or(SkillCuratorError::RevisionNotFound)?;
        let skill_dir = self.skill_directory(skill_id, false)?;
        let contents_dir = self.child_directory(&skill_dir, CONTENTS_DIRECTORY)?;
        let content_path = self.content_path(&contents_dir, &revision_record.sha256)?;
        let metadata = fs::symlink_metadata(&content_path).map_err(map_not_found)?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        if metadata.len() != revision_record.content_bytes
            || metadata.len() > MAX_SKILL_MD_BYTES as u64
        {
            return Err(SkillCuratorError::IntegrityMismatch);
        }
        let bytes = fs::read(content_path).map_err(map_not_found)?;
        if bytes.len() as u64 != revision_record.content_bytes
            || sha256_hex(&bytes) != revision_record.sha256
        {
            return Err(SkillCuratorError::IntegrityMismatch);
        }
        String::from_utf8(bytes).map_err(|_| SkillCuratorError::IntegrityMismatch)
    }

    /// The canonical curator root, intended for diagnostics and boundary checks.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, ()>, SkillCuratorError> {
        self.operation_lock
            .lock()
            .map_err(|_| SkillCuratorError::LockPoisoned)
    }

    fn check_write_quotas(
        &self,
        skill_id: &str,
        sha256: &str,
        content_bytes: u64,
    ) -> Result<(), SkillCuratorError> {
        let usage = self.retained_content_usage(skill_id, sha256)?;
        let attempted_skills = usage.skill_count + if usage.skill_exists { 0 } else { 1 };
        if attempted_skills > self.limits.max_skills {
            return Err(SkillCuratorError::QuotaExceeded {
                quota: SkillCuratorQuota::Skills,
                limit: self.limits.max_skills as u128,
                attempted: attempted_skills as u128,
            });
        }

        let additional_bytes = if usage.snapshot_exists {
            0
        } else {
            content_bytes as u128
        };
        let attempted_bytes = usage.total_content_bytes + additional_bytes;
        if attempted_bytes > self.limits.max_total_bytes as u128 {
            return Err(SkillCuratorError::QuotaExceeded {
                quota: SkillCuratorQuota::TotalBytes,
                limit: self.limits.max_total_bytes as u128,
                attempted: attempted_bytes,
            });
        }
        Ok(())
    }

    fn retained_content_usage(
        &self,
        target_skill_id: &str,
        target_sha256: &str,
    ) -> Result<RetainedContentUsage, SkillCuratorError> {
        let skills_root = self.child_directory(&self.root, SKILLS_DIRECTORY)?;
        let mut usage = RetainedContentUsage::default();
        for entry in fs::read_dir(&skills_root)? {
            let entry = entry?;
            let skill_id = entry
                .file_name()
                .into_string()
                .map_err(|_| SkillCuratorError::CorruptRecord)?;
            validate_skill_id(&skill_id)?;
            let skill_path = entry.path();
            let metadata = fs::symlink_metadata(&skill_path)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(SkillCuratorError::PathBoundaryViolation);
            }
            let skill_dir = fs::canonicalize(&skill_path)?;
            if !skill_dir.starts_with(&self.root) {
                return Err(SkillCuratorError::PathBoundaryViolation);
            }
            usage.skill_count += 1;
            if skill_id == target_skill_id {
                usage.skill_exists = true;
            }

            let contents_path = skill_dir.join(CONTENTS_DIRECTORY);
            let contents_metadata = match fs::symlink_metadata(&contents_path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(SkillCuratorError::Io(error)),
            };
            if contents_metadata.file_type().is_symlink() || !contents_metadata.is_dir() {
                return Err(SkillCuratorError::PathBoundaryViolation);
            }
            let contents_dir = fs::canonicalize(&contents_path)?;
            if !contents_dir.starts_with(&self.root) {
                return Err(SkillCuratorError::PathBoundaryViolation);
            }

            for content_entry in fs::read_dir(&contents_dir)? {
                let content_entry = content_entry?;
                let name = content_entry
                    .file_name()
                    .into_string()
                    .map_err(|_| SkillCuratorError::CorruptRecord)?;
                let sha256 = name
                    .strip_suffix(".md")
                    .filter(|sha256| valid_sha256(sha256))
                    .ok_or(SkillCuratorError::CorruptRecord)?;
                let content_metadata = fs::symlink_metadata(content_entry.path())?;
                if content_metadata.file_type().is_symlink() || !content_metadata.is_file() {
                    return Err(SkillCuratorError::PathBoundaryViolation);
                }
                usage.total_content_bytes += content_metadata.len() as u128;
                if skill_id == target_skill_id && sha256 == target_sha256 {
                    usage.snapshot_exists = true;
                }
            }
        }
        Ok(usage)
    }

    fn skill_directory(&self, skill_id: &str, create: bool) -> Result<PathBuf, SkillCuratorError> {
        validate_skill_id(skill_id)?;
        let skills_root = self.child_directory(&self.root, SKILLS_DIRECTORY)?;
        let skill_dir = skills_root.join(skill_id);
        if create {
            ensure_private_child_directory(&self.root, &skill_dir)?;
        }
        let metadata = fs::symlink_metadata(&skill_dir).map_err(map_not_found)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        let canonical = fs::canonicalize(&skill_dir)?;
        if !canonical.starts_with(&self.root) {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        Ok(canonical)
    }

    fn child_directory(&self, parent: &Path, name: &str) -> Result<PathBuf, SkillCuratorError> {
        if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        let path = parent.join(name);
        let canonical = fs::canonicalize(&path).map_err(map_not_found)?;
        if !canonical.starts_with(&self.root) {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        Ok(canonical)
    }

    fn content_path(
        &self,
        contents_dir: &Path,
        sha256: &str,
    ) -> Result<PathBuf, SkillCuratorError> {
        if !valid_sha256(sha256) {
            return Err(SkillCuratorError::CorruptRecord);
        }
        let path = contents_dir.join(format!("{sha256}.md"));
        if !path.starts_with(&self.root) {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        Ok(path)
    }

    fn write_content_if_missing(
        &self,
        skill_dir: &Path,
        content: &str,
        sha256: &str,
    ) -> Result<(), SkillCuratorError> {
        let contents_dir = self.ensure_child_directory(skill_dir, CONTENTS_DIRECTORY)?;
        let path = self.content_path(&contents_dir, sha256)?;
        match write_new_private_file(&path, content.as_bytes()) {
            Ok(()) => Ok(()),
            Err(SkillCuratorError::AlreadyExists) => {
                let metadata = fs::symlink_metadata(&path)?;
                if metadata.file_type().is_symlink() || !metadata.is_file() {
                    return Err(SkillCuratorError::PathBoundaryViolation);
                }
                let existing = fs::read(path)?;
                if existing == content.as_bytes() && sha256_hex(&existing) == sha256 {
                    Ok(())
                } else {
                    Err(SkillCuratorError::IntegrityMismatch)
                }
            }
            Err(error) => Err(error),
        }
    }

    fn ensure_child_directory(
        &self,
        parent: &Path,
        name: &str,
    ) -> Result<PathBuf, SkillCuratorError> {
        if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        let path = parent.join(name);
        ensure_private_child_directory(&self.root, &path)?;
        self.child_directory(parent, name)
    }

    fn load_latest(&self, skill_id: &str) -> Result<CuratedSkillRecord, SkillCuratorError> {
        let skill_dir = self.skill_directory(skill_id, false)?;
        let records_dir = self.child_directory(&skill_dir, RECORDS_DIRECTORY)?;
        let mut candidates = Vec::new();
        for entry in fs::read_dir(&records_dir)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| SkillCuratorError::CorruptRecord)?;
            let Some(generation) = parse_state_filename(&name) else {
                continue;
            };
            let metadata = fs::symlink_metadata(entry.path())?;
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                return Err(SkillCuratorError::PathBoundaryViolation);
            }
            candidates.push((generation, entry.path()));
        }
        candidates.sort_by_key(|(generation, _)| *generation);
        let Some((generation, path)) = candidates.pop() else {
            return Err(SkillCuratorError::NotFound);
        };
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.len() > MAX_RECORD_BYTES as u64 {
            return Err(SkillCuratorError::CorruptRecord);
        }
        let bytes = fs::read(path)?;
        let record: CuratedSkillRecord =
            serde_json::from_slice(&bytes).map_err(|_| SkillCuratorError::CorruptRecord)?;
        if record.generation != generation || record.skill_id != skill_id {
            return Err(SkillCuratorError::CorruptRecord);
        }
        validate_record(&record)?;
        Ok(record)
    }

    fn write_state(
        &self,
        skill_dir: &Path,
        record: &CuratedSkillRecord,
    ) -> Result<(), SkillCuratorError> {
        let records_dir = self.ensure_child_directory(skill_dir, RECORDS_DIRECTORY)?;
        let path = records_dir.join(format!("state-{:020}.json", record.generation));
        if !path.starts_with(&self.root) {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        let bytes = serde_json::to_vec(record).map_err(|_| SkillCuratorError::Serialization)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(SkillCuratorError::HistoryLimit);
        }
        match write_new_private_file(&path, &bytes) {
            Err(SkillCuratorError::AlreadyExists) => Err(SkillCuratorError::ConcurrentUpdate),
            result => result,
        }
    }
}

fn validate_revision_input(input: &SkillRevisionInput) -> Result<(), SkillCuratorError> {
    validate_skill_id(&input.skill_id)?;
    validate_timestamp(input.created_at_ms)?;
    validate_actor(&input.actor)?;
    validate_summary(&input.summary)?;
    validate_optional_text(input.spdx_license.as_deref(), 128)?;
    validate_optional_text(input.origin_run_id.as_deref(), 512)?;
    if input.content.is_empty() {
        return Err(SkillCuratorError::InvalidContent);
    }
    if input.content.len() > MAX_SKILL_MD_BYTES {
        return Err(SkillCuratorError::ContentTooLarge);
    }
    if contains_credential_material(&input.content)
        || contains_secret_looking_path_text(&input.content)
    {
        return Err(SkillCuratorError::SensitiveContent);
    }
    Ok(())
}

fn revision_matches_input(
    revision: &SkillRevisionRecord,
    input: &SkillRevisionInput,
    sha256: &str,
) -> bool {
    revision.sha256 == sha256
        && revision.created_at_ms == input.created_at_ms
        && revision.actor == input.actor
        && revision.summary == input.summary
        && revision.content_bytes == input.content.len() as u64
        && revision.spdx_license == input.spdx_license
        && revision.origin_run_id == input.origin_run_id
}

fn validate_record(record: &CuratedSkillRecord) -> Result<(), SkillCuratorError> {
    validate_skill_id(&record.skill_id)?;
    if record.format_version != SKILL_CURATOR_FORMAT_VERSION
        || record.generation == 0
        || record.current_revision == 0
        || record.revisions.is_empty()
        || record.revisions.len() > MAX_SKILL_REVISIONS
        || record.status_history.is_empty()
        || record.status_history.len() as u64 != record.generation
        || record.current_revision as usize != record.revisions.len()
    {
        return Err(SkillCuratorError::CorruptRecord);
    }
    for (index, revision) in record.revisions.iter().enumerate() {
        if revision.revision as usize != index + 1
            || !valid_sha256(&revision.sha256)
            || revision.content_bytes == 0
            || revision.content_bytes > MAX_SKILL_MD_BYTES as u64
        {
            return Err(SkillCuratorError::CorruptRecord);
        }
        validate_timestamp(revision.created_at_ms)?;
        validate_actor(&revision.actor)?;
        validate_summary(&revision.summary)?;
        validate_optional_text(revision.spdx_license.as_deref(), 128)?;
        validate_optional_text(revision.origin_run_id.as_deref(), 512)?;
    }
    let mut active = false;
    let mut current_revision = 0_u32;
    for (index, event) in record.status_history.iter().enumerate() {
        match event {
            SkillStatusEvent::Registered { at_ms, actor } if index == 0 => {
                validate_timestamp(*at_ms)?;
                validate_actor(actor)?;
                let first_revision = record
                    .revisions
                    .first()
                    .ok_or(SkillCuratorError::CorruptRecord)?;
                if *at_ms != first_revision.created_at_ms || actor != &first_revision.actor {
                    return Err(SkillCuratorError::CorruptRecord);
                }
                current_revision = 1;
                active = true;
            }
            SkillStatusEvent::Revised {
                at_ms,
                actor,
                revision,
            } if active && *revision == current_revision + 1 => {
                validate_timestamp(*at_ms)?;
                validate_actor(actor)?;
                let revision_record = record
                    .revisions
                    .get((*revision - 1) as usize)
                    .ok_or(SkillCuratorError::CorruptRecord)?;
                if *at_ms != revision_record.created_at_ms || actor != &revision_record.actor {
                    return Err(SkillCuratorError::CorruptRecord);
                }
                current_revision = *revision;
            }
            SkillStatusEvent::Archived {
                archived_at_ms,
                reason,
                archived_by,
            } if active => {
                validate_timestamp(*archived_at_ms)?;
                validate_summary(reason)?;
                validate_actor(archived_by)?;
                active = false;
            }
            SkillStatusEvent::Restored {
                restored_at_ms,
                restored_by,
            } if !active => {
                validate_timestamp(*restored_at_ms)?;
                validate_actor(restored_by)?;
                active = true;
            }
            _ => return Err(SkillCuratorError::CorruptRecord),
        }
    }
    if current_revision != record.current_revision
        || active != matches!(&record.status, CuratedSkillStatus::Active)
    {
        return Err(SkillCuratorError::CorruptRecord);
    }
    if let (
        CuratedSkillStatus::Archived {
            archived_at_ms,
            reason,
            archived_by,
        },
        Some(SkillStatusEvent::Archived {
            archived_at_ms: event_at,
            reason: event_reason,
            archived_by: event_actor,
        }),
    ) = (&record.status, record.status_history.last())
    {
        if archived_at_ms != event_at || reason != event_reason || archived_by != event_actor {
            return Err(SkillCuratorError::CorruptRecord);
        }
    }
    Ok(())
}

fn validate_skill_id(skill_id: &str) -> Result<(), SkillCuratorError> {
    let bytes = skill_id.as_bytes();
    if !(2..=MAX_SKILL_ID_BYTES).contains(&bytes.len())
        || !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit()
        || !bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-' || *byte == b'_'
        })
    {
        return Err(SkillCuratorError::InvalidSkillId);
    }
    Ok(())
}

fn validate_actor(actor: &str) -> Result<(), SkillCuratorError> {
    validate_text(actor, 512)
}

fn validate_summary(summary: &str) -> Result<(), SkillCuratorError> {
    validate_text(summary, 16 * 1024)
}

fn validate_optional_text(value: Option<&str>, max_bytes: usize) -> Result<(), SkillCuratorError> {
    if let Some(value) = value {
        validate_text(value, max_bytes)?;
    }
    Ok(())
}

fn validate_text(value: &str, max_bytes: usize) -> Result<(), SkillCuratorError> {
    if value.trim().is_empty() || value.len() > max_bytes {
        return Err(SkillCuratorError::InvalidMetadata);
    }
    if contains_credential_material(value) || contains_secret_looking_path_text(value) {
        return Err(SkillCuratorError::SensitiveContent);
    }
    Ok(())
}

fn validate_timestamp(timestamp: u64) -> Result<(), SkillCuratorError> {
    if timestamp == 0 {
        return Err(SkillCuratorError::InvalidMetadata);
    }
    Ok(())
}

fn next_generation(generation: u64) -> Result<u64, SkillCuratorError> {
    generation
        .checked_add(1)
        .ok_or(SkillCuratorError::HistoryLimit)
}

fn absolute_path_without_traversal(path: &Path) -> Result<PathBuf, SkillCuratorError> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(SkillCuratorError::InvalidRoot);
    }
    Ok(path.to_owned())
}

fn canonical_directory(path: &Path) -> Result<PathBuf, SkillCuratorError> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_dir() {
        return Err(SkillCuratorError::InvalidWorkspace);
    }
    Ok(fs::canonicalize(path)?)
}

fn resolve_prospective_directory(path: &Path) -> Result<PathBuf, SkillCuratorError> {
    let mut missing = Vec::<OsString>::new();
    let mut ancestor = path;
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if !metadata.is_dir() && !metadata.file_type().is_symlink() {
                    return Err(SkillCuratorError::InvalidRoot);
                }
                let mut canonical = fs::canonicalize(ancestor)?;
                for component in missing.into_iter().rev() {
                    canonical.push(component);
                }
                return Ok(canonical);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(
                    ancestor
                        .file_name()
                        .ok_or(SkillCuratorError::InvalidRoot)?
                        .to_owned(),
                );
                ancestor = ancestor.parent().ok_or(SkillCuratorError::InvalidRoot)?;
            }
            Err(error) => return Err(SkillCuratorError::Io(error)),
        }
    }
}

fn validate_root_boundary(root: &Path, workspace: &Path) -> Result<(), SkillCuratorError> {
    if paths_overlap(root, workspace) {
        return Err(SkillCuratorError::WorkspaceOverlap);
    }
    if contains_secret_looking_path(root) {
        return Err(SkillCuratorError::SensitivePath);
    }
    Ok(())
}

fn reject_native_runtime_directory(root: &Path) -> Result<(), SkillCuratorError> {
    let root = normalized_path(root);
    for native_root in native_runtime_roots() {
        let native_root = normalized_path(&native_root);
        if is_within(&root, &native_root) {
            return Err(SkillCuratorError::NativeRuntimeOverlap);
        }
    }
    Ok(())
}

fn native_runtime_roots() -> Vec<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    let mut roots = Vec::new();
    if let Some(home) = home {
        let home = fs::canonicalize(&home).unwrap_or(home);
        for relative in [
            ".claude",
            ".codex",
            ".config/opencode",
            ".pi",
            ".gemini",
            ".antigravity",
            ".hermes",
            ".omp",
        ] {
            roots.push(resolve_native_path(home.join(relative)));
        }
    }
    if let Some(app_data) = std::env::var_os("APPDATA").map(PathBuf::from) {
        for name in ["Claude", "Codex", "OpenCode", "Gemini", "Antigravity"] {
            roots.push(resolve_native_path(app_data.join(name)));
        }
    }
    roots
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    let left = normalized_path(left);
    let right = normalized_path(right);
    is_within(&left, &right) || is_within(&right, &left)
}

fn is_within(path: &str, root: &str) -> bool {
    path == root || path.starts_with(&format!("{root}/"))
}

fn normalized_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn resolve_native_path(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path).unwrap_or(path)
}

fn contains_secret_looking_path(path: &Path) -> bool {
    path.components().any(|component| match component {
        Component::Normal(value) => is_sensitive_path_segment(&value.to_string_lossy()),
        _ => false,
    })
}

fn contains_secret_looking_path_text(value: &str) -> bool {
    value
        .split(|character| character == '/' || character == '\\')
        .any(is_sensitive_path_segment)
}

fn is_sensitive_path_segment(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        ".env"
            | ".ssh"
            | ".aws"
            | ".azure"
            | ".gnupg"
            | "credential"
            | "credentials"
            | "secret"
            | "secrets"
            | "tokens"
    )
}

fn contains_credential_material(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let markers = [
        "authorization:",
        "proxy-authorization:",
        "x-api-key:",
        "api_key=",
        "api-key=",
        "access_token=",
        "refresh_token=",
        "client_secret=",
        "password=",
        "secret=",
        "bearer ",
        "basic ",
        "sk-ant-api",
        "sk-proj-",
        "github_pat_",
        "ghp_",
        "gho_",
        "xoxb-",
        "xoxp-",
    ];
    if markers.iter().any(|marker| lower.contains(marker)) {
        return true;
    }
    value.split_whitespace().any(|part| {
        let Some((name, _)) = part.split_once('=') else {
            return false;
        };
        !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
            && name.bytes().any(|byte| byte.is_ascii_uppercase())
    })
}

fn ensure_private_directory_mode(path: &Path) -> Result<(), SkillCuratorError> {
    #[cfg(not(unix))]
    let _ = path;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn ensure_private_child_directory(root: &Path, path: &Path) -> Result<(), SkillCuratorError> {
    if !path.starts_with(root) {
        return Err(SkillCuratorError::PathBoundaryViolation);
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(SkillCuratorError::PathBoundaryViolation);
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = fs::DirBuilder::new();
                builder.mode(0o700);
                builder
            };
            #[cfg(not(unix))]
            let builder = fs::DirBuilder::new();
            if let Err(error) = builder.create(path)
                && error.kind() != io::ErrorKind::AlreadyExists
            {
                return Err(SkillCuratorError::Io(error));
            }
        }
        Err(error) => return Err(SkillCuratorError::Io(error)),
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(SkillCuratorError::PathBoundaryViolation);
    }
    let canonical = fs::canonicalize(path)?;
    if !canonical.starts_with(root) {
        return Err(SkillCuratorError::PathBoundaryViolation);
    }
    ensure_private_directory_mode(&canonical)?;
    Ok(())
}

fn write_new_private_file(path: &Path, bytes: &[u8]) -> Result<(), SkillCuratorError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            SkillCuratorError::AlreadyExists
        } else {
            SkillCuratorError::Io(error)
        }
    })?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(SkillCuratorError::Io(error));
    }
    Ok(())
}

fn parse_state_filename(name: &str) -> Option<u64> {
    let digits = name.strip_prefix("state-")?.strip_suffix(".json")?;
    if digits.len() != 20 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn sha256_hex(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn operation_lock(root: &Path) -> Arc<Mutex<()>> {
    let operations = SKILL_CURATOR_OPERATIONS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut operations = operations
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    operations.retain(|_, lock| lock.strong_count() > 0);
    if let Some(existing) = operations.get(root).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(Mutex::new(()));
    operations.insert(root.to_owned(), Arc::downgrade(&created));
    created
}

fn map_not_found(error: io::Error) -> SkillCuratorError {
    if error.kind() == io::ErrorKind::NotFound {
        SkillCuratorError::NotFound
    } else {
        SkillCuratorError::Io(error)
    }
}

#[derive(Debug)]
pub enum SkillCuratorError {
    Io(io::Error),
    InvalidRoot,
    InvalidWorkspace,
    WorkspaceOverlap,
    NativeRuntimeOverlap,
    SensitivePath,
    SensitiveContent,
    PathBoundaryViolation,
    InvalidSkillId,
    InvalidMetadata,
    ContentTooLarge,
    QuotaExceeded {
        quota: SkillCuratorQuota,
        limit: u128,
        attempted: u128,
    },
    InvalidContent,
    RevisionConflict {
        expected: Option<u32>,
        actual: Option<u32>,
    },
    ConcurrentUpdate,
    RevisionLimit,
    HistoryLimit,
    ArchivedSkill,
    AlreadyArchived,
    NotFound,
    RevisionNotFound,
    IntegrityMismatch,
    CorruptRecord,
    Serialization,
    AlreadyExists,
    LockPoisoned,
}

impl SkillCuratorError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "skill_curator_io_error",
            Self::InvalidRoot => "skill_curator_root_invalid",
            Self::InvalidWorkspace => "skill_curator_workspace_invalid",
            Self::WorkspaceOverlap => "skill_curator_workspace_overlap",
            Self::NativeRuntimeOverlap => "skill_curator_native_runtime_overlap",
            Self::SensitivePath => "skill_curator_sensitive_path_rejected",
            Self::SensitiveContent => "skill_curator_sensitive_content_rejected",
            Self::PathBoundaryViolation => "skill_curator_path_boundary_violation",
            Self::InvalidSkillId => "skill_curator_skill_id_invalid",
            Self::InvalidMetadata => "skill_curator_metadata_invalid",
            Self::ContentTooLarge => "skill_curator_content_too_large",
            Self::QuotaExceeded { .. } => "skill_curator_quota_exceeded",
            Self::InvalidContent => "skill_curator_content_invalid",
            Self::RevisionConflict { .. } => "skill_curator_revision_conflict",
            Self::ConcurrentUpdate => "skill_curator_concurrent_update",
            Self::RevisionLimit => "skill_curator_revision_limit",
            Self::HistoryLimit => "skill_curator_history_limit",
            Self::ArchivedSkill => "skill_curator_archived",
            Self::AlreadyArchived => "skill_curator_already_archived",
            Self::NotFound => "skill_curator_not_found",
            Self::RevisionNotFound => "skill_curator_revision_not_found",
            Self::IntegrityMismatch => "skill_curator_integrity_mismatch",
            Self::CorruptRecord => "skill_curator_record_corrupt",
            Self::Serialization => "skill_curator_serialization_failed",
            Self::AlreadyExists => "skill_curator_record_exists",
            Self::LockPoisoned => "skill_curator_lock_poisoned",
        }
    }
}

impl fmt::Display for SkillCuratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{}: {error}", self.code()),
            Self::RevisionConflict { expected, actual } => {
                write!(
                    f,
                    "{} (expected {expected:?}, actual {actual:?})",
                    self.code()
                )
            }
            Self::QuotaExceeded {
                quota,
                limit,
                attempted,
            } => write!(
                f,
                "{} ({quota:?}: limit {limit}, attempted {attempted})",
                self.code()
            ),
            _ => f.write_str(self.code()),
        }
    }
}

impl Error for SkillCuratorError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for SkillCuratorError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectories(PathBuf);

    impl TestDirectories {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "prismlab-skill-curator-test-{}",
                crate::fresh_id("").expect("test directory id")
            ));
            fs::create_dir_all(root.join("workspace")).expect("workspace directory");
            Self(root)
        }

        fn store(&self) -> SkillCuratorStore {
            SkillCuratorStore::new(self.0.join("curator"), self.0.join("workspace"))
                .expect("private curator opens")
        }
    }

    impl Drop for TestDirectories {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn input(expected_revision: Option<u32>, content: &str, summary: &str) -> SkillRevisionInput {
        SkillRevisionInput {
            skill_id: "analysis-helper".to_owned(),
            content: content.to_owned(),
            expected_revision,
            created_at_ms: 1_795_478_400_000,
            actor: "coordinator".to_owned(),
            summary: summary.to_owned(),
            spdx_license: Some("MIT".to_owned()),
            origin_run_id: Some("run-01".to_owned()),
        }
    }

    #[test]
    fn create_revise_conflict_archive_restore_and_preserve_all_revisions() {
        let directories = TestDirectories::new();
        let store = directories.store();
        let first = store
            .register_or_revise(input(None, "# Analysis\nFirst", "Initial guidance"))
            .expect("first revision is registered");
        assert_eq!(first.current_revision, 1);
        assert_eq!(first.revisions.len(), 1);

        let replay = store
            .register_or_revise(input(None, "# Analysis\nFirst", "Initial guidance"))
            .expect("identical create replay is idempotent");
        assert_eq!(replay.generation, first.generation);
        assert_eq!(replay.revisions.len(), 1);

        let second = store
            .register_or_revise(input(
                Some(1),
                "# Analysis\nUse the verified evidence.",
                "Add evidence checks",
            ))
            .expect("expected revision advances");
        assert_eq!(second.current_revision, 2);
        assert_eq!(second.revisions.len(), 2);
        assert_eq!(
            store.read_revision_content("analysis-helper", 1).unwrap(),
            "# Analysis\nFirst"
        );

        let conflict = store.register_or_revise(input(
            Some(1),
            "# Analysis\nA stale writer",
            "This must not replace revision two",
        ));
        assert!(matches!(
            conflict,
            Err(SkillCuratorError::RevisionConflict {
                expected: Some(1),
                actual: Some(2)
            })
        ));
        assert_eq!(store.get("analysis-helper").unwrap(), second);

        let archived = store
            .archive(
                "analysis-helper",
                "coordinator",
                "Superseded",
                1_795_478_500_000,
            )
            .expect("Skill is archived");
        assert!(matches!(
            &archived.status,
            CuratedSkillStatus::Archived { .. }
        ));
        assert_eq!(archived.revisions, second.revisions);
        assert!(store.list(false).unwrap().is_empty());
        assert_eq!(store.list(true).unwrap(), vec![archived.clone()]);
        assert_eq!(
            store.read_revision_content("analysis-helper", 1).unwrap(),
            "# Analysis\nFirst"
        );
        assert_eq!(
            store.read_revision_content("analysis-helper", 2).unwrap(),
            "# Analysis\nUse the verified evidence."
        );

        let restored = store
            .restore("analysis-helper", "user", 1_795_478_600_000)
            .expect("Skill is restored");
        assert_eq!(restored.status, CuratedSkillStatus::Active);
        assert_eq!(restored.revisions, second.revisions);
        assert!(restored.status_history.iter().any(|event| matches!(
            event,
            SkillStatusEvent::Archived { reason, .. } if reason == "Superseded"
        )));
        assert!(matches!(
            restored.status_history.last(),
            Some(SkillStatusEvent::Restored { restored_by, .. }) if restored_by == "user"
        ));
        assert_eq!(store.list(false).unwrap(), vec![restored]);
    }

    #[test]
    fn revision_read_detects_content_tampering() {
        let directories = TestDirectories::new();
        let store = directories.store();
        let record = store
            .register_or_revise(input(None, "# Integrity\nKeep exact bytes", "Initial"))
            .expect("revision is registered");
        let skill_dir = store.skill_directory("analysis-helper", false).unwrap();
        let path = skill_dir
            .join(CONTENTS_DIRECTORY)
            .join(format!("{}.md", record.revisions[0].sha256));
        fs::write(path, b"tampered bytes").expect("tamper fixture");
        assert!(matches!(
            store.read_revision_content("analysis-helper", 1),
            Err(SkillCuratorError::IntegrityMismatch)
        ));
    }

    #[test]
    fn skill_ids_and_root_paths_reject_traversal() {
        let directories = TestDirectories::new();
        let store = directories.store();
        let invalid = SkillRevisionInput {
            skill_id: "../../outside".to_owned(),
            ..input(None, "# Safe", "A valid summary")
        };
        assert!(matches!(
            store.register_or_revise(invalid),
            Err(SkillCuratorError::InvalidSkillId)
        ));

        let traversal_root = directories
            .0
            .join("workspace")
            .join("..")
            .join("curator-through-traversal");
        assert!(matches!(
            SkillCuratorStore::new(&traversal_root, directories.0.join("workspace")),
            Err(SkillCuratorError::InvalidRoot)
        ));
        assert!(!directories.0.join("curator-through-traversal").exists());
    }

    #[test]
    fn workspace_and_native_runtime_roots_are_rejected_before_writes() {
        let directories = TestDirectories::new();
        let workspace = directories.0.join("workspace");
        assert!(matches!(
            SkillCuratorStore::new(workspace.join("curator"), &workspace),
            Err(SkillCuratorError::WorkspaceOverlap)
        ));

        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        if let Some(home) = home {
            let native_runtime = home.join(".codex").join(format!(
                "curator-test-{}",
                crate::fresh_id("").expect("test path id")
            ));
            assert!(matches!(
                SkillCuratorStore::new(native_runtime, &workspace),
                Err(SkillCuratorError::NativeRuntimeOverlap)
            ));
        }
    }

    #[test]
    fn skill_markdown_has_a_hard_size_cap() {
        let directories = TestDirectories::new();
        let store = directories.store();
        let oversized = input(None, &"x".repeat(MAX_SKILL_MD_BYTES + 1), "Oversized");
        assert!(matches!(
            store.register_or_revise(oversized),
            Err(SkillCuratorError::ContentTooLarge)
        ));
    }

    #[test]
    fn skill_count_quota_includes_archived_skills_and_keeps_restore_available() {
        let directories = TestDirectories::new();
        let store = SkillCuratorStore::new_with_limits(
            directories.0.join("curator"),
            directories.0.join("workspace"),
            SkillCuratorLimits {
                max_skills: 1,
                max_total_bytes: 1024,
            },
        )
        .expect("private curator opens with configured quotas");
        let first = store
            .register_or_revise(input(None, "# First", "Initial"))
            .expect("first Skill fits the project quota");
        let archived = store
            .archive(
                "analysis-helper",
                "coordinator",
                "Retired",
                1_795_478_500_000,
            )
            .expect("archiving does not consume or release quota");
        assert_eq!(archived.revisions, first.revisions);

        let mut second_input = input(None, "# Second", "Another Skill");
        second_input.skill_id = "second-helper".to_owned();
        assert!(matches!(
            store.register_or_revise(second_input),
            Err(SkillCuratorError::QuotaExceeded {
                quota: SkillCuratorQuota::Skills,
                limit: 1,
                attempted: 2,
            })
        ));
        assert!(!store.skills_root.join("second-helper").exists());

        let restored = store
            .restore("analysis-helper", "user", 1_795_478_600_000)
            .expect("restore remains available at the skill count limit");
        assert_eq!(restored.revisions, first.revisions);
        assert_eq!(
            store.read_revision_content("analysis-helper", 1).unwrap(),
            "# First"
        );
    }

    #[test]
    fn total_snapshot_byte_quota_counts_retained_revision_content() {
        let directories = TestDirectories::new();
        let store = SkillCuratorStore::new_with_limits(
            directories.0.join("curator"),
            directories.0.join("workspace"),
            SkillCuratorLimits {
                max_skills: 4,
                max_total_bytes: 5,
            },
        )
        .expect("private curator opens with configured quotas");
        let first = store
            .register_or_revise(input(None, "1234", "Initial"))
            .expect("first snapshot fits the project byte quota");

        assert!(matches!(
            store.register_or_revise(input(Some(1), "678", "Second revision")),
            Err(SkillCuratorError::QuotaExceeded {
                quota: SkillCuratorQuota::TotalBytes,
                limit: 5,
                attempted: 7,
            })
        ));
        assert_eq!(store.get("analysis-helper").unwrap(), first);
        assert_eq!(
            store.read_revision_content("analysis-helper", 1).unwrap(),
            "1234"
        );
    }

    #[test]
    fn curator_root_and_snapshots_use_private_unix_permissions() {
        let directories = TestDirectories::new();
        let store = directories.store();
        let _record = store
            .register_or_revise(input(None, "# Private", "Private snapshot"))
            .expect("revision is registered");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(store.root()).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            let skill_dir = store.skill_directory("analysis-helper", false).unwrap();
            let content_path = skill_dir
                .join(CONTENTS_DIRECTORY)
                .join(format!("{}.md", _record.revisions[0].sha256));
            let file_mode = fs::metadata(content_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
            let state_path = skill_dir
                .join(RECORDS_DIRECTORY)
                .join(format!("state-{:020}.json", _record.generation));
            let state_mode = fs::metadata(state_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(state_mode, 0o600);
        }
    }

    #[test]
    fn secret_material_and_secret_paths_are_rejected() {
        let directories = TestDirectories::new();
        let store = directories.store();
        let invalid = input(
            None,
            "Authorization: Bearer actual-token-value",
            "Contains credential",
        );
        assert!(matches!(
            store.register_or_revise(invalid),
            Err(SkillCuratorError::SensitiveContent)
        ));
        assert!(matches!(
            SkillCuratorStore::new(
                directories.0.join("workspace").join(".ssh").join("curator"),
                directories.0.join("workspace")
            ),
            Err(SkillCuratorError::SensitivePath | SkillCuratorError::WorkspaceOverlap)
        ));
    }
}
