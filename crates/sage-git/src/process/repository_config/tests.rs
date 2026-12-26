use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
};

use super::*;
use crate::{budget, test_fixture::git};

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

    for (name, key, value) in [
        ("filter", "filter.sentinel.clean", "echo ran"),
        ("ssh", "core.sshcommand", "echo ran"),
        ("diff", "diff.external", "echo ran"),
        ("include", "include.path", "extra.gitconfig"),
        ("credential", "credential.helper", "echo ran"),
        ("protectntfs", "core.protectNTFS", "false"),
    ] {
        let root = base.join(name);
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", key, value]);
        let refused = sage_git(&root, &["status", "--porcelain=v2", "-z"]).err();
        assert!(
            matches!(&refused, Some(AppError::UnsafeRepositoryConfig(m)) if m.contains(key)),
            "{key}: {refused:?}"
        );
    }
}
