use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use sage_acp_protocol::usage::{UsageCell, UsageSnapshot};
use sage_domain::harness::{ModelOption, OfferedAuthMethod};

use sage_acp_core::ReleaseVersion;
use sage_acp_core::{InstalledHarness, authentic_regular_file, cached_sha256_file};

use super::{
    AdmittedStandardAcpBinding, StandardAcpArtifact, StandardAcpArtifactProvenance,
    StandardAcpCandidate, admit, antigravity_probe, profile_for,
    registration::StandardAcpRegistrationCore,
};

pub const ANTIGRAVITY_BINDING_ID: &str = "antigravity-acp";

const NOTICE_CHARS: usize = 480;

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

#[derive(Debug, Default)]
struct SignInState {
    notice: Option<String>,
    offered_methods: Vec<OfferedAuthMethod>,
}

pub struct AntigravityBindingRegistration {
    core: StandardAcpRegistrationCore<AntigravityAdmissionUnavailable>,
    sign_in: Mutex<SignInState>,
}

impl std::fmt::Debug for AntigravityBindingRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AntigravityBindingRegistration")
            .field("core", &self.core)
            .field("sign_in", &self.sign_in)
            .finish()
    }
}

impl AntigravityBindingRegistration {
    pub fn startup() -> Self {
        Self {
            core: StandardAcpRegistrationCore::startup(),
            sign_in: Mutex::new(SignInState::default()),
        }
    }

    pub fn apply_discovery(&self, discovered: Option<&InstalledHarness>) {
        self.core.apply_discovery(
            discovered,
            AntigravityAdmissionUnavailable::Absent,
            AntigravityAdmissionUnavailable::VersionUnreadable,
            AntigravityAdmissionUnavailable::Drift,
            Self::admit_binary,
        );
    }

    pub fn refresh(
        &self,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, AntigravityAdmissionUnavailable> {
        self.core.refresh(
            AntigravityAdmissionUnavailable::DiscoveryPending,
            AntigravityAdmissionUnavailable::Drift,
        )
    }

    pub fn is_available(&self) -> bool {
        self.core
            .is_available(AntigravityAdmissionUnavailable::Drift)
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.core.admitted(AntigravityAdmissionUnavailable::Drift)
    }

    pub fn unavailable(&self) -> Option<AntigravityAdmissionUnavailable> {
        self.core.unavailable(
            AntigravityAdmissionUnavailable::DiscoveryPending,
            AntigravityAdmissionUnavailable::Drift,
        )
    }

    pub fn refused_below(&self) -> Option<&'static str> {
        matches!(
            self.unavailable(),
            Some(AntigravityAdmissionUnavailable::VersionUnsupported)
        )
        .then_some(sage_acp_core::ANTIGRAVITY_MIN_VERSION)
    }

    pub fn launch_models(&self, probe: bool) -> Option<Vec<ModelOption>> {
        let binding = self.admitted()?;
        if probe {
            antigravity_probe::models(&binding)
        } else {
            antigravity_probe::known_models(&binding)
        }
    }

    pub fn launch_models_unlisted(&self) -> bool {
        self.admitted()
            .is_some_and(|binding| antigravity_probe::listing_failed(&binding))
    }

    pub fn known_probed_usage(&self) -> Option<UsageSnapshot> {
        let binding = self.admitted()?;
        super::antigravity_usage::known_usage(&binding)
    }

    pub fn probe_usage(&self) -> Option<UsageSnapshot> {
        let binding = self.admitted()?;
        super::antigravity_usage::usage(&binding)
    }

    pub fn probe_usage_outcome(&self) -> sage_acp_protocol::usage::UsageProbeOutcome {
        let Some(binding) = self.admitted() else {
            return sage_acp_protocol::usage::UsageProbeOutcome::TransientFailure;
        };
        super::antigravity_usage::usage_outcome(&binding)
    }

    pub fn sign_in_notice(&self) -> Option<String> {
        self.lock_sign_in().notice.clone()
    }

    pub fn offered_auth_methods(&self) -> Vec<OfferedAuthMethod> {
        self.lock_sign_in().offered_methods.clone()
    }

