//! Black-box contract tests for first-principles harness discovery in `sage-acp-core`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use sage_acp_core::authentic_descendant_file;
use sage_acp_core::{
    DiscoverySource, DisplayVersionCache, InstalledHarness, authentic_harness_file,
    discover_installed_harness_presence_with_overrides,
    enrich_installed_harness_versions_each_with_sources, revalidate_harness_version,
    validate_override_file,
};
use sage_test_support::{temp_dir::TestTempDir, test_wait::serial_process_guard};

fn temp_dir(label: &str) -> TestTempDir {
    TestTempDir::new(&format!("sage-disc-{label}"))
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
}

#[test]
fn multiline_and_prerelease_version_parsing_contracts() {
    let _environment = serial_process_guard();
    let root = temp_dir("version-parse");

    for (id, warning, line, expected) in [
        (
            "claude-code",
            "(node:1234) [DEP0040] DeprecationWarning: punycode",
            "2.1.320-beta.1 (Claude Code)",
            "2.1.320-beta.1",
        ),
        (
            "codex",
            "Checking for updates...",
            "codex-cli 0.177.3-rc.1",
            "0.177.3-rc.1",
        ),
        (
            "pi",
            "(node:99) ExperimentalWarning: foo",
            "1.5.2-rc.2",
            "1.5.2-rc.2",
        ),
        (
            "opencode",
            "Notice: update available",
            "1.18.21-beta.4",
            "1.18.21-beta.4",
        ),
    ] {
        let name = id.trim_end_matches("-code");
        let (file, body) = if cfg!(windows) {
            (
                format!("{name}.cmd"),
                format!("@echo off\r\necho {warning}\r\necho {line}\r\n"),
            )
        } else {
            (
                name.to_owned(),
                format!("#!/bin/sh\necho '{warning}'\necho '{line}'\n"),
            )
        };
        let script = root.join(file);
        write_script(&script, &body);
        assert_eq!(
            revalidate_harness_version(id, &script).as_deref(),
            Some(expected),
            "harness={id}"
        );
    }
}

#[test]
fn multi_candidate_path_fallback_and_cache_retention_contract() {
    let _environment = serial_process_guard();
    let root = temp_dir("path-fallback");
    let broken_dir = root.join("01-broken");
    let outdated_dir = root.join("02-outdated");
    let working_dir = root.join("03-working");
    fs::create_dir_all(&broken_dir).unwrap();
    fs::create_dir_all(&outdated_dir).unwrap();
    fs::create_dir_all(&working_dir).unwrap();

    let name = if cfg!(windows) { "pi.cmd" } else { "pi" };
    let broken_shim = broken_dir.join(name);
    let outdated_shim = outdated_dir.join(name);
    let working_shim = working_dir.join(name);

    let (broken, working) = if cfg!(windows) {
        ("@echo off\r\nexit /b 1\r\n", "@echo off\r\necho 1.5.4\r\n")
    } else {
        ("#!/bin/sh\nexit 1\n", "#!/bin/sh\necho 1.5.4\n")
    };
    write_script(&broken_shim, broken);
    let outdated = working.replace("1.5.4", "0.1.0");
    write_script(&outdated_shim, &outdated);
    write_script(&working_shim, working);

    let prev_path = std::env::var_os("PATH");
    let joined_path =
        std::env::join_paths([&broken_dir, &outdated_dir, &working_dir]).expect("join PATH");
    // SAFETY: only this test changes the environment. Tests that look at `PATH` hold the same guard,
    // and all other reads go through `std::env`, which locks them.
    unsafe { std::env::set_var("PATH", &joined_path) };

    sage_acp_core::look_for_installed_harnesses();
    let gone = HashMap::from([("pi".to_owned(), root.join("removed").join(name))]);
    let present = discover_installed_harness_presence_with_overrides(&gone);
    let pi_present: Vec<(InstalledHarness, DiscoverySource)> =
        present.into_iter().filter(|(h, _)| h.id == "pi").collect();
    assert_eq!(pi_present.len(), 1);
    assert_eq!(pi_present[0].1, DiscoverySource::Path);
    assert_eq!(
        pi_present[0].0.executable.canonicalize().unwrap(),
        broken_shim.canonicalize().unwrap()
    );

    let cache_path = root.join("harness-versions.json");
    let cache = DisplayVersionCache::open_persisted(cache_path.clone());
    let enriched = enrich_installed_harness_versions_each_with_sources(&pi_present, &cache, |_| {});

    // SAFETY: the guard is still held.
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
        "discovery must pass over a broken and an outdated copy"
    );

    let reloaded = DisplayVersionCache::open_persisted(cache_path);
    let second = enrich_installed_harness_versions_each_with_sources(&enriched, &reloaded, |_| {});
    assert_eq!(second[0].0.version.as_deref(), Some("1.5.4"));
}

