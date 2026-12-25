use std::{ffi::OsString, path::PathBuf};

use sage_acp_core::{inherited_environment, set_variable};

use super::{AdmittedCodexBinding, BINDING_ID, EntrypointIdentity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodexAdmissionUnavailable {
    #[error("the exact Codex Binding has not completed independent Harness Admission")]
    IndependentAdmission,
    #[error("the admitted Codex Binding changed after admission")]
    Drift,
    #[error(transparent)]
    Projection(#[from] super::super::degrade::ProjectionUnavailable),
}

impl AdmittedCodexBinding {
    pub fn binding_id(&self) -> &str {
        BINDING_ID
    }

    pub fn binding_digest(&self) -> [u8; 32] {
        self.binding_digest
    }

    pub fn binding_digest_hex(&self) -> &str {
        &self.binding_digest_hex
    }

    pub fn artifact_digest(&self) -> &str {
        &self.artifact_digest
    }

    pub fn harness_version(&self) -> &str {
        &self.harness_version
    }

    pub fn refuses_edits(&self) -> bool {
        cfg!(windows)
            && self.is_observed()
            && self
                .read_config()
                .is_ok_and(|config| leaves_windows_sandbox_off(&config))
    }

    fn read_config(&self) -> std::io::Result<String> {
        let environment = self.launch_environment();
        let directory = |name: &str| {
            let (_, value) = environment.iter().find(|(key, _)| key == name)?;
            Some(PathBuf::from(value))
        };
        let home = directory("CODEX_HOME")
            .or_else(|| Some(directory("USERPROFILE")?.join(".codex")))
            .ok_or(std::io::ErrorKind::NotFound)?;
        match std::fs::read_to_string(home.join("config.toml")) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            config => config,
        }
    }

    pub(super) fn codex_home(&self) -> Option<&str> {
        self.observed.as_ref()?.codex_home.as_deref()
    }

    pub(crate) fn is_observed(&self) -> bool {
        self.observed.is_some()
    }

    pub fn is_desktop_fixture(&self) -> bool {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        return self.desktop_fixture.is_some();
        #[cfg(not(all(windows, feature = "fixture", debug_assertions)))]
        false
    }

    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub(crate) fn desktop_fixture_case(&self) -> Option<&str> {
        self.desktop_fixture
            .as_ref()
            .map(|fixture| fixture.selection.case.as_str())
    }

    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub(crate) fn desktop_fixture_project_root(&self) -> Option<&std::path::Path> {
        self.desktop_fixture
            .as_ref()
            .map(|fixture| fixture.selection.project_root.as_path())
    }

    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub(crate) fn consume_desktop_fixture(&self) -> Result<(), CodexAdmissionUnavailable> {
        self.desktop_fixture
            .as_ref()
            .ok_or(CodexAdmissionUnavailable::IndependentAdmission)?
            .selection
            .consume_one_shot()
            .map_err(|_| CodexAdmissionUnavailable::Drift)
    }

    pub fn characterisation(&self) -> sage_domain::harness::HarnessCharacterisation {
        self.characterisation
    }

    pub(super) fn observed_build(&self) -> Option<super::super::degrade::ObservedBuild<'_>> {
        self.observed
            .is_some()
            .then(|| super::super::degrade::ObservedBuild {
                reported_version: &self.harness_version,
                characterisation: self.characterisation,
            })
    }

    pub fn entrypoint(&self) -> &EntrypointIdentity {
        &self.entrypoint
    }

    #[cfg(windows)]
    pub fn package_manifest(&self) -> Option<&sage_acp_core::ManifestExpectation> {
        self.observed.as_ref()?.manifest.as_ref()
    }

    pub(crate) fn is_same_installation(&self, other: &Self) -> bool {
        #[cfg(windows)]
        let same_manifest = self.package_manifest() == other.package_manifest();
        #[cfg(not(windows))]
        let same_manifest = true;
        same_manifest
            && self.artifact_digest() == other.artifact_digest()
            && self.harness_version() == other.harness_version()
            && self.binding_digest() == other.binding_digest()
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub(crate) fn journey_test_entrypoint(&self) -> Option<&EntrypointIdentity> {
        self.journey_test_entrypoint.as_ref()
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub(crate) fn next_journey_test_case(&self) -> Option<&'static str> {
        self.journey_test_cases
            .as_ref()?
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
    }

    pub fn launch_environment(&self) -> Vec<(OsString, OsString)> {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if let Some(fixture) = &self.desktop_fixture {
            return fixture.environment.clone();
        }
        let mut environment = inherited_environment();
        if let Some(codex_home) = self.codex_home().filter(|home| !home.is_empty()) {
            set_variable(&mut environment, "CODEX_HOME", codex_home);
        }
        environment
    }

    pub fn capability_ceiling(
        &self,
    ) -> Result<sage_acp_protocol::intent::CapabilitySnapshotV1, CodexAdmissionUnavailable> {
        let ceiling = super::super::manifest::pinned_capability_ceiling();
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if self.is_desktop_fixture() {
            return super::super::degrade::projected_desktop_fixture_capabilities(&ceiling)
                .map_err(CodexAdmissionUnavailable::from);
        }
        super::super::degrade::projected_capabilities(&ceiling, self.observed_build())
            .map(|(snapshot, _)| snapshot)
            .map_err(CodexAdmissionUnavailable::from)
    }

    pub fn model_discovery_available(&self) -> Result<bool, CodexAdmissionUnavailable> {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if self.is_desktop_fixture() {
            return Ok(self
                .desktop_fixture_case()
                .is_some_and(sage_acp_protocol::native_cases::native_case_offers_models));
        }
        if self.is_desktop_fixture() {
            return Ok(false);
        }
        super::super::degrade::projected_capabilities(
            &super::super::manifest::pinned_capability_ceiling(),
            self.observed_build(),
        )
        .map(|(_, available)| available)
        .map_err(CodexAdmissionUnavailable::from)
    }
}

pub(super) fn leaves_windows_sandbox_off(config: &str) -> bool {
    const SANDBOX_FEATURES: [&str; 4] = [
        "elevated_windows_sandbox",
        "enable_experimental_windows_sandbox",
        "experimental_windows_sandbox",
        "prefer_mxc",
    ];
    config.parse::<toml::Value>().is_ok_and(|config| {
        let set = |table: &str, key: &str| config.get(table).and_then(|table| table.get(key));
        set("windows", "sandbox").is_none()
            && !SANDBOX_FEATURES
                .iter()
                .any(|key| set("features", key).and_then(toml::Value::as_bool) == Some(true))
    })
}
