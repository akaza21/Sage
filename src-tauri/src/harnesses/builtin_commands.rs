use super::HarnessCatalog;
use sage_acp_core::release_version::ReleaseVersion;

impl HarnessCatalog {
    pub(crate) fn draft_builtin_commands(&self, harness_id: &str) -> Vec<String> {
        let Some(table) = crate::harness_discovery::known_commands(harness_id) else {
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

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_core::harness_discovery::InstalledHarness;

    #[test]
    fn a_draft_projects_each_curated_harness_table_and_nothing_otherwise() {
        let catalog = HarnessCatalog::default();
        for (version, offered) in [
            (None, &["fast"][..]),
            (Some("2.1.151"), &["fast", "agents"]),
            (Some("2.1.300"), &["fast", "agents"]),
            (Some("2.1.330"), &["fast"]),
            (Some("2.1.332"), &["fast"]),
        ] {
            catalog.discovered.replace(vec![InstalledHarness {
                id: "claude-code",
                executable: "claude".into(),
                version: version.map(Into::into),
            }]);
            assert_eq!(
                catalog.draft_builtin_commands("claude-code"),
                offered,
                "{version:?}"
            );
        }
        assert_eq!(catalog.draft_builtin_commands("codex"), ["skills"]);
        for harness in ["pi", "gemini-cli", "sage-simulator", "missing"] {
            assert!(
                catalog.draft_builtin_commands(harness).is_empty(),
                "{harness}"
            );
        }
    }
}
