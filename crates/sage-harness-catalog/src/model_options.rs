//! The models a listed harness offers, the default harness choice, and the
//! harness a persisted binding identity belongs to.

use crate::{
    HarnessCatalog, SIMULATOR_DEEP_MODEL_ID, SIMULATOR_DEFAULT_MODEL_ID, simulator_in_catalog,
};
use sage_acp_store::SIMULATOR_ID;
use sage_core::error::{AppError, AppResult};
use sage_domain::harness::{HarnessDefinition, HarnessTransport, ModelOption};

impl HarnessCatalog {
    /// The models a harness offers before a session, as its binding lists
    /// them; this may start a bounded probe of the installed build, so call
    /// it off the main thread.
    pub fn models(&self, harness_id: &str) -> AppResult<Vec<ModelOption>> {
        self.models_for(harness_id, simulator_in_catalog(), true)
    }

    pub fn known_models(&self, harness_id: &str) -> AppResult<Vec<ModelOption>> {
        self.models_for(harness_id, simulator_in_catalog(), false)
    }

    /// Installed non-simulator harnesses eligible for background pre-warming.
    pub fn available_harness_ids(&self) -> Vec<String> {
        self.definitions_for(false)
            .into_iter()
            .filter(|definition| definition.install_state == "available")
            .map(|definition| definition.id)
            .collect()
    }

    pub fn binding_id_for_harness(&self, harness_id: &str) -> Option<String> {
        self.registry
            .for_harness(harness_id)
            .map(|record| record.binding_id().to_owned())
    }

    pub fn known_probed_usage(
        &self,
        harness_id: &str,
    ) -> Option<(String, sage_acp_protocol::usage::UsageSnapshot)> {
        let record = self.registry.for_harness(harness_id)?;
        let snapshot = record.known_probed_usage()?;
        Some((record.binding_id().to_owned(), snapshot))
    }

    pub fn probe_usage(
        &self,
        harness_id: &str,
    ) -> Option<(String, sage_acp_protocol::usage::UsageSnapshot)> {
        if harness_id == "codex" {
            let _ = self.refresh_codex_registration();
        }
        let record = self.registry.for_harness(harness_id)?;
        let snapshot = record.probe_usage()?;
        Some((record.binding_id().to_owned(), snapshot))
    }

    /// The harness's name when its build should list models and its latest
    /// probe listed none (it may still have been starting).
    pub fn models_unlisted(&self, harness_id: &str) -> Option<String> {
        self.registry
            .for_harness(harness_id)
            .filter(|record| record.launch_models_unlisted())?;
        self.definitions()
            .into_iter()
            .find(|definition| {
                definition.id == harness_id && definition.install_state == "available"
            })
            .map(|definition| definition.name)
    }

    fn models_for(
        &self,
        harness_id: &str,
        simulator_in_catalog: bool,
        probe: bool,
    ) -> AppResult<Vec<ModelOption>> {
        if harness_id == SIMULATOR_ID && simulator_in_catalog {
            return Ok(vec![
                ModelOption {
                    id: SIMULATOR_DEFAULT_MODEL_ID.into(),
                    name: "Simulator Fast".into(),
                    description: Some(
                        "Short deterministic responses for the walking skeleton.".into(),
                    ),
                    is_default: Some(true),
                    context_window: None,
                    effort_levels: None,
                },
                ModelOption {
                    id: SIMULATOR_DEEP_MODEL_ID.into(),
                    name: "Simulator Deep".into(),
                    description: Some("A second option for testing model changes.".into()),
                    is_default: Some(false),
                    context_window: None,
                    effort_levels: None,
                },
            ]);
        }

        let definition = self
            .definitions_for(simulator_in_catalog)
            .into_iter()
            .find(|definition| definition.id == harness_id)
            .ok_or_else(|| AppError::UnknownHarness(harness_id.into()))?;

        if definition.install_state == "available"
            && let Some(models) = self
                .registry
                .for_harness(harness_id)
                .and_then(|record| record.launch_models(probe))
        {
            return Ok(models);
        }
        if definition.install_state != "available" || definition.transport == HarnessTransport::Acp
        {
            return Ok(Vec::new());
        }

        Err(AppError::HarnessUnavailable(harness_id.into()))
    }

    pub fn preferred_available_harness_id(definitions: &[HarnessDefinition]) -> Option<String> {
        definitions
            .iter()
            .find(|harness| harness.install_state == "available")
            .map(|harness| harness.id.clone())
    }

    pub fn harness_id_for_binding(&self, binding_id: &str) -> Option<String> {
        #[cfg(all(windows, feature = "fixture"))]
        if self.characterization_available
            && binding_id == sage_acp_service::CHARACTERIZATION_BINDING_ID
        {
            return Some("sage-characterization".into());
        }
        if let Some(id) = self.registry.pending_claude_harness(binding_id) {
            return Some(id.into());
        }
        self.definitions()
            .into_iter()
            .find(|definition| {
                definition.binding_id.as_deref() == Some(binding_id)
                    || (definition.transport == HarnessTransport::LegacySimulator
                        && definition.id == binding_id)
            })
            .map(|definition| definition.id)
    }
}
