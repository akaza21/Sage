#[cfg(windows)]
use std::ffi::OsString;
use std::path::PathBuf;

use uuid::Uuid;

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_core::limits::LIMITS;
use sage_process::error::LaunchError;
use sage_project::ProjectRootAuthority;

use super::*;

#[cfg(not(windows))]
fn launch_spec(path: PathBuf) -> LaunchSpec {
    LaunchSpec::new(
        Uuid::nil(),
        1,
        ArtifactExpectation::new(Uuid::nil(), path, [7; 32], 10).unwrap(),
        BoundedOsArgs::new(Vec::new()).unwrap(),
        BoundedEnvironment::new(Vec::new()).unwrap(),
        test_project_root(),
        RequiredContainment::EnforcedTree,
    )
}

fn test_project_root() -> ProjectRootAuthority {
    ProjectRootAuthority::for_test(
        SageProjectId::parse("project-process-test").unwrap(),
        ProjectGeneration::ZERO,
        SageRootId::parse("root-process-test").unwrap(),
        &std::env::current_dir().unwrap(),
    )
    .unwrap()
}

#[test]
fn launch_inputs_are_bounded_and_reject_nul_invalid_names_and_case_aliases() {
    let arguments = |count: u64| BoundedOsArgs::new(vec!["a".into(); count as usize]).err();
    assert_eq!(arguments(LIMITS.process.arguments), None);
    assert_eq!(
        arguments(LIMITS.process.arguments + 1),
        Some(LaunchError::ArgumentLimit)
    );
    assert_eq!(
        BoundedOsArgs::new(vec!["a\0b".into()]).err(),
        Some(LaunchError::InvalidArgument)
    );
    let environment = |names: Vec<String>| {
        let entries = names.into_iter().map(|name| (name.into(), "v".into()));
        BoundedEnvironment::new(entries.collect()).err()
    };
    let numbered = |count: u64| (0..count).map(|index| format!("K{index}")).collect();
    let limit = LIMITS.process.environment_entries;
    assert_eq!(environment(numbered(limit)), None);
    assert_eq!(
        environment(numbered(limit + 1)),
        Some(LaunchError::EnvironmentLimit)
    );
    for names in [["A=B", "C"], ["PATH", "PATH"]] {
        let names = names.map(str::to_owned).to_vec();
        assert_eq!(environment(names), Some(LaunchError::InvalidEnvironment));
    }
    let aliases = environment(vec!["Path".into(), "PATH".into()]);
    assert_eq!(aliases.is_some(), cfg!(windows));
}

#[test]
fn batch_launch_contract_accepts_only_cmd_and_bat_launchers() {
    let root = std::env::current_dir().unwrap().canonicalize().unwrap();
    for extension in ["cmd", "bat", "CMD", "BAT"] {
        let artifact = ArtifactExpectation::windows_batch_launcher(
            Uuid::nil(),
            root.join(format!("codex.{extension}")),
            [7; 32],
            10,
            root.join("codex.js"),
        )
        .expect("npm launcher extension");
        assert_eq!(
            artifact.entrypoint_kind,
            EntryPointKind::WindowsBatchLauncher
        );
    }
    assert_eq!(
        ArtifactExpectation::windows_batch_launcher(
            Uuid::nil(),
            root.join("codex.exe"),
            [7; 32],
            10,
            root.join("codex.js"),
        )
        .err(),
        Some(LaunchError::InvalidAbsolutePath)
    );
}

#[cfg(not(windows))]
#[test]
fn cooperative_wsl_supervisor_rejects_windows_tree_requirement_before_artifact_access() {
    let missing = std::env::current_dir()
        .unwrap()
        .canonicalize()
        .unwrap()
        .join("definitely-missing-acp-fixture");
    let spec = launch_spec(missing.clone());
    let pool = TreeCapacityPool::live();
    let failure =
        PlatformSupervisor::launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap())
            .err()
            .unwrap();
    assert_eq!(failure.error(), LaunchError::ContainmentFailure);
    assert_eq!(
        failure.into_zero_process().unwrap().runtime_epoch(),
        spec.runtime_epoch
    );
    assert_eq!(pool.usage(), (0, 0));
    assert!(!missing.exists());
}

