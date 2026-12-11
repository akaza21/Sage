use crate::HarnessCatalog;
use sage_acp_core::ReleaseVersion;

impl HarnessCatalog {
    pub fn draft_builtin_commands(&self, harness_id: &str) -> Vec<String> {
        let Some(table) = sage_acp_service::known_commands(harness_id) else {
            return Vec::new();
        };
        let installed = self
            .discovered(harness_id)
            .and_then(|harness| harness.version.as_deref().and_then(ReleaseVersion::parse));
        table()
            .draft_builtins(installed.as_ref())
            .map(Into::into)
            .collect()
    }
}
