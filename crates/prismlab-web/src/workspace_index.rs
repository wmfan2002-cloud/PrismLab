//! User-facing workspace discovery. Directory walking and text reads run away
//! from the conversation actor; native configuration and private state never
//! become search documents.

use std::{
    cmp::Ordering as CmpOrdering,
    fs,
    path::{Path as FsPath, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use ignore::WalkBuilder;
use prismlab_collaboration::{
    ConversationRegistration, ProjectController, ProjectRegistration, WorkspaceFileReadError,
    project_configuration_roots, read_workspace_file, resolve_workspace_file,
    workspace_path_protected,
};
use serde::{Deserialize, Serialize};

use crate::{error::ApiError, projects::Projects};

const MAX_FILES: usize = 10_000;
const MAX_RESULTS: usize = 80;
const MAX_DIR_ENTRIES: usize = 1_000;
const MAX_SEARCH_BYTES: usize = 32 * 1024 * 1024;
const SEARCH_TIME: Duration = Duration::from_secs(3);
const MAX_DEPTH: usize = 48;
const GREP_DEFAULT_LIMIT: usize = 120;
const GREP_MAX_LIMIT: usize = 250;
const GREP_MAX_FILE_BYTES: u64 = 1024 * 1024;
const GREP_MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;
const GREP_TIME: Duration = Duration::from_millis(2500);
const GREP_MAX_LINE_CHARS: usize = 300;
const GREP_MAX_MATCHES_PER_LINE: usize = 8;

/// The entire recall request owns one clock and one text allowance, including
/// conversation records, material snapshots and working files.
pub(crate) struct SearchBudget {
    deadline: Instant,
    remaining_bytes: usize,
}

impl SearchBudget {
    pub(crate) fn new(duration: Duration, bytes: usize) -> Self {
        Self {
            deadline: Instant::now() + duration,
            remaining_bytes: bytes,
        }
    }

    pub(crate) fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub(crate) fn remaining_bytes(&self) -> usize {
        self.remaining_bytes
    }

    pub(crate) fn consume(&mut self, bytes: usize) -> bool {
        if self.expired() || bytes > self.remaining_bytes {
            return false;
        }
        self.remaining_bytes -= bytes;
        true
    }
}

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/files/entries", get(entries))
        .route("/api/v1/projects/{project}/files/search", get(search))
        .route("/api/v1/projects/{project}/files/grep", get(grep))
}

#[derive(Debug, Clone)]
pub(crate) struct WorkspaceContext {
    pub workspace: PathBuf,
    pub private_state: PathBuf,
    project_private_state: PathBuf,
    protected: Vec<PathBuf>,
}

impl WorkspaceContext {
    pub(crate) fn capture(owner: &ProjectController) -> Result<Self, ApiError> {
        Ok(Self {
            workspace: owner.registration.workspace.clone(),
            private_state: owner.private_state().to_owned(),
            project_private_state: owner.registration.private_state.clone(),
            protected: Vec::new(),
        })
    }

    /// Closed and archived conversations remain part of the Project's native
    /// configuration boundary. This reads metadata only, off the actor.
    pub(crate) fn protect_project(
        mut self,
        registration: &ProjectRegistration,
        identities: &[ConversationRegistration],
    ) -> Result<Self, ApiError> {
        for root in project_configuration_roots(registration, identities)? {
            let canonical = match root.canonicalize() {
                Ok(path) => path,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => root.clone(),
                Err(_) => return Err(ApiError::storage()),
            };
            self.protected.push(root);
            self.protected.push(canonical);
        }
        self.protected.sort();
        self.protected.dedup();
        Ok(self)
    }

    fn configuration_path(&self, path: &FsPath, directory_container: bool) -> bool {
        under(path, &self.project_private_state)
            || self.protected.iter().any(|root| {
                under(path, root)
                    && !under(path, &root.join("worktrees"))
                    && !(directory_container && under(root, path))
            })
    }

    pub(crate) fn check_file(&self, relative: &str) -> Result<(), ApiError> {
        let path = self.workspace.join(relative);
        if self.configuration_path(&path, false) || workspace_path_protected(relative) {
            return Err(crate::workspace_files::read_error(
                WorkspaceFileReadError::Forbidden,
            ));
        }
        Ok(())
    }

    fn visible(&self, path: &FsPath) -> Result<bool, ()> {
        let metadata = fs::symlink_metadata(path).map_err(|_| ())?;
        if linked(&metadata) {
            return Ok(false);
        }
        let Ok(relative) = path.strip_prefix(&self.workspace) else {
            return Err(());
        };
        if relative.as_os_str().is_empty() {
            return Ok(true);
        }
        if self.configuration_path(path, metadata.is_dir()) {
            return Ok(false);
        }
        let Some(relative_text) = relative.to_str() else {
            return Err(());
        };
        if workspace_path_protected(relative_text) {
            // Traverse just these containers so their real user worktrees are
            // reachable. Other children still meet the shared reader policy.
            let worktree_container = relative.file_name().is_some_and(|name| {
                name.to_str().is_some_and(|name| {
                    name.eq_ignore_ascii_case(".claude") || name.eq_ignore_ascii_case(".codex")
                })
            }) && relative
                .parent()
                .is_none_or(|parent| !workspace_path_protected(&parent.to_string_lossy()));
            if !worktree_container || !metadata.is_dir() {
                return Ok(false);
            }
        }
        for component in relative.components() {
            let name = component.as_os_str().to_string_lossy().to_ascii_lowercase();
            if matches!(name.as_str(), "node_modules" | "target" | "__pycache__") {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn list_directory(&self, dir: &str) -> Result<DirectoryListing, ApiError> {
        let workspace = fs::canonicalize(&self.workspace).map_err(|_| ApiError::storage())?;
        let private_state =
            fs::canonicalize(&self.private_state).map_err(|_| ApiError::storage())?;
        let mut directory = self.workspace.clone();
        if !dir.is_empty() {
            for part in dir.split('/') {
                directory.push(part);
                let metadata = fs::symlink_metadata(&directory).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        ApiError::invalid()
                    } else {
                        ApiError::storage()
                    }
                })?;
                if linked(&metadata) {
                    return Err(ApiError::forbidden());
                }
                if !metadata.is_dir() {
                    return Err(ApiError::invalid());
                }
                if !self.visible(&directory).map_err(|_| ApiError::storage())? {
                    return Err(ApiError::forbidden());
                }
                let canonical = fs::canonicalize(&directory).map_err(|_| ApiError::storage())?;
                if !under(&canonical, &workspace)
                    || under(&canonical, &private_state)
                    || self.configuration_path(&canonical, false)
                {
                    return Err(ApiError::forbidden());
                }
            }
        } else if !self.visible(&directory).map_err(|_| ApiError::storage())? {
            return Err(ApiError::forbidden());
        }

        let canonical_directory = fs::canonicalize(&directory).map_err(|_| ApiError::invalid())?;
        if !under(&canonical_directory, &workspace)
            || under(&canonical_directory, &private_state)
            || self.configuration_path(&canonical_directory, false)
        {
            return Err(ApiError::forbidden());
        }

        let read_dir = fs::read_dir(&canonical_directory).map_err(|_| ApiError::storage())?;
        let mut items = Vec::with_capacity(MAX_DIR_ENTRIES.min(128));
        let mut truncated = false;
        for entry in read_dir {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                truncated = true;
                continue;
            };
            let path = entry.path();
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            if linked(&metadata) {
                continue;
            }
            let canonical = match fs::canonicalize(&path) {
                Ok(path) => path,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            if !under(&canonical, &workspace)
                || under(&canonical, &private_state)
                || self.configuration_path(&canonical, metadata.is_dir())
            {
                continue;
            }
            let Some(relative_path) = path
                .strip_prefix(&workspace)
                .ok()
                .and_then(|path| path.to_str())
                .map(|path| path.replace('\\', "/"))
            else {
                truncated = true;
                continue;
            };
            let visible_path = self.workspace.join(&relative_path);

            let item = if metadata.is_dir() {
                if is_noisy_directory(name)
                    || !self.visible(&visible_path).unwrap_or(false)
                    || workspace_path_protected(&relative_path)
                {
                    continue;
                }
                DirectoryEntry {
                    name: name.to_owned(),
                    path: relative_path,
                    kind: "dir",
                    size: None,
                }
            } else if metadata.is_file() {
                if self.check_file(&relative_path).is_err() {
                    continue;
                }
                if resolve_workspace_file(&self.workspace, &self.private_state, &relative_path)
                    .is_err()
                {
                    continue;
                }
                DirectoryEntry {
                    name: name.to_owned(),
                    path: relative_path,
                    kind: "file",
                    size: Some(metadata.len()),
                }
            } else {
                continue;
            };

            if items.len() < MAX_DIR_ENTRIES {
                let index = items
                    .binary_search_by(|candidate| directory_entry_cmp(candidate, &item))
                    .unwrap_or_else(|index| index);
                items.insert(index, item);
            } else {
                truncated = true;
                if directory_entry_cmp(&item, items.last().expect("directory list is full"))
                    == CmpOrdering::Less
                {
                    let index = items
                        .binary_search_by(|candidate| directory_entry_cmp(candidate, &item))
                        .unwrap_or_else(|index| index);
                    items.insert(index, item);
                    items.pop();
                }
            }
        }

        Ok(DirectoryListing {
            dir: dir.to_owned(),
            items,
            truncated,
        })
    }

    pub(crate) fn scan(&self, query: &str, limit: usize) -> Result<FileSearch, ApiError> {
        self.scan_with_budget(
            query,
            limit,
            &mut SearchBudget::new(SEARCH_TIME, MAX_SEARCH_BYTES),
        )
    }

    pub(crate) fn scan_with_budget(
        &self,
        query: &str,
        limit: usize,
        budget: &mut SearchBudget,
    ) -> Result<FileSearch, ApiError> {
        let context = self.clone();
        let gaps = Arc::new(AtomicBool::new(false));
        let walk_gaps = gaps.clone();
        let deadline = budget.deadline;
        let mut builder = WalkBuilder::new(&self.workspace);
        builder
            .hidden(false)
            .follow_links(false)
            .git_global(true)
            .require_git(false)
            .sort_by_file_path(workspace_path_cmp)
            .filter_entry(move |entry| {
                if entry.error().is_some() {
                    walk_gaps.store(true, Ordering::Relaxed);
                }
                match context.visible(entry.path()) {
                    Ok(true) => {}
                    Ok(false) => return false,
                    Err(()) => {
                        walk_gaps.store(true, Ordering::Relaxed);
                        return false;
                    }
                }
                if entry.depth() > MAX_DEPTH || Instant::now() >= deadline {
                    walk_gaps.store(true, Ordering::Relaxed);
                    return false;
                }
                true
            });
        let needle = query.to_lowercase();
        let mut items = Vec::new();
        let mut examined = 0;
        let mut truncated = false;
        for entry in builder.build() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            if entry.error().is_some() {
                truncated = true;
            }
            if budget.expired() {
                truncated = true;
                break;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            if examined >= MAX_FILES {
                truncated = true;
                break;
            }
            examined += 1;
            let Some(path) = entry
                .path()
                .strip_prefix(&self.workspace)
                .ok()
                .and_then(|path| path.to_str())
                .map(|path| path.replace('\\', "/"))
            else {
                truncated = true;
                continue;
            };
            self.check_file(&path)?;
            if needle.is_empty() || path.to_lowercase().contains(&needle) {
                match resolve_workspace_file(&self.workspace, &self.private_state, &path) {
                    Ok(_) => {}
                    Err(
                        WorkspaceFileReadError::Forbidden
                        | WorkspaceFileReadError::InvalidPath
                        | WorkspaceFileReadError::NotFile,
                    ) => continue,
                    Err(_) => {
                        truncated = true;
                        continue;
                    }
                }
                if items.len() >= limit {
                    truncated = true;
                    break;
                }
                items.push(FileMatch {
                    path,
                    line: None,
                    end_line: None,
                    preview: None,
                });
                continue;
            }
            if budget.remaining_bytes() == 0 {
                truncated = true;
                break;
            }
            let metadata = match entry.metadata() {
                Ok(value) => value,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            if metadata.len() > budget.remaining_bytes() as u64 {
                truncated = true;
                continue;
            }
            let file = match read_workspace_file(&self.workspace, &self.private_state, &path) {
                Ok(file) => file,
                Err(
                    WorkspaceFileReadError::Forbidden
                    | WorkspaceFileReadError::InvalidPath
                    | WorkspaceFileReadError::NotFile,
                ) => continue,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            if !budget.consume(file.bytes.len()) {
                truncated = true;
                break;
            }
            let Ok(text) = std::str::from_utf8(&file.bytes) else {
                continue;
            };
            if text.contains('\0') {
                continue;
            }
            for (line, text) in text.lines().enumerate() {
                if text.to_lowercase().contains(&needle) {
                    if items.len() >= limit {
                        truncated = true;
                        break;
                    }
                    items.push(FileMatch {
                        path: path.clone(),
                        line: Some((line + 1) as u32),
                        end_line: None,
                        preview: Some(excerpt(text, query, 240)),
                    });
                }
            }
            if truncated && items.len() >= limit {
                break;
            }
        }
        truncated |= gaps.load(Ordering::Relaxed);
        Ok(FileSearch {
            items,
            truncated,
            examined_files: examined,
        })
    }

    pub(crate) fn grep(
        &self,
        query: &str,
        case_sensitive: bool,
        path_glob: Option<&str>,
        limit: usize,
    ) -> Result<GrepResponse, ApiError> {
        let mut budget = SearchBudget::new(GREP_TIME, GREP_MAX_TOTAL_BYTES);
        let context = self.clone();
        let gaps = Arc::new(AtomicBool::new(false));
        let walk_gaps = gaps.clone();
        let deadline = budget.deadline;
        let mut builder = WalkBuilder::new(&self.workspace);
        builder
            .hidden(false)
            .follow_links(false)
            .git_global(true)
            .require_git(false)
            .sort_by_file_path(|a, b| a.cmp(b))
            .filter_entry(move |entry| {
                if entry.error().is_some() {
                    walk_gaps.store(true, Ordering::Relaxed);
                }
                match context.visible(entry.path()) {
                    Ok(true) => {}
                    Ok(false) => return false,
                    Err(()) => {
                        walk_gaps.store(true, Ordering::Relaxed);
                        return false;
                    }
                }
                if entry.depth() > MAX_DEPTH || Instant::now() >= deadline {
                    walk_gaps.store(true, Ordering::Relaxed);
                    return false;
                }
                true
            });

        let needle_lower = if case_sensitive {
            String::new()
        } else {
            query.to_lowercase()
        };
        let path_filter = path_glob.map(str::trim).filter(|s| !s.is_empty());

        let mut files: Vec<GrepFileMatches> = Vec::new();
        let mut total_matches = 0usize;
        let mut examined = 0usize;
        let mut truncated = false;

        for entry in builder.build() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            if entry.error().is_some() {
                truncated = true;
            }
            if budget.expired() {
                truncated = true;
                break;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            if examined >= MAX_FILES {
                truncated = true;
                break;
            }
            examined += 1;

            let Some(path) = entry
                .path()
                .strip_prefix(&self.workspace)
                .ok()
                .and_then(|path| path.to_str())
                .map(|path| path.replace('\\', "/"))
            else {
                truncated = true;
                continue;
            };
            if self.check_file(&path).is_err() {
                continue;
            }
            if let Some(filter) = path_filter
                && !matches_path_filter(&path, filter)
            {
                continue;
            }

            let metadata = match entry.metadata() {
                Ok(value) => value,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            if metadata.len() > GREP_MAX_FILE_BYTES {
                continue;
            }
            if budget.remaining_bytes() == 0 {
                truncated = true;
                break;
            }
            if metadata.len() > budget.remaining_bytes() as u64 {
                truncated = true;
                continue;
            }

            let file = match read_workspace_file(&self.workspace, &self.private_state, &path) {
                Ok(file) => file,
                Err(
                    WorkspaceFileReadError::Forbidden
                    | WorkspaceFileReadError::InvalidPath
                    | WorkspaceFileReadError::NotFile,
                ) => continue,
                Err(_) => {
                    truncated = true;
                    continue;
                }
            };
            if file.bytes.len() as u64 > GREP_MAX_FILE_BYTES {
                continue;
            }
            if !budget.consume(file.bytes.len()) {
                truncated = true;
                break;
            }
            let Ok(text) = std::str::from_utf8(&file.bytes) else {
                continue;
            };
            if text.contains('\0') {
                continue;
            }

            let mut file_matches: Vec<GrepLineMatch> = Vec::new();
            for (idx, line_text) in text.lines().enumerate() {
                if budget.expired() {
                    truncated = true;
                    break;
                }
                let remaining = limit.saturating_sub(total_matches);
                if remaining == 0 {
                    truncated = true;
                    break;
                }
                let (line_hits, hit_cap) = grep_line_matches(
                    line_text,
                    (idx + 1) as u32,
                    query,
                    &needle_lower,
                    case_sensitive,
                    remaining.min(GREP_MAX_MATCHES_PER_LINE),
                );
                if hit_cap {
                    truncated = true;
                }
                if !line_hits.is_empty() {
                    total_matches += line_hits.len();
                    file_matches.extend(line_hits);
                    if total_matches >= limit {
                        truncated = true;
                        break;
                    }
                }
            }
            if !file_matches.is_empty() {
                files.push(GrepFileMatches {
                    path,
                    matches: file_matches,
                });
            }
            if total_matches >= limit || budget.expired() {
                truncated = true;
                break;
            }
        }

        truncated |= gaps.load(Ordering::Relaxed);
        Ok(GrepResponse {
            query: query.to_owned(),
            case_sensitive,
            truncated,
            total_matches,
            files,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FileMatch {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct FileSearch {
    pub items: Vec<FileMatch>,
    pub truncated: bool,
    pub examined_files: usize,
}

#[derive(Debug, Serialize)]
struct DirectoryListing {
    dir: String,
    items: Vec<DirectoryEntry>,
    truncated: bool,
}

#[derive(Debug, Serialize)]
struct DirectoryEntry {
    name: String,
    path: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntriesQuery {
    dir: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct GrepLineMatch {
    pub line: u32,
    pub column: u32,
    pub text: String,
    pub match_start: usize,
    pub match_end: usize,
}

#[derive(Debug, Serialize)]
pub(crate) struct GrepFileMatches {
    pub path: String,
    pub matches: Vec<GrepLineMatch>,
}

#[derive(Debug, Serialize)]
pub(crate) struct GrepResponse {
    pub query: String,
    pub case_sensitive: bool,
    pub truncated: bool,
    pub total_matches: usize,
    pub files: Vec<GrepFileMatches>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchQuery {
    #[serde(default)]
    query: String,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrepQuery {
    q: String,
    #[serde(default)]
    case_sensitive: Option<String>,
    #[serde(default)]
    path_glob: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn normalize_directory(raw: Option<&str>) -> Result<String, ApiError> {
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return Ok(String::new());
    };
    if raw.starts_with('/')
        || raw.contains('\\')
        || raw
            .chars()
            .any(|character| character.is_control() || character == ':')
        || raw
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return Err(ApiError::invalid());
    }
    if FsPath::new(raw)
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(ApiError::invalid());
    }
    Ok(raw.to_owned())
}

fn is_noisy_directory(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        ".git" | ".hg" | ".svn" | "node_modules" | "target" | ".prismlab" | "__pycache__"
    )
}

fn directory_entry_cmp(a: &DirectoryEntry, b: &DirectoryEntry) -> CmpOrdering {
    (a.kind != "dir")
        .cmp(&(b.kind != "dir"))
        .then_with(|| a.name.starts_with('.').cmp(&b.name.starts_with('.')))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.name.cmp(&b.name))
}

fn workspace_path_cmp(a: &FsPath, b: &FsPath) -> CmpOrdering {
    let mut a_components = a.components();
    let mut b_components = b.components();
    loop {
        match (a_components.next(), b_components.next()) {
            (Some(a), Some(b)) => {
                let a = a.as_os_str().to_string_lossy();
                let b = b.as_os_str().to_string_lossy();
                let order = a
                    .starts_with('.')
                    .cmp(&b.starts_with('.'))
                    .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
                    .then_with(|| a.cmp(&b));
                if order != CmpOrdering::Equal {
                    return order;
                }
            }
            (None, None) => return CmpOrdering::Equal,
            (None, Some(_)) => return CmpOrdering::Less,
            (Some(_), None) => return CmpOrdering::Greater,
        }
    }
}

async fn entries(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<EntriesQuery>,
) -> Result<Json<DirectoryListing>, ApiError> {
    let dir = normalize_directory(query.dir.as_deref())?;
    let controller = manager.any_opened_context(&project)?;
    let context = controller
        .inspect(|owner| WorkspaceContext::capture(owner))
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    controller
        .prepare_evidence(move || {
            context
                .protect_project(&registration, &identities)?
                .list_directory(&dir)
        })
        .await
        .map(Json)
}

fn parse_bool_param(raw: Option<&str>) -> Result<bool, ApiError> {
    match raw.map(str::trim) {
        None | Some("") | Some("0") | Some("false") => Ok(false),
        Some("1") | Some("true") => Ok(true),
        Some(_) => Err(ApiError::invalid()),
    }
}

async fn search(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<FileSearch>, ApiError> {
    validate_query(&query.query)?;
    let limit = query.limit.unwrap_or(MAX_RESULTS);
    if !(1..=MAX_RESULTS).contains(&limit) {
        return Err(ApiError::invalid());
    }
    let controller = manager.any_opened_context(&project)?;
    let context = controller
        .inspect(|owner| WorkspaceContext::capture(owner))
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    controller
        .prepare_evidence(move || {
            context
                .protect_project(&registration, &identities)?
                .scan(&query.query, limit)
        })
        .await
        .map(Json)
}

async fn grep(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<GrepQuery>,
) -> Result<Json<GrepResponse>, ApiError> {
    validate_query(&query.q)?;
    if query.q.is_empty() {
        return Err(ApiError::invalid());
    }
    if let Some(glob) = query.path_glob.as_deref() {
        validate_query(glob)?;
    }
    let case_sensitive = parse_bool_param(query.case_sensitive.as_deref())?;
    let limit = query.limit.unwrap_or(GREP_DEFAULT_LIMIT);
    if !(1..=GREP_MAX_LIMIT).contains(&limit) {
        return Err(ApiError::invalid());
    }
    let controller = manager.any_opened_context(&project)?;
    let context = controller
        .inspect(|owner| WorkspaceContext::capture(owner))
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    controller
        .prepare_evidence(move || {
            context.protect_project(&registration, &identities)?.grep(
                &query.q,
                case_sensitive,
                query.path_glob.as_deref(),
                limit,
            )
        })
        .await
        .map(Json)
}

fn grep_line_matches(
    line_text: &str,
    line_num: u32,
    query: &str,
    needle_lower: &str,
    case_sensitive: bool,
    max_hits: usize,
) -> (Vec<GrepLineMatch>, bool) {
    let mut matches = Vec::new();
    let mut truncated = false;
    if case_sensitive {
        if !line_text.contains(query) {
            return (matches, false);
        }
        let query_chars = query.chars().count();
        let mut cursor = 0usize;
        while let Some(rel) = line_text[cursor..].find(query) {
            let b_start = cursor + rel;
            let b_end = b_start + query.len();
            if matches.len() >= max_hits {
                truncated = true;
                break;
            }
            let orig_char_start = line_text[..b_start].chars().count();
            let orig_char_end = orig_char_start + query_chars;
            let (text, match_start, match_end) =
                build_grep_snippet(line_text, orig_char_start, orig_char_end);
            matches.push(GrepLineMatch {
                line: line_num,
                column: (orig_char_start + 1) as u32,
                text,
                match_start,
                match_end,
            });
            cursor = b_end;
        }
        return (matches, truncated);
    }

    if line_text.is_ascii() && query.is_ascii() {
        let lower_line = line_text.to_ascii_lowercase();
        let lower_query = query.to_ascii_lowercase();
        if !lower_line.contains(&lower_query) {
            return (matches, false);
        }
        let mut cursor = 0usize;
        while let Some(rel) = lower_line[cursor..].find(&lower_query) {
            let b_start = cursor + rel;
            let b_end = b_start + lower_query.len();
            if matches.len() >= max_hits {
                truncated = true;
                break;
            }
            let (text, match_start, match_end) = build_grep_snippet(line_text, b_start, b_end);
            matches.push(GrepLineMatch {
                line: line_num,
                column: (b_start + 1) as u32,
                text,
                match_start,
                match_end,
            });
            cursor = b_end;
        }
        return (matches, truncated);
    }

    if !line_text.to_lowercase().contains(needle_lower) {
        return (matches, false);
    }
    let mut lowered = String::with_capacity(line_text.len());
    let mut orig_char_for_byte: Vec<usize> = Vec::with_capacity(line_text.len());
    for (char_idx, ch) in line_text.chars().enumerate() {
        for lc in ch.to_lowercase() {
            let mut buf = [0u8; 4];
            let encoded = lc.encode_utf8(&mut buf);
            lowered.push_str(encoded);
            for _ in 0..encoded.len() {
                orig_char_for_byte.push(char_idx);
            }
        }
    }
    let mut cursor = 0usize;
    while let Some(rel) = lowered[cursor..].find(needle_lower) {
        let b_start = cursor + rel;
        let b_end = b_start + needle_lower.len();
        if matches.len() >= max_hits {
            truncated = true;
            break;
        }
        if b_end > b_start && b_end <= orig_char_for_byte.len() {
            let orig_char_start = orig_char_for_byte[b_start];
            let orig_char_end = orig_char_for_byte[b_end - 1] + 1;
            let (text, match_start, match_end) =
                build_grep_snippet(line_text, orig_char_start, orig_char_end);
            matches.push(GrepLineMatch {
                line: line_num,
                column: (orig_char_start + 1) as u32,
                text,
                match_start,
                match_end,
            });
        }
        cursor = b_end;
    }
    (matches, truncated)
}

fn build_grep_snippet(
    line_text: &str,
    orig_char_start: usize,
    orig_char_end: usize,
) -> (String, usize, usize) {
    let chars: Vec<char> = line_text.chars().collect();
    let total = chars.len();
    let safe_start = orig_char_start.min(total);
    let safe_end = orig_char_end.clamp(safe_start, total);
    if total <= GREP_MAX_LINE_CHARS {
        let match_start: usize = chars[..safe_start].iter().map(|c| c.len_utf16()).sum();
        let match_len: usize = chars[safe_start..safe_end]
            .iter()
            .map(|c| c.len_utf16())
            .sum();
        return (line_text.to_owned(), match_start, match_start + match_len);
    }
    let win_start = safe_start
        .saturating_sub(GREP_MAX_LINE_CHARS / 3)
        .min(total.saturating_sub(GREP_MAX_LINE_CHARS));
    let win_end = (win_start + GREP_MAX_LINE_CHARS).min(total);
    let has_prefix = win_start > 0;
    let has_suffix = win_end < total;
    let mut snippet = String::new();
    if has_prefix {
        snippet.push('…');
    }
    for &ch in &chars[win_start..win_end] {
        snippet.push(ch);
    }
    if has_suffix {
        snippet.push('…');
    }
    let m_start_char = safe_start.clamp(win_start, win_end);
    let m_end_char = safe_end.clamp(m_start_char, win_end);
    let prefix_utf16 = usize::from(has_prefix);
    let match_start = prefix_utf16
        + chars[win_start..m_start_char]
            .iter()
            .map(|c| c.len_utf16())
            .sum::<usize>();
    let match_len: usize = chars[m_start_char..m_end_char]
        .iter()
        .map(|c| c.len_utf16())
        .sum();
    (snippet, match_start, match_start + match_len)
}

fn matches_path_filter(path: &str, raw_filter: &str) -> bool {
    let path_lower = path.to_lowercase();
    let file_name_lower = path_lower.rsplit('/').next().unwrap_or(path_lower.as_str());
    let mut any_pattern = false;
    for raw_token in raw_filter.split(',') {
        let token = raw_token
            .trim()
            .replace('\\', "/")
            .trim_start_matches("./")
            .to_lowercase();
        if token.is_empty() {
            continue;
        }
        any_pattern = true;
        if token.contains(['*', '?']) {
            let normalized = token.replace("**/", "*");
            if wildcard_match(&normalized, &path_lower)
                || (!normalized.contains('/') && wildcard_match(&normalized, file_name_lower))
            {
                return true;
            }
        } else if token.starts_with('.') {
            if path_lower.ends_with(&token) || path_lower.contains(&token) {
                return true;
            }
        } else if path_lower.contains(&token) {
            return true;
        }
    }
    !any_pattern
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub(crate) fn project_scope(
    manager: &Projects,
    project: &str,
) -> Result<(ProjectRegistration, Vec<ConversationRegistration>), ApiError> {
    let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
    Ok((registry.project(project)?, registry.conversations(project)?))
}

pub(crate) fn validate_query(query: &str) -> Result<(), ApiError> {
    if query.chars().count() > 200 || query.chars().any(char::is_control) {
        return Err(ApiError::invalid());
    }
    Ok(())
}

pub(crate) fn excerpt(text: &str, query: &str, width: usize) -> String {
    let chars: Vec<_> = text.chars().collect();
    if chars.len() <= width {
        return text.to_owned();
    }
    let lowered = text.to_lowercase();
    let offset = lowered
        .find(&query.to_lowercase())
        .map(|byte| lowered[..byte].chars().count())
        .unwrap_or(0);
    let start = offset
        .saturating_sub(width / 3)
        .min(chars.len().saturating_sub(width));
    let end = (start + width).min(chars.len());
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        chars[start..end].iter().collect::<String>(),
        if end < chars.len() { "…" } else { "" }
    )
}

fn under(path: &FsPath, root: &FsPath) -> bool {
    if cfg!(windows) {
        let path = path_text(path).to_lowercase();
        let root = path_text(root).to_lowercase();
        path == root
            || path
                .strip_prefix(root.trim_end_matches('/'))
                .is_some_and(|suffix| suffix.starts_with('/'))
    } else {
        path.starts_with(root)
    }
}

pub(crate) fn path_text(path: &FsPath) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        if let Some(unc) = text.strip_prefix("//?/UNC/") {
            return format!("//{unc}");
        }
        if let Some(normal) = text.strip_prefix("//?/") {
            return normal.to_owned();
        }
    }
    text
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
