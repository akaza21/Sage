use super::{AdapterEgress, AdapterEvent, AdapterRuntimeError, PiRuntime, identity};
use crate::{ModelSummary, Operation, StateSnapshot};
use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::ItemLifecycle};

impl PiRuntime {
    pub(super) fn message_item(
        &mut self,
        payload: NormalizedPayload,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = self.next_local_item("message")?;
        self.item(id, ItemLifecycle::Completed, None, payload)
    }

    pub(super) fn configuration_reply(
        &mut self,
        state: StateSnapshot,
    ) -> Result<(Option<AdapterEvent>, Option<AdapterEgress>), AdapterRuntimeError> {
        let model = state.model.as_ref().map(identity::model_key).transpose()?;
        self.refresh_thinking_after_model = true;
        self.thinking_hydration_failed = false;
        self.current_model = model;
        self.current_thinking = state.thinking_level;
        self.auto_compaction = state.auto_compaction;

        let models = if self.fork.is_none() {
            self.begin_one(Operation::RefreshModels, super::super::RequestKind::Models)
                .ok()
        } else {
            None
        };
        self.configuration_models_pending = models.is_some();
        Ok((Some(AdapterEvent::IgnoredDuplicate), models))
    }

    pub(super) fn models_reply(
        &mut self,
        models: Vec<ModelSummary>,
    ) -> Result<(Option<AdapterEvent>, Option<AdapterEgress>), AdapterRuntimeError> {
        let event = identity::model_event(models.clone(), self.current_model.as_deref())?;
        if let AdapterEvent::Models {
            models: ref listed, ..
        } = event
        {
            self.model_count = listed
                .len()
                .try_into()
                .map_err(|_| AdapterRuntimeError::BatchCount)?;
        }
        crate::probe::remember_live_models(
            self.binding_digest,
            &models,
            self.current_model.as_deref(),
        );
        self.available_models = models;

        let configuration = std::mem::take(&mut self.configuration_models_pending);
        if configuration {
            self.configuration_dirty = false;
        }
        let levels = if configuration
            && self.initialized
            && self.external_session.is_some()
            && self.refresh_thinking_after_model
            && self.thinking_request_command.is_none()
            && self.fork.is_none()
        {
            Some(self.begin_thinking_discovery()?)
        } else {
            None
        };
        let emitted = if configuration {
            AdapterEvent::IgnoredDuplicate
        } else {
            event
        };
        Ok((Some(emitted), levels))
    }
}
