use super::{AdapterEvent, AdapterRuntimeError, PiRuntime, Step, identity};
use crate::{ModelSummary, Request, StateSnapshot};
use sage_acp_core::OrAdapterError;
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
    ) -> Result<Step, AdapterRuntimeError> {
        let model = state
            .model
            .map(|model| model.key().or_frame())
            .transpose()?;
        self.refresh_thinking_after_model = true;
        self.thinking_hydration_failed = false;
        self.current_model = model;
        self.current_thinking = state.thinking_level;
        self.auto_compaction = state.auto_compaction;

        let models = if self.fork.is_none() {
            self.ask(Request::ConfigurationModels).ok()
        } else {
            None
        };
        self.configuration_models_pending = models.is_some();
        Ok((Some(AdapterEvent::IgnoredDuplicate), models))
    }

    pub(super) fn models_reply(
        &mut self,
        models: Vec<ModelSummary>,
    ) -> Result<Step, AdapterRuntimeError> {
        let event = identity::model_event(&models, self.current_model.as_deref())?;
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
        let levels = if configuration {
            self.begin_thinking_discovery()?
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
