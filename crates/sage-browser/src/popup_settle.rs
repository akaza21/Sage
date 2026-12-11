pub(crate) use crate::error::PopupSettleError;

pub trait NewWindowRequest {
    fn set_new_window(&mut self) -> Result<(), PopupSettleError>;
    fn set_handled(&mut self) -> Result<(), PopupSettleError>;
    fn complete(&mut self) -> Result<(), PopupSettleError>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Settlement {
    Attached,
    FallBack(String),
    Abandoned(String),
}

pub fn settle<E: std::fmt::Display>(
    request: &mut impl NewWindowRequest,
    prepared: Result<(), E>,
) -> Settlement {
    let attached = prepared
        .map_err(|error| PopupSettleError::Prepare(error.to_string()))
        .and_then(|()| request.set_new_window());
    if let Err(error) = attached {
        let mut reason = error.to_string();
        if let Err(error) = request.set_handled() {
            reason = format!("{reason}; SetHandled failed: {error}");
        }
        if let Err(error) = request.complete() {
            reason = format!("{reason}; Complete failed: {error}");
        }
        return Settlement::FallBack(reason);
    }
    if let Err(error) = request.set_handled() {
        tracing::warn!("browser popup SetHandled failed after SetNewWindow: {error}");
    }
    match request.complete() {
        Ok(()) => Settlement::Attached,
        Err(error) => Settlement::Abandoned(format!("Complete failed: {error}")),
    }
}
