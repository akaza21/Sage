//! Hermetic Git fixture helpers shared by this crate's tests and by
//! dependents that enable `test-support` from `[dev-dependencies]`.
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::process::fixture_git;

/// Runs `git -C <root> <args>` and fails the test with Git's stderr when it
/// does not succeed.
pub fn git(root: &Path, args: &[&str]) {
    let output = fixture_git()
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("run fixture git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A fresh, uniquely named `<temp>/<prefix>-…` repository with a fixed identity, no line
/// ending conversion, and `readme.txt` (`first\n`) committed as `message`.
pub fn committed_repository(prefix: &str, message: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let root = std::env::temp_dir().join(format!(
        "{prefix}-{}-{nanos:x}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).expect("create fixture repository");
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "sage@example.invalid"],
        &["config", "user.name", "Sage Test"],
        &["config", "core.autocrlf", "false"],
    ] {
        git(&root, args);
    }
    std::fs::write(root.join("readme.txt"), "first\n").expect("write readme");
    git(&root, &["add", "readme.txt"]);
    git(&root, &["commit", "-q", "-m", message]);
    root
}
