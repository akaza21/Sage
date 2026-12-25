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

    #[test]
    fn a_harness_release_is_tested_newer_or_uncharacterised() {
        type Judge = fn(&str) -> Characterisation;
        for (judge, tested, newer, unknown) in [
            (
                codex_characterisation as Judge,
                &["0.167.0", "0.170.0", "codex-cli 0.170.0"][..],
                &["0.168.0-alpha.1", "0.175.0", "codex-cli 0.175.0"][..],
                &["0.166.9", "0.167.0-rc.1", "1.0.0", "codex-cli", "latest"][..],
            ),
            (
                opencode_characterisation,
                &["1.18.21", "opencode 1.18.21"],
                &["1.18.22", "2.0.0"],
                &["1.18.20", "1.18.21-rc.1", "1.18", "latest"],
            ),
            (
                antigravity_characterisation,
                &["1.5.19", "agy 1.5.19"],
                &["1.5.20", "2.0.0"],
                &["1.5.18", "1.5.19-rc.1", "", "latest"],
            ),
        ] {
            for (versions, expected) in [
                (tested, Characterisation::Characterised),
                (newer, Characterisation::NewerThanTested),
                (unknown, Characterisation::Uncharacterised),
            ] {
                for version in versions {
                    assert_eq!(judge(version), expected, "{version}");
                }
            }
        }
    }
}
