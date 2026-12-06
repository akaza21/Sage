use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
};

use super::{
    DiscoverySource, HarnessDiscovery, HarnessExecutable, ProbeLimits, candidates, validation,
};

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
}

#[test]
fn native_claude_install_is_discovered_and_available_to_sign_in() {
    let profile = Profile::new();
    profile.version("2.1.319");
    symlink("../share/claude/versions/2.1.319", profile.launcher()).unwrap();
    let launcher = super::native_claude::launcher(&profile.0).unwrap();
    let present = candidates::candidates_from_roots(
        &["claude"],
        [(
            DiscoverySource::KnownInstallRoot,
            launcher.parent().unwrap().to_owned(),
        )],
    );
    assert!(matches!(
        super::discover_from_candidates(
            HarnessExecutable::Claude,
            present,
            ProbeLimits::PRODUCTION
        ),
        HarnessDiscovery::Present(_)
    ));
}

#[test]
fn native_claude_rejects_link_chains_broken_links_and_escapes() {
    let profile = Profile::new();
    let binary = profile.version("2.1.319");
    let launcher = profile.launcher();
    let codex = launcher.with_file_name("codex");
    symlink(&binary, &codex).unwrap();
    assert!(!validation::authentic_harness_file(&codex, "codex"));

    let outside = profile.0.join("outside");
    fs::write(&outside, "outside").unwrap();
    let chain = binary.with_file_name("2.1.320");
    symlink(&binary, &chain).unwrap();
    for target in [outside, chain, binary.with_file_name("2.1.321")] {
        symlink(target, &launcher).unwrap();
        assert!(!validation::authentic_harness_file(&launcher, "claude"));
        fs::remove_file(&launcher).unwrap();
    }

    fs::write(&launcher, "regular executable").unwrap();
    assert!(validation::authentic_harness_file(&launcher, "claude"));
}

#[test]
fn native_claude_refuses_symlinked_install_store_parents() {
    let profile = Profile::new();
    let binary = profile.version("2.1.319");
    symlink(&binary, profile.launcher()).unwrap();
    let share = profile.0.join(".local/share");
    let moved = profile.0.join("moved-share");
    fs::rename(&share, &moved).unwrap();
    symlink(&moved, &share).unwrap();
    assert!(super::native_claude::launcher(&profile.0).is_none());
}
