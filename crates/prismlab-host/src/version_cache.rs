//! Successful, explicitly requested version observations only. File metadata
//! invalidates a replaced binary/CLI entry; expiry covers runtime dependencies
//! that can change without replacing that entry. No configuration is read.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

const TTL: Duration = Duration::from_secs(120);
const MAX_ENTRIES: usize = 256;

#[derive(PartialEq, Eq)]
struct FileIdentity {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

struct Entry {
    family: &'static str,
    files: Vec<FileIdentity>,
    observed: Instant,
    version: String,
}

static CACHE: OnceLock<Mutex<Vec<Entry>>> = OnceLock::new();

fn identity(paths: &[&Path]) -> Option<Vec<FileIdentity>> {
    paths
        .iter()
        .map(|path| {
            let path = path.canonicalize().ok()?;
            let metadata = path.metadata().ok()?;
            metadata.is_file().then_some(FileIdentity {
                path,
                bytes: metadata.len(),
                modified: metadata.modified().ok()?,
            })
        })
        .collect()
}

pub(crate) fn probe<E>(
    family: &'static str,
    paths: &[&Path],
    observe: impl FnOnce() -> Result<String, E>,
) -> Result<String, E> {
    let files = identity(paths);
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Some(files) = &files
        && let Ok(mut entries) = cache.lock()
    {
        entries.retain(|entry| entry.observed.elapsed() < TTL);
        if let Some(entry) = entries
            .iter()
            .find(|entry| entry.family == family && entry.files == *files)
        {
            return Ok(entry.version.clone());
        }
    }
    let version = observe()?;
    if let Some(files) = files
        && identity(paths).as_ref() == Some(&files)
        && let Ok(mut entries) = cache.lock()
    {
        entries.retain(|entry| {
            entry.observed.elapsed() < TTL && !(entry.family == family && entry.files == files)
        });
        if entries.len() >= MAX_ENTRIES {
            entries.remove(0);
        }
        entries.push(Entry {
            family,
            files,
            observed: Instant::now(),
            version: version.clone(),
        });
    }
    Ok(version)
}
