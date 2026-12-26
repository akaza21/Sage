use std::{ffi::OsString, path::PathBuf};

use sage_acp_core::{inherited_environment, set_variable};
use sage_acp_protocol::intent::CapabilitySnapshotV1;

use crate::degrade::ObservedBuild;

use super::{AdmittedCodexBinding, BINDING_ID, EntrypointIdentity};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodexAdmissionUnavailable {
    #[error("the exact Codex Binding has not completed independent Harness Admission")]
    IndependentAdmission,
    #[error("the admitted Codex Binding changed after admission")]
    Drift,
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
        &self.build.version
    }

    pub fn refuses_edits(&self) -> bool {
        cfg!(windows)
            && (self.read_config()).is_ok_and(|config| leaves_windows_sandbox_off(&config))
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
        self.codex_home.as_deref()
    }

    pub fn characterisation(&self) -> sage_domain::harness::HarnessCharacterisation {
        self.build.characterisation
    }

    pub(crate) fn build(&self) -> &ObservedBuild {
        &self.build
    }

    pub fn entrypoint(&self) -> &EntrypointIdentity {
        &self.entrypoint
    }

    #[cfg(windows)]
    pub(crate) fn npm_launch(&self) -> Option<&super::NpmLaunch> {
        self.npm.as_ref()
    }

    pub(crate) fn is_same_installation(&self, other: &Self) -> bool {
        #[cfg(windows)]
        let same_package = self.npm_launch() == other.npm_launch();
        #[cfg(not(windows))]
        let same_package = true;
        same_package
            && self.artifact_digest() == other.artifact_digest()
            && self.harness_version() == other.harness_version()
            && self.binding_digest() == other.binding_digest()
    }

    pub fn launch_environment(&self) -> Vec<(OsString, OsString)> {
        let mut environment = inherited_environment();
        if let Some(codex_home) = self.codex_home().filter(|home| !home.is_empty()) {
            set_variable(&mut environment, "CODEX_HOME", codex_home);
        }
        environment
    }

    pub fn capability_ceiling(&self) -> Result<CapabilitySnapshotV1, CodexAdmissionUnavailable> {
        (self.build.capabilities()).map_err(|_| CodexAdmissionUnavailable::Drift)
    }

    pub fn model_discovery_available(&self) -> bool {
        self.build.policy().session_extensions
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
