#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AttachmentError {
    #[error("invalid browser tab or URL")]
    InvalidTarget,
    #[error("browser tab is already attached to another chat")]
    AlreadyAttached,
    #[error("browser attachment limit reached")]
    CapacityReached,
    #[error("browser attachment is unavailable or stale")]
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BrowsingHistoryError {
    #[error("browsing history is unavailable")]
    Unavailable,
    #[error("browsing history timed out")]
    TimedOut,
    #[error("{0}")]
    Database(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DeviceAdmitError {
    #[error("unknown device preset")]
    UnknownPreset,
    #[error("device size must be {min}–{max} px, or the preset's size in either orientation")]
    InvalidSize { min: u32, max: u32 },
    #[error("device scale must be 10–100%")]
    InvalidScale,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PageCaptureError {
    #[error("browser page changed; retry")]
    PageChanged,
    #[error("browser page changed; retry screenshot")]
    ScreenshotPageChanged,
    #[error("browser screenshot exceeds size limit")]
    ExceedsSizeLimit,
    #[error("{0}")]
    Unavailable(&'static str),
    #[error("{0}")]
    UrlLookup(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DownloadError {
    #[error("{0}")]
    Rejected(&'static str),
    #[error("{0}")]
    LockPoisoned(String),
    #[error("{0}")]
    Native(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ElementError {
    #[error("browser element selector unavailable")]
    SelectorUnavailable,
    #[error("browser element box unavailable")]
    BoxUnavailable,
    #[error("browser element {0} rejected")]
    FieldRejected(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NavigationError {
    #[error("browser navigation is busy")]
    Busy,
    #[error("{0}")]
    Unavailable(&'static str),
}

#[derive(Debug, thiserror::Error)]
pub enum PinnedAppError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("pinned app limit ({0}) reached")]
    LimitReached(usize),
    #[error("at most {0} pinned apps can stay keep-alive")]
    KeepAliveLimitReached(usize),
    #[error("{0}")]
    Database(#[from] rusqlite::Error),
    #[error("{0}")]
    LockPoisoned(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PopupSettleError {
    #[error("{0}")]
    Prepare(String),
    #[error("popup tab unavailable")]
    TabUnavailable,
    #[error("popup request expired")]
    RequestExpired,
    #[error("deferral already completed")]
    DeferralCompleted,
    #[error("popup attach did not run on the main thread")]
    OffMainThread,
    #[error("CoreWebView2 failed: {0}")]
    CoreWebView(String),
    #[error("SetNewWindow failed: {0}")]
    SetNewWindow(String),
    #[error("{0}")]
    Platform(String),
}

#[derive(Debug, thiserror::Error)]
pub enum SitePermissionStoreError {
    #[error(transparent)]
    App(#[from] sage_core::error::AppError),
    #[error("{0}")]
    Message(String),
}

#[derive(Debug, thiserror::Error)]
pub enum SitePermissionError {
    #[error("invalid permission origin")]
    InvalidOrigin,
    #[error("no saved permission for this site")]
    NotFound,
    #[error("Sage keeps at most {0} site permissions")]
    LimitReached(usize),
    #[error(transparent)]
    Store(#[from] SitePermissionStoreError),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TeardownError {
    #[error("Browser is still closing; restart Sage before browsing again")]
    CapacityExceeded,
    #[error("{0}")]
    LockPoisoned(String),
}
