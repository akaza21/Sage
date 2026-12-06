use super::{AdmittedBinding, AdmittedBindingRecord};

impl AdmittedBindingRecord<'_> {
    pub fn undo_cut(
        &self,
        session: &str,
        turn: &str,
    ) -> Result<Option<String>, crate::bindings::claude::sdk::TranscriptError> {
        use crate::bindings::claude::sdk::{TranscriptError, resolve_undo};
        match &self.binding {
            AdmittedBinding::ClaudeSdk(binding) => {
                let config = binding
                    .config_directory()
                    .ok_or(TranscriptError::Unreadable)?;
                resolve_undo(&config, session, turn)
            }
            _ => Ok(None),
        }
    }
}
