//! Deterministic advisory overlap detection for writes in a shared workspace.
//!
//! These warnings describe path overlap only. They do not reserve files, serialize
//! agents, or change the shared-workspace execution model.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A task/run's declared workspace-relative write paths.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct WriteScopeClaim {
    pub task_id: String,
    pub run_id: Option<String>,
    pub instance_id: Option<String>,
    pub label: Option<String>,
    pub scopes: Vec<String>,
}

/// The relationship that makes two normalized scopes overlap.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WriteScopeOverlapKind {
    /// Both claims identify the same normalized path.
    ExactFile,
    /// One claim identifies a parent path of the other's scope.
    ParentDirectory,
    /// At least one claim covers the workspace root.
    WorkspaceWide,
}

/// Identity and optional display metadata for one overlapping task/run.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WriteScopeParticipant {
    pub task_id: String,
    pub run_id: Option<String>,
    pub instance_id: Option<String>,
    pub label: Option<String>,
}

/// A stable, non-blocking warning for a set of overlapping task/run claims.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct WriteScopeWarning {
    pub normalized_scope: String,
    pub overlap_kind: WriteScopeOverlapKind,
    pub participants: Vec<WriteScopeParticipant>,
    pub summary: String,
}

/// Normalize a workspace-relative path, rejecting absolute or traversing paths.
///
/// Empty strings are ignored. `.` and `./` identify the workspace root. The
/// function is lexical and performs no filesystem access.
pub fn normalize_write_scope(raw: &str) -> Option<String> {
    normalize_write_scope_with_case(raw, false)
}

fn normalize_write_scope_with_case(raw: &str, case_insensitive: bool) -> Option<String> {
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return None;
    }

    let mut path = raw.replace('\\', "/");
    // Check before collapsing separators so UNC and other rooted paths cannot
    // become indistinguishable from safe workspace-relative paths.
    if path.starts_with('/') {
        return None;
    }
    while path.ends_with('/') {
        path.pop();
    }
    let path = if path == "*" || path == "**" {
        return Some(".".to_owned());
    } else if let Some(directory) = path.strip_suffix("/**") {
        directory
    } else if let Some(directory) = path.strip_suffix("/*") {
        directory
    } else {
        path.as_str()
    };
    if path
        .chars()
        .any(|character| matches!(character, '*' | '?' | '['))
    {
        return None;
    }
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." || segment.contains(':') {
            return None;
        }
        segments.push(segment);
    }
    let normalized = if segments.is_empty() {
        ".".to_owned()
    } else {
        segments.join("/")
    };

    if case_insensitive {
        Some(normalized.to_lowercase())
    } else {
        Some(normalized)
    }
}

/// Find normalized write-scope overlaps without mutating or blocking any claim.
///
/// Claims with the same `task_id` and `run_id` are one participant: repeated
/// scopes are deduplicated, and a run never warns against its own other scopes.
/// Set `case_insensitive` explicitly to select Windows-like or POSIX-like path
/// comparison independently of the platform running this function.
pub fn detect_write_scope_warnings(
    claims: &[WriteScopeClaim],
    case_insensitive: bool,
) -> Vec<WriteScopeWarning> {
    let mut participants: BTreeMap<
        (String, Option<String>),
        (WriteScopeParticipant, BTreeSet<String>),
    > = BTreeMap::new();

    for claim in claims {
        let identity = (claim.task_id.clone(), claim.run_id.clone());
        let participant = WriteScopeParticipant {
            task_id: claim.task_id.clone(),
            run_id: claim.run_id.clone(),
            instance_id: claim.instance_id.clone(),
            label: claim.label.clone(),
        };
        let entry = participants
            .entry(identity)
            .or_insert_with(|| (participant.clone(), BTreeSet::new()));
        // If duplicated records disagree on display metadata, the lexicographic
        // minimum wins so input ordering cannot change the rendered warning.
        if participant < entry.0 {
            entry.0 = participant;
        }
        for raw_scope in &claim.scopes {
            if let Some(scope) = normalize_write_scope_with_case(raw_scope, case_insensitive) {
                entry.1.insert(scope);
            }
        }
    }

    let claims: Vec<_> = participants
        .into_values()
        .filter(|(_, scopes)| !scopes.is_empty())
        .collect();
    let mut grouped: BTreeMap<(String, WriteScopeOverlapKind), BTreeSet<WriteScopeParticipant>> =
        BTreeMap::new();

    for left_index in 0..claims.len() {
        for right_index in (left_index + 1)..claims.len() {
            let (left_participant, left_scopes) = &claims[left_index];
            let (right_participant, right_scopes) = &claims[right_index];
            for left_scope in left_scopes {
                for right_scope in right_scopes {
                    if let Some((scope, kind)) = overlap(left_scope, right_scope) {
                        let participants = grouped.entry((scope, kind)).or_default();
                        participants.insert(left_participant.clone());
                        participants.insert(right_participant.clone());
                    }
                }
            }
        }
    }

    grouped
        .into_iter()
        .map(|((normalized_scope, overlap_kind), participants)| {
            let participants: Vec<_> = participants.into_iter().collect();
            let participant_count = participants.len();
            let relationship = match overlap_kind {
                WriteScopeOverlapKind::ExactFile => "the same path",
                WriteScopeOverlapKind::ParentDirectory => "a parent-directory path",
                WriteScopeOverlapKind::WorkspaceWide => "the workspace root",
            };
            WriteScopeWarning {
                summary: format!(
                    "{participant_count} active task runs have overlapping write scopes at `{normalized_scope}` ({relationship})."
                ),
                normalized_scope,
                overlap_kind,
                participants,
            }
        })
        .collect()
}

