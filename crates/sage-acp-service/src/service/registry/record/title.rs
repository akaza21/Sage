use super::{Admission, AdmittedBindingRecord};
use sage_acp_core::TitleCapability;

impl AdmittedBindingRecord<'_> {
    pub(crate) fn title_capability(&self) -> TitleCapability {
        use TitleCapability::*;
        if !self.record.session_operations_enabled() {
            return Unsupported;
        }
        let tested = self
            .record
            .bound_build()
            .is_some_and(|build| build.characterisation.runs_tested_features());
        match &self.record.admission {
            Admission::Codex(_) | Admission::PiNative(_) | Admission::ClaudeSdk(_) if tested => {
                GenerateIsolated
            }
            Admission::OpenCode(_) if tested => ReadExisting,
            _ => Receive,
        }
    }
}
