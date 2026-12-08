//! Resource limits for the fixed PDF helper, installed before it reads input.
//! This bounds resource consumption; it is not an OS security sandbox. macOS
//! has no reliable per-process address-space enforcement, so its parent must
//! monitor the owned process group's resident memory while the helper runs.
use std::{fmt, sync::OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfHelperLimits {
    pub memory_bytes: usize,
    pub cpu_seconds: u32,
}

impl Default for PdfHelperLimits {
    fn default() -> Self {
        Self {
            memory_bytes: 512 * 1024 * 1024,
            cpu_seconds: 8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfLimitError {
    InvalidLimits,
    Unsupported,
    ConfigureFailed,
    AlreadyConfigured,
}

impl fmt::Display for PdfLimitError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidLimits => "invalid PDF helper resource limits",
            Self::Unsupported => "PDF helper resource limits are unavailable on this platform",
            Self::ConfigureFailed => "PDF helper resource limits could not be installed",
            Self::AlreadyConfigured => {
                "PDF helper resource limits were already configured differently"
            }
        })
    }
}
impl std::error::Error for PdfLimitError {}

static LIMITS: OnceLock<(PdfHelperLimits, Result<(), PdfLimitError>)> = OnceLock::new();

/// Call only from the early single-purpose helper entry point. A failure must
/// end that process before reading untrusted document bytes. Never call this
/// from a service or an Agent process: the limits are process-wide and lasting.
pub fn limit_pdf_helper_current_process(limits: PdfHelperLimits) -> Result<(), PdfLimitError> {
    if !(16 * 1024 * 1024..=2 * 1024 * 1024 * 1024).contains(&limits.memory_bytes)
        || !(1..=60).contains(&limits.cpu_seconds)
    {
        return Err(PdfLimitError::InvalidLimits);
    }
    let (configured, outcome) = LIMITS.get_or_init(|| (limits, install(limits)));
    if *configured != limits {
        Err(PdfLimitError::AlreadyConfigured)
    } else {
        *outcome
    }
}

#[cfg(windows)]
fn install(limits: PdfHelperLimits) -> Result<(), PdfLimitError> {
    super::lifetime::apply_pdf_limits(limits).map_err(|_| PdfLimitError::ConfigureFailed)
}

#[cfg(unix)]
#[cfg(not(target_os = "macos"))]
fn install(limits: PdfHelperLimits) -> Result<(), PdfLimitError> {
    use nix::sys::resource::{Resource, setrlimit};
    setrlimit(
        Resource::RLIMIT_AS,
        limits.memory_bytes as u64,
        limits.memory_bytes as u64,
    )
    .map_err(|_| PdfLimitError::ConfigureFailed)?;
    setrlimit(
        Resource::RLIMIT_CPU,
        u64::from(limits.cpu_seconds),
        u64::from(limits.cpu_seconds),
    )
    .map_err(|_| PdfLimitError::ConfigureFailed)
}

#[cfg(target_os = "macos")]
fn install(limits: PdfHelperLimits) -> Result<(), PdfLimitError> {
    use nix::sys::resource::{Resource, setrlimit};
    // Darwin accepts RLIMIT_AS but does not enforce it consistently. Enforce
    // CPU in the helper and let its owner monitor process-group RSS instead.
    setrlimit(
        Resource::RLIMIT_CPU,
        u64::from(limits.cpu_seconds),
        u64::from(limits.cpu_seconds),
    )
    .map_err(|_| PdfLimitError::ConfigureFailed)
}

#[cfg(not(any(windows, unix)))]
fn install(_: PdfHelperLimits) -> Result<(), PdfLimitError> {
    Err(PdfLimitError::Unsupported)
}
