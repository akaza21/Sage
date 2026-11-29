use super::*;

impl ClaudeRuntime {
    /// Opens the Turn the next prompt request answers, in `native_mode`. It
    /// opens only while the session is, by every source it reports, in that
    /// mode, so a flip after the mode was selected stops it here.
    pub(super) fn begin_turn(
        &mut self,
        client_message_id: RequiredText<512>,
        native_mode: &'static str,
    ) -> Result<u64, AdapterRuntimeError> {
        let id = self
            .next_request_id
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)
            .ok_or(AdapterRuntimeError::Operation)?;
        let external_turn_id = ExternalId::new("externalTurnId", format!("prompt-{id}"))
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let active = self.active.as_mut().ok_or(AdapterRuntimeError::Operation)?;
        if active.turn.is_some() || !active.config.in_mode(native_mode) {
            return Err(AdapterRuntimeError::Operation);
        }
        active
            .translator
            .begin_prompt(&id.to_string())
            .map_err(map_translation)?;
        active.turn = Some(TurnIntent {
            external_turn_id,
            client_message_id,
            request_id: id,
            cancel_written: false,
            native_mode: Some(native_mode),
            sanctioned_mode: None,
        });
        self.selected_mode = Some(native_mode);
        Ok(id)
    }
}
