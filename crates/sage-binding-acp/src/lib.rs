#![warn(unreachable_pub)]

mod admission;
mod antigravity;
mod antigravity_models;
pub mod antigravity_probe;
mod antigravity_usage;
pub mod auth_probe;
mod custom;
pub mod custom_executable;
mod environment;
mod handshake;
mod launch;
mod opencode;
mod opencode_policy;
mod profile;
mod registration;
mod runtime;
pub mod surface;
pub mod translator;

#[cfg(test)]
mod conformance_tests;
#[cfg(test)]
mod diff_drain_tests;
#[cfg(test)]
mod manifest_launch_tests;
#[cfg(test)]
mod open_items_tests;
#[cfg(test)]
mod permission_summary_tests;
#[cfg(all(test, windows))]
mod real_binary_tests;
#[cfg(test)]
mod render_contract_tests;
#[cfg(test)]
mod retired_replay_profiles;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tool_input_tests;
#[cfg(test)]
mod usage_tests;
#[cfg(test)]
mod web_search_tests;

pub use admission::{
    AdmittedStandardAcpBinding, StandardAcpAdmissionError, StandardAcpArtifact,
    StandardAcpArtifactProvenance, StandardAcpCandidate, admit,
};
pub use antigravity::{
    ANTIGRAVITY_BINDING_ID, AntigravityAdmissionUnavailable, AntigravityBindingRegistration,
};
pub use custom::{CUSTOM_ACP_POLICY_ID, CustomAcpRegistration, CustomAcpUnavailable};
pub use handshake::{StandardAcpHandshake, StandardAcpHandshakeError};
pub use launch::AcpLaunchAuthority;
#[cfg(any(test, feature = "test-support"))]
pub use opencode::candidate_from_global_npm_shim;
pub use opencode::{
    OPENCODE_BINDING_ID, OpenCodeAdmissionUnavailable, OpenCodeBindingRegistration,
};
#[cfg(any(test, feature = "test-support"))]
pub use profile::PROFILES;
pub use profile::{NpmPackageManifestRequirement, StandardAcpProfile, profile_for};
pub use runtime::{StandardAcpBindingSource, StandardAcpRuntimeFactory};

pub use sage_acp_core::{elicitation, sanitize, wire};
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
