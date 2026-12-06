use super::super::{AdapterError, CodexAdapter};
use crate::request::OutgoingRequest;

impl CodexAdapter {
    pub fn rewind_at(
        &mut self,
        id: u64,
        native_turn: &str,
    ) -> Result<OutgoingRequest, AdapterError> {
        self.admit_revert()?;
        if native_turn.starts_with(super::super::REJECTED_TURN) {
            return Err(AdapterError::ForeignRequest);
        }
        let request = self.revert_before(id, native_turn)?;
        self.revert_target = self
            .previous_turn
            .as_ref()
            .map(|turn| turn.id.as_str().to_owned());
        Ok(request)
    }
}
