#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DelegationPortError {
    #[error("{0}")]
    Rejected(&'static str),
    #[error("{0}")]
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BrowserTabQueryError {
    #[error("browser tab unavailable")]
    TabUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BrowserAttachmentError {
    #[error("browser chat is not active")]
    ChatNotLive,
    #[error("browser session owner is no longer active")]
    OwnerNotLive,
    #[error(transparent)]
    Attachment(#[from] sage_browser::AttachmentError),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AcpHostError {
    #[error("browser tab unavailable")]
    TabUnavailable,
    #[error("{0}")]
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PromptDraftError {
    #[error("Attachment draft is invalid.")]
    InvalidDraft,
}

#[derive(Debug, thiserror::Error)]
pub enum PickedImageError {
    #[error("Cannot read attachment.")]
    ReadFailed,
    #[error("{0}")]
    TooLarge(String),
    #[error("Attachment reader failed.")]
    ReaderFailed,
    #[error(transparent)]
    App(#[from] sage_core::error::AppError),
}

#[cfg(any(debug_assertions, feature = "diagnostics"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum RuntimeIdentityError {
    #[error("process identity receipt unavailable")]
    ReceiptUnavailable,
    #[error("runtime identity ledger unavailable")]
    LedgerUnavailable,
    #[error("runtime identity owner is already recorded or exited")]
    OwnerRejected,
    #[error("runtime identity field is invalid")]
    InvalidField,
}
