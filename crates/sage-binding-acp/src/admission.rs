use std::{
    ffi::OsString,
    path::{Component, PathBuf},
    sync::Arc,
};

use sage_acp_core::{authentic_regular_file, cached_sha256_file};
use sha2::{Digest, Sha256};

use super::profile::StandardAcpProfile;

const BINDING_DIGEST_DOMAIN: &[u8] = b"sage:standard-acp:v1:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandardAcpArtifact {
    pub path: PathBuf,
    pub sha256: String,
    pub byte_len: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandardAcpCandidate {
    pub runtime: StandardAcpArtifact,
    pub reported_version: String,
}

impl StandardAcpCandidate {
    pub(crate) fn measure(path: PathBuf, version: &str) -> Option<Self> {
        let measured = authentic_regular_file(&path).then(|| std::fs::metadata(&path).ok())??;
        Some(Self {
            runtime: StandardAcpArtifact {
                sha256: cached_sha256_file(&path)?,
                byte_len: measured.len(),
                path,
            },
            reported_version: version.to_owned(),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StandardAcpLaunchExtension {
    pub args: Vec<String>,
    pub saved_env_names: Vec<String>,
}

#[derive(Debug)]
pub struct AdmittedStandardAcpBinding {
    profile: &'static StandardAcpProfile,
    binding_id: String,
    candidate: StandardAcpCandidate,
    extension: StandardAcpLaunchExtension,
    binding_digest: [u8; 32],
    binding_digest_hex: String,
}

impl AdmittedStandardAcpBinding {
    pub fn profile(&self) -> &'static StandardAcpProfile {
        self.profile
    }

    pub fn binding_id(&self) -> &str {
        &self.binding_id
    }

    pub fn candidate(&self) -> &StandardAcpCandidate {
        &self.candidate
    }

    pub fn extension(&self) -> &StandardAcpLaunchExtension {
        &self.extension
    }

    pub fn binding_digest(&self) -> [u8; 32] {
        self.binding_digest
    }

    pub fn binding_digest_hex(&self) -> &str {
        &self.binding_digest_hex
    }

    pub fn artifact_digest(&self) -> &str {
        &self.candidate.runtime.sha256
    }

    pub fn harness_version(&self) -> &str {
        &self.candidate.reported_version
    }

    pub(crate) fn launch_args(&self, of_session: &[String]) -> Vec<OsString> {
        let fixed = self.profile.fixed_args.iter().map(OsString::from);
        let chosen = of_session.iter().chain(&self.extension.args);
        fixed.chain(chosen.map(OsString::from)).collect()
    }

    pub fn revalidate(&self) -> Result<(), StandardAcpAdmissionError> {
        validate_artifact(&self.candidate.runtime)
    }
}

pub(crate) fn admit(
    profile: &'static StandardAcpProfile,
    candidate: StandardAcpCandidate,
) -> Result<Arc<AdmittedStandardAcpBinding>, StandardAcpAdmissionError> {
    admit_extended(
        profile,
        profile.binding_id,
        candidate,
        StandardAcpLaunchExtension::default(),
    )
}

pub(crate) fn admit_extended(
    profile: &'static StandardAcpProfile,
    binding_id: &str,
    candidate: StandardAcpCandidate,
    extension: StandardAcpLaunchExtension,
) -> Result<Arc<AdmittedStandardAcpBinding>, StandardAcpAdmissionError> {
    if !profile.version_shape.accepts(&candidate.reported_version) {
        return Err(StandardAcpAdmissionError::Version);
    }
    validate_artifact(&candidate.runtime)?;
    let mut digest = Sha256::new()
        .chain_update(BINDING_DIGEST_DOMAIN)
        .chain_update(binding_id.as_bytes())
        .chain_update(candidate.reported_version.as_bytes())
        .chain_update(candidate.runtime.sha256.as_bytes());
    if extension != StandardAcpLaunchExtension::default() {
        for (tag, values) in [(b'a', &extension.args), (b'e', &extension.saved_env_names)] {
            for value in values {
                digest.update([tag]);
                digest.update((value.len() as u64).to_le_bytes());
                digest.update(value.as_bytes());
            }
        }
    }
    let binding_digest: [u8; 32] = digest.finalize().into();
    Ok(Arc::new(AdmittedStandardAcpBinding {
        profile,
        binding_id: binding_id.to_owned(),
        candidate,
        extension,
        binding_digest_hex: sage_acp_core::hex(&binding_digest),
        binding_digest,
    }))
}

fn validate_artifact(artifact: &StandardAcpArtifact) -> Result<(), StandardAcpAdmissionError> {
    let path = &artifact.path;
    let direct = path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir));
    if !direct
        || !super::custom_executable::native_executable_name(path, cfg!(windows))
        || !authentic_regular_file(path)
    {
        return Err(StandardAcpAdmissionError::Path);
    }
    let unchanged = std::fs::metadata(path).is_ok_and(|found| found.len() == artifact.byte_len)
        && valid_sha256(&artifact.sha256)
        && cached_sha256_file(path).is_some_and(|digest| digest == artifact.sha256);
    unchanged
        .then_some(())
        .ok_or(StandardAcpAdmissionError::Drift)
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StandardAcpAdmissionError {
    #[error("standard ACP candidate has an invalid version")]
    Version,
    #[error("standard ACP candidate has an invalid path")]
    Path,
    #[error("standard ACP candidate does not match its package manifest contract")]
    Manifest,
    #[error("standard ACP candidate changed after admission")]
    Drift,
}
