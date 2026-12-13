use super::{AdapterEgress, AdapterEvent, AdapterRuntimeError, PiRuntime, identity::model_key};
use crate::{ModelSummary, StateSnapshot};

type ConfigReply = (Option<AdapterEvent>, Option<AdapterEgress>);

impl PiRuntime {
    pub(in crate::runtime) fn hydrate_thinking_config(&mut self) -> Option<AdapterEgress> {
        if self.poisoned
            || !self.initialized
            || self.external_session.is_none()
            || !self.refresh_thinking_after_model
            || self.translator.configuration_refresh_pending()
            || self.thinking_request_command.is_some()
            || self.fork.is_some()
        {
            return None;
        }
        self.begin_one(
            crate::Operation::GetState,
            super::super::RequestKind::RefreshState,
        )
        .ok()
    }

    pub(in crate::runtime) fn thinking_config_hydrating(&self) -> bool {
        self.initialized
            && self.external_session.is_some()
            && (self.refresh_thinking_after_model
                || self.thinking_request_command.is_some()
                || self.translator.configuration_refresh_pending())
    }

    pub(in crate::runtime) fn refresh_configuration(&mut self) -> Option<AdapterEgress> {
        if self.poisoned
            || !self.initialized
            || self.external_session.is_none()
            || self.translator.configuration_refresh_pending()
            || self.thinking_request_command.is_some()
            || self.fork.is_some()
        {
            return None;
        }
        self.configuration_models_pending = false;
        self.begin_one(
            crate::Operation::RefreshConfiguration,
            super::super::RequestKind::RefreshState,
        )
        .ok()
    }
    pub(super) fn state_reply(
        &mut self,
        state: StateSnapshot,
    ) -> Result<ConfigReply, AdapterRuntimeError> {
        self.current_model = state.model.as_ref().map(model_key).transpose()?;
        self.current_thinking = state.thinking_level;
        self.auto_compaction = state.auto_compaction;
        let _ = state.is_streaming;

        self.session_file = state.session_file.as_deref().and_then(|file| {
            sage_acp_protocol::contract::RequiredText::new("sessionFile", file).ok()
        });
        self.session_dir = state
            .session_file
            .as_deref()
            .and_then(|file| std::path::Path::new(file).parent())
            .map(std::path::Path::to_path_buf);
        if self.refresh_thinking_after_model
            && self.initialized
            && self.external_session.is_some()
            && self.thinking_request_command.is_none()
            && self.fork.is_none()
        {
            let levels = self.begin_thinking_discovery()?;
            Ok((Some(AdapterEvent::IgnoredDuplicate), Some(levels)))
        } else {
            Ok((
                self.initialized.then_some(AdapterEvent::IgnoredDuplicate),
                None,
            ))
        }
    }

    pub(super) fn model_reply(
        &mut self,
        model: ModelSummary,
    ) -> Result<ConfigReply, AdapterRuntimeError> {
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
    ) -> Result<ConfigReply, AdapterRuntimeError> {
        let selected = model_key(&model)?;
        if !self
            .available_models
            .iter()
            .any(|candidate| model_key(candidate).ok().as_deref() == Some(selected.as_str()))
        {
            return Err(AdapterRuntimeError::Frame);
        }
        self.current_model = Some(selected);
        self.current_thinking = None;
        self.available_thinking.clear();
        self.refresh_thinking_after_model = true;
        self.thinking_hydration_failed = false;
        let state = if self.initialized
            && self.external_session.is_some()
            && !self.translator.configuration_refresh_pending()
            && self.thinking_request_command.is_none()
            && self.fork.is_none()
        {
            self.begin_one(
                crate::Operation::GetState,
                super::super::RequestKind::RefreshState,
            )
            .ok()
        } else {
            None
        };
        Ok((Some(AdapterEvent::IgnoredDuplicate), state))
    }

    pub(super) fn thinking_levels(&mut self, levels: Vec<String>) -> ConfigReply {
        if self.thinking_request_session.as_ref() != self.external_session.as_ref()
            || self.thinking_request_owner.as_ref()
                != Some(&(self.session_id.clone(), self.runtime_epoch))
        {
            self.clear_thinking_request();
            return (Some(AdapterEvent::IgnoredLate), None);
        }
        self.clear_thinking_request();
        self.available_thinking = levels;
        self.refresh_thinking_after_model = false;
        self.thinking_hydration_failed = false;
        (Some(AdapterEvent::IgnoredDuplicate), None)
    }

    pub(super) fn thinking_selected(
        &mut self,
        level: String,
    ) -> Result<ConfigReply, AdapterRuntimeError> {
        if !self
            .available_thinking
            .iter()
            .any(|available| available == &level)
        {
            return Err(AdapterRuntimeError::Frame);
        }
        self.current_thinking = Some(level);
        Ok((Some(AdapterEvent::IgnoredDuplicate), None))
    }
}
