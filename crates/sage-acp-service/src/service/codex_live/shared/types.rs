use std::ffi::OsString;
use std::path::PathBuf;

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};

use sage_acp_core::process::{LaunchSpec, RequiredContainment};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in crate::service) struct SharedHostKey {
    binding_digest: String,
    executable: PathBuf,
    executable_sha256: [u8; 32],
    executable_bytes: u64,
    fixed_args: Vec<OsString>,
    environment: Vec<(OsString, OsString)>,
    project_id: SageProjectId,
    project_generation: ProjectGeneration,
    root_id: SageRootId,
    project_path: PathBuf,
    root_identity: [u8; 24],
    containment: u8,
}

impl SharedHostKey {
    pub(super) fn from_spec(binding_digest: &str, spec: &LaunchSpec) -> Self {
        let mut environment = spec.environment.as_slice().to_vec();
        environment.sort();
        let (project_id, project_generation, root_id) = spec.project_root.scope();
        Self {
            binding_digest: binding_digest.to_owned(),
            executable: spec.artifact.canonical_absolute_path.clone(),
            executable_sha256: spec.artifact.sha256,
            executable_bytes: spec.artifact.byte_len,
            fixed_args: spec.fixed_args.as_slice().to_vec(),
            environment,
            project_id: project_id.clone(),
            project_generation,
            root_id: root_id.clone(),
            project_path: spec.project_root.as_path().to_path_buf(),
            root_identity: spec.project_root.identity_bytes(),
            containment: match spec.required_guarantee {
                RequiredContainment::EnforcedTree => 0,
                RequiredContainment::TrustedCooperativeTree => 1,
            },
        }
    }
}

pub(super) trait HostPoolRemoval: Send + Sync {
    fn remove_host(&self, key: &SharedHostKey, host_id: u64);
}
