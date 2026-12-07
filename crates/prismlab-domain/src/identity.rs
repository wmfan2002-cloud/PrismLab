use std::{error::Error, fmt, num::NonZeroU32, str::FromStr};

/// An identifier is opaque, nonempty and contains no whitespace or control characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityError {
    Empty,
    Whitespace,
    ControlCharacter,
}

impl fmt::Display for IdentityError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "identifier must not be empty",
            Self::Whitespace => "identifier must not contain whitespace",
            Self::ControlCharacter => "identifier must not contain control characters",
        })
    }
}

impl Error for IdentityError {}

fn validate_identity(value: &str) -> Result<(), IdentityError> {
    if value.is_empty() {
        return Err(IdentityError::Empty);
    }
    if value.chars().any(char::is_control) {
        return Err(IdentityError::ControlCharacter);
    }
    if value.chars().any(char::is_whitespace) {
        return Err(IdentityError::Whitespace);
    }
    Ok(())
}

macro_rules! identity {
    ($name:ident, $description:literal) => {
        #[doc = $description]
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Validates identifier syntax; does not establish existence or authority.
            pub fn new(value: impl Into<String>) -> Result<Self, IdentityError> {
                let value = value.into();
                validate_identity(&value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = IdentityError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }
    };
}

identity!(
    ProjectId,
    "Stable identity of a Project; not a filesystem path."
);
identity!(
    TaskId,
    "Stable identity of work across revisions and execution attempts."
);
identity!(
    RunId,
    "Identity of one execution attempt, not of a task or native session."
);
identity!(
    InstanceId,
    "Identity of a user-configured runtime instance, independent of role."
);
identity!(SessionId, "Lab-owned session registration identity.");
identity!(
    NativeSessionId,
    "Exact opaque session identity returned by a native runtime."
);
identity!(
    AuthorizationId,
    "Identity of an externally authorized, one-use execution decision."
);
identity!(SubmissionId, "Identity of one formal submission.");
identity!(ReviewId, "Identity of one acceptance decision.");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionError {
    Zero,
    Exhausted,
}

impl fmt::Display for RevisionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Zero => "revision number must be positive",
            Self::Exhausted => "revision number range is exhausted",
        })
    }
}

impl Error for RevisionError {}

/// Positive business revision; separate from persistence concurrency versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RevisionNumber(NonZeroU32);

impl RevisionNumber {
    pub fn new(value: u32) -> Result<Self, RevisionError> {
        NonZeroU32::new(value).map(Self).ok_or(RevisionError::Zero)
    }

    pub fn first() -> Self {
        Self(NonZeroU32::MIN)
    }

    pub fn get(self) -> u32 {
        self.0.get()
    }

    pub fn next(self) -> Result<Self, RevisionError> {
        self.get()
            .checked_add(1)
            .ok_or(RevisionError::Exhausted)
            .and_then(Self::new)
    }
}

#[cfg(test)]
#[path = "tests/identity.rs"]
mod tests;
