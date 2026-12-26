use std::{path::Path, sync::Arc};

use sage_acp_core::{ANTIGRAVITY_MIN_VERSION, ReleaseVersion};
use sage_acp_protocol::usage::{UsageCell, UsageProbeOutcome, UsageSnapshot};
use sage_domain::harness::ModelOption;

use super::{
    AdmittedStandardAcpBinding, StandardAcpCandidate, admit, antigravity_probe, antigravity_usage,
    discovered::{DiscoveredAgent, DiscoveredRegistration},
    profile_for,
};

pub const ANTIGRAVITY_BINDING_ID: &str = "antigravity-acp";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AntigravityAdmissionUnavailable {
    #[error("Antigravity discovery is still in progress")]
    DiscoveryPending,
    #[error("Antigravity is not installed")]
    Absent,
    #[error("the installed Antigravity version could not be read")]
    VersionUnreadable,
    #[error("the installed Antigravity version is older than Sage supports")]
    VersionUnsupported,
    #[error("the discovered Antigravity installation is invalid")]
    CandidateInvalid,
    #[error("the discovered Antigravity installation changed after admission")]
    Drift,
}

pub type AntigravityBindingRegistration = DiscoveredRegistration<AntigravityAdmissionUnavailable>;

impl AntigravityBindingRegistration {
    pub fn refused_below(&self) -> Option<&'static str> {
        (self.unavailable() == Some(AntigravityAdmissionUnavailable::VersionUnsupported))
            .then_some(ANTIGRAVITY_MIN_VERSION)
    }

    pub fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        let binding = self.admitted()?;
        if probe {
            antigravity_probe::models(&binding)
        } else {
            antigravity_probe::known_models(&binding)
        }
    }

    pub fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        antigravity_usage::known_usage(&*self.admitted()?)
    }

    pub fn probe_usage_outcome(&self) -> UsageProbeOutcome {
        self.admitted()
            .map_or(UsageProbeOutcome::TransientFailure, |binding| {
                antigravity_usage::usage_outcome(&binding)
            })
    }
}

impl DiscoveredAgent for AntigravityAdmissionUnavailable {
    const PENDING: Self = Self::DiscoveryPending;
    const ABSENT: Self = Self::Absent;
    const DRIFT: Self = Self::Drift;

    fn admit(
        executable: &Path,
        version: Option<&str>,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, Self> {
        let profile = profile_for("antigravity").ok_or(Self::CandidateInvalid)?;
        let version = version.map(bare_version).ok_or(Self::VersionUnreadable)?;
        let parsed = ReleaseVersion::parse(version).ok_or(Self::VersionUnreadable)?;
        let minimum =
            ReleaseVersion::parse(ANTIGRAVITY_MIN_VERSION).ok_or(Self::CandidateInvalid)?;
        if parsed < minimum {
            return Err(Self::VersionUnsupported);
        }
        if !profile.version_shape.accepts(version) {
            return Err(Self::VersionUnreadable);
        }
        executable
            .canonicalize()
            .ok()
            .and_then(|path| StandardAcpCandidate::measure(path, version))
            .and_then(|candidate| admit(profile, candidate).ok())
            .ok_or(Self::CandidateInvalid)
    }

    fn usage_cell(registration: &AntigravityBindingRegistration) -> Option<Arc<UsageCell>> {
        let cell = Arc::new(UsageCell::default());
        if let Some(snapshot) = registration.known_probed_usage() {
            cell.replace(snapshot);
        }
        Some(cell)
    }
}

fn bare_version(version: &str) -> &str {
    let version = version.trim();
    ["agy ", "antigravity "]
        .iter()
        .find_map(|name| version.strip_prefix(name))
        .unwrap_or(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom_executable::write_test_executable;
    use sage_acp_core::InstalledHarness;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = sage_test_support::test_paths::temp_dir()
            .join(format!("sage-antigravity-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn launched_processes_never_update_agy_by_themselves() {
        let dir = temp_dir("environment");
        let binary = dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        write_test_executable(&binary, b"synthetic-agy-binary");
        let registration = AntigravityBindingRegistration::admitted_for_test(&binary, "1.5.22");
        let binding = registration.admitted().expect("admitted");
        let environment = antigravity_probe::binding_environment(&binding);
        assert!(
            environment
                .iter()
                .any(|(key, value)| key == "AGY_CLI_DISABLE_AUTO_UPDATE" && value == "true")
        );
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[test]
    fn admits_native_binary_at_or_above_minimum_and_refuses_older_versions() {
        let dir = temp_dir("admit");
        let binary_name = if cfg!(windows) { "agy.exe" } else { "agy" };
        let binary = dir.join(binary_name);
        write_test_executable(&binary, b"synthetic-agy-binary");

        let registration = AntigravityBindingRegistration::startup();
        registration.apply_discovery(Some(&InstalledHarness {
            id: "antigravity",
            executable: binary.clone(),
            version: Some("1.5.0".into()),
        }));
        assert_eq!(
            registration.unavailable(),
            Some(AntigravityAdmissionUnavailable::VersionUnsupported)
        );
        assert_eq!(
            registration.refused_below(),
            Some(sage_acp_core::ANTIGRAVITY_MIN_VERSION)
        );

        registration.apply_discovery(Some(&InstalledHarness {
            id: "antigravity",
            executable: binary.clone(),
            version: Some("1.5.19".into()),
        }));
        assert!(registration.is_available());
        let admitted = registration.admitted().expect("admitted");
        assert_eq!(admitted.harness_version(), "1.5.19");

        write_test_executable(&binary, b"modified-agy-binary");
        assert_eq!(
            registration.refresh().err(),
            Some(AntigravityAdmissionUnavailable::Drift)
        );
        assert!(!registration.is_available());

        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[cfg(windows)]
    #[test]
    fn refuses_windows_cmd_shim_for_direct_antigravity_launch() {
        let dir = temp_dir("shim");
        let shim = dir.join("agy.cmd");
        std::fs::write(&shim, "@echo off\r\necho 1.5.19\r\n").expect("write shim");
        let registration = AntigravityBindingRegistration::startup();
        registration.apply_discovery(Some(&InstalledHarness {
            id: "antigravity",
            executable: shim,
            version: Some("1.5.19".into()),
        }));
        assert_eq!(
            registration.unavailable(),
            Some(AntigravityAdmissionUnavailable::CandidateInvalid)
        );
        std::fs::remove_dir_all(dir).expect("cleanup");
    }
}
