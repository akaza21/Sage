//! What to say when another computer's answer cannot be used.

use sage_core::error::{AppError, AppResult};

pub(super) fn unreadable(error: impl std::fmt::Display) -> AppError {
    AppError::InvalidRequest(format!(
        "The other computer gave an unreadable answer: {error}"
    ))
}

pub(super) fn on_wire(value: &impl serde::Serialize) -> AppResult<serde_json::Value> {
    serde_json::to_value(value).map_err(unreadable)
}

pub(super) fn remote_unsupported(feature: &str) -> AppError {
    AppError::InvalidRequest(format!(
        "{feature} is not available for remote projects yet."
    ))
}
