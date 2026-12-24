use std::io::ErrorKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitContainmentState {
    TerminatedUnreaped,
    PotentiallyRunning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitCredentialHelperFailure {
    NotAdmitted,
    DiscoveryFailed,
}

impl GitCredentialHelperFailure {
    pub fn public_message(self) -> &'static str {
        match self {
            Self::NotAdmitted => {
                "Your configured Git credential helper is not admitted by Sage (supported: manager, osxkeychain, libsecret, gnome-keyring, wincred, cache). Use the terminal for Git here."
            }
            Self::DiscoveryFailed => {
                "Host credential helper discovery failed; Git could not authenticate with the remote. Check your Git config or use the terminal."
            }
        }
    }
}

/// Refused because Git would reach repository data other than the opened
/// folder's own `.git` directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryLayout {
    NestedRoot,
    /// A linked worktree, a `gitdir:` file or a `commondir` pointer.
    ExternalGitDir,
}

impl RepositoryLayout {
    pub fn public_message(self) -> &'static str {
        match self {
            Self::NestedRoot => {
                "This folder is inside a parent Git repository. Open the repository root to use Git."
            }
            Self::ExternalGitDir => {
                "This folder's Git data is not its own .git directory, as in a linked worktree or submodule. Open the repository root to use Git."
            }
        }
    }
}

/// A failed database operation. sage-core does not link SQLite, so the
/// driver's error is held here opaquely; `sage-db` makes these from its
/// rusqlite errors. `Display`, `Debug` and `source` read through to the
/// driver's error, so logs and messages read as they did when `AppError`
/// held it directly. `AppError::source` is this wrapper, so reach the driver's
/// error with [`DatabaseError::downcast_ref`].
pub struct DatabaseError(Box<dyn std::error::Error + Send + Sync + 'static>);

impl DatabaseError {
    pub fn new(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        Self(Box::new(error))
    }

    /// The driver's error, for callers that tell SQLite failures apart.
    pub fn downcast_ref<E: std::error::Error + 'static>(&self) -> Option<&E> {
        self.0.downcast_ref()
    }
}

impl std::fmt::Display for DatabaseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

impl std::fmt::Debug for DatabaseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, formatter)
    }
}

impl std::error::Error for DatabaseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("database operation failed: {0}")]
    Database(#[source] DatabaseError),

    #[error("unknown harness: {0}")]
    UnknownHarness(String),

    #[error("harness is not available: {0}")]
    HarnessUnavailable(String),

    #[error("Mixed line endings require a read-only viewer")]
    MixedLineEndings,

    #[error("invalid request: {0}")]
    InvalidRequest(String),

    #[error("unsupported operation: {0}")]
    Unsupported(String),

    #[error("filesystem operation failed: {0}")]
    Io(#[from] std::io::Error),

    #[error("resource limit exceeded: {0}")]
    ResourceLimit(String),

    #[error("Git operation failed: {0}")]
    Git(String),

    /// Refused because the repository's own config names a program Git would
    /// run. The message is safe to show to the user.
    #[error("{0}")]
    UnsafeRepositoryConfig(String),

    #[error("{}", .0.public_message())]
    RepositoryOutsideRoot(RepositoryLayout),

    #[error("{}", .0.public_message())]
    GitCredentialHelper(GitCredentialHelperFailure),

    #[error("Git mutation effect is unknown: {0}")]
    GitEffectUnknown(String),

    #[error("Git was stopped after {seconds} seconds: {detail}")]
    GitTimedOut {
        seconds: u64,
        may_be_done: bool,
        detail: String,
    },

    #[error("Git process containment is active: {message}")]
    GitContainment {
        state: GitContainmentState,
        message: String,
    },

    #[error(
        "this Sage profile was written by a newer version of Sage (data version \
         {stored_version}; this version reads up to {supported_version}) and was left unchanged"
    )]
    NewerProfile {
        stored_version: i64,
        supported_version: u32,
    },

    /// The detail is for logs only; `public_message` redacts it.
    #[error("background task ended before finishing: {0}")]
    TaskInterrupted(String),
}

