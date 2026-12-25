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
