use crate::BrowserFailure;

pub fn dispatch_timeout_failure(issued: bool) -> BrowserFailure {
    if issued {
        BrowserFailure::OutcomeUnknown
    } else {
        BrowserFailure::Unavailable
    }
}

pub fn dispatch_disconnected_failure(issued: bool) -> BrowserFailure {
    dispatch_timeout_failure(issued)
}

pub(crate) fn navigation_failure(issued: bool, error: BrowserFailure) -> BrowserFailure {
    if issued {
        BrowserFailure::OutcomeUnknown
    } else {
        error
    }
}

pub(crate) fn navigation_matches(
    requested_url: &str,
    issued_loader_id: Option<&str>,
    settled_url: &str,
    settled_loader_id: Option<&str>,
) -> bool {
    match issued_loader_id {
        Some(issued) => settled_loader_id == Some(issued),
        None => settled_url == requested_url,
    }
}
