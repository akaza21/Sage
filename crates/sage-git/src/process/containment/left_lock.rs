use std::path::Path;

use sage_process::process_tree::ProcessTree;

#[cfg(unix)]
pub(super) struct LeftLock;

#[cfg(unix)]
impl LeftLock {
    pub(super) async fn before_stopping(tree: &ProcessTree, _root: &Path) -> Self {
        const GIT_REMOVES_ITS_LOCKS: std::time::Duration = std::time::Duration::from_secs(1);
        tree.end_on_request(GIT_REMOVES_ITS_LOCKS).await;
        Self
    }

    pub(super) fn remove(self) {}
}

#[cfg(windows)]
pub(super) struct LeftLock(Option<(std::path::PathBuf, sage_workspace::RootIdentity)>);

#[cfg(windows)]
impl LeftLock {
    pub(super) async fn before_stopping(tree: &ProcessTree, root: &Path) -> Self {
        Self(
            crate::process::repository_config::index_lock(root).and_then(|path| {
                let lock = open(&path)?;
                tree.has_open(&lock).then_some(())?;
                Some((path, sage_workspace::root_identity_file(&lock).ok()?))
            }),
        )
    }

    pub(super) fn remove(self) {
        if let Some((path, ours)) = self.0
            && open(&path)
                .and_then(|lock| sage_workspace::root_identity_file(&lock).ok())
                .is_some_and(|found| found == ours)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(windows)]
fn open(path: &Path) -> Option<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;

    std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(path)
        .ok()
}
