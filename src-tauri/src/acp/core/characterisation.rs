pub(crate) use sage_domain::harness::HarnessCharacterisation as Characterisation;

use super::release_version::characterise_against;

const OPENCODE_TESTED_VERSION: &str = "1.18.21";
pub(crate) const ANTIGRAVITY_TESTED_VERSION: &str = "1.5.19";

pub(crate) fn valid_numeric_version(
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

pub(crate) fn codex_characterisation(reported_version: &str) -> Characterisation {
    if sage_acp_protocol::codex_compatibility::observed_capabilities(reported_version)
        .characterised()
    {
        Characterisation::Characterised
    } else {
        Characterisation::Uncharacterised
    }
}

pub(crate) fn opencode_characterisation(reported_version: &str) -> Characterisation {
    characterise_against(reported_version, OPENCODE_TESTED_VERSION)
}

pub(crate) fn antigravity_characterisation(reported_version: &str) -> Characterisation {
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
    fn unproven_codex_releases_do_not_inherit_tested_features() {
        let [major, minor, patch] = PINNED_CODEX_VERSION
            .split('.')
            .map(|part| part.parse::<u32>().unwrap())
            .collect::<Vec<_>>()[..]
        else {
            panic!("the pinned version has three components");
        };
        let previous_minor = minor
            .checked_sub(1)
            .expect("the pinned version has an earlier minor release");
        for version in [
            format!("{major}.{minor}.{}", patch + 2),
            format!("{major}.{}.0", minor + 1),
            format!("{major}.{}.0-alpha.1", minor + 1),
            format!("{}.0.0", major + 1),
        ] {
            assert_eq!(
                codex_characterisation(&version),
                Characterisation::Uncharacterised,
                "{version}"
            );
        }
        for version in [
            format!("{major}.{previous_minor}.0"),
            format!("{PINNED_CODEX_VERSION}-rc.1"),
            "0.146.0".to_owned(),
            String::new(),
            "codex-cli".to_owned(),
            "latest".to_owned(),
        ] {
            assert_eq!(
                codex_characterisation(&version),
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
