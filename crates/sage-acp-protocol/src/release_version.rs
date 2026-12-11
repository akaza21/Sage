//! Semantic release version parsing and ordering shared by protocol
//! compatibility policies and harness characterisation.

use std::cmp::Ordering;

const COMPONENT_DIGITS_MAX: usize = 10;
const PRERELEASE_BYTES_MAX: usize = 64;

/// A `major.minor.patch` release with an optional `-prerelease` tag. Build metadata after `+` is
/// accepted and ignored, as semantic versioning specifies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseVersion {
    core: (u64, u64, u64),
    prerelease: Option<String>,
}

impl ReleaseVersion {
    /// Reads the last whitespace-separated token, so both `0.168.0` and a
    /// `codex-cli 0.168.0` version line parse.
    pub fn parse(reported: &str) -> Option<Self> {
        let token = reported.split_ascii_whitespace().next_back()?;
        let token = token.split_once('+').map_or(token, |(version, _)| version);
        let (core, prerelease) = match token.split_once('-') {
            Some((core, tag)) => (core, Some(tag)),
            None => (token, None),
        };
        let mut parts = core.split('.').map(component);
        let parsed = (parts.next()??, parts.next()??, parts.next()??);
        if parts.next().is_some() {
            return None;
        }
        let prerelease = match prerelease {
            None => None,
            Some(tag)
                if tag.len() <= PRERELEASE_BYTES_MAX
                    && tag.split('.').all(prerelease_identifier) =>
            {
                Some(tag.to_owned())
            }
            Some(_) => return None,
        };
        Some(Self {
            core: parsed,
            prerelease,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        self.prerelease.is_some()
    }

    pub fn same_major(&self, other: &Self) -> bool {
        self.core.0 == other.core.0
    }

    pub fn same_minor_line(&self, other: &Self) -> bool {
        (self.core.0, self.core.1) == (other.core.0, other.core.1)
    }
}

fn component(value: &str) -> Option<u64> {
    (!value.is_empty()
        && value.len() <= COMPONENT_DIGITS_MAX
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && (value == "0" || !value.starts_with('0')))
    .then(|| value.parse().ok())
    .flatten()
}

fn prerelease_identifier(identifier: &str) -> bool {
    !identifier.is_empty()
        && identifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && (!identifier.bytes().all(|byte| byte.is_ascii_digit())
            || identifier == "0"
            || !identifier.starts_with('0'))
}

/// Semantic-versioning precedence of two prerelease tags: identifiers
/// compare left to right, numeric ones numerically and below alphanumeric
/// ones, and a tag that is a prefix of the other sorts first.
fn prerelease_order(left: &str, right: &str) -> Ordering {
    let identifier = |part: &str| match part.parse::<u64>() {
        Ok(number) if part.bytes().all(|byte| byte.is_ascii_digit()) => Ok(number),
        _ => Err(part.to_owned()),
    };
    left.split('.')
        .map(identifier)
        .cmp(right.split('.').map(identifier))
}

impl Ord for ReleaseVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => prerelease_order(left, right),
            })
    }
}

impl PartialOrd for ReleaseVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
