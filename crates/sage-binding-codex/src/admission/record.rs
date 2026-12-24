use super::{
    AdmittedCodexBinding, CodexAdmissionUnavailable, ObservedEntrypoint, ObservedLaunchInputs,
    observed_environment,
    verify::{observed_binding_digest, observed_entrypoint_identity, sha256_hex},
};

impl AdmittedCodexBinding {
    pub(crate) fn admit_observed_with_inputs(
        executable: std::path::PathBuf,
        version: String,
        inputs: std::sync::Arc<dyn ObservedLaunchInputs>,
    ) -> Result<Self, CodexAdmissionUnavailable> {
        if version.is_empty() || version.len() > 512 {
            return Err(CodexAdmissionUnavailable::IndependentAdmission);
        }
        let entrypoint = observed_entrypoint_identity(&executable)?;
        #[cfg(windows)]
        let manifest = npm_manifest_expectation(&entrypoint.path)
            .map_err(|_| CodexAdmissionUnavailable::IndependentAdmission)?;
        let environment = observed_environment(&entrypoint.path, inputs.as_ref())?;
        let binding_digest = observed_binding_digest(&entrypoint, &environment);
        let artifact_digest = sha256_hex(entrypoint.sha256);
        let binding_digest_hex = sha256_hex(binding_digest);
        let characterisation = sage_acp_core::codex_characterisation(&version);
        Ok(Self {
            entrypoint,
            observed: Some(ObservedEntrypoint {
                environment,
                inputs,
                #[cfg(windows)]
                manifest,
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
fn npm_manifest_expectation(
    entrypoint: &std::path::Path,
) -> Result<Option<sage_acp_core::ManifestExpectation>, sage_process::error::LaunchError> {
    use sage_acp_core::ManifestExpectation;
    use sage_process::error::LaunchError;

    let extension = entrypoint.extension().and_then(|value| value.to_str());
    if !extension
        .is_some_and(|value| value.eq_ignore_ascii_case("cmd") || value.eq_ignore_ascii_case("bat"))
    {
        return Ok(None);
    }
    let parent = entrypoint
        .parent()
        .ok_or(LaunchError::InvalidAbsolutePath)?;
    let candidates = [
        parent
            .join("node_modules")
            .join("@openai")
            .join("codex")
            .join("package.json"),
        parent
            .join("global")
            .join("5")
            .join("node_modules")
            .join("@openai")
            .join("codex")
            .join("package.json"),
    ];
    for candidate in candidates {
        if candidate.is_file() {
            return ManifestExpectation::record(candidate).map(Some);
        }
    }
    // pnpm, Volta, Scoop, and Bun shims may live outside a sibling `node_modules` tree.
    // Still pin the shim file digest via `entrypoint`, without requiring a sibling manifest.
    Ok(None)
}
