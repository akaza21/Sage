use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
};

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
    validate_candidate(profile, &candidate)?;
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
        binding_digest_hex: binding_digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        binding_digest,
    }))
}

fn validate_candidate(
    profile: &StandardAcpProfile,
    candidate: &StandardAcpCandidate,
) -> Result<(), StandardAcpAdmissionError> {
    if !profile.version_shape.accepts(&candidate.reported_version) {
        return Err(StandardAcpAdmissionError::Version);
    }
    validate_artifact(&candidate.runtime)
}

fn validate_artifact(artifact: &StandardAcpArtifact) -> Result<(), StandardAcpAdmissionError> {
    validate_artifact_location(artifact)?;
    if std::fs::metadata(&artifact.path)
        .ok()
        .is_none_or(|metadata| metadata.len() != artifact.byte_len)
        || !valid_sha256(&artifact.sha256)
        || sage_acp_core::cached_sha256_file(&artifact.path)
            .is_none_or(|digest| digest != artifact.sha256)
    {
        return Err(StandardAcpAdmissionError::Drift);
    }
    Ok(())
}

fn validate_artifact_location(
    artifact: &StandardAcpArtifact,
) -> Result<(), StandardAcpAdmissionError> {
    let path = &artifact.path;
    validate_path(path)?;
    (super::custom_executable::native_executable_name(path, cfg!(windows))
        && sage_acp_core::authentic_regular_file(path))
    .then_some(())
    .ok_or(StandardAcpAdmissionError::Path)
}

fn validate_path(path: &Path) -> Result<(), StandardAcpAdmissionError> {
    if !path.is_absolute()
        || path.as_os_str().is_empty()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(StandardAcpAdmissionError::Path);
    }
    Ok(())
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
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
