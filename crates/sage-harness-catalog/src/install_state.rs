use crate::{HarnessCatalog, simulator_admission, simulator_in_catalog};
use sage_acp_core::known_harness_spec;
use sage_acp_store::SIMULATOR_ID;
use sage_domain::harness::HarnessInstallState;

impl HarnessCatalog {
    pub(crate) fn codex_install_state(&self) -> HarnessInstallState {
        if self.discovered.is_pending() || self.discovered.is_version_checking("codex") {
            return HarnessInstallState::Detecting;
        }
        if self.registry.codex_admission().is_available() {
            HarnessInstallState::Available
        } else if self.discovered("codex").is_some() || self.observed_codex_present() {
            HarnessInstallState::Unavailable
        } else {
            HarnessInstallState::NotInstalled
        }
    }

    pub(crate) fn install_state(&self, harness_id: &str) -> HarnessInstallState {
        if self.discovered.is_pending() || self.discovered.is_version_checking(harness_id) {
            return HarnessInstallState::Detecting;
        }
        if self
            .registry
            .for_harness(harness_id)
            .is_some_and(|record| record.admission_available())
        {
            HarnessInstallState::Available
        } else if self.discovered(harness_id).is_some() {
            HarnessInstallState::Unavailable
        } else {
            HarnessInstallState::NotInstalled
        }
    }

    /// `None` when the catalog does not list the harness.
    pub fn install_state_of(&self, harness_id: &str) -> Option<HarnessInstallState> {
        self.install_state_for(harness_id, simulator_in_catalog())
    }

    pub(crate) fn install_state_for(
        &self,
        harness_id: &str,
        simulator_in_catalog: bool,
    ) -> Option<HarnessInstallState> {
        match harness_id {
            SIMULATOR_ID => simulator_admission(simulator_in_catalog),
            #[cfg(all(windows, feature = "fixture"))]
            "sage-characterization" if self.characterization_available && simulator_in_catalog => {
                Some(HarnessInstallState::Available)
            }
            "codex" => Some(self.codex_install_state()),
            custom if sage_acp_core::custom_acp_number(custom).is_some() => {
                self.custom_acp_install_state(custom)
            }
            curated if known_harness_spec(curated).is_some() => Some(self.install_state(curated)),
            _ => None,
        }
    }
}
