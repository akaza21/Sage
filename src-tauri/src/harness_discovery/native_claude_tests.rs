use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};

use sage_acp_core::harness_discovery::InstalledHarness;

struct Profile(sage_test_support::temp_dir::TestTempDir);

impl Profile {
    fn new() -> Self {
        let root = sage_test_support::temp_dir::TestTempDir::unique_in(
            &std::env::temp_dir().canonicalize().unwrap(),
            "sage-native-claude",
        );
        fs::create_dir_all(root.join(".local/bin")).unwrap();
        fs::create_dir_all(root.join(".local/share/claude/versions")).unwrap();
        Self(root)
    }

    fn launcher(&self) -> PathBuf {
        self.0.join(".local/bin/claude")
    }

    fn version(&self, version: &str) -> PathBuf {
        let path = self.0.join(".local/share/claude/versions").join(version);
        sage_test_support::test_executable::write(
            &path,
            format!("#!/bin/sh\nprintf '%s\\n' '{version} (Claude Code)'\n"),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn installed(&self, version: &str) -> InstalledHarness {
        InstalledHarness {
            id: "claude-code",
            executable: self.launcher(),
            version: Some(version.into()),
        }
    }
}

#[test]
fn native_claude_install_is_available_to_sign_in() {
    let profile = Profile::new();
    let binary = profile.version("2.1.319");
    symlink("../share/claude/versions/2.1.319", profile.launcher()).unwrap();
    let catalog = crate::harnesses::HarnessCatalog::default();
    catalog.apply_presence(vec![profile.installed("2.1.319")]);
    assert_eq!(catalog.claude_cli_path(), Some(binary));
}

#[test]
fn native_claude_revalidates_the_link_and_artifact_when_the_cli_updates() {
    use sage_binding_claude::sdk::ClaudeSdkBindingRegistration;

    let profile = Profile::new();
    symlink(profile.version("2.1.319"), profile.launcher()).unwrap();
    let registration = ClaudeSdkBindingRegistration::startup();
    registration.apply_discovery(Some(&profile.installed("2.1.319")));
    let old = registration.admitted().unwrap();
    assert!(old.revalidate().is_ok());
    fs::remove_file(profile.launcher()).unwrap();
    let updated = profile.version("2.1.322");
    symlink(&updated, profile.launcher()).unwrap();
    assert!(old.revalidate().is_err());
    let stale = ClaudeSdkBindingRegistration::startup();
    stale.apply_discovery(Some(&profile.installed("2.1.319")));
    assert!(stale.admitted().is_none());

    let new = registration.refresh().unwrap();
    assert_eq!(new.harness_version(), "2.1.322");
    assert_ne!(old.artifact_digest(), new.artifact_digest());
    assert!(new.revalidate().is_ok());

    fs::write(updated, b"changed artifact").unwrap();
    assert!(new.revalidate().is_err());
    fs::remove_file(profile.launcher()).unwrap();
    symlink(profile.version("2.1.299"), profile.launcher()).unwrap();
    assert!(registration.refresh().is_err());
}
