use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::supervisor::validate_absolute_normalized;
use sage_process::error::LaunchError;

pub(super) const MANIFEST_BYTES_MAX: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestExpectation {
    canonical_absolute_path: PathBuf,
    sha256: [u8; 32],
    byte_len: u64,
}

impl ManifestExpectation {
    #[cfg(windows)]
    pub fn record(canonical_absolute_path: PathBuf) -> Result<Self, LaunchError> {
        let Some(bytes) = sage_core::bounded_read::read_capped(
            open_denying_writers(&canonical_absolute_path)?,
            MANIFEST_BYTES_MAX,
        )
        .map_err(|_| LaunchError::Io)?
        else {
            validate_absolute_normalized(&canonical_absolute_path)?;
            return Err(LaunchError::IdentityMismatch);
        };
        Self::new(
            canonical_absolute_path,
            Sha256::digest(&bytes).into(),
            bytes.len() as u64,
        )
    }

    #[cfg_attr(
        not(windows),
        expect(
            dead_code,
            reason = "only the Windows supervisor pins launch manifests"
        )
    )]
    pub(super) fn open_for_launch(
        spec: &super::supervisor::LaunchSpec,
    ) -> Result<Option<ManifestGuard>, LaunchError> {
        spec.artifact
            .manifest
            .as_ref()
            .map(Self::open_guard)
            .transpose()
    }

    pub fn new(
        canonical_absolute_path: PathBuf,
        sha256: [u8; 32],
        byte_len: u64,
    ) -> Result<Self, LaunchError> {
        validate_absolute_normalized(&canonical_absolute_path)?;
        if byte_len > MANIFEST_BYTES_MAX {
            return Err(LaunchError::IdentityMismatch);
        }
        Ok(Self {
            canonical_absolute_path,
            sha256,
            byte_len,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn path(&self) -> &Path {
        &self.canonical_absolute_path
    }

    pub fn open_guard(&self) -> Result<ManifestGuard, LaunchError> {
        let mut file = open_denying_writers(&self.canonical_absolute_path)?;
        let mut bytes = Vec::with_capacity(usize::try_from(self.byte_len).unwrap_or(0));
        file.by_ref()
            .take(self.byte_len.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| LaunchError::Io)?;
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) != self.byte_len || digest != self.sha256
        {
            tracing::warn!(
                path = ?self.canonical_absolute_path,
                expected_bytes = self.byte_len,
                observed_bytes = bytes.len(),
                "ACP launch package manifest changed after admission"
            );
            return Err(LaunchError::IdentityMismatch);
        }
        Ok(ManifestGuard { _file: file, bytes })
    }
}

#[must_use = "dropping the manifest guard reopens the substitution window"]
pub struct ManifestGuard {
    /// Held open so writers stay denied until the guard drops.
    _file: File,
    #[cfg_attr(
        not(windows),
        expect(
            dead_code,
            reason = "only the Windows supervisor reads the pinned bytes"
        )
    )]
    bytes: Vec<u8>,
}

impl ManifestGuard {
    #[cfg(windows)]
    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[cfg(windows)]
fn open_denying_writers(path: &Path) -> Result<File, LaunchError> {
    super::windows::artifact::open_pinned_regular_file(path)
}

#[cfg(not(windows))]
fn open_denying_writers(path: &Path) -> Result<File, LaunchError> {
    File::open(path).map_err(|_| LaunchError::Io)
}
