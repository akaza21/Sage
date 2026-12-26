use std::{path::Path, sync::Arc};

use sage_acp_core::{Admission, InstalledHarness, authentic_harness_file, cached_sha256_file};

use super::{
    AdmittedStandardAcpBinding, StandardAcpArtifact, StandardAcpCandidate, admit, profile_for,
};

pub const OPENCODE_BINDING_ID: &str = "opencode-acp";
#[cfg(any(test, feature = "test-support"))]
pub const OPENCODE_OBSERVED_VERSION: &str = "1.18.21";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OpenCodeAdmissionUnavailable {
    #[error("OpenCode discovery is still in progress")]
    DiscoveryPending,
    #[error("OpenCode is not installed")]
    Absent,
    #[error("the discovered OpenCode installation is invalid")]
    CandidateInvalid,
    #[error("the discovered OpenCode installation changed after admission")]
    Drift,
}

#[derive(Debug)]
pub struct OpenCodeBindingRegistration {
    core: Admission<AdmittedStandardAcpBinding, OpenCodeAdmissionUnavailable>,
}

impl OpenCodeBindingRegistration {
    pub fn startup() -> Self {
        Self {
            core: Admission::new(
                Err(OpenCodeAdmissionUnavailable::DiscoveryPending),
                OpenCodeAdmissionUnavailable::Drift,
            ),
        }
    }

    pub fn apply_discovery(&self, discovered: Option<&InstalledHarness>) {
        self.core.set(
            discovered
                .ok_or(OpenCodeAdmissionUnavailable::Absent)
                .and_then(|discovered| {
                    let version = discovered
                        .version
                        .as_deref()
                        .ok_or(OpenCodeAdmissionUnavailable::CandidateInvalid)?;
                    Self::admit_program(&discovered.executable, version)
                }),
        );
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedStandardAcpBinding>, OpenCodeAdmissionUnavailable> {
        self.core.recheck(|binding| binding.revalidate().is_ok())
    }

    pub fn is_available(&self) -> bool {
        self.core.is_available()
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.core.current().ok()
    }

    pub fn unavailable(&self) -> Option<OpenCodeAdmissionUnavailable> {
        self.core.unavailable()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn admitted_for_test(executable: &Path, version: &str) -> Self {
        let binding = Self::admit_program(executable, version).expect("test OpenCode must admit");
        Self {
            core: Admission::new(Ok(binding), OpenCodeAdmissionUnavailable::Drift),
        }
    }

    fn admit_program(
        executable: &Path,
        version: &str,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, OpenCodeAdmissionUnavailable> {
        let profile =
            profile_for("opencode").ok_or(OpenCodeAdmissionUnavailable::CandidateInvalid)?;
        native_candidate(executable)
            .and_then(|runtime| {
                admit(
                    profile,
                    StandardAcpCandidate {
                        runtime,
                        reported_version: version.to_owned(),
                    },
                )
                .ok()
            })
            .ok_or(OpenCodeAdmissionUnavailable::CandidateInvalid)
    }
}

impl super::StandardAcpBindingSource for OpenCodeBindingRegistration {
    fn refresh_binding(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.refresh().ok()
    }
}

fn native_candidate(executable: &Path) -> Option<StandardAcpArtifact> {
    let expected_name = if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    };
    let path = authentic_harness_file(executable, expected_name)
        .then(|| executable.canonicalize().ok())??;
    Some(StandardAcpArtifact {
        sha256: cached_sha256_file(&path)?,
        byte_len: std::fs::metadata(&path).ok()?.len(),
        path,
    })
}

#[cfg(test)]
mod tests;
