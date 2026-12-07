use std::{error::Error, fmt};

use crate::{InstanceId, NativeSessionId, ProjectId, SessionId};

/// Immutable identity binding for a session the application created and registered.
///
/// The application must establish provenance and persist this record. Constructing
/// the value does not prove Lab ownership or authorize opening a native session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRegistration {
    project_id: ProjectId,
    instance_id: InstanceId,
    session_id: SessionId,
    native_session_id: NativeSessionId,
}

impl SessionRegistration {
    pub fn record_created(
        project_id: ProjectId,
        instance_id: InstanceId,
        session_id: SessionId,
        native_session_id: NativeSessionId,
    ) -> Self {
        Self {
            project_id,
            instance_id,
            session_id,
            native_session_id,
        }
    }

    pub fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    pub fn instance_id(&self) -> &InstanceId {
        &self.instance_id
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub fn native_session_id(&self) -> &NativeSessionId {
        &self.native_session_id
    }

    /// Requires the exact registered identity, never a native "latest session" lookup.
    pub fn validate_resume(
        &self,
        project_id: &ProjectId,
        instance_id: &InstanceId,
        session_id: &SessionId,
        native_session_id: &NativeSessionId,
    ) -> Result<(), SessionMismatch> {
        if project_id != &self.project_id {
            return Err(SessionMismatch::Project);
        }
        if instance_id != &self.instance_id {
            return Err(SessionMismatch::Instance);
        }
        if session_id != &self.session_id {
            return Err(SessionMismatch::LabSession);
        }
        if native_session_id != &self.native_session_id {
            return Err(SessionMismatch::NativeSession);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionMismatch {
    Project,
    Instance,
    LabSession,
    NativeSession,
}

impl fmt::Display for SessionMismatch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Project => "resume target belongs to another project",
            Self::Instance => "resume target belongs to another instance",
            Self::LabSession => "resume target does not match the Lab session",
            Self::NativeSession => "resume target does not match the registered native session",
        })
    }
}

impl Error for SessionMismatch {}

#[cfg(test)]
#[path = "tests/session.rs"]
mod tests;
