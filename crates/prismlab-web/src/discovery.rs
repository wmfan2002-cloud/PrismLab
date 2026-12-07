//! A shared, read-only executable search snapshot. Configuration roots remain
//! those supplied by the launcher; refresh changes only discovery directories.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

use prismlab_host::agent_config::{FreshSearchPath, fresh_search_path};

const REFRESH_INTERVAL: Duration = Duration::from_secs(30);

struct Snapshot {
    paths: FreshSearchPath,
    refreshed: Option<Instant>,
}

pub(crate) struct SearchPaths {
    snapshot: Mutex<Snapshot>,
    refreshable: bool,
    process_path: Vec<PathBuf>,
}

impl SearchPaths {
    pub(crate) fn live(path: Vec<PathBuf>) -> Self {
        Self::new(path, true)
    }

    /// Injected environments keep their established search boundary. Normal
    /// service startup explicitly enables the public OS-directory refresh.
    pub(crate) fn fixed(path: Vec<PathBuf>) -> Self {
        Self::new(path, false)
    }

    fn new(path: Vec<PathBuf>, refreshable: bool) -> Self {
        Self {
            snapshot: Mutex::new(Snapshot {
                paths: FreshSearchPath {
                    path: path.clone(),
                    notices: Vec::new(),
                    variables: BTreeMap::new(),
                },
                refreshed: None,
            }),
            refreshable,
            process_path: path,
        }
    }

    pub(crate) fn refresh(&self, force: bool) -> FreshSearchPath {
        let mut snapshot = self
            .snapshot
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.refreshable
            && (force
                || snapshot
                    .refreshed
                    .is_none_or(|at| at.elapsed() >= REFRESH_INTERVAL))
        {
            // Start from the launcher's original PATH each time so removed
            // registry entries do not survive a later explicit refresh.
            let refreshed = fresh_search_path(&self.process_path);
            if refreshed.notices.is_empty() {
                snapshot.paths = refreshed;
            } else {
                // Keep the last good registry snapshot if the OS lookup is
                // temporarily unavailable, and surface its diagnostic.
                let mut fallback = snapshot.paths.clone();
                fallback.notices = refreshed.notices;
                snapshot.paths = fallback;
            }
            snapshot.refreshed = Some(Instant::now());
        }
        snapshot.paths.clone()
    }
}
