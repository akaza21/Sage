use super::super::PiRuntime;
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
        let model = self
            .title_model_override
            .as_deref()
            .and_then(|preferred| {
                self.available_models.iter().find(|model| {
                    format!("{}:{}", model.provider, model.id) == preferred || model.id == preferred
                })
            })
            .or_else(|| {
                self.current_model.as_ref().and_then(|current| {
                    self.available_models
                        .iter()
                        .find(|model| format!("{}:{}", model.provider, model.id) == *current)
                })
            })
            .or_operation()?;
        if self.active_turn.is_some() || self.title_request.is_some() || input.len() > 4096 {
            return Err(AdapterRuntimeError::Operation);
        }
        let command = self
            .title_launch
            .as_ref()
            .or_launch_unavailable()?
            .command(model)?;
        self.title_request = Some(crate::title_request::start(command, input)?);
        Ok(())
    }
    pub(in crate::runtime) fn poll_title_request(&mut self) -> Option<AdapterEgress> {
        if let Some(result) = self
            .title_request
            .as_mut()
            .and_then(|request| request.poll())
        {
            self.title_result = match result {
                crate::title_request::TitleOutcome::Generated(title) => Some(Some(title)),
                crate::title_request::TitleOutcome::Failed => Some(None),
                crate::title_request::TitleOutcome::Preempted => None,
            };
            self.title_request = None;
        }
        None
    }
}
