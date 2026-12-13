use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use sage_acp_core::{
    InstalledHarness, authentic_harness_file, authentic_npm_global_descendant,
    authentic_regular_file, cached_sha256_file,
};

use super::{
    AdmittedStandardAcpBinding, NpmPackageManifestRequirement, StandardAcpAdmissionError,
    StandardAcpArtifact, StandardAcpArtifactProvenance, StandardAcpCandidate, StandardAcpProfile,
    admit, profile_for, registration::StandardAcpRegistrationCore,
};

pub(crate) const OPENCODE_SHIM: &str = "opencode.cmd";
pub(crate) const PACKAGE_BYTES_MAX: u64 = 64 * 1024;
pub const OPENCODE_BINDING_ID: &str = "opencode-acp";
#[cfg(any(test, feature = "test-support"))]
pub const OPENCODE_OBSERVED_VERSION: &str = "1.18.21";

const OPENCODE_DIRECT_PROFILE: StandardAcpProfile = StandardAcpProfile {
    package_manifest: None,
    ..super::profile::PROFILES[0]
};

#[derive(Deserialize)]
struct PackageManifest {
    name: String,
    version: String,
    bin: BTreeMap<String, String>,
}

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
    core: StandardAcpRegistrationCore<OpenCodeAdmissionUnavailable>,
}

impl OpenCodeBindingRegistration {
    pub fn startup() -> Self {
        Self {
            core: StandardAcpRegistrationCore::startup(),
        }
    }

    pub fn apply_discovery(&self, discovered: Option<&InstalledHarness>) {
        self.core.apply_discovery(
            discovered,
            OpenCodeAdmissionUnavailable::Absent,
            OpenCodeAdmissionUnavailable::CandidateInvalid,
            OpenCodeAdmissionUnavailable::Drift,
            Self::admit_shim,
        );
    }

    pub fn refresh(&self) -> Result<Arc<AdmittedStandardAcpBinding>, OpenCodeAdmissionUnavailable> {
        self.core.refresh(
            OpenCodeAdmissionUnavailable::DiscoveryPending,
            OpenCodeAdmissionUnavailable::Drift,
        )
    }

    pub fn is_available(&self) -> bool {
        self.core.is_available(OpenCodeAdmissionUnavailable::Drift)
    }

    pub fn admitted(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.core.admitted(OpenCodeAdmissionUnavailable::Drift)
    }

