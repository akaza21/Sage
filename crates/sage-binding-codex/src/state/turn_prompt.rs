use crate::{
    request::OutgoingRequest,
    turn_policy::{Collaboration, TurnPolicySurface, TurnSettings},
};
use sage_acp_core::Prompt;
use sage_acp_protocol::{access_mode::SessionAccessMode, contract::RequiredText};

use super::{AdapterError, CodexAdapter};

impl CodexAdapter {
    pub fn steer(
        &mut self,
        id: u64,
        prompt: &Prompt,
        client_message_id: &RequiredText<512>,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.snapshot.active_turn_steer)?;
        let thread = self
            .external_thread_id
            .clone()
            .ok_or(AdapterError::SessionUnavailable)?;
        let turn = self
            .active_turn_id
            .clone()
            .ok_or(AdapterError::TurnUnavailable)?;
        self.reserve(OutgoingRequest::steer(
            id,
            &thread,
            &turn,
            prompt,
            client_message_id,
        )?)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn prompt(
        &mut self,
        id: u64,
        prompt: &Prompt,
        client_message_id: &RequiredText<512>,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.prompt_with_settings(
            id,
            prompt,
            client_message_id,
            SessionAccessMode::ReadOnly,
            TurnSettings::default(),
        )
    }

    #[cfg(test)]
    pub(crate) fn prompt_with_access_mode(
        &mut self,
        id: u64,
        prompt: &Prompt,
        client_message_id: &RequiredText<512>,
        access_mode: SessionAccessMode,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.prompt_with_settings(
            id,
            prompt,
            client_message_id,
            access_mode,
            TurnSettings::default(),
        )
    }

    pub(crate) fn prompt_with_settings(
        &mut self,
        id: u64,
        prompt: &Prompt,
        client_message_id: &RequiredText<512>,
        access_mode: SessionAccessMode,
        settings: TurnSettings<'_>,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.require_method(|methods| methods.snapshot.prompt)?;
        if self.turn_start_correlations.has_pending()
            || self.active_turn_id.is_some()
            || self.provisional_turn.is_some()
            || self.has_announced_native_turn()
        {
            return Err(AdapterError::TurnAlreadyActive);
        }
        if !sage_acp_core::codex_offers_asking()
            && matches!(
                access_mode,
                SessionAccessMode::AcceptEdits | SessionAccessMode::Auto
            )
        {
            return Err(crate::request::RequestError::UnsupportedAccessMode.into());
        }
        let thread = self
            .external_thread_id
            .clone()
            .ok_or(AdapterError::SessionUnavailable)?;
        let surface = TurnPolicySurface::from_identity(
            self.observed_build_characterisation,
            &self.runtime_version,
        );
        let access_mode = match (access_mode, surface) {
            (SessionAccessMode::Plan, TurnPolicySurface::Unsupported) => {
                SessionAccessMode::ReadOnly
            }
            (asked, _) => asked,
        };
        let request = match &prompt.action {
            Some(action) => {
                self.require_method(|methods| action.admitted_by(&methods.snapshot))?;
                OutgoingRequest::session_action(id, &thread, action)?
            }
            None => OutgoingRequest::turn_start_with_access_mode(
                id,
                &thread,
                prompt,
                client_message_id,
                access_mode,
                surface,
                TurnSettings {
                    collaboration: match access_mode {
                        SessionAccessMode::Plan => Some(Collaboration::Plan),
                        _ if self.thread_plans() => Some(Collaboration::Default),
                        _ => None,
                    },
                    ..settings
                },
            )?,
        };
        let request = match self.skill_input(prompt) {
            Some((name, path)) if prompt.action.is_none() => request.with_skill(&name, &path)?,
            _ => request,
        };
        let request = self.reserve(request)?;
        self.ask_thread_access(id, access_mode);
        self.turn_start_correlations
            .register(id, client_message_id.clone());
        Ok(request)
    }
}
