//! A uniquely named scratch directory removed when the guard drops.
use std::{
    ffi::OsStr,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
static PARENT: LazyLock<PathBuf> = LazyLock::new(|| {
    let parent = std::env::temp_dir().join("sage-tests");
    remove_older_than(&parent, Duration::from_secs(7200));
    parent
});

/// Windows keeps a folder while a killed test, or a window that outlives the
/// guard, has a file open in it, so a later run removes what is left.
fn remove_older_than(parent: &Path, age: Duration) {
    for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let modified = entry.metadata().and_then(|metadata| metadata.modified());
        if modified.is_ok_and(|at| at.elapsed().is_ok_and(|elapsed| elapsed >= age)) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Removal is best effort: a handle a failed test still holds must not turn
/// its failure into a panic during unwinding.
#[derive(Debug)]
pub struct TestTempDir(PathBuf);

impl TestTempDir {
    /// Creates `<temp>/sage-tests/<prefix>-<unique>`.
    pub fn new(prefix: &str) -> Self {
        let directory = Self::unique(prefix);
        std::fs::create_dir_all(&directory.0).expect("create test temp directory");
        directory
    }

    pub fn new_canonical(prefix: &str) -> Self {
        let mut directory = Self::new(prefix);
        directory.0 = directory
            .0
            .canonicalize()
            .expect("canonicalize test temp directory");
        directory
    }

    pub fn new_in(parent: &Path, prefix: &str) -> Self {
        let directory = Self::unique_in(parent, prefix);
        std::fs::create_dir_all(&directory.0).expect("create test temp directory");
        directory
    }

    /// Reserves `<temp>/sage-tests/<prefix>-<unique>` without creating it, for
    /// code under test that must create the directory itself.
    pub fn unique(prefix: &str) -> Self {
        Self::unique_in(&PARENT, prefix)
    }

    /// Reserves `<parent>/<prefix>-<unique>` without creating it.
    pub fn unique_in(parent: &Path, prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(parent.join(format!(
            "{prefix}-{}-{nanos:x}-{sequence}",
            std::process::id()
        )))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn remove(self) -> std::io::Result<()> {
        std::fs::remove_dir_all(&self.0)
    }
}

impl Deref for TestTempDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TestTempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for TestTempDir {
    fn as_ref(&self) -> &OsStr {
        self.0.as_os_str()
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::TestTempDir;
    use std::time::Duration;

    #[test]
    fn creates_a_fresh_directory_and_removes_it_with_its_contents_on_drop() {
        let first = TestTempDir::new("sage-test-support");
        let second = TestTempDir::new("sage-test-support");
        assert_ne!(first.path(), second.path());
        assert!(first.is_dir());
        std::fs::create_dir(first.join("nested")).unwrap();
        std::fs::write(first.join("nested").join("file.txt"), b"x").unwrap();
        let path = first.path().to_path_buf();
        drop(first);
        assert!(!path.exists());
    }

    #[test]
    fn a_folder_an_earlier_run_left_is_removed_and_a_new_one_stays() {
        let parent = TestTempDir::new("sage-test-support-sweep");
        let left = parent.join("left");
        std::fs::create_dir(&left).unwrap();
        super::remove_older_than(&parent, Duration::from_secs(7200));
        assert!(left.exists());
        super::remove_older_than(&parent, Duration::ZERO);
        assert!(!left.exists());
    }
}
