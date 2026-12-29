//! Admission helpers shared by the native harness bindings: the pinned
//! binding identity and the contained launch every admitted harness receives.
use std::ffi::OsString;

use uuid::Uuid;

use crate::process::{
    ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec, RequiredContainment,
    environment_variable_bytes, same_variable,
};
use sage_project::ProjectRootAuthority;

pub const MAX_ADDITIONAL_DIRS: usize = 8;

/// The process identity a binding digest pins: its first 16 bytes.
pub fn digest_identity(digest: [u8; 32]) -> Uuid {
    let mut identity = [0_u8; 16];
    identity.copy_from_slice(&digest[..16]);
    Uuid::from_bytes(identity)
}

/// Variables that mark a process as part of the agent session that started it.
const PARENT_SESSION_VARIABLES: [&str; 11] = [
    "AI_AGENT",
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_EFFORT",
    "CLAUDE_PID",
];

/// The user's environment, as every agent and the MCP servers it starts receive it.
pub fn inherited_environment() -> Vec<(OsString, OsString)> {
    agent_environment(std::env::vars_os())
}

/// `variables` without Sage's own, those of a parent agent session, empty ones, and any that a
/// launch cannot carry.
pub fn agent_environment(
    variables: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut environment: Vec<(OsString, OsString)> = Vec::new();
    for (name, value) in variables {
        let own = name.to_str().is_none_or(|name| {
            let name = name.to_ascii_uppercase();
            name.starts_with("SAGE_") || PARENT_SESSION_VARIABLES.contains(&name.as_str())
        });
        if !own
            && !value.is_empty()
            && environment_variable_bytes(&name, &value).is_ok()
            && !environment
                .iter()
                .any(|(known, _)| same_variable(known, &name))
        {
            environment.push((name, value));
        }
    }
    environment
}

pub fn runs_as_root() -> bool {
    #[cfg(unix)]
    // SAFETY: `libc::getuid()` is a standard POSIX query with no pointer invariants.
    let root = unsafe { libc::getuid() } == 0;
    #[cfg(not(unix))]
    let root = false;
    root
}

/// Sets one variable, in place of any inherited value.
pub fn set_variable(
    environment: &mut Vec<(OsString, OsString)>,
    name: &str,
    value: impl Into<OsString>,
) {
    let name = OsString::from(name);
    environment.retain(|(known, _)| !same_variable(known, &name));
    environment.push((name, value.into()));
}

/// A launch under the ADE-0006a tree limits and deadlines. Windows enforces
/// the tree with a Job object; elsewhere (including the admitted WSL beta
/// host) the supervisor owns the root process only, which must never be
/// presented as enforced tree containment.
pub fn contained_launch_spec(
    binding_id: Uuid,
    runtime_epoch: u64,
    artifact: ArtifactExpectation,
    fixed_args: BoundedOsArgs,
    environment: BoundedEnvironment,
    project_root: ProjectRootAuthority,
) -> LaunchSpec {
    LaunchSpec::new(
        binding_id,
        runtime_epoch,
        artifact,
        fixed_args,
        environment,
        project_root,
        if cfg!(windows) {
            RequiredContainment::EnforcedTree
        } else {
            RequiredContainment::TrustedCooperativeTree
        },
    )
}