/// `ERROR_SHARING_VIOLATION` and `ERROR_UNABLE_TO_REMOVE_REPLACED`: nothing was changed.
const IN_USE_ON_WINDOWS: [i32; 2] = [32, 1175];

impl AppError {
    pub fn is_file_in_use(&self) -> bool {
        let code = match self {
            Self::Io(error) => error.raw_os_error(),
            _ => None,
        };
        cfg!(windows) && code.is_some_and(|code| IN_USE_ON_WINDOWS.contains(&code))
    }

    pub fn public_message(&self) -> String {
        match self {
            Self::InvalidRequest(message) => message.clone(),
            Self::TaskInterrupted(_) => "Sage could not finish this change; try again.".into(),
            Self::Database(_) => "Sage could not save this change; try again.".into(),
            Self::GitTimedOut {
                seconds,
                may_be_done: true,
                ..
            } => format!(
                "Git took longer than {seconds} seconds, so Sage stopped it. Part of it may \
                 already be done. Check before you try again."
            ),
            Self::GitTimedOut { seconds, .. } => {
                format!("Git took longer than {seconds} seconds, so Sage stopped it. Try again.")
            }
            Self::GitEffectUnknown(_) => {
                "Git was interrupted. Part of it may already be done. Check before you try again."
                    .into()
            }
            Self::GitContainment { .. } => {
                "Git is still closing. Your last action may already be done. Wait a moment and \
                 check before you try again."
                    .into()
            }
            Self::MixedLineEndings => {
                "This file mixes Windows (CRLF) and Unix (LF) line endings, so Sage can't edit it."
                    .into()
            }
            Self::Io(_) if self.is_file_in_use() => {
                "Another program is using the file. Close it there, then try again.".into()
            }
            Self::Io(error) => match error.kind() {
                ErrorKind::AlreadyExists => "This name is already taken in this folder.".into(),
                ErrorKind::NotFound => "The file or folder is no longer there.".into(),
                ErrorKind::PermissionDenied => {
                    "The system does not allow it. The file may be read-only or in use.".into()
                }
                _ => self.to_string(),
            },
            other => other.to_string(),
        }
    }

    pub fn hides_detail(&self) -> bool {
        matches!(self, Self::TaskInterrupted(_) | Self::Database(_))
    }
}

pub type AppResult<T> = Result<T, AppError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_messages_drop_the_refusal_prefix_and_hide_task_detail() {
        let refusal = AppError::InvalidRequest("Only an archived Chat can be deleted".into());
        assert_eq!(
            refusal.to_string(),
            "invalid request: Only an archived Chat can be deleted"
        );
        assert_eq!(
            refusal.public_message(),
            "Only an archived Chat can be deleted"
        );
        let interrupted = AppError::TaskInterrupted("task 7 panicked".into());
        assert_eq!(
            interrupted.public_message(),
            "Sage could not finish this change; try again."
        );
        assert!(!interrupted.public_message().contains("panicked"));
        let database = AppError::Database(DatabaseError::new(std::io::Error::other(
            "database is locked in chat_tabs",
        )));
        assert_eq!(
            database.public_message(),
            "Sage could not save this change; try again."
        );
        assert!(!database.public_message().contains("chat_tabs"));
        assert!(database.hides_detail() && interrupted.hides_detail());
        let limit = AppError::ResourceLimit("too many Chats".into());
        assert_eq!(limit.public_message(), limit.to_string());
        assert!(!limit.hides_detail() && !refusal.hides_detail());
        let layout = AppError::RepositoryOutsideRoot(RepositoryLayout::NestedRoot);
        assert_eq!(
            layout.public_message(),
            RepositoryLayout::NestedRoot.public_message()
        );
    }
}
