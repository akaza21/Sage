use std::path::{Path, PathBuf};

use sage_repo_state::forge::{macos_gh_fallback_dirs, resolve_gh_program_with_fallbacks as res};

#[test]
fn macos_app_bundle_gh_fallback_resolution_contract() {
    let home = Path::new("/Users/alice");
    let fb = macos_gh_fallback_dirs(Some(home));
    let want = [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/Users/alice/.local/bin",
        "/opt/local/bin",
    ];
    assert_eq!(fb, want.map(PathBuf::from));
    let explicit = PathBuf::from("/custom/bin/gh");
    let min = std::env::join_paths([Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let hb = PathBuf::from("/opt/homebrew/bin/gh");
    let usr = PathBuf::from("/usr/bin/gh");
    let gh = Path::new("gh");
    assert_eq!(res(&explicit, Some(&min), &fb, |_| true), explicit);
    assert_eq!(res(gh, Some(&min), &fb, |p| p == hb), hb);
    assert_eq!(res(gh, Some(&min), &fb, |p| p == usr || p == hb), usr);
    let relative = std::env::join_paths(["", ".", "bin"]).unwrap();
    let found = |p: &Path| p.is_relative() || p == hb;
    assert_eq!(res(gh, Some(&relative), &fb, found), hb);
}
