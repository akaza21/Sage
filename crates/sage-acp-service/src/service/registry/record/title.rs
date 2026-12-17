use super::{Admission, AdmittedBindingRecord};
use sage_acp_core::TitleCapability;

impl AdmittedBindingRecord<'_> {
    pub(crate) fn title_capability(&self) -> TitleCapability {
        use TitleCapability::*;
        if !self.record.session_operations_enabled() {
            return Unsupported;
        }
        match &self.record.admission {
            Admission::Codex(_)
            | Admission::PiNative(_)
            | Admission::ClaudeSdk(_)
            | Admission::Antigravity(_)
                if self
                    .record
                    .bound_build()
                    .is_some_and(|build| build.characterisation.runs_tested_features()) =>
            {
                GenerateIsolated
            }
            Admission::OpenCode(_)
                if self
                    .record
                    .bound_build()
                    .is_some_and(|build| build.characterisation.runs_tested_features()) =>
            {
                ReadExisting
            }
            Admission::Codex(_)
            | Admission::OpenCode(_)
            | Admission::Antigravity(_)
            | Admission::ClaudeSdk(_)
            | Admission::CustomAcp(_)
            | Admission::PiNative(_) => Receive,
            #[cfg(all(windows, feature = "fixture", debug_assertions))]
            Admission::Pi(_) => Unsupported,
        }
    }
}
