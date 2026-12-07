//! Process-wide lifetime binding: everything this process starts afterwards,
//! including grandchildren that inherit membership, ends when this process ends
//! for any reason (normal exit, panic abort, crash or external termination).
//!
//! Windows uses one unnamed, non-inheritable kill-on-close Job Object that the
//! current process joins; its only handle is never closed by PrismLab, so the
//! operating system closes it, and terminates the tree, only at process exit.
//! Per-child Jobs created by [`ManagedProcess`] nest inside it and keep their
//! own explicit termination. Other platforms report [`DescendantBindingError::Unsupported`].
//!
//! Processes created on an Agent's behalf by unrelated system services (WMI,
//! Task Scheduler, out-of-process COM servers, an already running browser) are
//! not descendants and are outside this guarantee.
use std::sync::OnceLock;

use super::*;

#[cfg(windows)]
#[allow(unsafe_code)] // The single reviewed exception; see docs/development/ENGINEERING.md.
mod windows_job;

/// Stable diagnostic categories without OS error text or user data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescendantBindingError {
    /// Not implemented on this platform yet; descendants may outlive an abrupt exit.
    Unsupported,
    /// The operating system did not create the kill-on-close Job Object.
    CreateJob(io::ErrorKind),
    /// The Job Object was created but kill-on-close could not be configured.
    ConfigureJob(io::ErrorKind),
    /// This process could not join the Job, for example because an enclosing
    /// Job does not permit nesting (`PermissionDenied`).
    AssignProcess(io::ErrorKind),
}

impl DescendantBindingError {
    /// Stable machine-readable code for logs and status endpoints.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Unsupported => "descendant_binding_unsupported",
            Self::CreateJob(_) => "job_create_failed",
            Self::ConfigureJob(_) => "job_configure_failed",
            Self::AssignProcess(_) => "job_assign_failed",
        }
    }
}

impl fmt::Display for DescendantBindingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unsupported => {
                "binding started processes to this process's lifetime is not implemented on this platform"
            }
            Self::CreateJob(_) => "could not create the kill-on-close Windows Job Object",
            Self::ConfigureJob(_) => "could not configure the Windows Job Object to end its processes",
            Self::AssignProcess(_) => {
                "could not place this process in its kill-on-close Windows Job Object"
            }
        })
    }
}

impl Error for DescendantBindingError {}

/// What this process currently guarantees about the processes it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DescendantBindingStatus {
    /// [`bind_descendants_to_this_process`] has not been called in this process.
    NotRequested,
    /// Processes started from now on end when this process ends.
    Bound,
    /// The binding was requested and is unavailable; started processes can
    /// outlive an abrupt exit and need reconciliation on the next start.
    Unavailable(DescendantBindingError),
}

static BINDING: OnceLock<Result<(), DescendantBindingError>> = OnceLock::new();

/// Call once at service start-up, before any child process exists; children
/// created earlier keep their old membership. Later calls return the first
/// outcome without creating another Job. Failure leaves the process unchanged.
///
/// There is no unbind: closing the Job would terminate this process as well.
/// No breakaway is permitted, so nothing started below can opt out.
pub fn bind_descendants_to_this_process() -> Result<(), DescendantBindingError> {
    bind_once(&BINDING, attempt)
}

/// Reports the outcome of [`bind_descendants_to_this_process`] without
/// attempting a binding.
pub fn descendant_binding_status() -> DescendantBindingStatus {
    status_of(BINDING.get().copied())
}

fn bind_once(
    cell: &OnceLock<Result<(), DescendantBindingError>>,
    attempt: impl FnOnce() -> Result<(), DescendantBindingError>,
) -> Result<(), DescendantBindingError> {
    *cell.get_or_init(attempt)
}

fn status_of(outcome: Option<Result<(), DescendantBindingError>>) -> DescendantBindingStatus {
    match outcome {
        None => DescendantBindingStatus::NotRequested,
        Some(Ok(())) => DescendantBindingStatus::Bound,
        Some(Err(error)) => DescendantBindingStatus::Unavailable(error),
    }
}

#[cfg(windows)]
fn attempt() -> Result<(), DescendantBindingError> {
    windows_job::join_kill_on_close_job().map_err(|(stage, code)| classify(stage, code))
}

#[cfg(windows)]
pub(super) fn apply_pdf_limits(
    limits: super::PdfHelperLimits,
) -> Result<(), DescendantBindingError> {
    windows_job::join_pdf_helper_job(limits).map_err(|(stage, code)| classify(stage, code))
}

#[cfg(not(windows))]
fn attempt() -> Result<(), DescendantBindingError> {
    Err(DescendantBindingError::Unsupported)
}

/// The Job setup step that failed.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Create,
    Configure,
    Assign,
}

#[cfg(windows)]
fn classify(stage: Stage, hresult: i32) -> DescendantBindingError {
    let kind = os_error_kind(hresult);
    match stage {
        Stage::Create => DescendantBindingError::CreateJob(kind),
        Stage::Configure => DescendantBindingError::ConfigureJob(kind),
        Stage::Assign => DescendantBindingError::AssignProcess(kind),
    }
}

/// Win32 failures arrive as `HRESULT_FROM_WIN32` values; std categorizes the
/// underlying Win32 code, so unwrap that facility before mapping.
#[cfg(windows)]
fn os_error_kind(hresult: i32) -> io::ErrorKind {
    const FACILITY_WIN32_FAILURE: u32 = 0x8007_0000;
    let value = hresult as u32;
    let code = if value & 0xFFFF_0000 == FACILITY_WIN32_FAILURE {
        (value & 0xFFFF) as i32
    } else {
        hresult
    };
    io::Error::from_raw_os_error(code).kind()
}

#[cfg(test)]
#[path = "../tests/lifetime.rs"]
mod tests;
