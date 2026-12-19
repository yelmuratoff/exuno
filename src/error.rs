use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}: {source}", .path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A refusal of `lib/helpers/backup.sh`, printed as `Error: <message>`.
    #[error("{0}")]
    Backup(String),
    #[error("Repository root not found: {}", .0.display())]
    ProjectRootNotFound(PathBuf),
    #[error("EXUNO_CONFIG_PATH is set but file not found: {}", .0.display())]
    ConfigPathNotFound(PathBuf),
    #[error("Manifest template {template}: {reason}")]
    Manifest { template: String, reason: String },
    #[error("Refusing to {action} {path}: {reason}")]
    UnsafeOutput {
        action: &'static str,
        path: String,
        reason: String,
    },
    /// A project config value the engine refuses, worded for the user.
    #[error("{0}")]
    Config(String),
    #[error("internal error: {0}")]
    TaskInternal(String),
    #[error("{0}")]
    TaskStalled(String),
    #[error("Claude exceeded the reserved budget")]
    TaskBudgetExceeded { cents: u32 },
    #[error("agent authentication failed. Sign in to the selected host and resume the task")]
    TaskAuthentication,
    #[error("usage: {0}")]
    TaskUsage(String),
    #[error("illegal transition: {0}")]
    TaskIllegalTransition(String),
    #[error(
        "{path} is locked: another exuno task process is writing this bundle; retry in a moment"
    )]
    TaskLockBusy { path: String },
    #[error("cannot read {path}: {reason}")]
    TaskCorruptState { path: String, reason: String },
    #[error("{path} has schema_version {found}; supported {supported}")]
    TaskUnsupportedSchema {
        path: String,
        found: u64,
        supported: u32,
    },
    #[error("stale state version: expected {expected}, found {found}")]
    TaskStaleVersion { expected: u64, found: u64 },
    #[error("proof missing: {0}")]
    TaskProofMissing(String),
    #[error("no bundle found: {0}")]
    TaskNoBundle(String),
}

impl Error {
    /// `TaskInternal` from anything printable: an I/O or JSON failure with no better name.
    pub fn task_internal(cause: impl std::fmt::Display) -> Self {
        Self::TaskInternal(cause.to_string())
    }

    /// The process exit status: 1 for every variant that existed before the task variants.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Io { .. }
            | Self::Backup(_)
            | Self::ProjectRootNotFound(_)
            | Self::ConfigPathNotFound(_)
            | Self::Manifest { .. }
            | Self::UnsafeOutput { .. }
            | Self::Config(_)
            | Self::TaskInternal(_)
            | Self::TaskStalled(_)
            | Self::TaskBudgetExceeded { .. }
            | Self::TaskAuthentication
            | Self::TaskCorruptState { .. }
            | Self::TaskUnsupportedSchema { .. } => 1,
            Self::TaskUsage(_) => 2,
            Self::TaskIllegalTransition(_) => 3,
            Self::TaskLockBusy { .. } | Self::TaskStaleVersion { .. } => 4,
            Self::TaskProofMissing(_) => 5,
            Self::TaskNoBundle(_) => 6,
        }
    }

    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub fn is_broken_pipe(&self) -> bool {
        matches!(self, Self::Io { source, .. } if source.kind() == std::io::ErrorKind::BrokenPipe)
    }
}

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn exit_codes_match_the_task_contract() {
        assert_eq!(Error::task_internal("x").exit_code(), 1);
        assert_eq!(Error::TaskStalled("x".into()).exit_code(), 1);
        assert_eq!(Error::TaskAuthentication.exit_code(), 1);
        assert_eq!(Error::TaskUsage("x".into()).exit_code(), 2);
        assert_eq!(Error::TaskIllegalTransition("x".into()).exit_code(), 3);
        assert_eq!(Error::TaskLockBusy { path: "p".into() }.exit_code(), 4);
        assert_eq!(
            Error::TaskStaleVersion {
                expected: 1,
                found: 2
            }
            .exit_code(),
            4
        );
        assert_eq!(Error::TaskProofMissing("x".into()).exit_code(), 5);
        assert_eq!(Error::TaskNoBundle("x".into()).exit_code(), 6);
        assert_eq!(
            Error::TaskCorruptState {
                path: "p".into(),
                reason: "r".into()
            }
            .exit_code(),
            1
        );
        assert_eq!(
            Error::TaskUnsupportedSchema {
                path: "p".into(),
                found: 2,
                supported: 1
            }
            .exit_code(),
            1
        );
        assert_eq!(Error::Config("x".into()).exit_code(), 1);
        assert_eq!(Error::Backup("x".into()).exit_code(), 1);
        assert_eq!(
            Error::task_internal("disk full").to_string(),
            "internal error: disk full"
        );
        assert_eq!(
            Error::TaskStalled("still failing".into()).to_string(),
            "still failing"
        );
    }
}