#[test]
fn local_path_lookup_rejects_unc_and_traversal_while_resolving_local_binary() {
    use sage_acp_core::find_local_executable_in_path;

    let root = temp_dir("local-path-vault");
    let local_bin = root.path().join("bin");
    fs::create_dir_all(&local_bin).unwrap();
    let file = |name: &str| {
        if cfg!(windows) {
            format!("{name}.cmd")
        } else {
            name.to_owned()
        }
    };
    for name in ["op", "npm"] {
        fs::write(local_bin.join(file(name)), "ok").unwrap();
    }
    let network = Path::new(r"\\evil-host\share\bin");
    let path = |folders: &[&Path]| std::env::join_paths(folders).unwrap();
    let npm = file("npm");

    for folder in [network, Path::new("relative-bin")] {
        for name in ["op", npm.as_str()] {
            let found = find_local_executable_in_path(name, Some(&path(&[folder])));
            assert_eq!(found, None, "{name} in {}", folder.display());
        }
    }
    let mixed = path(&[network, &local_bin]);
    for (name, target) in [("op", file("op")), (npm.as_str(), npm.clone())] {
        assert_eq!(
            find_local_executable_in_path(name, Some(&mixed)),
            Some(local_bin.join(target).canonicalize().unwrap())
        );
    }
    for bad_name in ["", "../op", r"sub\op", "sub/op", "."] {
        let found = find_local_executable_in_path(bad_name, Some(&mixed));
        assert_eq!(found, None, "{bad_name:?}");
    }
}

#[test]
fn macos_app_bundle_nvm_default_sort_and_install_roots_contract() {
    use sage_acp_core::{
        discover_nvm_node_bins, unix_known_install_roots, unix_node_candidate_roots,
        unix_npm_global_roots,
    };

    let tmp = temp_dir("nvm-roots");
    for major in 10..46u32 {
        fs::create_dir_all(tmp.join(format!(".nvm/versions/node/v{major}.0.0/bin"))).unwrap();
    }
    fs::create_dir_all(tmp.join(".nvm/alias")).unwrap();
    fs::write(tmp.join(".nvm/alias/default"), "v20\n").unwrap();
    let nvm = discover_nvm_node_bins(&tmp);
    let v20 = tmp.join(".nvm/versions/node/v20.0.0/bin");
    let v45 = tmp.join(".nvm/versions/node/v45.0.0/bin");
    assert_eq!(nvm.len(), 4);
    assert_eq!(nvm[0], v20, "alias/default must take priority");
    assert_eq!(
        nvm[1], v45,
        "newest semver must not be dropped past 32 dirs"
    );

    let h = Path::new("/Users/tester");
    let roots = unix_known_install_roots(Some(h), Some(Path::new("/opt/npm")), &nvm);
    for rel in [
        ".local/bin",
        ".npm-global/bin",
        "Library/pnpm",
        ".volta/bin",
        ".yarn/bin",
        ".bun/bin",
        ".cargo/bin",
    ] {
        assert!(roots.contains(&h.join(rel)));
    }
    assert!(
        ["/opt/homebrew/bin", "/usr/local/bin", "/opt/npm/bin"]
            .iter()
            .all(|p| roots.contains(&PathBuf::from(p)))
    );
    assert!(roots.contains(&v20));
    assert_eq!(
        unix_node_candidate_roots(Some(h), &nvm)[0],
        PathBuf::from("/opt/homebrew/bin")
    );
    assert!(
        unix_npm_global_roots(Some(h), None, &nvm).contains(&v20.parent().unwrap().join("lib"))
    );
}

