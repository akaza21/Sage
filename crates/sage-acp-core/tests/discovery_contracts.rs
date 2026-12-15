//! Black-box contract tests for first-principles harness discovery in `sage-acp-core`.
//!
//! Contracts locked in:
//! 1. Local NTFS junctions/symlinks and Windows `.bat`/`.cmd`/`.exe` case-insensitive filenames
//!    validate via safe local canonicalization while UNC paths and relative traversals are rejected.
//! 2. Multi-line `--version` output (with Node deprecation warnings) and prerelease semver tags
//!    (`-beta.1`, `-rc.1`) parse cleanly across harnesses.
//! 3. Multi-candidate PATH discovery falls through a broken/stale shim to a later working candidate
//!    and `DisplayVersionCache` retains the resolved target without evicting across refreshes.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use sage_acp_core::{
    DiscoverySource, DisplayVersionCache, InstalledHarness, authentic_descendant_file,
    authentic_harness_file, discover_installed_harness_presence_with_overrides,
    enrich_installed_harness_versions_each_with_sources, revalidate_harness_version,
    validate_override_file,
};
use uuid::Uuid;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-disc-{label}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn write_script(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, body).expect("write script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms).unwrap();
    }
}

#[test]
fn local_junctions_case_insensitive_bat_and_unc_rejection_contracts() {
    let root = temp_dir("validation");
    let target_dir = root.join("store");
    fs::create_dir_all(&target_dir).unwrap();

    #[cfg(windows)]
    {
        let bat = target_dir.join("CODEX.BAT");
        write_script(&bat, "@echo off\r\necho codex-cli 0.177.3\r\n");
        assert!(authentic_harness_file(&bat, "codex.bat"));
        assert!(validate_override_file(&bat).is_ok());

        let junction = root.join("pnpm-bin");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target_dir)
            .status()
            .expect("create junction");
        if status.success() {
            let via_junction = junction.join("codex.bat");
            assert!(
                validate_override_file(&via_junction).is_ok(),
                "local NTFS junction override must be allowed"
            );
            assert!(
                authentic_descendant_file(&root, Path::new("pnpm-bin").join("codex.bat")),
                "local NTFS junction descendant must be allowed"
            );
        }

        // UNC paths and relative traversals remain strictly refused.
        assert!(validate_override_file(Path::new(r"\\server\share\codex.exe")).is_err());
        assert!(validate_override_file(&root.join("..").join("codex.exe")).is_err());
        assert!(validate_override_file(&target_dir).is_err());
    }

    #[cfg(unix)]
    {
        let real = target_dir.join("codex");
        write_script(&real, "#!/bin/sh\necho codex-cli 0.177.3\n");
        let link = root.join("codex");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(validate_override_file(&link).is_ok());
        assert!(authentic_harness_file(&link, "codex"));
        assert!(validate_override_file(&root.join("..").join("codex")).is_err());
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn multiline_and_prerelease_version_parsing_contracts() {
    let root = temp_dir("version-parse");

    #[cfg(windows)]
    let cases: &[(&str, &str, &str, &str)] = &[
        (
            "claude-code",
            "claude.cmd",
            "@echo off\r\necho (node:1234) [DEP0040] DeprecationWarning: punycode\r\necho 2.1.320-beta.1 (Claude Code)\r\n",
            "2.1.320-beta.1",
        ),
        (
            "codex",
            "codex.bat",
            "@echo off\r\necho Checking for updates...\r\necho codex-cli 0.177.3-rc.1\r\n",
            "0.177.3-rc.1",
        ),
        (
            "pi",
            "pi.cmd",
            "@echo off\r\necho (node:99) ExperimentalWarning: foo\r\necho 1.5.2-rc.2\r\n",
            "1.5.2-rc.2",
        ),
        (
            "opencode",
            "opencode.cmd",
            "@echo off\r\necho Notice: update available\r\necho 1.18.21-beta.4\r\n",
            "1.18.21-beta.4",
        ),
    ];

    #[cfg(not(windows))]
    let cases: &[(&str, &str, &str, &str)] = &[
        (
            "claude-code",
            "claude",
            "#!/bin/sh\necho '(node:1234) [DEP0040] DeprecationWarning: punycode'\necho '2.1.320-beta.1 (Claude Code)'\n",
            "2.1.320-beta.1",
        ),
        (
            "codex",
            "codex",
            "#!/bin/sh\necho 'Checking for updates...'\necho 'codex-cli 0.177.3-rc.1'\n",
            "0.177.3-rc.1",
        ),
        (
            "pi",
            "pi",
            "#!/bin/sh\necho '(node:99) ExperimentalWarning: foo'\necho '1.5.2-rc.2'\n",
            "1.5.2-rc.2",
        ),
        (
            "opencode",
            "opencode",
            "#!/bin/sh\necho 'Notice: update available'\necho '1.18.21-beta.4'\n",
            "1.18.21-beta.4",
        ),
    ];

    for (id, file, body, expected) in cases {
        let script = root.join(file);
        write_script(&script, body);
        let parsed = revalidate_harness_version(id, &script);
        assert_eq!(parsed.as_deref(), Some(*expected), "harness={id}");
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn multi_candidate_path_fallback_and_cache_retention_contract() {
    let root = temp_dir("path-fallback");
    let broken_dir = root.join("01-broken");
    let working_dir = root.join("02-working");
    fs::create_dir_all(&broken_dir).unwrap();
    fs::create_dir_all(&working_dir).unwrap();

    let name = if cfg!(windows) { "pi.cmd" } else { "pi" };
    let broken_shim = broken_dir.join(name);
    let working_shim = working_dir.join(name);

    #[cfg(windows)]
    {
        write_script(&broken_shim, "@echo off\r\nexit /b 1\r\n");
        write_script(&working_shim, "@echo off\r\necho 1.5.4\r\n");
    }
    #[cfg(not(windows))]
    {
        write_script(&broken_shim, "#!/bin/sh\nexit 1\n");
        write_script(&working_shim, "#!/bin/sh\necho 1.5.4\n");
    }

    let prev_path = std::env::var_os("PATH");
    let joined_path =
        std::env::join_paths([broken_dir.as_path(), working_dir.as_path()]).expect("join PATH");
    // SAFETY: integration test binary runs this single PATH-mutating test; restored before return.
    unsafe { std::env::set_var("PATH", &joined_path) };

    let present = discover_installed_harness_presence_with_overrides(&HashMap::new());
    let pi_present: Vec<(InstalledHarness, DiscoverySource)> =
        present.into_iter().filter(|(h, _)| h.id == "pi").collect();
    assert_eq!(pi_present.len(), 1);
    assert_eq!(
        pi_present[0].0.executable.canonicalize().unwrap(),
        broken_shim.canonicalize().unwrap()
    );

    let cache_path = root.join("harness-versions.json");
    let cache = DisplayVersionCache::open_persisted(cache_path.clone());
    let enriched = enrich_installed_harness_versions_each_with_sources(&pi_present, &cache, |_| {});

    // SAFETY: restores the original `PATH` captured at the start of this test.
    unsafe {
        if let Some(prev) = prev_path {
            std::env::set_var("PATH", prev);
        } else {
            std::env::remove_var("PATH");
        }
    }

    assert_eq!(enriched.len(), 1);
    assert_eq!(enriched[0].0.version.as_deref(), Some("1.5.4"));
    assert_eq!(
        enriched[0].0.executable.canonicalize().unwrap(),
        working_shim.canonicalize().unwrap(),
        "discovery must fall through broken first PATH shim to working candidate"
    );

    // Persisted cache retains the working target across reloads.
    let reloaded = DisplayVersionCache::open_persisted(cache_path);
    let second = enrich_installed_harness_versions_each_with_sources(&enriched, &reloaded, |_| {});
    assert_eq!(second[0].0.version.as_deref(), Some("1.5.4"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn local_path_lookup_rejects_unc_and_traversal_while_resolving_local_binary() {
    use sage_acp_core::find_local_executable_in_path;

    let root = temp_dir("local-path-vault");
    let local_bin = root.join("bin");
    fs::create_dir_all(&local_bin).unwrap();
    #[cfg(windows)]
    let shim = local_bin.join("op.cmd");
    #[cfg(not(windows))]
    let shim = local_bin.join("op");
    fs::write(&shim, "ok").unwrap();

    #[cfg(windows)]
    let npm_shim = local_bin.join("npm.cmd");
    #[cfg(not(windows))]
    let npm_shim = local_bin.join("npm");
    fs::write(&npm_shim, "ok").unwrap();

    // UNC / network / relative PATH entries never resolve; local fallback still resolves
    // both bare names ("op") and extension-bearing names ("npm.cmd", R4).
    let unc_only = std::env::join_paths([std::path::Path::new(r"\\evil-host\share\bin")]).unwrap();
    let npm_query = if cfg!(windows) { "npm.cmd" } else { "npm" };
    assert_eq!(find_local_executable_in_path("op", Some(&unc_only)), None);
    assert_eq!(
        find_local_executable_in_path(npm_query, Some(&unc_only)),
        None
    );
    let rel_only = std::env::join_paths([std::path::Path::new("relative-bin")]).unwrap();
    assert_eq!(find_local_executable_in_path("op", Some(&rel_only)), None);

    let mixed = std::env::join_paths([
        std::path::Path::new(r"\\evil-host\share\bin"),
        local_bin.as_path(),
    ])
    .unwrap();
    assert_eq!(
        find_local_executable_in_path("op", Some(&mixed)),
        Some(shim.canonicalize().unwrap())
    );
    assert_eq!(
        find_local_executable_in_path(npm_query, Some(&mixed)),
        Some(npm_shim.canonicalize().unwrap())
    );
    for bad_name in ["", "../op", r"sub\op", "sub/op", "."] {
        assert_eq!(
            find_local_executable_in_path(bad_name, Some(&mixed)),
            None,
            "must reject non-basename {bad_name:?}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}
