//! On Windows, Git cannot replace `HEAD` or the index while another program has the file open, so
//! a mutation waits for the reads that Sage runs in the same folder, and new reads wait for it.
//! A turn ends after [`LONGEST_WAIT`] even if its Git still runs, so a slow one holds the others up
//! once, not at each of their commands.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError},
    time::Duration,
};

use tokio::{
    sync::{RwLock, oneshot},
    time::timeout,
};

use super::GitProcessPolicy;

const LONGEST_WAIT: Duration = Duration::from_secs(2);

static FOLDERS: LazyLock<Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>> = LazyLock::new(Mutex::default);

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
        Some(hold(guard))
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
