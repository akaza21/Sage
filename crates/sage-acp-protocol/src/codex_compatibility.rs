//! Floor-and-major-ceiling compatibility policy for user-installed Codex releases.
//!
//! Per `docs/specs/harness-resilience-and-viewmodel.md` §3.1, observed builds
//! on the same major line at or above `CODEX_MIN_VERSION` (`0.167.0`, i.e.
//! `< 1.0.0`) receive full native capabilities, while newer major versions
//! degrade fail-closed until explicitly characterised. `codex_proven_builds.json`
//! stays the committed CI schema-evidence fixture.

#[cfg(test)]
use std::sync::OnceLock;

use serde::Deserialize;

use crate::release_version::ReleaseVersion;

pub const CODEX_MIN_VERSION: &str = "0.167.0";
pub const CODEX_TESTED_VERSION: &str = "0.170.0";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexCapabilities {
    pub session_extensions: bool,
    pub access_policy: bool,
    pub goals: bool,
    pub browser: bool,
}

impl CodexCapabilities {
    pub const FULL: Self = Self {
        session_extensions: true,
        access_policy: true,
        goals: true,
        browser: true,
    };

    pub fn characterised(self) -> bool {
        self.session_extensions && self.access_policy && self.goals && self.browser
    }
}

#[cfg(test)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProvenBuild {
    version: String,
    capabilities: CodexCapabilities,
}

#[cfg(test)]
fn builds() -> &'static [ProvenBuild] {
    static BUILDS: OnceLock<Vec<ProvenBuild>> = OnceLock::new();
    BUILDS.get_or_init(|| {
        serde_json::from_str(include_str!("codex_proven_builds.json"))
            .expect("Codex evidence is validated by the wire compatibility tests")
    })
}

/// Floor-and-major-ceiling capability policy shared by all Codex gating call sites.
///
/// Accepts bare versions (`0.175.0`) or `codex-cli <version>` strings. Any
/// release on the same major line (`0.x`) at or above `CODEX_MIN_VERSION`
/// (`0.167.0`) receives full native capabilities; prereleases of `0.167.0`,
/// older builds, newer major lines (`1.0.0+`), and unreadable version strings
/// degrade to `CodexCapabilities::default()`.
pub fn codex_build_policy(reported_version: &str) -> CodexCapabilities {
    let Some(found) = ReleaseVersion::parse(reported_version) else {
        return CodexCapabilities::default();
    };
    let floor = ReleaseVersion::parse(CODEX_MIN_VERSION).expect("valid CODEX_MIN_VERSION");
    if found >= floor && found.same_major(&floor) {
        CodexCapabilities::FULL
    } else {
        CodexCapabilities::default()
    }
}

pub fn protocol_capabilities(identity: &str) -> CodexCapabilities {
    if identity == super::codex_protocol::PINNED_PROTOCOL_IDENTITY {
        return CodexCapabilities::FULL;
    }
    identity
        .strip_prefix("codex-app-server-observed-")
        .filter(|version| !version.bytes().any(|byte| byte.is_ascii_whitespace()))
        .map(codex_build_policy)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod schema;

#[cfg(test)]
mod sent;