#[test]
fn capacity_lease_is_mandatory_bounded_and_fail_closed_after_activation() {
    let pool = TreeCapacityPool::live();
    let trees = sage_core::limits::LIMITS.process.operational_live_trees as u32;
    let leases: Vec<_> = (0..trees).map(|_| pool.try_acquire(32).unwrap()).collect();
    assert_eq!(pool.usage(), (trees, 32 * trees));
    assert_eq!(
        pool.try_acquire(1).err(),
        Some(LaunchError::CapacityUnavailable)
    );
    drop(leases);
    assert_eq!(pool.usage(), (0, 0));

    let mut active = pool.try_acquire(32).unwrap();
    active.activate();
    drop(active);
    assert_eq!(pool.usage(), (1, 32));
}

#[test]
fn zero_release_is_exactly_once_for_prelaunch_and_active_leases() {
    let pool = TreeCapacityPool::live();
    let mut prelaunch = pool.try_acquire(32).unwrap();
    assert_eq!(prelaunch.release_prelaunch_after_zero(), Ok(()));
    assert_eq!(
        prelaunch.release_prelaunch_after_zero(),
        Err(LaunchError::ContainmentFailure)
    );
    assert_eq!(pool.usage(), (0, 0));

    let mut active = pool.try_acquire(32).unwrap();
    active.activate();
    assert_eq!(active.release_active_after_zero(), Ok(()));
    assert_eq!(
        active.release_active_after_zero(),
        Err(LaunchError::ContainmentFailure)
    );
    assert_eq!(pool.usage(), (0, 0));
}

#[cfg(windows)]
fn npm_launcher_spec(
    launcher: &std::path::Path,
    contents: &[u8],
    script: PathBuf,
    manifest: Option<ManifestExpectation>,
) -> LaunchSpec {
    use sha2::{Digest, Sha256};

    std::fs::write(launcher, contents).unwrap();
    LaunchSpec::new(
        Uuid::nil(),
        72,
        ArtifactExpectation::windows_batch_launcher(
            Uuid::nil(),
            launcher.canonicalize().unwrap(),
            Sha256::digest(contents).into(),
            u64::try_from(contents.len()).unwrap(),
            script,
        )
        .unwrap()
        .with_manifest(manifest),
        BoundedOsArgs::new(vec![OsString::from("app-server")]).unwrap(),
        BoundedEnvironment::new(
            ["PATH", "SystemRoot", "TEMP", "TMP", "WINDIR"]
                .into_iter()
                .filter_map(|key| std::env::var_os(key).map(|value| (OsString::from(key), value)))
                .collect(),
        )
        .unwrap(),
        test_project_root(),
        RequiredContainment::EnforcedTree,
    )
}

#[cfg(windows)]
#[test]
fn a_batch_launcher_changed_after_verification_never_runs() {
    let directory = sage_test_support::temp_dir::TestTempDir::new("sage-batch-launcher");
    let launcher = directory.path().join("codex.cmd");
    let script = b"@echo off\r\necho original> \"%~dp0executed.txt\"\r\n";
    let mut spec = npm_launcher_spec(&launcher, script, directory.path().join("codex.js"), None);
    let changed = launcher.clone();
    spec.set_test_after_artifact_verified(Box::new(move || {
        std::fs::write(&changed, b"@echo off\r\n").unwrap();
    }));
    let pool = TreeCapacityPool::live();
    let failure =
        PlatformSupervisor::launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap())
            .err()
            .expect("the launcher must not start");
    assert_eq!(failure.error(), LaunchError::IdentityMismatch);
    assert_eq!(failure.into_zero_process().unwrap().runtime_epoch(), 72);
    assert!(!directory.path().join("executed.txt").exists());
    assert_eq!(pool.usage(), (0, 0));
}

