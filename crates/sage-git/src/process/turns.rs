//! On Windows, Git cannot replace `HEAD` or the index while another program has the file open, so
//! a mutation waits for the reads that Sage runs in the same folder, and new reads wait for it.
//! A turn ends after [`LONGEST_WAIT`] even if its Git still runs, so a slow one holds the others up
//! once, not at each of their commands.
//!
//! Another program's Git can't wait for Sage, so new reads wait for it: while it holds a lock file, and
//! [`BETWEEN_LOCKS`] longer, because `git switch` lets go of the index before it locks `HEAD`. A lock
//! older than [`LONGEST_WAIT`] is left over, or belongs to a slow command, and is not waited for.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError},
    time::Duration,
};

use tokio::{
    sync::{RwLock, oneshot, watch},
    time::{sleep, timeout},
};

use super::GitProcessPolicy;
use crate::change_stamp::git_dirs;

const LONGEST_WAIT: Duration = Duration::from_secs(2);
const BETWEEN_LOCKS: Duration = Duration::from_millis(50);

static FOLDERS: LazyLock<Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>> = LazyLock::new(Mutex::default);
static LOCK_WAITERS: LazyLock<watch::Sender<usize>> = LazyLock::new(watch::Sender::default);

pub fn subscribe_lock_waiters() -> watch::Receiver<usize> {
    LOCK_WAITERS.subscribe()
}

/// Dropped when Git ends.
pub(super) struct Turn {
    _git_ended: oneshot::Sender<()>,
}

pub(super) async fn turn(root: &Path, args: &[&str], policy: &GitProcessPolicy) -> Option<Turn> {
    let writes_another_folder = policy.mutation && args.first() == Some(&"worktree");
    if policy.remote_transport || writes_another_folder {
        return None;
    }
    let folder = {
        let mut folders = FOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
        folders.retain(|_, folder| Arc::strong_count(folder) > 1);
        Arc::clone(folders.entry(root.to_owned()).or_default())
    };
    if policy.mutation {
        let guard = timeout(LONGEST_WAIT, folder.write_owned()).await.ok()?;
        Some(hold(guard))
    } else {
        let guard = timeout(LONGEST_WAIT, folder.read_owned()).await.ok()?;
        let _ = timeout(LONGEST_WAIT, other_git_ended(root)).await;
        Some(hold(guard))
    }
}

async fn other_git_ended(root: &Path) {
    let Some((git_dir, _)) = git_dirs(root) else {
        return;
    };
    let is_locked = || {
        ["index.lock", "HEAD.lock"].iter().any(|lock| {
            fs::symlink_metadata(git_dir.join(lock))
                .and_then(|lock| lock.modified())
                .is_ok_and(|since| since.elapsed().is_ok_and(|age| age < LONGEST_WAIT))
        })
    };
    let mut was_locked = is_locked();
    if !was_locked {
        return;
    }
    struct WaitGuard;
    impl Drop for WaitGuard {
        fn drop(&mut self) {
            LOCK_WAITERS.send_modify(|count| *count = count.saturating_sub(1));
        }
    }
    LOCK_WAITERS.send_modify(|count| *count += 1);
    let _guard = WaitGuard;
    while was_locked {
        sleep(BETWEEN_LOCKS).await;
        was_locked = is_locked() || {
            sleep(BETWEEN_LOCKS).await;
            is_locked()
        };
    }
}

fn hold(guard: impl Send + 'static) -> Turn {
    let (git_ended, ended) = oneshot::channel();
    tokio::spawn(async move {
        let _ = timeout(LONGEST_WAIT, ended).await;
        drop(guard);
    });
    Turn {
        _git_ended: git_ended,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[tokio::test]
    async fn a_slow_git_holds_up_the_others_only_once() {
        let folder = Path::new("a slow folder");
        let wait_for = async |args: &[&str], policy: &GitProcessPolicy| {
            let started = Instant::now();
            let turn = turn(folder, args, policy).await;
            (turn, started.elapsed())
        };
        let mutation = GitProcessPolicy::mutation(LONGEST_WAIT);
        let read = GitProcessPolicy::read(LONGEST_WAIT);
        let (_slow_stash, _) = wait_for(&["stash"], &mutation).await;
        let (_, worktree) = wait_for(&["worktree"], &mutation).await;
        let (_, first) = wait_for(&["diff"], &read).await;
        let (_, second) = wait_for(&["diff"], &read).await;
        assert!(first > LONGEST_WAIT / 2, "{first:?}");
        assert!(worktree.max(second) < LONGEST_WAIT / 2, "{second:?}");
    }
}
