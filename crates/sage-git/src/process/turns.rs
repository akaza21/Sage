//! On Windows, Git cannot replace `HEAD` or the index while another program has the file open, so
//! a mutation waits for the reads that Sage runs in the same folder, and new reads wait for it.
//! A slow read or mutation holds the others up for [`LONGEST_WAIT`] only.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, PoisonError},
    time::Duration,
};

use tokio::{
    sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock},
    time::timeout,
};

use super::GitProcessPolicy;

const LONGEST_WAIT: Duration = Duration::from_secs(2);

static FOLDERS: LazyLock<Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>> = LazyLock::new(Mutex::default);

pub(super) enum Turn {
    Read(#[expect(dead_code, reason = "held until Git ends")] OwnedRwLockReadGuard<()>),
    Mutation(#[expect(dead_code, reason = "held until Git ends")] OwnedRwLockWriteGuard<()>),
}

pub(super) async fn turn(root: &Path, policy: &GitProcessPolicy) -> Option<Turn> {
    let folder = {
        let mut folders = FOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
        folders.retain(|_, folder| Arc::strong_count(folder) > 1);
        Arc::clone(folders.entry(root.to_owned()).or_default())
    };
    let waited = if policy.mutation && !policy.remote_transport {
        timeout(LONGEST_WAIT, folder.write_owned())
            .await
            .map(Turn::Mutation)
    } else {
        timeout(LONGEST_WAIT, folder.read_owned())
            .await
            .map(Turn::Read)
    };
    waited.ok()
}
