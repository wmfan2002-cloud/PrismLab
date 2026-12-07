use std::{ffi::OsString, fmt, path::PathBuf};

use prismlab_domain::{InstanceId, NativeSessionId, RunId, SessionId, TaskId};
use prismlab_runtime::process::ProcessLimits;

/// Protocol selection is independent of the instance's coordinator/worker role.
#[derive(Clone, PartialEq, Eq)]
pub enum Runtime {
    Codex,
    /// Each Claude run owns a dedicated stream and fresh input UUID.
    Claude {
        native_session: NativeSessionId,
        input_uuid: String,
    },
}

impl Runtime {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude { .. } => "claude",
        }
    }
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A verified runtime-specific state redirection mechanism. The host inserts the
/// private session directory as this variable's value, never copies a user home.
/// The launch policy must validate the evidence for the exact version/platform;
/// a nonempty string alone is not a capability approval.
#[derive(Clone)]
pub struct PrivateStateBinding {
    pub environment_variable: OsString,
    pub evidence: String,
}

impl fmt::Debug for PrivateStateBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateStateBinding(<redacted>)")
    }
}

/// Complete caller-approved launch request. Paths/argv are not shell strings.
/// Session/run/attempt IDs are fixed before creating any external process.
#[derive(Clone)]
pub struct LaunchPlan {
    pub session: SessionId,
    pub attempt: String,
    pub task: TaskId,
    pub run: RunId,
    pub instance: InstanceId,
    pub runtime: Runtime,
    pub runtime_version: String,
    pub executable: PathBuf,
    pub arguments: Vec<OsString>,
    pub environment: Vec<(OsString, OsString)>,
    pub private_state: PrivateStateBinding,
    /// None creates a new Lab session. Some uses a previously verified exact
    /// native session; the verification must already exist in the private store.
    pub resume_verification: Option<String>,
}

impl fmt::Debug for LaunchPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchPlan")
            .field("runtime", &self.runtime)
            .field("resuming", &self.resume_verification.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchDenied;

/// An independent gate for starting a specific program. Existing task dispatch
/// authorization never authorizes an arbitrary executable or configuration.
pub trait LaunchPolicy {
    fn authorize_launch(
        &self,
        plan: &LaunchPlan,
        workspace: &std::path::Path,
        private_state: &std::path::Path,
    ) -> Result<(), LaunchDenied>;
}

/// Opaque handles understood only by the injected application policy.
pub struct HostCredentials {
    pub dispatcher: String,
    pub runtime: String,
}

impl fmt::Debug for HostCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostCredentials(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HostLimits {
    pub processes: usize,
    /// Bounds notifications awaiting a turn/start response and therefore a
    /// reliable fixed turn binding. Overflow stops delivery and requires review.
    pub pending_native_events: usize,
    pub process: ProcessLimits,
}

impl Default for HostLimits {
    fn default() -> Self {
        Self {
            processes: 16,
            pending_native_events: 64,
            process: ProcessLimits::default(),
        }
    }
}
