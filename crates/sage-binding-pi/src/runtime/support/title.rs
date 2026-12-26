use super::super::PiRuntime;
use crate::title_request::{self, TitleOutcome, TitleRequest};
use sage_acp_core::{AdapterEgress, AdapterRuntimeError, OrAdapterError};

impl PiRuntime {
    pub(in crate::runtime) fn begin_title_request(
        &mut self,
        input: &str,
    ) -> Result<(), AdapterRuntimeError> {
        self.launch
            .as_ref()
            .or_launch_unavailable()?
            .revalidate_title()?;
        let preferred = self.title_model_override.as_deref();
        let model = preferred
            .and_then(|preferred| {
                let mut models = self.available_models.iter();
                models.find(|model| model.is(preferred) || model.id == preferred)
            })
            .or_else(|| self.current_model())
            .or_operation()?;
        if self.active_turn.is_some() || self.title_request.is_some() || input.len() > 4096 {
            return Err(AdapterRuntimeError::Operation);
        }
        let command = self
            .title_launch
            .as_ref()
            .or_launch_unavailable()?
            .command(model)?;
        self.title_request = Some(title_request::start(command, input)?);
        Ok(())
    }
    pub(in crate::runtime) fn poll_title_request(&mut self) -> Option<AdapterEgress> {
        if let Some(result) = self.title_request.as_mut().and_then(TitleRequest::poll) {
            self.title_result = match result {
                TitleOutcome::Generated(title) => Some(Some(title)),
                TitleOutcome::Failed => Some(None),
                TitleOutcome::Preempted => None,
            };
            self.title_request = None;
        }
        None
    }
}
