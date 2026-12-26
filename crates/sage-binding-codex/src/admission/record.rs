use sage_acp_core::hex;

use super::{
    AdmittedCodexBinding, CodexAdmissionUnavailable, ObservedEntrypoint,
    verify::{observed_binding_digest, observed_entrypoint_identity},
};

impl AdmittedCodexBinding {
    pub fn admit_observed(
        executable: std::path::PathBuf,
        version: String,
        codex_home: Option<String>,
    ) -> Result<Self, CodexAdmissionUnavailable> {
        if version.is_empty() || version.len() > 512 {
            return Err(CodexAdmissionUnavailable::IndependentAdmission);
        }
        let entrypoint = observed_entrypoint_identity(&executable)?;
        #[cfg(windows)]
        let npm = npm_launch(&entrypoint.path)?;
        let binding_digest = observed_binding_digest(&entrypoint, codex_home.as_deref());
        let artifact_digest = hex(&entrypoint.sha256);
        let binding_digest_hex = hex(&binding_digest);
        let characterisation = sage_acp_core::codex_characterisation(&version);
        Ok(Self {
            entrypoint,
            observed: Some(ObservedEntrypoint {
                codex_home,
                #[cfg(windows)]
                npm,
            }),
            binding_digest,
            binding_digest_hex,
            artifact_digest,
            harness_version: version,
            characterisation,
            #[cfg(all(any(test, feature = "test-support"), windows))]
            _cleanup: None,
        })
    }
}

#[cfg(windows)]
pub(crate) fn is_batch_launcher(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("cmd" | "bat")
    )
}

#[cfg(windows)]
fn npm_launch(
    entrypoint: &std::path::Path,
) -> Result<Option<super::NpmLaunch>, CodexAdmissionUnavailable> {
    let unavailable = CodexAdmissionUnavailable::IndependentAdmission;
    if !is_batch_launcher(entrypoint) {
        return Ok(None);
    }
    let script = sage_acp_core::shim_target(entrypoint).ok_or(unavailable)?;
    let manifest = script
        .ancestors()
        .map(|folder| folder.join("package.json"))
        .find(|manifest| manifest.is_file())
        .and_then(|manifest| sage_acp_core::ManifestExpectation::record(manifest).ok())
        .ok_or(unavailable)?;
    Ok(Some(super::NpmLaunch { script, manifest }))
}
