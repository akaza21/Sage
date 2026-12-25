use std::path::{Path, PathBuf};

use sage_gpui::runtime::BackendRuntime;
use sage_test_support::TestTempDir;
use sage_workbench_store::CustomAcpAgentDraft;

#[cfg(windows)]
fn program(folder: &Path, name: &str, is_working: bool) -> PathBuf {
    let path = folder.join(name).with_extension("cmd");
    let script = if is_working {
        "@echo off\r\necho probe 1.2.3 %AGY_CLI_DISABLE_AUTO_UPDATE%\r\n"
    } else {
        "@echo off\r\nexit /b 1\r\n"
    };
    std::fs::write(&path, script).unwrap();
    path
}

#[cfg(not(windows))]
fn program(folder: &Path, name: &str, is_working: bool) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = folder.join(name);
    let script = if is_working {
        "#!/bin/sh\necho \"probe 1.2.3 $AGY_CLI_DISABLE_AUTO_UPDATE\"\n"
    } else {
        "#!/bin/sh\nexit 1\n"
    };
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    path
}

#[test]
fn only_a_working_local_program_can_stand_in_for_an_agent() {
    let folder = TestTempDir::new("sage-agent-program");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let text = |path: PathBuf| path.display().to_string();
    let working = text(program(&folder, "working", true));
    let broken = text(program(&folder, "broken", false));
    let missing = text(folder.join("missing.cmd"));
    for refused in ["relative/pi.cmd", r"\\server\share\pi.cmd", &missing] {
        let verified = runtime.verify_harness_binary_path(refused, Some("pi"));
        let saved = runtime.save_harness_override("pi", Some(refused), None);
        assert!(verified.is_err() && saved.is_err(), "{refused}");
    }
    let broken = runtime.verify_harness_binary_path(&broken, Some("pi"));
    assert!(broken.is_err());
    for (agent, answer) in [("pi", "probe 1.2.3"), ("antigravity", "probe 1.2.3 true")] {
        let verified = runtime.verify_harness_binary_path(&working, Some(agent));
        assert_eq!(verified.unwrap().version_output, answer, "{agent}");
    }
    let saved = runtime.save_harness_override("pi", Some(&working), None);
    let saved = saved.unwrap();
    assert!(
        saved
            .iter()
            .any(|it| it.harness_id == "pi" && it.binary_path.is_some())
    );
    assert!(
        runtime
            .save_harness_override("pi", None, None)
            .unwrap()
            .is_empty()
    );

    let own = CustomAcpAgentDraft {
        id: None,
        name: "Own agent".into(),
        executable: text(std::env::current_exe().unwrap()),
        args: vec!["--acp".into()],
    };
    #[cfg(windows)]
    {
        let script = CustomAcpAgentDraft {
            executable: working,
            ..own.clone()
        };
        assert!(runtime.save_custom_acp_agent(script).is_err());
    }
    let agents = runtime.save_custom_acp_agent(own).unwrap();
    assert_eq!(agents.len(), 1);
    let left = runtime.remove_custom_acp_agent(&agents[0].id).unwrap();
    assert!(left.is_empty());
}

#[test]
fn an_agent_keeps_its_settings_only_in_a_local_folder() {
    let folder = TestTempDir::new("sage-agent-settings");
    let runtime = BackendRuntime::open_in(folder.join("profile")).unwrap();
    let settings = folder.join("settings");
    std::fs::create_dir(&settings).unwrap();
    #[cfg(not(windows))]
    let settings = settings.canonicalize().unwrap();
    let file = settings.join("file.txt");
    std::fs::write(&file, "x").unwrap();
    let [settings, file] = [settings, file].map(|path| path.display().to_string());
    let save = |agent, at| runtime.save_harness_override(agent, None, at);
    for (agent, refused) in [
        ("unknown", None),
        ("pi", Some(settings.as_str())),
        ("claude-code", Some("relative/config")),
        ("claude-code", Some(r"\\server\share\config")),
        ("claude-code", Some(&file)),
    ] {
        assert!(save(agent, refused).is_err(), "{agent} {refused:?}");
    }
    let saved = save("claude-code", Some(&settings)).unwrap();
    assert!(saved.iter().any(|it| it.config_dir.is_some()));
}
