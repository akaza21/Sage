use std::path::PathBuf;
#[cfg(any(test, feature = "test-support"))]
use std::sync::Mutex;

use sage_domain::harness::HarnessCharacterisation;

pub const BINDING_ID: &str = "codex-app-server";

#[derive(Debug)]
pub struct EntrypointIdentity {
    pub path: PathBuf,
    pub sha256: [u8; 32],
    pub byte_len: u64,
}

#[derive(Debug)]
pub struct AdmittedCodexBinding {
    entrypoint: EntrypointIdentity,
    observed: Option<ObservedEntrypoint>,
    binding_digest: [u8; 32],
    binding_digest_hex: String,
    artifact_digest: String,
    harness_version: String,
    characterisation: HarnessCharacterisation,
    #[cfg(all(any(test, feature = "test-support"), windows))]
    _cleanup: Option<authenticate_tests::TestCleanup>,
}

#[derive(Debug)]
struct ObservedEntrypoint {
    codex_home: Option<String>,
    #[cfg(windows)]
    npm: Option<NpmLaunch>,
}

/// What a `.cmd` launcher starts with Node, and the package it belongs to.
#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NpmLaunch {
    pub(crate) script: PathBuf,
    pub(crate) manifest: sage_acp_core::ManifestExpectation,
}

mod record;
#[cfg(windows)]
pub(crate) use record::is_batch_launcher;
mod report;
mod verify;

pub use report::CodexAdmissionUnavailable;
#[cfg(test)]
use report::leaves_windows_sandbox_off;

mod registration;
pub use registration::CodexBindingRegistration;
pub(crate) use registration::{CodexRegistrationAuthority, CodexRegistrationState};

mod startup;
pub use startup::{admit_discovered_codex_with_config_dir, startup_codex_binding_registration};

#[cfg(any(test, feature = "test-support"))]
mod test_registration;

#[cfg(all(any(test, feature = "test-support"), windows))]
mod authenticate_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use sage_test_support::temp_dir::TestTempDir;

    #[test]
    fn an_admitted_codex_that_changes_on_disk_is_refused() {
        let directory = TestTempDir::new("sage-observed-codex");
        let path = directory.join("codex.bin");
        std::fs::write(&path, b"observed-codex").unwrap();
        let binding =
            AdmittedCodexBinding::admit_observed(path.clone(), "codex 1.2.3".into(), None).unwrap();
        assert_eq!(binding.entrypoint().path, path.canonicalize().unwrap());
        binding.revalidate().unwrap();
        std::fs::write(&path, b"changed-codex").unwrap();
        assert_eq!(binding.revalidate(), Err(CodexAdmissionUnavailable::Drift));
    }

    #[test]
    fn codex_refuses_edits_until_a_windows_sandbox_is_chosen() {
        for (config, refuses) in [
            ("", true),
            ("[windows]", true),
            ("[features]\nprefer_mxc = false", true),
            ("[windows]\nsandbox = \"unelevated\"", false),
            ("[features]\nelevated_windows_sandbox = true", false),
            ("unreadable = [", false),
        ] {
            assert_eq!(leaves_windows_sandbox_off(config), refuses, "{config}");
        }
    }
}
