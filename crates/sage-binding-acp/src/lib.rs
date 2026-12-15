mod admission;
mod antigravity;
mod antigravity_models;
mod antigravity_probe;
mod antigravity_usage;
mod auth_probe;
mod custom;
mod custom_executable;
mod environment;
mod handshake;
mod launch;
mod opencode;
mod opencode_policy;
mod profile;
mod registration;
mod runtime;
mod surface;
mod translator;

#[cfg(test)]
mod conformance_tests;
#[cfg(test)]
mod manifest_launch_tests;
#[cfg(test)]
mod retired_replay_profiles;
#[cfg(test)]
mod tests;

pub(crate) use admission::admit;
pub use admission::{
    AdmittedStandardAcpBinding, StandardAcpAdmissionError, StandardAcpArtifact,
    StandardAcpArtifactProvenance, StandardAcpCandidate, StandardAcpLaunchExtension,
};
pub use antigravity::{
    ANTIGRAVITY_BINDING_ID, AntigravityAdmissionUnavailable, AntigravityBindingRegistration,
};
pub use antigravity_probe::{
    binding_environment, configure_antigravity_models_cache_path, profile_directory,
};
pub use antigravity_usage::{
    CREDITS_CACHE_TTL as ANTIGRAVITY_CREDITS_CACHE_TTL,
    USAGE_CACHE_TTL as ANTIGRAVITY_USAGE_CACHE_TTL,
};

pub fn invalidate_models_cache(digest: [u8; 32]) {
    antigravity_probe::invalidate_models_cache(digest);
    antigravity_usage::invalidate_usage_cache(digest);
}
pub use auth_probe::{StandardAcpAuthError, probe_acp_auth_methods, run_acp_authenticate};
pub use custom::{CUSTOM_ACP_POLICY_ID, CustomAcpRegistration, CustomAcpUnavailable};
#[cfg(any(test, feature = "test-support"))]
pub use custom_executable::write_test_executable;
pub use custom_executable::{ExecutableRefusal, check_custom_executable};
pub use handshake::{StandardAcpHandshake, StandardAcpHandshakeError};
pub(crate) use launch::AcpLaunchAuthority;
#[cfg(test)]
pub(crate) use opencode::candidate_from_global_npm_shim;
pub use opencode::{
    OPENCODE_BINDING_ID, OpenCodeAdmissionUnavailable, OpenCodeBindingRegistration,
};
#[cfg(any(test, feature = "test-support"))]
pub use profile::PROFILES;
pub use profile::{
    NpmPackageManifestRequirement, StandardAcpCapabilityCeiling, StandardAcpClientCapabilities,
    StandardAcpLaunchPolicy, StandardAcpProfile, StandardAcpVersionShape, profile_for,
};
pub use runtime::{StandardAcpBindingSource, StandardAcpRuntimeFactory};
pub use surface::UnmappedUpdate;
pub use translator::{
    AdapterEvent as StandardAcpEvent, PromptTerminal, StandardAcpTranslator,
    TranslationError as StandardAcpTranslationError, UsageLimitClassification,
};

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