#[cfg(windows)]
#[test]
fn a_running_program_can_be_replaced_by_its_update() {
    let directory = sage_test_support::temp_dir::TestTempDir::new("sage-running-program");
    let program = directory.path().join("agent.exe");
    let system_root = std::env::var_os("SystemRoot").unwrap();
    let shell = PathBuf::from(&system_root).join(r"System32\cmd.exe");
    std::fs::copy(shell, &program).unwrap();
    let environment = vec![("SystemRoot".into(), system_root)];
    let mut spec = test_launch::spec(73, program.clone(), Vec::new(), environment);
    let (checked, moved) = (program.clone(), directory.path().join("agent.old.exe"));
    let aside = moved.clone();
    spec.set_test_after_artifact_verified(Box::new(move || {
        assert!(std::fs::rename(&checked, &aside).is_err());
    }));
    let pool = TreeCapacityPool::live();
    let tree =
        PlatformSupervisor::launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap())
            .expect("the program starts");
    let (mut stdin, _stdout, control) = tree.into_parts();
    std::fs::rename(&program, &moved).unwrap();
    std::fs::write(&program, b"the update").unwrap();
    assert_eq!(control.native_exit_code_if_exited(), Ok(None));
    stdin.close();
    control.wait_zero().unwrap();
}

#[cfg(windows)]
#[test]
fn windows_npm_codex_launcher_hands_node_ordinary_script_and_working_directory_paths() {
    // Node 22.23 cannot load a main script named by a verbatim `\\?\` path,
    // and the launcher's canonical path is verbatim; the project root is too.
    let directory = std::env::temp_dir().join(format!("sage-npm-codex-{}", Uuid::new_v4()));
    let script_directory = directory
        .join("node_modules")
        .join("@openai")
        .join("codex")
        .join("bin");
    std::fs::create_dir_all(&script_directory).unwrap();
    std::fs::write(
        script_directory.join("codex.js"),
        b"process.stdout.write([process.argv[1], process.argv[2], process.cwd()].join('|'));\n",
    )
    .unwrap();
    std::fs::write(
        script_directory.parent().unwrap().join("package.json"),
        br#"{"name":"@openai/codex","bin":{"codex":"bin/codex.js"}}"#,
    )
    .unwrap();
    let launcher = directory.join("codex.cmd");
    let contents = concat!(
        "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n",
        ":start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n",
        "  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n",
        "  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\n",
        "endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  ",
        "\"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n"
    )
    .as_bytes();
    let package = script_directory.parent().unwrap().join("package.json");
    let manifest = ManifestExpectation::record(package.canonicalize().unwrap()).unwrap();
    std::fs::write(&launcher, contents).unwrap();
    let canonical = launcher.canonicalize().unwrap();
    let script = crate::shim_target(&canonical).unwrap();
    let spec = npm_launcher_spec(&launcher, contents, script, Some(manifest));
    let pool = TreeCapacityPool::live();
    let tree =
        PlatformSupervisor::launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap())
            .expect("the npm Codex launcher starts node");
    let (mut stdin, mut stdout, control) = tree.into_parts();
    stdin.close();
    let mut output = Vec::new();
    let mut chunk = [0_u8; 256];
    loop {
        let read = stdout.read(&mut chunk).unwrap();
        if read == 0 {
            break;
        }
        output.extend_from_slice(&chunk[..read]);
        assert!(output.len() <= 4096);
    }
    assert!(matches!(
        control.wait_zero(),
        Ok((TreeExit::Exited { code: Some(0) }, _))
    ));
    let script = sage_core::win32_path::simplified(
        &canonical
            .parent()
            .unwrap()
            .join(r"node_modules\@openai\codex\bin\codex.js"),
    );
    // Pi names its session folder after the working directory, and a
    // verbatim prefix there produced an illegal file name.
    let cwd = sage_core::win32_path::simplified(spec.project_root.as_path());
    assert!(!cwd.to_string_lossy().starts_with(r"\\?\"));
    assert_eq!(
        String::from_utf8(output).unwrap(),
        format!("{}|app-server|{}", script.display(), cwd.display())
    );
    assert_eq!(pool.usage(), (0, 0));
    std::fs::remove_dir_all(directory).unwrap();
}
