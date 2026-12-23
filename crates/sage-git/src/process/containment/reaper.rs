//! The background reaper: after a failed Git call returns, it keeps
//! terminating the Git tree until the root has exited, the tree is empty and
//! the inherited pipes have closed, and only then releases the call's
//! admission charge and root handles. An owner it cannot settle is
//! quarantined with everything it holds, and checked again before later calls.

use super::*;

pub(super) fn handoff_reaper(
    git: GitChild,
    readers: ReaderTasks,
    reaper_lease: ReaperLease,
    exit_charge: ExitCharge,
    #[cfg(any(test, feature = "test-support"))] control: Option<Arc<ReaperTestControl>>,
    root_authority: Option<GitRootAuthority>,
) {
    let registry = Arc::clone(&exit_charge.registry);
    let active_reaper = ActiveReaper::new(&registry);
    let mut owned = ReaperOwner(Some(QuarantinedGitProcess {
        child: git.root,
        tree: git.tree,
        readers,
        _reaper_lease: reaper_lease,
        exit_charge,
        _root_authority: root_authority,
    }));
    tokio::spawn(async move {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(control) = &control
            && control.wait_mode == ReaperWaitMode::ReleaseGate
        {
            let _ = timeout(TEST_RELEASE_GATE_TIMEOUT, control.release_wait.notified()).await;
        }
        for _ in 0..GIT_REAPER_ATTEMPTS {
            let Some(owner) = owned.0.as_mut() else {
                break;
            };
            owner.terminate();
            if registry.abandoning.load(Ordering::Acquire) {
                break;
            }
            let exited = wait_for_exit(
                &mut owner.child,
                #[cfg(any(test, feature = "test-support"))]
                control.as_deref(),
            )
            .await;
            if exited {
                owner.tree.mark_root_reaped();
            }
            if exited
                && wait_until_empty(&owner.tree, REAPER_WAIT_TIMEOUT).await
                && owner.readers.wait_for_eof(REAPER_WAIT_TIMEOUT).await
            {
                if let Some(owner) = owned.0.take() {
                    owner.confirm_exit();
                }
                break;
            }
            reaper_pause(
                #[cfg(any(test, feature = "test-support"))]
                control.as_deref(),
            )
            .await;
        }
        drop(owned);
        drop(active_reaper);
        #[cfg(any(test, feature = "test-support"))]
        if let Some(control) = &control {
            control.completed.notify_one();
        }
    });
}

struct ReaperOwner(Option<QuarantinedGitProcess>);

async fn wait_for_exit(
    child: &mut Child,
    #[cfg(any(test, feature = "test-support"))] control: Option<&ReaperTestControl>,
) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(control) = control
        && control.wait_mode == ReaperWaitMode::Exhaust
    {
        control.wait_attempts.fetch_add(1, Ordering::SeqCst);
        tokio::task::yield_now().await;
        return false;
    }
    matches!(timeout(REAPER_WAIT_TIMEOUT, child.wait()).await, Ok(Ok(_)))
}

async fn reaper_pause(
    #[cfg(any(test, feature = "test-support"))] control: Option<&ReaperTestControl>,
) {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(control) = control
        && control.wait_mode == ReaperWaitMode::Exhaust
    {
        tokio::task::yield_now().await;
        return;
    }
    sleep(REAPER_RETRY_DELAY).await;
}

impl Drop for ReaperOwner {
    fn drop(&mut self) {
        let Some(mut owner) = self.0.take() else {
            return;
        };
        let registry = Arc::clone(&owner.exit_charge.registry);
        let mut owners = registry
            .quarantined
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if registry.abandoning.load(Ordering::Acquire) {
            owner.terminate();
            let _ = owner.child.try_wait();
            return;
        }
        debug_assert!(owners.len() < GIT_REAPER_CAPACITY);
        owners.push(owner);
    }
}
