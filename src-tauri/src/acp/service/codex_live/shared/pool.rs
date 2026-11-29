use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};

use crate::acp::process::{
    LaunchSpec, RequiredContainment, StdinEndpoint, StdoutEndpoint, TreeControl, ZeroProcessToken,
};

use super::host::CodexSharedHost;
use super::lease::LeasePipes;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(in crate::acp::service) struct SharedHostKey {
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

#[derive(Default)]
struct PoolState {
    next_id: u64,
    buckets: HashMap<SharedHostKey, Vec<Arc<CodexSharedHost>>>,
}

/// Bounded per-service pool of live shared Codex app-server host processes.
#[derive(Default)]
pub(crate) struct CodexSharedHostPool(Mutex<PoolState>);

impl CodexSharedHostPool {
    pub(in crate::acp::service) fn can_share(spec: &LaunchSpec) -> bool {
        #[cfg(all(test, windows))]
        if spec.test_after_artifact_verified.is_some() {
            return false;
        }
        spec.fixed_args.as_slice() == [std::ffi::OsStr::new("app-server")]
    }

    pub(super) fn try_acquire_existing(
        self: &Arc<Self>,
        binding_digest: &str,
        spec: &LaunchSpec,
        lease_epoch: u64,
    ) -> Option<LeasePipes> {
        if !Self::can_share(spec) {
            return None;
        }
        let key = SharedHostKey::from_spec(binding_digest, spec);
        let candidates = {
            let guard = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.buckets.get(&key).cloned().unwrap_or_default()
        };
        for host in candidates {
            if let Some(pipes) = host.try_admit(lease_epoch) {
                return Some(pipes);
            }
        }
        None
    }

    pub(super) fn launch_first(
        self: &Arc<Self>,
        binding_digest: &str,
        spec: &LaunchSpec,
        lease_epoch: u64,
        endpoints: (StdinEndpoint, StdoutEndpoint, TreeControl),
        deadlines: (Instant, Instant),
    ) -> Result<(LeasePipes, bool), Option<ZeroProcessToken>> {
        let (stdin, stdout, control) = endpoints;
        let (handshake_deadline, cleanup_deadline) = deadlines;
        let key = SharedHostKey::from_spec(binding_digest, spec);
        let host_id = {
            let mut guard = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.next_id = guard.next_id.wrapping_add(1);
            guard.next_id
        };
        let host = CodexSharedHost::spawn(
            host_id,
            key.clone(),
            Arc::downgrade(self),
            stdin,
            stdout,
            control,
            cleanup_deadline,
        )?;
        let Some((pipes, poolable)) =
            host.perform_handshake_and_admit_first(lease_epoch, handshake_deadline)
        else {
            host.force_shutdown(cleanup_deadline);
            return Err(None);
        };
        if poolable {
            let mut guard = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.buckets.entry(key).or_default().push(host);
        }
        Ok((pipes, poolable))
    }

    pub(super) fn remove_host(&self, key: &SharedHostKey, host_id: u64) {
        let mut guard = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let empty = match guard.buckets.get_mut(key) {
            Some(list) => {
                list.retain(|host| host.id() != host_id);
                list.is_empty()
            }
            None => false,
        };
        if empty {
            guard.buckets.remove(key);
        }
    }

    pub(crate) fn shutdown_all(&self, deadline: Instant) {
        let hosts: Vec<Arc<CodexSharedHost>> = {
            let mut guard = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard
                .buckets
                .drain()
                .flat_map(|(_, list)| list.into_iter())
                .collect()
        };
        for host in hosts {
            host.force_shutdown(deadline);
        }
    }
}
