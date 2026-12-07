//! Safe local Chromium/Edge executable detection.
//!
//! Only checks filesystem paths with `is_file()`; NEVER invokes `--version` or
//! spawns executables (on Windows, `chrome.exe --version` / `msedge.exe --version`
//! can open a visible browser window).

use std::{
    collections::HashSet,
    env,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BrowserExecutable {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
}

/// Detects locally installed Chromium-family browsers without spawning them.
pub(crate) fn detect_browsers() -> Vec<BrowserExecutable> {
    let mut found = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut seen_ids = HashSet::new();

    if let Ok(raw) = env::var("PRISMLAB_BROWSER_PATH") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            push_if_executable(
                &mut found,
                &mut seen_paths,
                &mut seen_ids,
                "custom",
                "Configured Chromium",
                path,
                true,
            );
        }
    }

    #[cfg(target_os = "windows")]
    detect_windows(&mut found, &mut seen_paths, &mut seen_ids);

    #[cfg(target_os = "macos")]
    detect_macos(&mut found, &mut seen_paths, &mut seen_ids);

    #[cfg(all(unix, not(target_os = "macos")))]
    detect_linux(&mut found, &mut seen_paths, &mut seen_ids);

    found
}

/// Resolves a browser executable by optional preferred id or explicit path,
/// falling back to the highest-priority detected installation.
pub(crate) fn resolve_browser(preferred: Option<&str>) -> Option<BrowserExecutable> {
    let detected = detect_browsers();
    if let Some(pref) = preferred.map(str::trim).filter(|value| !value.is_empty()) {
        if let Some(matched) = detected
            .iter()
            .find(|item| item.id.eq_ignore_ascii_case(pref))
        {
            return Some(matched.clone());
        }
        let explicit = PathBuf::from(pref);
        if explicit.is_absolute() && explicit.is_file() {
            return Some(BrowserExecutable {
                id: "custom".to_owned(),
                label: "Configured Chromium".to_owned(),
                path: explicit,
            });
        }
    }
    detected.into_iter().next()
}

fn push_if_executable(
    out: &mut Vec<BrowserExecutable>,
    seen_paths: &mut HashSet<String>,
    seen_ids: &mut HashSet<String>,
    id: &str,
    label: &str,
    path: PathBuf,
    allow_duplicate_id: bool,
) {
    if !path.is_file() {
        return;
    }
    if !allow_duplicate_id && seen_ids.contains(id) {
        return;
    }
    let key = normalized_path_key(&path);
    if !seen_paths.insert(key) {
        return;
    }
    seen_ids.insert(id.to_owned());
    out.push(BrowserExecutable {
        id: id.to_owned(),
        label: label.to_owned(),
        path,
    });
}

fn normalized_path_key(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy();
    #[cfg(windows)]
    {
        text.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        text.into_owned()
    }
}

#[cfg(target_os = "windows")]
fn detect_windows(
    out: &mut Vec<BrowserExecutable>,
    seen_paths: &mut HashSet<String>,
    seen_ids: &mut HashSet<String>,
) {
    let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(|key| env::var_os(key))
        .map(PathBuf::from)
        .collect();

    let candidates: &[(&str, &str, &[&str])] = &[
        (
            "chrome",
            "Google Chrome",
            &["Google", "Chrome", "Application", "chrome.exe"],
        ),
        (
            "edge",
            "Microsoft Edge",
            &["Microsoft", "Edge", "Application", "msedge.exe"],
        ),
        (
            "chromium",
            "Chromium",
            &["Chromium", "Application", "chrome.exe"],
        ),
        (
            "brave",
            "Brave Browser",
            &["BraveSoftware", "Brave-Browser", "Application", "brave.exe"],
        ),
    ];

    for &(id, label, segments) in candidates {
        for root in &roots {
            let mut full = root.clone();
            for segment in segments {
                full.push(segment);
            }
            push_if_executable(out, seen_paths, seen_ids, id, label, full, false);
        }
    }

    if let Some(path_var) = env::var_os("PATH") {
        let path_candidates: &[(&str, &str, &[&str])] = &[
            (
                "chrome",
                "Google Chrome",
                &["chrome.exe", "google-chrome.exe"],
            ),
            ("edge", "Microsoft Edge", &["msedge.exe"]),
            ("chromium", "Chromium", &["chromium.exe"]),
            ("brave", "Brave Browser", &["brave.exe"]),
        ];
        let dirs: Vec<PathBuf> = env::split_paths(&path_var).collect();
        for &(id, label, names) in path_candidates {
            for dir in &dirs {
                for name in names {
                    push_if_executable(out, seen_paths, seen_ids, id, label, dir.join(name), false);
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn detect_macos(
    out: &mut Vec<BrowserExecutable>,
    seen_paths: &mut HashSet<String>,
    seen_ids: &mut HashSet<String>,
) {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }

    let candidates: &[(&str, &str, &[&str])] = &[
        (
            "chrome",
            "Google Chrome",
            &["Google Chrome.app", "Contents", "MacOS", "Google Chrome"],
        ),
        (
            "edge",
            "Microsoft Edge",
            &["Microsoft Edge.app", "Contents", "MacOS", "Microsoft Edge"],
        ),
        (
            "chromium",
            "Chromium",
            &["Chromium.app", "Contents", "MacOS", "Chromium"],
        ),
        (
            "brave",
            "Brave Browser",
            &["Brave Browser.app", "Contents", "MacOS", "Brave Browser"],
        ),
    ];

    for &(id, label, segments) in candidates {
        for root in &roots {
            let mut full = root.clone();
            for segment in segments {
                full.push(segment);
            }
            push_if_executable(out, seen_paths, seen_ids, id, label, full, false);
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect_linux(
    out: &mut Vec<BrowserExecutable>,
    seen_paths: &mut HashSet<String>,
    seen_ids: &mut HashSet<String>,
) {
    let mut dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|raw| env::split_paths(&raw).collect())
        .unwrap_or_default();
    for fallback in [
        "/usr/bin",
        "/usr/local/bin",
        "/snap/bin",
        "/opt/google/chrome",
        "/opt/microsoft/msedge",
        "/opt/brave.com/brave",
    ] {
        dirs.push(PathBuf::from(fallback));
    }

    let candidates: &[(&str, &str, &[&str])] = &[
        (
            "chrome",
            "Google Chrome",
            &["google-chrome", "google-chrome-stable", "chrome"],
        ),
        (
            "edge",
            "Microsoft Edge",
            &["microsoft-edge", "microsoft-edge-stable"],
        ),
        ("chromium", "Chromium", &["chromium", "chromium-browser"]),
        ("brave", "Brave Browser", &["brave-browser", "brave"]),
    ];

    for &(id, label, names) in candidates {
        for dir in &dirs {
            for name in names {
                push_if_executable(out, seen_paths, seen_ids, id, label, dir.join(name), false);
            }
        }
    }
}