fn overlap(left: &str, right: &str) -> Option<(String, WriteScopeOverlapKind)> {
    if left == "." || right == "." {
        return Some((".".to_owned(), WriteScopeOverlapKind::WorkspaceWide));
    }
    if left == right {
        return Some((left.to_owned(), WriteScopeOverlapKind::ExactFile));
    }
    if is_parent_scope(left, right) {
        return Some((left.to_owned(), WriteScopeOverlapKind::ParentDirectory));
    }
    if is_parent_scope(right, left) {
        return Some((right.to_owned(), WriteScopeOverlapKind::ParentDirectory));
    }
    None
}

fn is_parent_scope(parent: &str, child: &str) -> bool {
    child
        .strip_prefix(parent)
        .is_some_and(|remainder| remainder.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::{
        WriteScopeClaim, WriteScopeOverlapKind, detect_write_scope_warnings, normalize_write_scope,
    };

    fn claim(task_id: &str, scopes: &[&str]) -> WriteScopeClaim {
        WriteScopeClaim {
            task_id: task_id.to_owned(),
            run_id: Some(format!("run-{task_id}")),
            instance_id: Some(format!("instance-{task_id}")),
            label: Some(format!("Agent {task_id}")),
            scopes: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
        }
    }

    #[test]
    fn detects_exact_matches() {
        let warnings = detect_write_scope_warnings(
            &[
                claim("task-a", &["src/app.tsx"]),
                claim("task-b", &["src/app.tsx"]),
            ],
            false,
        );

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].normalized_scope, "src/app.tsx");
        assert_eq!(warnings[0].overlap_kind, WriteScopeOverlapKind::ExactFile);
        assert_eq!(warnings[0].participants.len(), 2);
    }

    #[test]
    fn detects_parent_directory_containment() {
        let warnings = detect_write_scope_warnings(
            &[
                claim("task-a", &["web/src/chat"]),
                claim("task-b", &["web/src/chat/ProjectChat.tsx"]),
            ],
            false,
        );

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].normalized_scope, "web/src/chat");
        assert_eq!(
            warnings[0].overlap_kind,
            WriteScopeOverlapKind::ParentDirectory
        );
    }

    #[test]
    fn sibling_prefixes_do_not_overlap() {
        let warnings = detect_write_scope_warnings(
            &[
                claim("task-a", &["web/src/chat"]),
                claim("task-b", &["web/src/chat-extra/foo.ts"]),
            ],
            false,
        );

        assert!(warnings.is_empty());
    }

    #[test]
    fn scopes_within_one_task_run_never_warn_against_themselves() {
        let warnings = detect_write_scope_warnings(
            &[claim(
                "task-a",
                &["web/src/chat", "web/src/chat/file.ts", "web/src/chat"],
            )],
            false,
        );

        assert!(warnings.is_empty());
    }

    #[test]
    fn normalizes_windows_separators_and_selectable_case_semantics() {
        assert_eq!(
            normalize_write_scope(r".\Web\\SRC\App.tsx"),
            Some("Web/SRC/App.tsx".into())
        );

        let claims = [
            claim("task-a", &[r"Web\SRC\App.tsx"]),
            claim("task-b", &["web/src/app.tsx"]),
        ];
        assert!(detect_write_scope_warnings(&claims, false).is_empty());

        let warnings = detect_write_scope_warnings(&claims, true);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].normalized_scope, "web/src/app.tsx");
    }

    #[test]
    fn normalizes_dot_segments_without_changing_workspace_root_semantics() {
        assert_eq!(
            normalize_write_scope("src/./app.tsx"),
            Some("src/app.tsx".into())
        );
        assert_eq!(normalize_write_scope("src/."), Some("src".into()));
        assert_eq!(normalize_write_scope("."), Some(".".into()));
        assert_eq!(normalize_write_scope("./"), Some(".".into()));
        assert_eq!(
            normalize_write_scope(".//./src/app.tsx"),
            Some("src/app.tsx".into())
        );
    }

    #[test]
    fn rejects_traversal_and_external_paths() {
        for unsafe_scope in [
            "../outside",
            "src/../outside",
            "/etc/passwd",
            r"C:\outside\file.txt",
            "C:/outside/file.txt",
            r"\\server\share\file.txt",
            ".//./C:/outside",
            r".\\.\C:\outside",
            "src/app.tsx:stream",
            "src/a\0b",
        ] {
            assert_eq!(normalize_write_scope(unsafe_scope), None, "{unsafe_scope}");
        }
        assert_eq!(
            normalize_write_scope("./src//lib.rs/"),
            Some("src/lib.rs".into())
        );

        let warnings = detect_write_scope_warnings(
            &[
                claim("task-a", &["../outside"]),
                claim("task-b", &["../outside"]),
            ],
            false,
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn workspace_root_overlaps_all_scopes() {
        let warnings = detect_write_scope_warnings(
            &[claim("task-a", &["."]), claim("task-b", &["src/foo.rs"])],
            false,
        );

        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].normalized_scope, ".");
        assert_eq!(
            warnings[0].overlap_kind,
            WriteScopeOverlapKind::WorkspaceWide
        );
    }

    #[test]
    fn normalizes_trailing_globs_and_detects_their_directory_scope() {
        assert_eq!(normalize_write_scope("*"), Some(".".into()));
        assert_eq!(normalize_write_scope("**"), Some(".".into()));
        assert_eq!(normalize_write_scope("src/*"), Some("src".into()));
        assert_eq!(normalize_write_scope("src/**"), Some("src".into()));

        let warnings = detect_write_scope_warnings(
            &[
                claim("task-a", &["src/**"]),
                claim("task-b", &["src/lib.rs"]),
            ],
            true,
        );
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].normalized_scope, "src");
        assert_eq!(
            warnings[0].overlap_kind,
            WriteScopeOverlapKind::ParentDirectory
        );

        let single_level_glob = detect_write_scope_warnings(
            &[
                claim("task-c", &["src/*"]),
                claim("task-d", &["src/lib.rs"]),
            ],
            true,
        );
        assert_eq!(single_level_glob.len(), 1);
        assert_eq!(single_level_glob[0].normalized_scope, "src");

        for workspace_glob in ["*", "**"] {
            let root_warning = detect_write_scope_warnings(
                &[
                    claim("task-root", &[workspace_glob]),
                    claim("task-file", &["src/lib.rs"]),
                ],
                true,
            );
            assert_eq!(root_warning.len(), 1, "{workspace_glob}");
            assert_eq!(root_warning[0].normalized_scope, ".");
            assert_eq!(
                root_warning[0].overlap_kind,
                WriteScopeOverlapKind::WorkspaceWide
            );
        }
    }

    #[test]
    fn rejects_glob_wildcards_inside_paths() {
        for scope in ["src/**/lib.rs", "src/file?.rs", "src/[ab].rs"] {
            assert_eq!(normalize_write_scope(scope), None, "{scope}");
        }
    }

    #[test]
    fn groups_three_way_overlaps_with_stable_participants_and_order() {
        let claims = [
            claim("task-c", &["src/lib.rs", "src"]),
            claim("task-a", &["src"]),
            claim("task-b", &["src/lib.rs"]),
        ];
        let warnings = detect_write_scope_warnings(&claims, false);

        let parent_overlap = warnings
            .iter()
            .find(|warning| warning.overlap_kind == WriteScopeOverlapKind::ParentDirectory)
            .expect("directory containment should be reported");
        assert_eq!(parent_overlap.normalized_scope, "src");
        assert_eq!(parent_overlap.participants.len(), 3);
        assert_eq!(parent_overlap.participants[0].task_id, "task-a");

        let reordered = [claims[2].clone(), claims[1].clone(), claims[0].clone()];
        assert_eq!(warnings, detect_write_scope_warnings(&reordered, false));
    }
}
