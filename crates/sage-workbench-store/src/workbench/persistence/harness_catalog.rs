use sage_domain::harness::HarnessDefinition;

pub trait HarnessCatalogRestore {
    fn definitions(&self) -> Vec<HarnessDefinition>;
    fn restore_binding(&self, binding_id: &str, definitions: &mut Vec<HarnessDefinition>)
    -> String;
    fn harness_serving_binding(&self, binding_id: &str) -> Option<String>;
    fn preferred_available_harness_id(&self, definitions: &[HarnessDefinition]) -> Option<String>;
}
