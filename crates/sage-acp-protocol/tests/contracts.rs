//! Black-box contract tests for `sage-acp-protocol`.
//!
//! Contracts locked in:
//! 1. `ReleaseVersion::parse` & `Ord` enforce strict SemVer ordering (prereleases < release,
//!    prefixed CLI versions accepted, malformed/leading-zero strings rejected).
//! 2. `codex_build_policy` admits `>= 0.167.0` with full capabilities and degrades `< 0.167.0`
//!    or prereleases below the floor.

use sage_acp_protocol::{
    codex_compatibility::{codex_build_policy, protocol_capabilities},
    release_version::ReleaseVersion,
};

#[test]
fn release_version_semver_and_codex_floor_policy_contracts() {
    let ordered = [
        "0.166.9",
        "0.167.0-alpha.1",
        "0.167.0-alpha.2",
        "0.167.0-alpha.10",
        "0.167.0-rc.1",
        "0.167.0",
        "0.167.1",
        "0.170.0",
        "0.175.0",
    ]
    .map(|v| ReleaseVersion::parse(v).unwrap());
    assert!(ordered.windows(2).all(|p| p[0] < p[1]));
    assert_eq!(
        ReleaseVersion::parse("codex-cli 0.167.0+build.5"),
        ReleaseVersion::parse("0.167.0")
    );
    for invalid in ["", "0.167", "01.2.3", "1.0.0-01", "1.0.0-a..b", "latest"] {
        assert_eq!(ReleaseVersion::parse(invalid), None, "{invalid:?}");
    }
    for admitted in ["0.167.0", "0.168.0-alpha.1", "0.170.0", "0.175.0+other"] {
        assert!(codex_build_policy(admitted).characterised(), "{admitted}");
        assert!(codex_build_policy(&format!("codex-cli {admitted}")).characterised());
        let identity = format!("codex-app-server-observed-{admitted}");
        assert!(protocol_capabilities(&identity).browser, "{admitted}");
    }
    for degraded in ["", "0.166.9", "0.167.0-rc.1", "1.0.0", "0.170.0\u{7}"] {
        assert!(!codex_build_policy(degraded).characterised(), "{degraded}");
    }
}
