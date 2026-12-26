use std::{path::Path, sync::Arc};

use sage_acp_core::authentic_harness_file;

use super::{
    AdmittedStandardAcpBinding, StandardAcpCandidate, admit,
    discovered::{DiscoveredAgent, DiscoveredRegistration},
    profile_for,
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

pub type OpenCodeBindingRegistration = DiscoveredRegistration<OpenCodeAdmissionUnavailable>;

impl DiscoveredAgent for OpenCodeAdmissionUnavailable {
    const PENDING: Self = Self::DiscoveryPending;
    const ABSENT: Self = Self::Absent;
    const DRIFT: Self = Self::Drift;

    fn admit(
        executable: &Path,
        version: Option<&str>,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, Self> {
        native_binding(executable, version).ok_or(Self::CandidateInvalid)
    }
}

fn native_binding(
    executable: &Path,
    version: Option<&str>,
) -> Option<Arc<AdmittedStandardAcpBinding>> {
    let name = if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    };
    let version = version.filter(|_| authentic_harness_file(executable, name))?;
    let candidate = StandardAcpCandidate::measure(executable.canonicalize().ok()?, version)?;
    admit(profile_for("opencode")?, candidate).ok()
}

#[cfg(test)]
mod tests;
