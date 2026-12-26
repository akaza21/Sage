use std::{
    process::Child,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use sage_process::{error::LaunchError, process_group::ProcessGroup};

#[cfg(any(debug_assertions, feature = "diagnostics"))]
use crate::process::ProcessIdentityReceipt;
use crate::process::{
    graceful_exit::EXIT_POLL,
    supervisor::{LaunchSpec, TreeExit},
};

pub(in crate::process) struct NativeTree {
    pub(super) child: Mutex<Child>,
    group: Option<ProcessGroup>,
    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    identity: ProcessIdentityReceipt,
}

impl NativeTree {
    #[cfg_attr(
        not(any(debug_assertions, feature = "diagnostics")),
        expect(
            unused_variables,
            reason = "only diagnostics report the process identity"
        )
    )]
    pub(super) fn new(child: Child, spec: &LaunchSpec) -> Self {
        Self {
            group: ProcessGroup::led_by(child.id()).ok(),
            #[cfg(any(debug_assertions, feature = "diagnostics"))]
            identity: ProcessIdentityReceipt {
                runtime_epoch: spec.runtime_epoch,
                process_id: child.id(),
                creation_time_filetime_100ns: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis()
                    .try_into()
                    .unwrap_or(u64::MAX)
                    .saturating_mul(10_000),
                executable_sha256: spec.artifact.sha256,
                executable_bytes: spec.artifact.byte_len,
                canonical_image_path: spec.artifact.canonical_absolute_path.clone(),
            },
            child: Mutex::new(child),
        }
    }

    pub(in crate::process) fn contain(&mut self, _: &LaunchSpec) -> Result<(), LaunchError> {
        Ok(())
    }

    pub(in crate::process) fn resume(&self) -> Result<(), LaunchError> {
        Ok(())
    }

    pub(in crate::process) fn log_observation(&self, checkpoint: &'static str) {
        tracing::info!(
            checkpoint,
            pid = self
                .child
                .lock()
                .map(|child| child.id())
                .unwrap_or_default(),
            "Unix harness root-process watcher attached"
        );
    }

    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    pub(in crate::process) fn identity_receipt(
        &self,
        _: u64,
    ) -> Result<ProcessIdentityReceipt, LaunchError> {
        Ok(self.identity.clone())
    }

    pub(in crate::process) fn try_exit(&self) -> Result<Option<TreeExit>, LaunchError> {
        let status = self.child.lock()?.try_wait().map_err(|_| LaunchError::Io)?;
        Ok(status.map(|status| TreeExit::Exited {
            code: status.code(),
        }))
    }

    pub(in crate::process) fn wait_exit(
        &self,
        deadline: Option<Instant>,
    ) -> Result<TreeExit, LaunchError> {
        let poll = deadline.map_or(EXIT_POLL, |_| Duration::from_millis(10));
        loop {
            if let Some(exit) = self.try_exit()? {
                return Ok(exit);
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(LaunchError::Deadline);
            }
            thread::sleep(poll);
        }
    }

    pub(in crate::process) fn kill(&self) -> Result<(), LaunchError> {
        let mut child = self.child.lock()?;
        if child.try_wait().map_err(|_| LaunchError::Io)?.is_some() {
            return Ok(());
        }
        let group_killed = self.group.is_some_and(|group| group.terminate());
        let killed = child.kill();
        if group_killed {
            return Ok(());
        }
        killed.map_err(|_| LaunchError::Io)
    }

    pub(in crate::process) fn settle(&self, _: Instant) -> Result<(), LaunchError> {
        Ok(())
    }

    pub(in crate::process) fn reap(&self, deadline: Instant) -> Result<(), LaunchError> {
        self.kill()?;
        self.wait_exit(Some(deadline)).map(drop)
    }
}
