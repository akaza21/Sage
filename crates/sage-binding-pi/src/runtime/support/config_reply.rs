use super::{AdapterEgress, AdapterEvent, AdapterRuntimeError, PiRuntime, Step};
use crate::{ModelSummary, Request, StateSnapshot};
use sage_acp_core::OrAdapterError;
use sage_acp_protocol::contract::RequiredText;
use std::path::Path;

impl PiRuntime {
    pub(in crate::runtime) fn hydrate_thinking_config(&mut self) -> Option<AdapterEgress> {
        if !self.refresh_thinking_after_model
            || !self.may_refresh()
            || self.translator.configuration_refresh_pending()
        {
            return None;
        }
        self.ask(Request::State).ok()
    }

    pub(in crate::runtime) fn thinking_config_hydrating(&self) -> bool {
        self.initialized
            && self.external_session.is_some()
            && (self.refresh_thinking_after_model
                || self.thinking_request.is_some()
                || self.translator.configuration_refresh_pending())
    }

    pub(in crate::runtime) fn refresh_configuration(&mut self) -> Option<AdapterEgress> {
        if !self.may_refresh() || self.translator.configuration_refresh_pending() {
            return None;
        }
        self.configuration_models_pending = false;
        self.ask(Request::Configuration).ok()
    }
    pub(super) fn state_reply(
        &mut self,
        state: StateSnapshot,
    ) -> Result<Step, AdapterRuntimeError> {
        self.current_model = state
            .model
            .map(|model| model.key().or_frame())
            .transpose()?;
        self.current_thinking = state.thinking_level;
        self.auto_compaction = state.auto_compaction;

        let file = state.session_file.as_deref();
        self.session_file = file.and_then(|file| RequiredText::new("sessionFile", file).ok());
        self.session_dir = file.and_then(|file| Some(Path::new(file).parent()?.to_path_buf()));
        Ok((
            self.initialized.then_some(AdapterEvent::IgnoredDuplicate),
            self.begin_thinking_discovery()?,
        ))
    }

    pub(super) fn model_reply(&mut self, model: ModelSummary) -> Result<Step, AdapterRuntimeError> {
        self.model_request = None;
        if std::mem::take(&mut self.model_disagreed) {
            self.configuration_dirty = true;
            return Ok((
                Some(AdapterEvent::IgnoredLate),
                self.refresh_configuration(),
            ));
        }
        self.model_selected(model)
    }

    pub(super) fn model_selected(
        &mut self,
        model: ModelSummary,
    ) -> Result<Step, AdapterRuntimeError> {
        let selected = model.key().or_frame()?;
        self.listed_model(&selected).or_frame()?;
        self.current_model = Some(selected);
        self.current_thinking = None;
        self.available_thinking.clear();
        self.refresh_thinking_after_model = true;
        self.thinking_hydration_failed = false;
        Ok((
            Some(AdapterEvent::IgnoredDuplicate),
            self.hydrate_thinking_config(),
        ))
    }

    pub(in crate::runtime) fn take_thinking_request(&mut self) -> bool {
        self.thinking_request
            .take()
            .is_some_and(|asked| asked.session == self.external_session)
    }

    pub(super) fn thinking_levels(&mut self, levels: Vec<String>) -> AdapterEvent {
        if !self.take_thinking_request() {
            return AdapterEvent::IgnoredLate;
        }
        self.available_thinking = levels;
        self.refresh_thinking_after_model = false;
        self.thinking_hydration_failed = false;
        AdapterEvent::IgnoredDuplicate
    }

    pub(super) fn thinking_selected(
        &mut self,
        level: String,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        if !self.available_thinking.contains(&level) {
            return Err(AdapterRuntimeError::Frame);
        }
        self.current_thinking = Some(level);
        Ok(AdapterEvent::IgnoredDuplicate)
    }
}