    pub fn unavailable(&self) -> Option<OpenCodeAdmissionUnavailable> {
        self.core.unavailable(
            OpenCodeAdmissionUnavailable::DiscoveryPending,
            OpenCodeAdmissionUnavailable::Drift,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn admitted_for_test(shim: &Path, version: &str) -> Self {
        let binding = Self::admit_shim(shim, version).expect("test OpenCode layout must admit");
        Self {
            core: StandardAcpRegistrationCore::admitted_with(binding),
        }
    }

    fn admit_shim(
        shim: &Path,
        version: &str,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, OpenCodeAdmissionUnavailable> {
        let profile =
            profile_for("opencode").ok_or(OpenCodeAdmissionUnavailable::CandidateInvalid)?;
        if let Some(candidate) = candidate_from_global_npm_shim(shim, version.to_owned()) {
            return admit(profile, candidate)
                .map_err(|_| OpenCodeAdmissionUnavailable::CandidateInvalid);
        }
        let direct = candidate_from_native_binary(shim, version.to_owned())
            .ok_or(OpenCodeAdmissionUnavailable::CandidateInvalid)?;
        admit(&OPENCODE_DIRECT_PROFILE, direct)
            .map_err(|_| OpenCodeAdmissionUnavailable::CandidateInvalid)
    }
}

impl super::StandardAcpBindingSource for OpenCodeBindingRegistration {
    fn refresh_binding(&self) -> Option<Arc<AdmittedStandardAcpBinding>> {
        self.refresh().ok()
    }
}

fn candidate_from_native_binary(
    executable: &Path,
    reported_version: String,
) -> Option<StandardAcpCandidate> {
    if !OPENCODE_DIRECT_PROFILE
        .version_shape
        .accepts(&reported_version)
    {
        return None;
    }
    let expected_name = if cfg!(windows) {
        "opencode.exe"
    } else {
        "opencode"
    };
    if !authentic_harness_file(executable, expected_name) {
        return None;
    }
    let canonical = executable.canonicalize().ok()?;
    if !authentic_regular_file(&canonical) {
        return None;
    }
    let metadata = std::fs::metadata(&canonical).ok()?;
    let sha256 = cached_sha256_file(&canonical)?;
    Some(StandardAcpCandidate {
        runtime: StandardAcpArtifact {
            path: canonical,
            sha256,
            byte_len: metadata.len(),
            provenance: StandardAcpArtifactProvenance::Direct,
        },
        package_manifest: None,
        reported_version,
    })
}

pub(crate) fn candidate_from_global_npm_shim(
    shim: &Path,
    reported_version: String,
) -> Option<StandardAcpCandidate> {
    let profile = profile_for("opencode")?;
    let valid_shim_name = if cfg!(windows) {
        authentic_harness_file(shim, OPENCODE_SHIM) || authentic_harness_file(shim, "opencode.bat")
    } else {
        authentic_harness_file(shim, "opencode")
    };
    if !profile.version_shape.accepts(&reported_version)
        || !valid_shim_name
        || shim
            .symlink_metadata()
            .ok()
            .is_none_or(|m| m.file_type().is_symlink())
    {
        return None;
    }
    let root = shim.parent()?.to_path_buf();
    let requirement = profile.package_manifest?;
    let package_relative = package_relative(requirement);
    let runtime_relative = runtime_relative(requirement)?;
    let package_manifest =
        package_artifact(&root, &package_relative, requirement, &reported_version)?;
    let runtime = root.join(&runtime_relative);
    authentic_npm_global_descendant(&root, &runtime_relative).then_some(())?;
    if runtime
        .symlink_metadata()
        .ok()
        .is_none_or(|m| m.file_type().is_symlink())
    {
        return None;
    }
    Some(StandardAcpCandidate {
        runtime: artifact(&root, &runtime_relative, runtime)?,
        package_manifest: Some(package_manifest),
        reported_version,
    })
}

pub(crate) fn validate_package_manifest(
    artifact: &StandardAcpArtifact,
    requirement: NpmPackageManifestRequirement,
    reported_version: &str,
) -> Result<(), StandardAcpAdmissionError> {
    let StandardAcpArtifactProvenance::NpmGlobal { root, relative } = &artifact.provenance else {
        return Err(StandardAcpAdmissionError::Manifest);
    };
    if relative != &package_relative(requirement) || artifact.path != root.join(relative) {
        return Err(StandardAcpAdmissionError::Manifest);
    }
    let bytes = bounded_file_bytes(&artifact.path).ok_or(StandardAcpAdmissionError::Manifest)?;
    if u64::try_from(bytes.len()).ok() != Some(artifact.byte_len)
        || digest(&bytes) != artifact.sha256
        || !manifest_matches(&bytes, requirement, reported_version)
    {
        return Err(StandardAcpAdmissionError::Manifest);
    }
    Ok(())
}

fn package_artifact(
    root: &Path,
    relative: &Path,
    requirement: NpmPackageManifestRequirement,
    reported_version: &str,
) -> Option<StandardAcpArtifact> {
    let path = root.join(relative);
    authentic_npm_global_descendant(root, relative).then_some(())?;
    let bytes = bounded_file_bytes(&path)?;
    manifest_matches(&bytes, requirement, reported_version).then_some(())?;
    Some(StandardAcpArtifact {
        path,
        sha256: digest(&bytes),
        byte_len: u64::try_from(bytes.len()).ok()?,
        provenance: StandardAcpArtifactProvenance::NpmGlobal {
            root: root.to_path_buf(),
            relative: relative.to_path_buf(),
        },
    })
}

fn artifact(root: &Path, relative: &Path, path: PathBuf) -> Option<StandardAcpArtifact> {
    let metadata = std::fs::metadata(&path).ok()?;
    Some(StandardAcpArtifact {
        sha256: cached_sha256_file(&path)?,
        byte_len: metadata.len(),
        path,
        provenance: StandardAcpArtifactProvenance::NpmGlobal {
            root: root.to_path_buf(),
            relative: relative.to_path_buf(),
        },
    })
}

fn package_relative(requirement: NpmPackageManifestRequirement) -> PathBuf {
    PathBuf::from("node_modules")
        .join(requirement.package_dir)
        .join("package.json")
}

pub(super) fn runtime_relative(requirement: NpmPackageManifestRequirement) -> Option<PathBuf> {
    let stripped = Path::new(requirement.bin_path).strip_prefix("./").ok()?;
    let mut relative = PathBuf::from("node_modules");
    relative.push(requirement.package_dir);
    let mut has_segment = false;
    for component in stripped.components() {
        let std::path::Component::Normal(segment) = component else {
            return None;
        };
        relative.push(segment);
        has_segment = true;
    }
    has_segment.then_some(relative)
}

fn bounded_file_bytes(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    sage_core::bounded_read::read_capped(file, PACKAGE_BYTES_MAX)
        .ok()
        .flatten()
}

fn manifest_matches(
    bytes: &[u8],
    requirement: NpmPackageManifestRequirement,
    reported_version: &str,
) -> bool {
    let Ok(manifest) = serde_json::from_slice::<PackageManifest>(bytes) else {
        return false;
    };
    manifest.name == requirement.name
        && manifest.version == reported_version
        && manifest
            .bin
            .get(requirement.bin_name)
            .is_some_and(|path| path == requirement.bin_path)
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests;
