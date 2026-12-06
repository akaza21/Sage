mod admission;
mod antigravity;
mod antigravity_models;
pub(crate) mod antigravity_probe;
mod antigravity_usage;
pub(crate) mod auth_probe;
mod custom;
pub(crate) mod custom_executable;
pub(crate) use crate::acp::core::elicitation;
mod environment;
mod handshake;
mod launch;
mod opencode;
mod opencode_policy;
mod profile;
mod registration;
mod runtime;
pub(crate) use crate::acp::core::sanitize;
pub(crate) mod surface;
pub(crate) mod translator;
pub(crate) use crate::acp::core::wire;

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

pub(crate) use admission::{
    AdmittedStandardAcpBinding, StandardAcpAdmissionError, StandardAcpArtifact,
    StandardAcpArtifactProvenance, StandardAcpCandidate, admit,
};
pub(crate) use antigravity::{
    ANTIGRAVITY_BINDING_ID, AntigravityAdmissionUnavailable, AntigravityBindingRegistration,
};
pub(crate) use custom::{CUSTOM_ACP_POLICY_ID, CustomAcpRegistration, CustomAcpUnavailable};
pub(crate) use handshake::{StandardAcpHandshake, StandardAcpHandshakeError};
pub(crate) use launch::AcpLaunchAuthority;
#[cfg(test)]
pub(crate) use opencode::candidate_from_global_npm_shim;
pub(crate) use opencode::{
    OPENCODE_BINDING_ID, OpenCodeAdmissionUnavailable, OpenCodeBindingRegistration,
};
#[cfg(test)]
pub(crate) use profile::PROFILES;
pub(crate) use profile::{NpmPackageManifestRequirement, StandardAcpProfile, profile_for};
pub(crate) use runtime::{StandardAcpBindingSource, StandardAcpRuntimeFactory};
