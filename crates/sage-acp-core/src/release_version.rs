//! A release newer than the tested one keeps every feature whose wire shape it still speaks;
//! only a release older than the supported floor, or one whose version cannot be read, loses the
//! tested features.

use std::cmp::Ordering;

pub use sage_acp_protocol::release_version::ReleaseVersion;
use sage_domain::harness::HarnessCharacterisation;

pub fn characterise_against(reported: &str, tested: &str) -> HarnessCharacterisation {
    let (Some(reported), Some(tested)) = (
        ReleaseVersion::parse(reported),
        ReleaseVersion::parse(tested),
    ) else {
        return HarnessCharacterisation::Uncharacterised;
    };
    match reported.cmp(&tested) {
        Ordering::Equal => HarnessCharacterisation::Characterised,
        Ordering::Greater => HarnessCharacterisation::NewerThanTested,
        Ordering::Less => HarnessCharacterisation::Uncharacterised,
    }
}

/// Floor-and-major-ceiling version characterisation:
/// - unreadable, `< min`, prerelease of `min`, or different major line → `Uncharacterised`
/// - `min <= v <= tested` (non-prerelease) → `Characterised`
/// - `> tested` (or prerelease strictly above `min`) on the same major line → `NewerThanTested`
pub fn characterise_floor(reported: &str, min: &str, tested: &str) -> HarnessCharacterisation {
    let (Some(found), Some(floor), Some(ceiling)) = (
        ReleaseVersion::parse(reported),
        ReleaseVersion::parse(min),
        ReleaseVersion::parse(tested),
    ) else {
        return HarnessCharacterisation::Uncharacterised;
    };
    if found < floor || !found.same_major(&ceiling) {
        HarnessCharacterisation::Uncharacterised
    } else if found <= ceiling && !found.is_prerelease() {
        HarnessCharacterisation::Characterised
    } else {
        HarnessCharacterisation::NewerThanTested
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_is_tested_newer_or_uncharacterised_against_the_tested_release() {
        for (reported, expected) in [
            ("codex-cli 0.167.0", HarnessCharacterisation::Characterised),
            ("0.167.0+build.5", HarnessCharacterisation::Characterised),
            ("0.167.1", HarnessCharacterisation::NewerThanTested),
            ("0.170.0-alpha.3", HarnessCharacterisation::NewerThanTested),
            ("1.0.0", HarnessCharacterisation::NewerThanTested),
            ("0.167.0-rc.1", HarnessCharacterisation::Uncharacterised),
            ("0.166.9", HarnessCharacterisation::Uncharacterised),
            ("latest", HarnessCharacterisation::Uncharacterised),
        ] {
            assert_eq!(
                characterise_against(reported, "0.167.0"),
                expected,
                "{reported}"
            );
        }
    }
}