#[test]
fn a_desktop_start_searches_the_missing_folders_after_its_own() {
    use sage_acp_core::search_path_with;

    let root = temp_dir("search-path");
    let [own, added] = ["own", "Jörg Müller"].map(|name| root.join(name));
    let current = std::env::join_paths([&own]).unwrap();
    let completed = std::env::join_paths([&own, &added]).unwrap();
    assert_eq!(
        search_path_with(
            &current,
            [own.clone(), added.clone(), PathBuf::from("relative")]
        ),
        Some(completed.clone())
    );
    assert_eq!(search_path_with(&completed, [added.clone(), own]), None);
    let full = "a".repeat(32_760);
    assert_eq!(search_path_with(full.as_ref(), [added]), None);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_program_that_is_updated_or_removed_is_noticed_behind_its_launcher() {
    let _environment = serial_process_guard();
    let root = temp_dir("programs");
    let (launcher, script) = (root.join("codex.cmd"), root.join("codex.js"));
    fs::write(&launcher, "@node  \"%~dp0\\codex.js\" %*").unwrap();
    fs::write(&script, "old").unwrap();
    let overrides = HashMap::from([("codex".to_owned(), launcher)]);
    let programs = || sage_acp_core::installed_programs(&overrides);
    let old = programs();
    assert_eq!(programs(), old);
    fs::write(&script, "newer").unwrap();
    let updated = programs();
    assert_ne!(updated, old);
    fs::remove_file(&script).unwrap();
    assert_ne!(programs(), updated);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn an_update_that_leaves_the_launcher_the_same_shows_its_version_at_once() {
    let _environment = serial_process_guard();
    let root = temp_dir("same-launcher");
    let (launcher, version) = (root.join("codex"), root.join("version"));
    for installed in ["0.180.0", "0.181.0"] {
        fs::write(&version, format!("codex-cli {installed}\n")).unwrap();
        write_script(
            &launcher,
            &format!("#!/bin/sh\ncat '{}'\n", version.display()),
        );
        let found = sage_acp_core::revalidate_harness_version("codex", &launcher);
        assert_eq!(found.as_deref(), Some(installed));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn launchers_of_every_package_manager_lead_to_what_they_start() {
    let root = temp_dir("shim-target");
    let script = root.join("global/node_modules/@openai/codex/bin/codex.js");
    let program = root.join("node_modules/claude-code/bin/claude.exe");
    let write = |path: &Path, contents: &str| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    };
    write(&script, "");
    write(&program, "");
    write(&root.join("node.exe"), "");
    let pnpm = "@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\global\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n)";
    let yarn = "@\"%~dp0\\..\\global\\node_modules\\.bin\\codex.cmd\"   %*\r\n";
    let yarn_inner = "@node  \"%~dp0\\..\\@openai\\codex\\bin\\codex.js\" %*\r\n";
    let npm = "SET dp0=%~dp0\r\n\"%dp0%\\node_modules\\claude-code\\bin\\claude.exe\"   %*\r\n";
    let missing = "@\"%~dp0\\gone\\codex.js\" %*\r\n";
    write(&root.join("global/node_modules/.bin/codex.cmd"), yarn_inner);
    for (launcher, contents, target) in [
        ("codex.cmd", pnpm, Some(&script)),
        ("bin/codex.cmd", yarn, Some(&script)),
        ("claude.cmd", npm, Some(&program)),
        ("gone.cmd", missing, None),
    ] {
        write(&root.join(launcher), contents);
        assert_eq!(
            sage_acp_core::shim_target(&root.join(launcher)),
            target.map(|target| target.canonicalize().unwrap()),
            "{launcher}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn windows_safe_terminal_command_formatting_and_config_dir_env_contracts() {
    use std::ffi::OsString;

    use sage_acp_core::{
        TerminalShellKind as Shell, clean_display_path, format_harness_terminal_command_with_path,
        format_terminal_launch_command_with_path, with_config_dir_env,
    };

    for (path, is_win, want) in [
        (None, true, Shell::PowerShell),
        (None, false, Shell::Posix),
        (Some(r"C:\Windows\System32\cmd.exe"), true, Shell::Cmd),
        (
            Some(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            true,
            Shell::PowerShell,
        ),
    ] {
        assert_eq!(Shell::from_shell_path(path, is_win), want);
    }

    let root = temp_dir("shell-cmd");
    let on_path_dir = root.join("on-path");
    let off_path_dir = root.join("Program Files").join("O'Brien Tools");
    let [on_cmd, on_exe, off_exe] = [
        on_path_dir.join("claude.cmd"),
        on_path_dir.join("agy.exe"),
        off_path_dir.join("claude.exe"),
    ];
    for p in [&on_cmd, &on_exe, &off_exe] {
        write_script(p, "fixture");
    }
    let path_var = std::env::join_paths([&on_path_dir]).unwrap();
    let clean_off = clean_display_path(&off_exe);
    let off_ps = format!("& '{}' auth login", clean_off.replace('\'', "''"));
    let off_cmd = format!("\"{clean_off}\" auth login");

    for (cmd, resolved, shell, want) in [
        (
            "npm install -g @openai/codex",
            None,
            Shell::PowerShell,
            "npm.cmd install -g @openai/codex",
        ),
        (
            "npm install -g @openai/codex",
            None,
            Shell::Cmd,
            "npm.cmd install -g @openai/codex",
        ),
        (
            "npm install -g @openai/codex",
            None,
            Shell::Posix,
            "npm install -g @openai/codex",
        ),
        (
            "irm https://claude.ai/install.ps1 | iex",
            None,
            Shell::PowerShell,
            "irm https://claude.ai/install.ps1 | iex",
        ),
        (
            "claude auth login",
            Some(on_cmd.as_path()),
            Shell::PowerShell,
            "claude.cmd auth login",
        ),
        (
            "claude auth login",
            Some(on_cmd.as_path()),
            Shell::Cmd,
            "claude.cmd auth login",
        ),
        (
            "agy login",
            Some(on_exe.as_path()),
            Shell::PowerShell,
            "agy.exe login",
        ),
        (
            "claude auth login",
            Some(off_exe.as_path()),
            Shell::PowerShell,
            off_ps.as_str(),
        ),
        (
            "claude auth login",
            Some(off_exe.as_path()),
            Shell::Cmd,
            off_cmd.as_str(),
        ),
        (
            off_ps.as_str(),
            Some(off_exe.as_path()),
            Shell::Cmd,
            off_cmd.as_str(),
        ),
        ("codex login", None, Shell::PowerShell, "codex.cmd login"),
        ("agy login", None, Shell::PowerShell, "agy.exe login"),
    ] {
        let got = format_harness_terminal_command_with_path(
            cmd,
            resolved,
            shell,
            Some(path_var.as_os_str()),
        );
        assert_eq!(got, want, "{cmd} ({shell:?})");
        assert!(!got.to_ascii_lowercase().contains("executionpolicy"));
    }

    let args = [OsString::from("auth"), OsString::from("login")];
    for (exe, shell, want) in [
        (&on_cmd, Shell::PowerShell, "claude.cmd auth login"),
        (&off_exe, Shell::PowerShell, off_ps.as_str()),
        (&off_exe, Shell::Cmd, off_cmd.as_str()),
    ] {
        assert_eq!(
            format_terminal_launch_command_with_path(exe, &args, shell, Some(path_var.as_os_str())),
            want
        );
    }
    for (cmd, var, dir, shell, want) in [
        (
            "claude.cmd auth login",
            "CLAUDE_CONFIG_DIR",
            r"C:\Users\O'Brien\.claude",
            Shell::PowerShell,
            r"$env:CLAUDE_CONFIG_DIR='C:\Users\O''Brien\.claude'; claude.cmd auth login",
        ),
        (
            "claude.cmd auth login",
            "CLAUDE_CONFIG_DIR",
            r"C:\Users\Me\.claude",
            Shell::Cmd,
            r#"set "CLAUDE_CONFIG_DIR=C:\Users\Me\.claude" && claude.cmd auth login"#,
        ),
        (
            "claude auth login",
            "CLAUDE_CONFIG_DIR",
            "/tmp/a\nrm -rf /",
            Shell::Posix,
            "claude auth login",
        ),
        (
            "claude.cmd auth login",
            "BAD;VAR",
            r"C:\cfg",
            Shell::PowerShell,
            "claude.cmd auth login",
        ),
    ] {
        assert_eq!(
            with_config_dir_env(cmd.into(), Some(var), Some(dir), shell),
            want
        );
    }
    let _ = fs::remove_dir_all(&root);
}
