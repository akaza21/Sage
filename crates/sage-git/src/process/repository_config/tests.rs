use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
};

use super::*;
use crate::test_fixture::git;

static PROBES: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Mutex::default);

pub(super) fn record_probe(root: &Path) {
    *PROBES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(root.to_path_buf())
        .or_default() += 1;
}

fn probes(root: &Path) -> usize {
    PROBES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(root)
        .copied()
        .unwrap_or_default()
}

fn sage_git(root: &Path, args: &[&str]) -> AppResult<GitOutput> {
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(super::super::run(
            root,
            args,
            64 * 1024,
            GitProcessPolicy::read(budget::READ),
        ))
}

#[test]
fn unsafe_repository_config_refuses_hooks_filters_fsmonitor_and_caches_clean_probe() {
    let base = sage_test_support::temp_dir::TestTempDir::new_canonical("sage-git-config");
    let clean = base.join("clean");
    fs::create_dir_all(&clean).unwrap();
    git(&clean, &["init", "-q"]);
    assert!(sage_git(&clean, &["status", "--porcelain=v2", "-z"]).is_ok());
    let first_probes = probes(&clean);
    assert!(first_probes >= 1);
    assert!(sage_git(&clean, &["status", "--porcelain=v2", "-z"]).is_ok());
    assert_eq!(probes(&clean), first_probes);

    for (name, key, value, expected_key) in [
        (
            "filter",
            "filter.sentinel.clean",
            "echo ran",
            "filter.sentinel.clean",
        ),
        ("ssh", "core.sshCommand", "echo ran", "core.sshcommand"),
        ("diff", "diff.external", "echo ran", "diff.external"),
        ("include", "include.path", "extra.gitconfig", "include.path"),
        (
            "credential",
            "credential.helper",
            "echo ran",
            "credential.helper",
        ),
        (
            "protectntfs",
            "core.protectNTFS",
            "false",
            "core.protectNTFS",
        ),
    ] {
        let root = base.join(name);
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", key, value]);
        let err = sage_git(&root, &["status", "--porcelain=v2", "-z"])
            .err()
            .expect("unsafe repository config must be refused");
        assert!(
            matches!(err, AppError::UnsafeRepositoryConfig(ref msg) if msg.contains(expected_key)),
            "{name}: expected UnsafeRepositoryConfig containing {expected_key}, got {err}"
        );
    }
}
