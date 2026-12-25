use super::*;
use crate::test_support::discovered;

#[test]
fn node_engine_is_checked_against_the_discovered_runtime() {
    for (range, version, satisfied) in [
        (">=20.6.0", "22.18.0", Some(true)),
        (">=20.6.0", "20.5.9", Some(false)),
        ("^20.19.0 || >=22.12.0", "22.18.0", Some(true)),
        ("^20", "22.18.0", Some(false)),
        ("^20.6.0-rc.1", "20.6.0", Some(true)),
        (">=20.6.0", "garbage", None),
    ] {
        assert_eq!(
            engine_satisfied(range, version),
            satisfied,
            "{range} {version}"
        );
    }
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
    std::fs::write(root.join("cli.js"), b"tampered").unwrap();
    assert_eq!(
        registration.refresh().err(),
        Some(PiAdmissionUnavailable::Drift)
    );
    assert!(!registration.is_available());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn only_readable_pi_releases_with_the_extension_gate_are_admitted() {
    use PiAdmissionUnavailable::{VersionUnreadable, VersionUnsupported};
    for (version, refusal) in [
        ("1.5.0", None),
        ("1.6.0", None),
        ("2.0.0-beta.1", None),
        ("1.6", Some(VersionUnreadable)),
        ("01.6.0", Some(VersionUnreadable)),
        ("1.4.9", Some(VersionUnsupported)),
        ("1.5.0-rc.1", Some(VersionUnsupported)),
    ] {
        let (discovery, root) = discovered(version);
        let registration = PiBindingRegistration::from_discovery_for_test(discovery);
        assert_eq!(registration.unavailable(), refusal, "{version}");
        std::fs::remove_dir_all(root).unwrap();
    }
}
