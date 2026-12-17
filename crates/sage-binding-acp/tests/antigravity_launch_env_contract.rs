//! Contract test for L4: curated Antigravity launch env (`AGY_CLI_DISABLE_AUTO_UPDATE=true`)
//! propagates through both discovery/version probes and Standard ACP binding launches.

use std::ffi::OsStr;

use sage_acp_core::{
    InstalledHarness, ProbeLimits, known_harness_spec, run_bounded_command_with_env,
};
use sage_binding_acp::{
    ANTIGRAVITY_CREDITS_CACHE_TTL, ANTIGRAVITY_USAGE_CACHE_TTL, AntigravityBindingRegistration,
    binding_environment, profile_for,
};

#[test]
fn antigravity_launch_env_disables_auto_update_in_profile_and_spawned_child() {
    assert!(ANTIGRAVITY_USAGE_CACHE_TTL >= std::time::Duration::from_secs(15 * 60));
    assert!(ANTIGRAVITY_CREDITS_CACHE_TTL >= std::time::Duration::from_secs(15 * 60));
    let spec = known_harness_spec("antigravity").expect("antigravity spec");
    assert!(
        spec.launch_env
            .contains(&("AGY_CLI_DISABLE_AUTO_UPDATE", "true")),
        "curated Antigravity harness spec must carry AGY_CLI_DISABLE_AUTO_UPDATE=true"
    );
    let profile = profile_for("antigravity").expect("antigravity profile");
    assert_eq!(profile.launch_env, spec.launch_env);
    assert!(
        profile_for("opencode")
            .expect("opencode profile")
            .launch_env
            .is_empty()
    );

    let dir = std::env::temp_dir().join(format!("sage-l4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let fake_bin = dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    std::fs::write(&fake_bin, b"fake-agy-binary").expect("write fake binary");
    #[cfg(windows)]
    let (script_path, args): (std::path::PathBuf, Vec<&OsStr>) = {
        let p = dir.join("echo-agy.cmd");
        std::fs::write(
            &p,
            "@echo off\r\necho AGY=%AGY_CLI_DISABLE_AUTO_UPDATE%\r\n",
        )
        .expect("write echo script");
        (p, Vec::new())
    };
    #[cfg(not(windows))]
    let (script_path, args): (std::path::PathBuf, Vec<&OsStr>) = {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("echo-agy.sh");
        std::fs::write(&p, "#!/bin/sh\necho AGY=$AGY_CLI_DISABLE_AUTO_UPDATE\n")
            .expect("write echo script");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        (p, Vec::new())
    };

    // Verify binding_environment (shared by usage/models/credits/auth/ACP sessions) includes it.
    let reg = AntigravityBindingRegistration::startup();
    reg.apply_discovery(Some(&InstalledHarness {
        id: "antigravity",
        executable: fake_bin,
        version: Some("1.5.22".to_owned()),
    }));
    let binding = reg.admitted().expect("admitted binding");
    let env = binding_environment(&binding).expect("binding environment");
    assert!(
        env.iter()
            .any(|(k, v)| k == "AGY_CLI_DISABLE_AUTO_UPDATE" && v == "true"),
        "binding_environment must inject AGY_CLI_DISABLE_AUTO_UPDATE=true from profile.launch_env"
    );

    // Spawn the echo fixture through the shared launcher and confirm child sees the variable.
    let out = run_bounded_command_with_env(
        &script_path,
        &args,
        Some(&dir),
        spec.launch_env,
        ProbeLimits::PRODUCTION,
    )
    .expect("spawn echo fixture");
    let stdout = String::from_utf8_lossy(&out.stdout.bytes);
    assert!(
        stdout.contains("AGY=true"),
        "child process did not receive AGY_CLI_DISABLE_AUTO_UPDATE=true; stdout={stdout:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
