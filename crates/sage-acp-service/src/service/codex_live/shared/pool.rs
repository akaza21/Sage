use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use sage_acp_core::{LaunchSpec, StdinEndpoint, StdoutEndpoint, TreeControl, ZeroProcessToken};
use sage_core::sync::lock;

use super::{host::CodexSharedHost, lease::LeasePipes, types::SharedHostKey};

#[derive(Default)]
pub(crate) struct CodexSharedHostPool(Mutex<Vec<(SharedHostKey, Arc<CodexSharedHost>)>>);

impl CodexSharedHostPool {
    pub(super) fn can_share(spec: &LaunchSpec) -> bool {
        !spec.has_test_after_artifact_verified()
            && spec.fixed_args.as_slice() == [std::ffi::OsStr::new("app-server")]
    }

    pub(super) fn try_acquire_existing(
        &self,
        binding_digest: &str,
        spec: &LaunchSpec,
        lease_epoch: u64,
    ) -> Option<LeasePipes> {
        if !Self::can_share(spec) {
            return None;
        }
        let key = SharedHostKey::from_spec(binding_digest, spec);
        let hosts = lock(&self.0).clone();
        hosts
            .iter()
            .filter(|(held, _)| *held == key)
            .find_map(|(_, host)| host.try_admit(lease_epoch))
    }

    pub(super) fn launch_first(
        self: &Arc<Self>,
        binding_digest: &str,
        spec: &LaunchSpec,
        lease_epoch: u64,
        (stdin, stdout, control): (StdinEndpoint, StdoutEndpoint, TreeControl),
        (handshake_deadline, cleanup_deadline): (Instant, Instant),
    ) -> Result<LeasePipes, Option<ZeroProcessToken>> {
        let pool = Arc::downgrade(self);
        let evict = move |host: &CodexSharedHost| {
            if let Some(pool) = pool.upgrade() {
                lock(&pool.0).retain(|(_, held)| !std::ptr::eq(&**held, host));
            }
        };
        let host =
            CodexSharedHost::spawn(Box::new(evict), stdin, stdout, control, cleanup_deadline)?;
        let Some((pipes, poolable)) =
            host.perform_handshake_and_admit_first(lease_epoch, handshake_deadline)
        else {
            host.force_shutdown(cleanup_deadline);
            return Err(None);
        };
        if poolable {
            let key = SharedHostKey::from_spec(binding_digest, spec);
            lock(&self.0).push((key, host));
        }
        Ok(pipes)
    }

    pub(crate) fn shutdown_all(&self, deadline: Instant) {
        let hosts = std::mem::take(&mut *lock(&self.0));
        for (_, host) in hosts {
            host.force_shutdown(deadline);
        }
    }
}
