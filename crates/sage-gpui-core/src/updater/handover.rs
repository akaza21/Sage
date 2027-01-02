use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::{InstallReceipt, StagedUpdate, now_epoch_ms, sha256_file};

pub struct UpdateSwapGate {
    pending: Mutex<Option<(PathBuf, StagedUpdate)>>,
    swap_lock: Mutex<()>,
}

impl UpdateSwapGate {
    pub const fn new() -> Self {
        Self {
            pending: Mutex::new(None),
            swap_lock: Mutex::new(()),
        }
    }

    pub fn arm(&self, profile_dir: PathBuf, staged: StagedUpdate) {
        if let Ok(mut slot) = self.pending.lock() {
            *slot = Some((profile_dir, staged));
        }
    }

    pub fn clear(&self) {
        if let Ok(mut slot) = self.pending.lock() {
            *slot = None;
        }
    }

    pub fn run_once<F: FnOnce(&Path, StagedUpdate)>(&self, run: F) -> bool {
        let _guard = self.swap_lock.lock().unwrap_or_else(|e| e.into_inner());
        let taken = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((profile_dir, staged)) = taken {
            run(&profile_dir, staged);
            true
        } else {
            false
        }
    }
}

impl Default for UpdateSwapGate {
    fn default() -> Self {
        Self::new()
    }
}

static PENDING_UPDATE_GATE: UpdateSwapGate = UpdateSwapGate::new();

pub(crate) fn arm_pending_update(profile_dir: PathBuf, staged: StagedUpdate) {
    PENDING_UPDATE_GATE.arm(profile_dir, staged);
}

pub(crate) fn clear_pending_update() {
    PENDING_UPDATE_GATE.clear();
}

pub fn finish_pending_update_swap_if_any() -> bool {
    PENDING_UPDATE_GATE.run_once(finish_pending_update_swap)
}

pub fn finish_pending_update_swap(profile_dir: &Path, staged: StagedUpdate) {
    let Ok(target_exe) = super::apply::current_exe_for_update() else {
        tracing::error!("cannot determine current executable for update swap");
        return;
    };
    let pid = std::process::id();
    let receipt = InstallReceipt {
        from_version: env!("CARGO_PKG_VERSION").to_owned(),
        from_sha256: sha256_file(&target_exe).ok(),
        target_version: staged.version.clone(),
        target_sha256: staged.binary_sha256.clone(),
        target_exe: target_exe.display().to_string(),
        staged_dir: staged.staged_dir.display().to_string(),
        started_at_ms: now_epoch_ms(),
    };
    if let Err(err) = super::receipt::write_install_receipt(profile_dir, &receipt) {
        tracing::error!("failed writing update install receipt: {err}");
        super::apply::relaunch_after_swap_error(&target_exe, pid);
        return;
    }
    if let Err(err) = super::receipt::verify_staged_update(&staged) {
        tracing::error!("refusing modified or invalid staged update: {err}");
        super::apply::relaunch_after_swap_error(&target_exe, pid);
        return;
    }
    if let Err(err) = super::apply::spawn_detached_update_swapper(&target_exe, &staged, pid) {
        tracing::error!("failed launching detached update swapper: {err}");
        super::apply::relaunch_after_swap_error(&target_exe, pid);
    }
}
