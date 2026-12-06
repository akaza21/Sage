use super::*;
use crate::test_support::discovered;

#[test]
fn pi_admission_requires_the_extension_gate_api() {
    for admitted in ["1.5.0", "1.5.2", "1.6.0", "2.0.0-beta.1"] {
        assert!(version_admitted(admitted), "{admitted}");
    }
    for refused in [
        "0.74.0",
        "0.74.2",
        "1.4.9",
        "1.5.0-rc.1",
        "1.5",
        "garbage",
        "",
    ] {
        assert!(!version_admitted(refused), "{refused}");
    }
}

#[test]
fn node_engine_is_checked_against_the_discovered_runtime() {
    assert_eq!(engine_satisfied(">=20.6.0", "22.18.0"), Some(true));
    assert_eq!(engine_satisfied(">=20.6.0", "20.5.9"), Some(false));
    assert_eq!(
        engine_satisfied("^20.19.0 || >=22.12.0", "22.18.0"),
        Some(true)
    );
    assert_eq!(engine_satisfied("^20", "22.18.0"), Some(false));
    assert_eq!(engine_satisfied("^20.6.0-rc.1", "22.18.0"), Some(false));
    assert_eq!(engine_satisfied("^20.6.0-rc.1", "20.6.0"), Some(true));
    assert_eq!(engine_satisfied(">=20.6.0", "garbage"), None);
}

#[test]
fn both_access_modes_launch_the_gate_with_extensions_and_without_builtin_writers() {
    let bridge = PathBuf::from("bridge").join("extension.mjs");
    let args = pi_launch_args(bridge.clone());
    assert_eq!(
        args,
        [
            "--mode",
            "rpc",
            "--no-builtin-tools",
            "--no-themes",
            "--extension"
        ]
        .map(OsString::from)
        .into_iter()
        .chain([bridge.into_os_string()])
        .collect::<Vec<_>>()
    );
}

#[test]
fn an_installed_pi_in_range_is_admitted_and_drift_revokes_it() {
    let (discovery, root) = discovered("1.5.2");
    let registration = PiBindingRegistration::from_discovery_for_test(discovery);
    let binding = registration.refresh().expect("in-range Pi is admitted");
    assert_eq!(binding.harness_version(), "1.5.2");
    assert_eq!(
        binding.characterisation(),
        HarnessCharacterisation::NewerThanTested
    );
    assert_eq!(binding.binding_digest_hex().len(), 64);
    std::fs::write(root.join("cli.js"), b"tampered").unwrap();
    assert_eq!(
        registration.refresh().err(),
        Some(PiAdmissionUnavailable::Drift)
    );
    assert!(!registration.is_available());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn older_and_newer_pi_releases_are_admitted_and_an_unreadable_or_too_old_one_is_not() {
    for version in ["1.5.0", "1.6.0"] {
        let (discovery, root) = discovered(version);
        let registration = PiBindingRegistration::from_discovery_for_test(discovery);
        assert_eq!(registration.unavailable(), None, "{version}");
        std::fs::remove_dir_all(root).unwrap();
    }
    for (version, reason) in [
        ("1.6", PiAdmissionUnavailable::VersionUnreadable),
        ("01.6.0", PiAdmissionUnavailable::VersionUnreadable),
        ("1.6.0-01", PiAdmissionUnavailable::VersionUnreadable),
        ("0.73.0", PiAdmissionUnavailable::VersionUnsupported),
        ("0.74.0-rc.1", PiAdmissionUnavailable::VersionUnsupported),
    ] {
        let (discovery, root) = discovered(version);
        let registration = PiBindingRegistration::from_discovery_for_test(discovery);
        assert_eq!(registration.unavailable(), Some(reason), "{version}");
        std::fs::remove_dir_all(root).unwrap();
    }
}
