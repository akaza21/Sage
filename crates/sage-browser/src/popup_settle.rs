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

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorder {
        calls: Vec<&'static str>,
        fail: Vec<&'static str>,
    }

    impl Recorder {
        fn failing(fail: &[&'static str]) -> Self {
            Self {
                calls: Vec::new(),
                fail: fail.to_vec(),
            }
        }
        fn call(&mut self, name: &'static str) -> Result<(), PopupSettleError> {
            self.calls.push(name);
            if self.fail.contains(&name) {
                Err(PopupSettleError::Platform(format!("{name} E_FAIL")))
            } else {
                Ok(())
            }
        }
    }

    impl NewWindowRequest for Recorder {
        fn set_new_window(&mut self) -> Result<(), PopupSettleError> {
            self.call("SetNewWindow")
        }
        fn set_handled(&mut self) -> Result<(), PopupSettleError> {
            self.call("SetHandled")
        }
        fn complete(&mut self) -> Result<(), PopupSettleError> {
            self.call("Complete")
        }
    }

    #[test]
    fn attaches_with_set_new_window_last_and_completes_once() {
        let mut request = Recorder::default();
        assert_eq!(
            settle(&mut request, Ok::<(), PopupSettleError>(())),
            Settlement::Attached
        );
        assert_eq!(request.calls, ["SetNewWindow", "SetHandled", "Complete"]);
    }

    #[test]
    fn preparation_failure_denies_without_set_new_window_and_falls_back() {
        let mut request = Recorder::default();
        assert_eq!(
            settle(&mut request, Err("hooks failed")),
            Settlement::FallBack("hooks failed".into())
        );
        assert_eq!(request.calls, ["SetHandled", "Complete"]);
    }

    struct Expired;

    impl NewWindowRequest for Expired {
        fn set_new_window(&mut self) -> Result<(), PopupSettleError> {
            Err(PopupSettleError::RequestExpired)
        }
        fn set_handled(&mut self) -> Result<(), PopupSettleError> {
            Err(PopupSettleError::RequestExpired)
        }
        fn complete(&mut self) -> Result<(), PopupSettleError> {
            Err(PopupSettleError::DeferralCompleted)
        }
    }

    #[test]
    fn structured_failures_render_the_settlement_reason() {
        assert_eq!(
            settle(&mut Expired, Ok::<(), PopupSettleError>(())),
            Settlement::FallBack(
                concat!(
                    "popup request expired; SetHandled failed: popup request expired; ",
                    "Complete failed: deferral already completed"
                )
                .into()
            )
        );
    }

    #[test]
    fn set_new_window_failure_denies_and_falls_back() {
        let mut request = Recorder::failing(&["SetNewWindow", "SetHandled"]);
        assert_eq!(
            settle(&mut request, Ok::<(), PopupSettleError>(())),
            Settlement::FallBack(
                "SetNewWindow E_FAIL; SetHandled failed: SetHandled E_FAIL".into()
            )
        );
        assert_eq!(request.calls, ["SetNewWindow", "SetHandled", "Complete"]);
    }

    #[test]
    fn set_handled_failure_after_set_new_window_still_completes_and_attaches() {
        let mut request = Recorder::failing(&["SetHandled"]);
        assert_eq!(
            settle(&mut request, Ok::<(), PopupSettleError>(())),
            Settlement::Attached
        );
        assert_eq!(request.calls, ["SetNewWindow", "SetHandled", "Complete"]);
    }

    #[test]
    fn complete_failure_after_set_new_window_abandons_without_a_duplicate_intent() {
        let mut request = Recorder::failing(&["SetHandled", "Complete"]);
        assert_eq!(
            settle(&mut request, Ok::<(), PopupSettleError>(())),
            Settlement::Abandoned("Complete failed: Complete E_FAIL".into())
        );
        assert_eq!(request.calls, ["SetNewWindow", "SetHandled", "Complete"]);
    }
}