    pub fn clear_sign_in(&self) {
        let mut sign_in = self.lock_sign_in();
        sign_in.notice = None;
        sign_in.offered_methods.clear();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn admitted_for_test(executable: &Path, version: &str) -> Self {
        let binding =
            Self::admit_binary(executable, version).expect("test Antigravity binary must admit");
        Self {
            core: StandardAcpRegistrationCore::admitted_with(binding),
            sign_in: Mutex::new(SignInState::default()),
        }
    }

    fn admit_binary(
        executable: &Path,
        version: &str,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, AntigravityAdmissionUnavailable> {
        let profile =
            profile_for("antigravity").ok_or(AntigravityAdmissionUnavailable::CandidateInvalid)?;
        let normalized_version =
            normalize_version(version).ok_or(AntigravityAdmissionUnavailable::VersionUnreadable)?;
        let parsed = ReleaseVersion::parse(&normalized_version)
            .ok_or(AntigravityAdmissionUnavailable::VersionUnreadable)?;
        let minimum = ReleaseVersion::parse(sage_acp_core::ANTIGRAVITY_MIN_VERSION)
            .ok_or(AntigravityAdmissionUnavailable::CandidateInvalid)?;
        if parsed < minimum {
            return Err(AntigravityAdmissionUnavailable::VersionUnsupported);
        }
        if !profile.version_shape.accepts(&normalized_version) {
            return Err(AntigravityAdmissionUnavailable::VersionUnreadable);
        }
        let canonical = executable
            .canonicalize()
            .map_err(|_| AntigravityAdmissionUnavailable::CandidateInvalid)?;
        if !authentic_regular_file(&canonical) {
            return Err(AntigravityAdmissionUnavailable::CandidateInvalid);
        }
        let metadata = std::fs::metadata(&canonical)
            .map_err(|_| AntigravityAdmissionUnavailable::CandidateInvalid)?;
        let sha256 = cached_sha256_file(&canonical)
            .ok_or(AntigravityAdmissionUnavailable::CandidateInvalid)?;
        let candidate = StandardAcpCandidate {
            runtime: StandardAcpArtifact {
                path: canonical,
                sha256,
                byte_len: metadata.len(),
                provenance: StandardAcpArtifactProvenance::Direct,
            },
            package_manifest: None,
            reported_version: normalized_version,
        };
        admit(profile, candidate).map_err(|_| AntigravityAdmissionUnavailable::CandidateInvalid)
    }

    fn lock_sign_in(&self) -> std::sync::MutexGuard<'_, SignInState> {
        self.sign_in
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn normalize_version(version: &str) -> Option<String> {
    let trimmed = version.trim();
    let stripped = trimmed
        .strip_prefix("agy ")
        .or_else(|| trimmed.strip_prefix("antigravity "))
        .unwrap_or(trimmed);
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

impl super::StandardAcpBindingSource for AntigravityBindingRegistration {
    fn refresh_binding(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.refresh().ok()
    }

    fn record_sign_in(&self, notice: &str) {
        let notice: String = notice.chars().take(NOTICE_CHARS).collect();
        self.lock_sign_in().notice = Some(notice);
    }

    fn record_sign_in_methods(&self, methods: Vec<OfferedAuthMethod>) {
        self.lock_sign_in().offered_methods = methods;
    }

    fn session_ready(&self) {
        self.clear_sign_in();
    }

    fn usage_cell(&self) -> Option<Arc<UsageCell>> {
        let cell = Arc::new(UsageCell::default());
        if let Some(snapshot) = self.known_probed_usage() {
            cell.replace(snapshot);
        }
        Some(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom_executable::write_test_executable;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = sage_test_support::test_paths::temp_dir()
            .join(format!("sage-antigravity-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn admits_native_binary_at_or_above_minimum_and_refuses_older_versions() {
        let dir = temp_dir("admit");
        let binary_name = if cfg!(windows) { "agy.exe" } else { "agy" };
        let binary = dir.join(binary_name);
        write_test_executable(&binary, b"synthetic-agy-binary");

        let registration = AntigravityBindingRegistration::startup();
        assert_eq!(
            registration.unavailable(),
            Some(AntigravityAdmissionUnavailable::DiscoveryPending)
        );

        registration.apply_discovery(Some(&InstalledHarness {
            id: "antigravity",
            executable: binary.clone(),
            version: Some("1.5.0".into()),
        }));
        assert!(!registration.is_available());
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
        assert_eq!(registration.unavailable(), None);
        assert_eq!(registration.refused_below(), None);
        let admitted = registration.admitted().expect("admitted");
        assert_eq!(admitted.binding_id(), ANTIGRAVITY_BINDING_ID);
        assert_eq!(admitted.harness_version(), "1.5.19");
        assert!(!admitted.profile().client_capabilities.read_text_file);
        assert!(!admitted.profile().client_capabilities.write_text_file);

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
