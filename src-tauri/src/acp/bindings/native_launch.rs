//! Admission helpers shared by the native harness bindings: the pinned
//! binding identity and the contained launch every admitted harness receives.
use std::ffi::OsString;

use uuid::Uuid;

use crate::{
    acp::process::{
        ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec, ProcessDeadlines,
        RequiredContainment, TreeLimits,
    },
    project_registry::ProjectRootAuthority,
};

pub(in crate::acp::bindings) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The process identity a binding digest pins: its first 16 bytes.
pub(in crate::acp::bindings) fn digest_identity(digest: [u8; 32]) -> Uuid {
    let mut identity = [0_u8; 16];
    identity.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(identity)
}

/// The listed variables that are set to a non-empty value, in list order.
pub(in crate::acp::bindings) fn present_environment(
    keys: &[&str],
    read: impl Fn(&str) -> Option<OsString>,
) -> Vec<(OsString, OsString)> {
    keys.iter()
        .filter_map(|key| {
            read(key)
                .filter(|value| !value.is_empty())
                .map(|value| (OsString::from(key), value))
        })
        .collect()
}

/// A launch under the ADE-0006a tree limits and deadlines. Windows enforces
/// the tree with a Job object; elsewhere (including the admitted WSL beta
/// host) the supervisor owns the root process only, which must never be
/// presented as enforced tree containment.
pub(in crate::acp::bindings) fn contained_launch_spec(
    binding_id: Uuid,
    runtime_epoch: u64,
    artifact: ArtifactExpectation,
    fixed_args: BoundedOsArgs,
    environment: BoundedEnvironment,
    project_root: ProjectRootAuthority,
) -> LaunchSpec {
    LaunchSpec {
        binding_id,
        runtime_epoch,
        artifact,
        fixed_args,
        environment,
        project_root,
        required_guarantee: if cfg!(windows) {
            RequiredContainment::EnforcedTree
        } else {
            RequiredContainment::TrustedCooperativeTree
        },
        limits: TreeLimits::ade_0006a(),
        deadlines: ProcessDeadlines::ade_0006a(),
        absolute_cleanup_deadline: None,
        #[cfg(all(test, windows))]
        test_after_artifact_verified: None,
    }
}
