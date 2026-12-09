//! Read-only resource observations of an existing ManagedProcess owner.
//! A PID alone is never a capability. Clones become invalid before their
//! owning child handle is released, and sampling never waits for or kills it.

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(any(windows, target_os = "macos"))]
use std::sync::Mutex;

use serde::Serialize;

#[cfg(target_os = "macos")]
mod macos_ps;
#[cfg(windows)]
mod windows_job;
#[cfg(windows)]
mod windows_reader;

#[cfg(any(windows, target_os = "macos"))]
const MAX_PROCESS_ROWS: usize = 128;

struct ResourceOwner {
    pid: u32,
    live: AtomicBool,
    #[cfg(windows)]
    job: Option<Arc<win32job::Job>>,
    #[cfg(windows)]
    history: Mutex<windows_reader::History>,
    #[cfg(target_os = "macos")]
    history: Mutex<macos_ps::History>,
}

/// A read capability issued only by a live ManagedProcess. It contains no
/// process-control handle, command, environment or external-PID constructor.
#[derive(Clone)]
pub struct OwnedProcessView {
    owner: Arc<ResourceOwner>,
}

impl fmt::Debug for OwnedProcessView {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OwnedProcessView")
            .field("pid", &self.owner.pid)
            .field("live", &self.is_live())
            .finish_non_exhaustive()
    }
}

impl OwnedProcessView {
    pub(super) fn new(pid: u32) -> Self {
        Self {
            owner: Arc::new(ResourceOwner {
                pid,
                live: AtomicBool::new(true),
                #[cfg(windows)]
                job: None,
                #[cfg(windows)]
                history: Mutex::new(windows_reader::History::default()),
                #[cfg(target_os = "macos")]
                history: Mutex::new(macos_ps::History::default()),
            }),
        }
    }
    #[cfg(windows)]
    fn from_job(pid: u32, job: Option<Arc<win32job::Job>>) -> Self {
        Self {
            owner: Arc::new(ResourceOwner {
                pid,
                live: AtomicBool::new(true),
                job,
                history: Mutex::new(windows_reader::History::default()),
            }),
        }
    }
    pub(super) fn ended(&self) {
        self.owner.live.store(false, Ordering::Release);
    }
    pub fn is_live(&self) -> bool {
        self.owner.live.load(Ordering::Acquire)
    }
    /// Identity of this actual owner, not equality of two PID numbers.
    pub fn same_owner(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.owner, &other.owner)
    }

    /// Call only on the background/evidence worker after releasing the actor.
    /// Windows combines exact owned Job membership with .NET process counters.
    /// macOS reads members of the dedicated process group created for this owner.
    pub fn sample(&self) -> ProcessResourceReading {
        if !self.is_live() {
            return ProcessResourceReading::empty(ProcessResourceState::Ended);
        }
        #[cfg(windows)]
        let reading = {
            let Ok(mut history) = self.owner.history.lock() else {
                return ProcessResourceReading::empty(ProcessResourceState::Unavailable);
            };
            windows_reader::sample(self, &mut history)
        };
        #[cfg(target_os = "macos")]
        let reading = {
            let Ok(mut history) = self.owner.history.lock() else {
                return ProcessResourceReading::empty(ProcessResourceState::Unavailable);
            };
            macos_ps::sample(self, &mut history)
        };
        #[cfg(all(not(windows), not(target_os = "macos")))]
        let reading = ProcessResourceReading::empty(ProcessResourceState::Unavailable);
        // A close raced with the read: do not return it as a current sample.
        if self.is_live() {
            reading
        } else {
            ProcessResourceReading::empty(ProcessResourceState::Ended)
        }
    }
}

#[cfg(windows)]
pub(super) use windows_job::ResourceJob;

pub(super) fn for_child(child: &dyn process_wrap::std::ChildWrapper) -> OwnedProcessView {
    #[cfg(windows)]
    if let Some(view) = windows_job::view(child) {
        return view;
    }
    OwnedProcessView::new(child.id())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessResourceState {
    Observed,
    Partial,
    Ended,
    NotObserved,
    IdentityUnavailable,
    Unavailable,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessResourceRow {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub root: bool,
    /// 100% is one logical CPU; this is not machine-normalized.
    pub cpu_percent: Option<f64>,
    pub cpu_interval_ms: Option<u64>,
    pub memory_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessResourceReading {
    pub source: &'static str,
    pub state: ProcessResourceState,
    pub observed_at_ms: Option<u64>,
    pub cpu_percent: Option<f64>,
    /// Complete resident-set sum; shared mappings can count in several PIDs.
    pub memory_bytes: Option<u64>,
    /// Minimum of the successful per-process CPU counter intervals.
    pub sample_interval_ms: Option<u64>,
    pub process_count: usize,
    pub uncertain_process_count: usize,
    pub list_truncated: bool,
    pub processes: Vec<ProcessResourceRow>,
}

impl ProcessResourceReading {
    fn empty(state: ProcessResourceState) -> Self {
        Self {
            source: if cfg!(windows) {
                "windows_job_dotnet"
            } else if cfg!(target_os = "macos") {
                "macos_process_group_ps"
            } else {
                "unavailable"
            },
            state,
            observed_at_ms: None,
            cpu_percent: None,
            memory_bytes: None,
            sample_interval_ms: None,
            process_count: 0,
            uncertain_process_count: 0,
            list_truncated: false,
            processes: Vec::new(),
        }
    }
}
