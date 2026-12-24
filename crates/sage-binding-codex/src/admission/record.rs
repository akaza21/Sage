use super::{
    AdmittedCodexBinding, CodexAdmissionUnavailable, ObservedEntrypoint,
    verify::{observed_binding_digest, observed_entrypoint_identity, sha256_hex},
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
        let artifact_digest = sha256_hex(entrypoint.sha256);
        let binding_digest_hex = sha256_hex(binding_digest);
        let characterisation = sage_acp_core::codex_characterisation(&version);
        Ok(Self {
            entrypoint,
            observed: Some(ObservedEntrypoint {
                codex_home,
                #[cfg(windows)]
                npm,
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
            fixture_child_environment_path(path).map(|path| (name.into(), path.into()))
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
