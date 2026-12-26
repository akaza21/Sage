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
