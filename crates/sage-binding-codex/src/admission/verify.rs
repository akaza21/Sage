use std::{fs::File, io::Read};

use sha2::{Digest, Sha256};

use super::{
    AdmittedCodexBinding, CodexAdmissionUnavailable, EntrypointIdentity, observed_environment,
};

impl AdmittedCodexBinding {
    pub fn revalidate(&self) -> Result<(), CodexAdmissionUnavailable> {
        #[cfg(all(windows, feature = "fixture", debug_assertions))]
        if let Some(fixture) = &self.desktop_fixture {
            return fixture
                .selection
                .revalidate()
                .map_err(|_| CodexAdmissionUnavailable::Drift);
        }
        if let Some(observed) = &self.observed {
            #[cfg(windows)]
            let _manifest_guard = observed
                .manifest
                .as_ref()
                .map(|manifest| manifest.open_guard())
                .transpose()
                .map_err(|_| CodexAdmissionUnavailable::Drift)?;
            let current = observed_entrypoint_identity(&self.entrypoint.path)?;
            return (current.sha256 == self.entrypoint.sha256
                && current.byte_len == self.entrypoint.byte_len
                && observed.environment
                    == observed_environment(&self.entrypoint.path, observed.inputs.as_ref())?)
            .then_some(())
            .ok_or(CodexAdmissionUnavailable::Drift);
        }
        Err(CodexAdmissionUnavailable::IndependentAdmission)
    }
}

pub(super) fn observed_entrypoint_identity(
    path: &std::path::Path,
) -> Result<EntrypointIdentity, CodexAdmissionUnavailable> {
    const MAX_OBSERVED_EXECUTABLE_BYTES: u64 = 512 * 1024 * 1024;
    let path = path
        .canonicalize()
        .map_err(|_| CodexAdmissionUnavailable::IndependentAdmission)?;
    let metadata = path
        .metadata()
        .map_err(|_| CodexAdmissionUnavailable::IndependentAdmission)?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_OBSERVED_EXECUTABLE_BYTES
    {
        return Err(CodexAdmissionUnavailable::IndependentAdmission);
    }
    let mut file =
        File::open(&path).map_err(|_| CodexAdmissionUnavailable::IndependentAdmission)?;
    let mut digest = Sha256::new();
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut chunk)
            .map_err(|_| CodexAdmissionUnavailable::IndependentAdmission)?;
        if read == 0 {
            break;
        }
        digest.update(&chunk[..read]);
    }
    Ok(EntrypointIdentity {
        path,
        sha256: digest.finalize().into(),
        byte_len: metadata.len(),
    })
}

pub(super) fn observed_binding_digest(
    entrypoint: &EntrypointIdentity,
    environment: &[(String, String)],
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"sage:observed-codex-app-server:v1:");
    digest.update(entrypoint.path.as_os_str().as_encoded_bytes());
    digest.update(entrypoint.sha256);
    digest.update(entrypoint.byte_len.to_le_bytes());
    if let Some((_, codex_home)) = environment.iter().find(|(k, _)| k == "CODEX_HOME") {
        digest.update(b":codex_home:");
        digest.update(codex_home.as_bytes());
    }
    digest.finalize().into()
}

pub(super) fn sha256_hex(digest: [u8; 32]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}
