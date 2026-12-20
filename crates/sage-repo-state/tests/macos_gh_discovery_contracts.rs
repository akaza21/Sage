//! Black-box contract test for macOS `.app`-bundle `gh` CLI fallback discovery.
//!
//! Contracts: Homebrew/`~/.local/bin`/MacPorts order; explicit > `PATH` > fallback resolution.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use sage_repo_state::forge::{macos_gh_fallback_dirs, resolve_gh_program_with_fallbacks};

#[test]
fn macos_app_bundle_gh_fallback_resolution_contract() {
    let home = Path::new("/Users/alice");
    let fb = macos_gh_fallback_dirs(Some(home));
    assert_eq!(
        fb,
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/Users/alice/.local/bin",
            "/opt/local/bin"
        ]
        .map(PathBuf::from)
    );
    let explicit = PathBuf::from("/custom/bin/gh");
    let min = std::env::join_paths([Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let (hb, usr) = (
        PathBuf::from("/opt/homebrew/bin/gh"),
        PathBuf::from("/usr/bin/gh"),
    );
    assert_eq!(
        resolve_gh_program_with_fallbacks(&explicit, Some(OsStr::new("/usr/bin")), &fb, |_| true),
        explicit
    );
    assert_eq!(
        resolve_gh_program_with_fallbacks(Path::new("gh"), Some(&min), &fb, |p| p == hb),
        hb
    );
    assert_eq!(
        resolve_gh_program_with_fallbacks(Path::new("gh"), Some(&min), &fb, |p| p == usr
            || p == hb),
        usr
    );
    let rel = std::env::join_paths([Path::new(""), Path::new("."), Path::new("bin")]).unwrap();
    assert_eq!(
        resolve_gh_program_with_fallbacks(Path::new("gh"), Some(&rel), &fb, |p| {
            p == Path::new("gh") || p == Path::new("./gh") || p == Path::new("bin/gh") || p == hb
        }),
        hb
    );
}
