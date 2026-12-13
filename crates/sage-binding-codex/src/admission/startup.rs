use std::sync::{Arc, Mutex};

use super::{
    CodexAdmissionUnavailable, CodexBindingRegistration, CodexRegistrationAuthority,
    CodexRegistrationState, ObservedLaunchInputs, SystemLaunchInputs,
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
    candidate: Option<sage_acp_core::InstalledHarness>,
    config_dir: Option<&str>,
) -> bool {
    admit_discovered_codex_with_inputs(
        registration,
        candidate,
        Arc::new(SystemLaunchInputs::with_codex_home(
            config_dir.map(str::to_owned),
        )),
    )
}

fn admit_discovered_codex_with_inputs(
    registration: &CodexBindingRegistration,
    candidate: Option<sage_acp_core::InstalledHarness>,
    inputs: Arc<dyn ObservedLaunchInputs>,
) -> bool {
    let Some(candidate) = candidate else {
        registration.clear_absent();
        return false;
    };
    if let Some(existing) = registration.admitted()
        && existing.is_observed()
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
                .authenticate_observed_with_inputs(candidate.executable, version, inputs)
                .is_ok()
        });
    if !admitted {
        registration.clear_absent();
    }
    admitted
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::super::environment_tests;
    use super::*;
    use crate::test_identity::version_line;
    use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;

    #[cfg(windows)]
    fn write_package_manifest(directory: &std::path::Path) {
        let package = directory.join("node_modules/@openai/codex");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package.json"), br#"{"name":"@openai/codex"}"#).unwrap();
    }

    #[test]
    fn startup_promotes_a_runnable_discovered_codex_cli() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("sage-discovered-codex-{nonce}"));
        fs::create_dir_all(&directory).unwrap();
        #[cfg(windows)]
        write_package_manifest(&directory);
        #[cfg(windows)]
        let executable = directory.join("codex.cmd");
        #[cfg(not(windows))]
        let executable = directory.join("codex");
        #[cfg(windows)]
        sage_test_support::test_executable::write(
            &executable,
            format!("@echo off\r\necho {}\r\n", version_line("codex-cli")),
        )
        .unwrap();
        #[cfg(not(windows))]
        {
            sage_test_support::test_executable::write(
                &executable,
                format!("#!/bin/sh\necho {}\n", version_line("codex-cli")),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&executable).unwrap().permissions();
            permissions.set_mode(0o700);
            fs::set_permissions(&executable, permissions).unwrap();
        }
        let registration = CodexBindingRegistration::unavailable_for_test();

        assert!(admit_discovered_codex_with_inputs(
            &registration,
            Some(sage_acp_core::InstalledHarness {
                id: "codex",
                executable: executable.clone(),
                version: Some(PINNED_CODEX_VERSION.into()),
            }),
            Arc::new(environment_tests::TestLaunchInputs::default()),
        ));
        let binding = registration.refresh().unwrap();
        assert!(binding.is_observed());
        assert_eq!(
            binding.entrypoint().path,
            executable.canonicalize().unwrap()
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rediscovery_admits_a_codex_cli_updated_in_place() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("sage-updated-codex-{nonce}"));
        fs::create_dir_all(&directory).unwrap();
        #[cfg(windows)]
        write_package_manifest(&directory);
        #[cfg(windows)]
        let executable = directory.join("codex.cmd");
        #[cfg(not(windows))]
        let executable = directory.join("codex");
        let install = |version: &str| {
            #[cfg(windows)]
            sage_test_support::test_executable::write(
                &executable,
                format!("@echo off\r\necho codex-cli {version}\r\n"),
            )
            .unwrap();
            #[cfg(not(windows))]
            {
                sage_test_support::test_executable::write(
                    &executable,
                    format!("#!/bin/sh\necho codex-cli {version}\n"),
                )
                .unwrap();
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = fs::metadata(&executable).unwrap().permissions();
                permissions.set_mode(0o700);
                fs::set_permissions(&executable, permissions).unwrap();
            }
        };
        let discover = |registration: &CodexBindingRegistration| {
            admit_discovered_codex_with_inputs(
                registration,
                Some(sage_acp_core::InstalledHarness {
                    id: "codex",
                    executable: executable.clone(),
                    version: None,
                }),
                Arc::new(environment_tests::TestLaunchInputs::default()),
            )
        };
        let registration = CodexBindingRegistration::unavailable_for_test();
        install("0.167.1");
        assert!(discover(&registration));
        let earlier = registration.refresh().unwrap();
        assert_eq!(earlier.harness_version(), "0.167.1");

        install("0.168.0");
        assert_eq!(
            registration.refresh().err(),
            Some(CodexAdmissionUnavailable::Drift)
        );
        assert!(discover(&registration));
        assert_eq!(registration.refresh().unwrap().harness_version(), "0.168.0");

        install("0.169.0");
        assert!(discover(&registration));
        assert_eq!(registration.refresh().unwrap().harness_version(), "0.169.0");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn display_version_cannot_admit_a_cli_that_fails_an_authoritative_version_probe() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("sage-cached-codex-{nonce}"));
        fs::create_dir_all(&directory).unwrap();
        #[cfg(windows)]
        let executable = directory.join("codex.cmd");
        #[cfg(not(windows))]
        let executable = directory.join("codex");
        #[cfg(windows)]
        sage_test_support::test_executable::write(
            &executable,
            b"@echo off\r\necho codex-cli not-a-version\r\n",
        )
        .unwrap();
        #[cfg(not(windows))]
        {
            sage_test_support::test_executable::write(
                &executable,
                b"#!/bin/sh\necho codex-cli not-a-version\n",
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&executable).unwrap().permissions();
            permissions.set_mode(0o700);
            fs::set_permissions(&executable, permissions).unwrap();
        }
        let registration = CodexBindingRegistration::unavailable_for_test();

        assert!(!admit_discovered_codex_with_inputs(
            &registration,
            Some(sage_acp_core::InstalledHarness {
                id: "codex",
                executable,
                version: Some(PINNED_CODEX_VERSION.into()),
            }),
            Arc::new(environment_tests::TestLaunchInputs::default()),
        ));
        assert!(!registration.is_available());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn absent_candidate_clears_admitted_state_and_shim_without_sibling_node_modules_admits() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("sage-codex-clear-{nonce}"));
        fs::create_dir_all(&directory).unwrap();
        #[cfg(windows)]
        let executable = directory.join("codex.cmd");
        #[cfg(not(windows))]
        let executable = directory.join("codex");
        #[cfg(windows)]
        sage_test_support::test_executable::write(
            &executable,
            format!("@echo off\r\necho {}\r\n", version_line("codex-cli")),
        )
        .unwrap();
        #[cfg(not(windows))]
        {
            sage_test_support::test_executable::write(
                &executable,
                format!("#!/bin/sh\necho {}\n", version_line("codex-cli")),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&executable).unwrap().permissions();
            permissions.set_mode(0o700);
            fs::set_permissions(&executable, permissions).unwrap();
        }
        let registration = CodexBindingRegistration::unavailable_for_test();
        assert!(admit_discovered_codex_with_inputs(
            &registration,
            Some(sage_acp_core::InstalledHarness {
                id: "codex",
                executable,
                version: Some(PINNED_CODEX_VERSION.into()),
            }),
            Arc::new(environment_tests::TestLaunchInputs::default()),
        ));
        assert!(registration.is_available());

        assert!(!admit_discovered_codex_with_inputs(
            &registration,
            None,
            Arc::new(environment_tests::TestLaunchInputs::default()),
        ));
        assert!(
            !registration.is_available(),
            "uninstalling Codex or removing override must clear Admitted state"
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
