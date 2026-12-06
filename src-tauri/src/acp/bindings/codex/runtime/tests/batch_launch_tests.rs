use std::fs;
use std::path::PathBuf;

use crate::acp::process::batch_launch_plan_for_test;
use sage_process::error::LaunchError;

fn npm_tree() -> PathBuf {
    let directory = std::env::temp_dir().join(format!("sage-batch-plan-{}", uuid::Uuid::new_v4()));
    let package = directory.join("node_modules/@openai/codex");
    fs::create_dir_all(package.join("bin")).unwrap();
    fs::write(package.join("bin/codex.js"), b"").unwrap();
    fs::write(
        package.join("package.json"),
        br#"{"name":"@openai/codex","bin":{"codex":"bin/codex.js"}}"#,
    )
    .unwrap();
    let contents = concat!(
        "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n",
        ":start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n",
        "  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n",
        "  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\n",
        "endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  ",
        "\"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n"
    );
    fs::write(directory.join("codex.cmd"), contents).unwrap();
    fs::write(directory.join("node.exe"), b"node").unwrap();
    directory.canonicalize().unwrap()
}

#[test]
fn accepts_the_observed_npm_codex_launcher_and_resolves_node_from_path() {
    let directory = npm_tree();
    assert_eq!(
        sage_acp_core::harness_discovery::npm_package_bin(&directory, "@openai/codex", "codex")
            .unwrap(),
        directory
            .join("node_modules")
            .join("@openai")
            .join("codex")
            .join("bin")
            .join("codex.js")
    );
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn refuses_a_manifest_only_bin_redirect_after_admission() {
    use crate::acp::bindings::codex::{
        AdmittedCodexBinding, CodexProjectRootAuthority, CodexRuntime,
    };
    use sage_acp_protocol::contract::{
        ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
    };
    use sage_project::ProjectRootAuthority;

    let directory = npm_tree();
    let launcher = directory.join("codex.cmd");
    let package = directory.join("node_modules/@openai/codex");
    fs::write(package.join("bin/other.js"), b"").unwrap();
    let manifest = package.join("package.json");
    let binding =
        AdmittedCodexBinding::admit_observed_for_test(launcher, "0.167.1".into()).unwrap();
    let root = ProjectRootAuthority::for_test(
        SageProjectId::parse("project-batch-plan").unwrap(),
        ProjectGeneration::ZERO,
        SageRootId::parse("root-batch-plan").unwrap(),
        &directory,
    )
    .unwrap();
    let spec = CodexRuntime::from_admitted_binding(
        std::sync::Arc::new(binding),
        CodexProjectRootAuthority::for_test(root),
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-batch-plan").unwrap(),
    )
    .unwrap()
    .launch_spec()
    .unwrap();
    let plan = || batch_launch_plan_for_test(&spec);
    assert!(plan().is_ok());
    fs::write(
        manifest,
        br#"{"name":"@openai/codex","bin":{"codex":"bin/other.js"}}"#,
    )
    .unwrap();

    assert_eq!(plan().err(), Some(LaunchError::IdentityMismatch));
    drop(spec);
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn rediscovery_admits_and_plans_a_manifest_only_codex_reinstall() {
    use crate::acp::bindings::codex::{
        CodexBindingRegistration, CodexProjectRootAuthority, CodexRuntime,
    };
    use sage_acp_protocol::contract::{
        ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId, SageRootId,
    };
    use sage_project::ProjectRootAuthority;

    let directory = npm_tree();
    let launcher = directory.join("codex.cmd");
    let package = directory.join("node_modules/@openai/codex");
    fs::write(package.join("bin/reinstalled.js"), b"").unwrap();
    let registration = CodexBindingRegistration::unavailable_for_test();
    let discover = || {
        registration
            .authenticate_observed_for_test(launcher.clone(), "0.167.1".into())
            .unwrap()
    };
    let earlier = discover();

    fs::write(
        package.join("package.json"),
        br#"{"name":"@openai/codex","bin":{"codex":"bin/reinstalled.js"}}"#,
    )
    .unwrap();
    discover();
    let current = registration.refresh().unwrap();
    assert!(registration.is_available());
    assert_ne!(current.package_manifest(), earlier.package_manifest());
    assert_eq!(current.binding_digest(), earlier.binding_digest());

    let root = ProjectRootAuthority::for_test(
        SageProjectId::parse("project-manifest-reinstall").unwrap(),
        ProjectGeneration::ZERO,
        SageRootId::parse("root-manifest-reinstall").unwrap(),
        &directory,
    )
    .unwrap();
    let spec = CodexRuntime::from_admitted_binding(
        current,
        CodexProjectRootAuthority::for_test(root),
        RuntimeEpoch::new(1).unwrap(),
        SageAgentSessionId::parse("session-manifest-reinstall").unwrap(),
    )
    .unwrap()
    .launch_spec()
    .unwrap();
    let (node, args) = batch_launch_plan_for_test(&spec).unwrap();
    assert_eq!(node, directory.join("node.exe"));
    assert_eq!(args[0], package.join("bin/reinstalled.js").into_os_string());
    drop(spec);
    fs::remove_dir_all(directory).unwrap();
}
