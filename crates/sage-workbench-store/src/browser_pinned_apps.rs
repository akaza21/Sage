pub(crate) mod store;
pub(crate) mod types;

#[derive(Debug, thiserror::Error)]
pub enum PinnedAppError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("This page is already pinned.")]
    AlreadyPinned,
    #[error("pinned app limit ({0}) reached")]
    LimitReached(usize),
    #[error("at most {0} pinned apps can stay keep-alive")]
    KeepAliveLimitReached(usize),
    #[error("{0}")]
    Database(#[from] rusqlite::Error),
    #[error("{0}")]
    LockPoisoned(String),
}
