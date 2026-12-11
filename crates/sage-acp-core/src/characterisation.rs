pub(crate) use sage_domain::harness::HarnessCharacterisation as Characterisation;

use super::release_version::{characterise_against, characterise_floor};
use sage_acp_protocol::codex_compatibility::{CODEX_MIN_VERSION, CODEX_TESTED_VERSION};

const OPENCODE_TESTED_VERSION: &str = "1.18.21";
pub const ANTIGRAVITY_TESTED_VERSION: &str = "1.5.19";

pub fn valid_numeric_version(
    value: &str,
    minimum_components: usize,
    maximum_components: usize,
) -> bool {
    let mut component_count = 0;
    value.split('.').all(|component| {
        component_count += 1;
        !component.is_empty()
            && component.len() <= 10
            && component.bytes().all(|byte| byte.is_ascii_digit())
    }) && (minimum_components..=maximum_components).contains(&component_count)
}

pub fn codex_characterisation(reported_version: &str) -> Characterisation {
    characterise_floor(reported_version, CODEX_MIN_VERSION, CODEX_TESTED_VERSION)
}

pub fn opencode_characterisation(reported_version: &str) -> Characterisation {
    characterise_against(reported_version, OPENCODE_TESTED_VERSION)
}

pub fn antigravity_characterisation(reported_version: &str) -> Characterisation {
    characterise_against(reported_version, ANTIGRAVITY_TESTED_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;

    use sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION;

    #[test]
    fn a_codex_version_is_read_from_either_the_bare_or_prefixed_form() {
        assert_eq!(
            codex_characterisation(&format!("codex-cli {PINNED_CODEX_VERSION}")),
            Characterisation::Characterised
        );
        assert_eq!(
            codex_characterisation(PINNED_CODEX_VERSION),
            Characterisation::Characterised
        );
    }

    #[test]
    fn codex_releases_follow_floor_characterisation_without_locking_out_newer_builds() {
        for version in ["0.167.0", "0.167.1", "0.170.0", "codex-cli 0.170.0"] {
            assert_eq!(
                codex_characterisation(version),
                Characterisation::Characterised,
                "{version}"
            );
        }
        for version in ["0.168.0-alpha.1", "0.171.0", "0.175.0", "codex-cli 0.175.0"] {
            assert_eq!(
                codex_characterisation(version),
                Characterisation::NewerThanTested,
                "{version}"
            );
        }
        for version in [
            "0.166.9",
            "0.167.0-rc.1",
            "0.146.0",
            "1.0.0",
            "",
            "codex-cli",
            "latest",
        ] {
            assert_eq!(
                codex_characterisation(version),
                Characterisation::Uncharacterised,
                "{version}"
            );
        }
    }

    #[test]
    fn the_recorded_opencode_build_is_characterised() {
        assert_eq!(
            opencode_characterisation("1.18.21"),
            Characterisation::Characterised
        );
        assert_eq!(
            opencode_characterisation("opencode 1.18.21"),
            Characterisation::Characterised
        );
    }

    #[test]
    fn a_later_opencode_release_is_newer_than_tested_and_an_earlier_one_is_uncharacterised() {
        for version in ["1.18.22", "1.19.0", "2.0.0"] {
            assert_eq!(
                opencode_characterisation(version),
                Characterisation::NewerThanTested,
                "{version}"
            );
        }
        for version in ["1.18.20", "1.17.21", "1.18.21-rc.1", "1.18", "", "latest"] {
            assert_eq!(
                opencode_characterisation(version),
                Characterisation::Uncharacterised,
                "{version}"
            );
        }
    }

    #[test]
    fn antigravity_characterises_against_tested_baseline() {
        assert_eq!(
            antigravity_characterisation("1.5.19"),
            Characterisation::Characterised
        );
        assert_eq!(
            antigravity_characterisation("agy 1.5.19"),
            Characterisation::Characterised
        );
        for version in ["1.5.20", "1.6.0", "2.0.0"] {
            assert_eq!(
                antigravity_characterisation(version),
                Characterisation::NewerThanTested,
                "{version}"
            );
        }
        for version in ["1.5.18", "1.5.1", "1.5.19-rc.1", "", "latest"] {
            assert_eq!(
                antigravity_characterisation(version),
                Characterisation::Uncharacterised,
                "{version}"
            );
        }
    }
}
