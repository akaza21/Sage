use std::sync::{Arc, Mutex};

use sage_acp_core::InstalledHarness;

use super::{
    CodexAdmissionUnavailable, CodexBindingRegistration, CodexRegistrationAuthority,
    CodexRegistrationState,
};

pub fn startup_codex_binding_registration() -> CodexBindingRegistration {
    CodexBindingRegistration {
        authority: Arc::new(CodexRegistrationAuthority {
            state: Mutex::new(CodexRegistrationState::Unavailable(
                CodexAdmissionUnavailable::IndependentAdmission,
            )),
            models: Default::default(),
            #[cfg(all(windows, feature = "fixture", debug_assertions))]
            fixture_only: false,
        }),
    }
}

pub fn admit_discovered_codex_with_config_dir(
    registration: &CodexBindingRegistration,
    candidate: Option<InstalledHarness>,
    config_dir: Option<&str>,
) -> bool {
    let Some(candidate) = candidate else {
        registration.clear_absent();
        return false;
    };
    if let Some(existing) = registration.admitted()
        && existing.is_observed()
        && existing.codex_home() == config_dir
        && existing.revalidate().is_ok()
        && candidate.executable.canonicalize().ok().as_deref()
            == Some(existing.entrypoint().path.as_path())
        && candidate.version.as_deref() == Some(existing.harness_version())
    {
        return true;
    }
    let admitted = sage_acp_core::revalidate_harness_version(candidate.id, &candidate.executable)
        .is_some_and(|version| {
            registration
                .authenticate_observed(candidate.executable, version, config_dir.map(str::to_owned))
                .is_ok()
        });
    if !admitted {
        registration.clear_absent();
    }
    admitted
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_identity::version_line;
    use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;
    use sage_test_support::TestTempDir;

    fn install(directory: &TestTempDir, line: &str) -> InstalledHarness {
        #[cfg(windows)]
        let (name, script) = {
            let package = directory.join("node_modules/@openai/codex");
            fs::create_dir_all(&package).unwrap();
            fs::write(package.join("codex.js"), b"").unwrap();
            fs::write(package.join("package.json"), br#"{"name":"@openai/codex"}"#).unwrap();
            let target = r#""%~dp0\node_modules\@openai\codex\codex.js""#;
            (
                "codex.cmd",
                format!("@echo off\r\necho {line}\r\nrem {target}\r\n"),
            )
        };
        #[cfg(not(windows))]
        let (name, script) = ("codex", format!("#!/bin/sh\necho {line}\n"));
        let executable = directory.join(name);
        sage_test_support::test_executable::write(&executable, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        }
        InstalledHarness {
            id: "codex",
            executable,
            version: Some(PINNED_CODEX_VERSION.into()),
        }
    }

    fn discover(registration: &CodexBindingRegistration, found: &InstalledHarness) -> bool {
        admit_discovered_codex_with_config_dir(registration, Some(found.clone()), None)
    }

    #[test]
    fn a_runnable_codex_is_admitted_until_it_is_gone() {
        let directory = TestTempDir::new("sage-discovered-codex");
        let found = install(&directory, &version_line("codex-cli"));
        let registration = CodexBindingRegistration::unavailable_for_test();
        assert!(discover(&registration, &found));
        assert_eq!(
            registration.refresh().unwrap().entrypoint().path,
            found.executable.canonicalize().unwrap()
        );
        assert!(!admit_discovered_codex_with_config_dir(
            &registration,
            None,
            None
        ));
        assert!(!registration.is_available());
    }

    #[test]
    fn rediscovery_admits_an_updated_codex_and_a_changed_config_folder() {
        let directory = TestTempDir::new("sage-updated-codex");
        let registration = CodexBindingRegistration::unavailable_for_test();
        let mut found = install(&directory, "codex-cli 0.167.1");
        found.version = None;
        assert!(discover(&registration, &found));
        assert_eq!(registration.refresh().unwrap().harness_version(), "0.167.1");

        install(&directory, "codex-cli 0.168.0");
        assert_eq!(
            registration.refresh().err(),
            Some(CodexAdmissionUnavailable::Drift)
        );
        assert!(discover(&registration, &found));
        assert_eq!(registration.refresh().unwrap().harness_version(), "0.168.0");

        found.version = Some("0.168.0".into());
        let other_home = Some("/other/codex-home");
        assert!(admit_discovered_codex_with_config_dir(
            &registration,
            Some(found.clone()),
            other_home
        ));
        assert!(
            registration
                .refresh()
                .unwrap()
                .launch_environment()
                .contains(&("CODEX_HOME".into(), "/other/codex-home".into()))
        );
    }

    #[test]
    fn display_version_cannot_admit_a_cli_that_fails_an_authoritative_version_probe() {
        let directory = TestTempDir::new("sage-cached-codex");
        let found = install(&directory, "codex-cli not-a-version");
        let registration = CodexBindingRegistration::unavailable_for_test();
        assert!(!discover(&registration, &found));
        assert!(!registration.is_available());
    }
}
