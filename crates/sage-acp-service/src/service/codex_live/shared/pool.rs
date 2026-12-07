use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sage_acp_core::process::{
    LaunchSpec, StdinEndpoint, StdoutEndpoint, TreeControl, ZeroProcessToken,
};

use super::host::CodexSharedHost;
use super::lease::LeasePipes;
use super::types::{HostPoolRemoval, SharedHostKey};

#[derive(Default)]
struct PoolState {
    next_id: u64,
    buckets: HashMap<SharedHostKey, Vec<Arc<CodexSharedHost>>>,
}

#[derive(Default)]
pub(crate) struct CodexSharedHostPool(Mutex<PoolState>);

impl CodexSharedHostPool {
    pub(in crate::service) fn can_share(spec: &LaunchSpec) -> bool {
        if spec.has_test_after_artifact_verified() {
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
            if let Some(admitted) = host.try_admit(lease_epoch) {
                return Some(LeasePipes::from_admitted(admitted));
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
        let pool_ref: Arc<dyn HostPoolRemoval> = self.clone();
        let host = CodexSharedHost::spawn(
            host_id,
            key.clone(),
            Arc::downgrade(&pool_ref),
            stdin,
            stdout,
            control,
            cleanup_deadline,
        )?;
        let Some((admitted, poolable)) =
            host.perform_handshake_and_admit_first(lease_epoch, handshake_deadline)
        else {
            host.force_shutdown(cleanup_deadline);
            return Err(None);
        };
        let pipes = LeasePipes::from_admitted(admitted);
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

impl HostPoolRemoval for CodexSharedHostPool {
    fn remove_host(&self, key: &SharedHostKey, host_id: u64) {
        CodexSharedHostPool::remove_host(self, key, host_id);
    }
}
