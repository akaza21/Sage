use crate::{
    HarnessCatalog,
    catalog_definition::{CuratedProtocol, definition},
};
use sage_domain::harness::{HarnessDefinition, HarnessInstallState, HarnessUnavailableReason};
use sage_workbench_store::HarnessCatalogRestore;

impl HarnessCatalog {
    /// The harness a binding serves, whether or not discovery admitted it yet.
    pub fn harness_serving_binding(&self, binding_id: &str) -> Option<String> {
        self.harness_id_for_binding(binding_id).or_else(|| {
            self.registry
                .route(binding_id)
                .ok()?
                .curated_harness_id()
                .map(Into::into)
        })
    }

    /// Restore display identity without granting launch authority or changing
    /// the durable binding. These entries never enter the curated registry.
    pub fn restore_binding(
        &self,
        binding_id: &str,
        definitions: &mut Vec<HarnessDefinition>,
    ) -> String {
        if let Some(id) = self.harness_id_for_binding(binding_id) {
            return id;
        }
        let canonical = self
            .registry
            .route(binding_id)
            .ok()
            .map_or(binding_id, |record| record.binding_id());
        if let Some(existing) = definitions
            .iter()
            .find(|entry| entry.binding_id.as_deref() == Some(canonical))
        {
            return existing.id.clone();
        }
        let id = format!("unavailable-binding:{binding_id}");
        let mut entry = definition(
            &id,
            "Unavailable harness",
            "The harness bound to this Chat is not available in this build.",
            HarnessInstallState::Unavailable.as_str(),
            "custom",
            CuratedProtocol::acp(Some(binding_id)),
        );
        entry.unavailable_reason = Some(HarnessUnavailableReason::BindingMissing);
        definitions.push(entry);
        id
    }
}

impl HarnessCatalogRestore for HarnessCatalog {
    fn definitions(&self) -> Vec<HarnessDefinition> {
        HarnessCatalog::definitions(self)
    }

    fn restore_binding(
        &self,
        binding_id: &str,
        definitions: &mut Vec<HarnessDefinition>,
    ) -> String {
        HarnessCatalog::restore_binding(self, binding_id, definitions)
    }

    fn harness_serving_binding(&self, binding_id: &str) -> Option<String> {
        HarnessCatalog::harness_serving_binding(self, binding_id)
    }

    fn preferred_available_harness_id(&self, definitions: &[HarnessDefinition]) -> Option<String> {
        HarnessCatalog::preferred_available_harness_id(definitions)
    }
}
