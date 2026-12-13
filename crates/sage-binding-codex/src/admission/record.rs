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
            #[cfg(all(windows, feature = "fixture", debug_assertions))]
            desktop_fixture: None,
            binding_digest,
            binding_digest_hex,
            artifact_digest,
            harness_version: version,
            characterisation,
            #[cfg(all(any(test, feature = "test-support"), windows))]
            journey_test_entrypoint: None,
            #[cfg(all(any(test, feature = "test-support"), windows))]
            journey_test_cases: None,
            #[cfg(all(any(test, feature = "test-support"), windows))]
            _cleanup: None,
        })
    }

    #[cfg(all(windows, feature = "fixture", debug_assertions))]
    pub fn admit_desktop_fixture(
        selection: sage_acp_core::CodexFixtureSelection,
    ) -> Result<Self, CodexAdmissionUnavailable> {
        use sha2::{Digest, Sha256};

        selection
            .revalidate()
            .map_err(|_| CodexAdmissionUnavailable::IndependentAdmission)?;
        let entrypoint = super::EntrypointIdentity {
            path: selection.artifact_path.clone(),
            sha256: selection.artifact_sha256,
            byte_len: selection.artifact_bytes,
        };
        let mut digest = Sha256::new();
        digest.update(b"sage:cp14:codex-desktop-fixture:v1");
        digest.update(selection.profile_root.as_os_str().as_encoded_bytes());
        digest.update(selection.artifact_path.as_os_str().as_encoded_bytes());
        digest.update(selection.artifact_sha256);
        digest.update(selection.artifact_bytes.to_le_bytes());
        digest.update(selection.case.as_bytes());
        let binding_digest: [u8; 32] = digest.finalize().into();
        let artifact_digest = sha256_hex(entrypoint.sha256);
        let environment = [
            ("USERPROFILE", &selection.profile_root),
            ("APPDATA", &selection.durable_dir),
            ("LOCALAPPDATA", &selection.durable_dir),
            ("TEMP", &selection.durable_dir),
            ("TMP", &selection.durable_dir),
        ]
        .into_iter()
        .map(|(name, path)| {
            fixture_child_environment_path(path).map(|path| (name.to_owned(), path))
        })
        .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            entrypoint,
            observed: None,
            desktop_fixture: Some(super::DesktopCodexFixture {
                selection,
                environment,
            }),
            binding_digest,
            binding_digest_hex: sha256_hex(binding_digest),
            artifact_digest,
            harness_version: sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION.into(),
            characterisation: sage_domain::harness::HarnessCharacterisation::Characterised,
            #[cfg(all(any(test, feature = "test-support"), windows))]
            journey_test_entrypoint: None,
            #[cfg(all(any(test, feature = "test-support"), windows))]
            journey_test_cases: None,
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

#[cfg(all(windows, feature = "fixture", debug_assertions))]
fn fixture_child_environment_path(
    path: &std::path::Path,
) -> Result<String, CodexAdmissionUnavailable> {
    let canonical = path
        .to_str()
        .ok_or(CodexAdmissionUnavailable::IndependentAdmission)?;
    let child_path = canonical.strip_prefix(r"\\?\").unwrap_or(canonical);
    if !matches!(child_path.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic()) {
        return Err(CodexAdmissionUnavailable::IndependentAdmission);
    }
    Ok(child_path.to_owned())
}
