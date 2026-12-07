//! A uniquely named scratch directory removed when the guard drops.
use std::{
    ffi::OsStr,
    ops::Deref,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Removal is best effort: a handle a failed test still holds must not turn
/// its failure into a panic during unwinding.
#[derive(Debug)]
pub struct TestTempDir(PathBuf);

impl TestTempDir {
    /// Creates `<temp>/<prefix>-<unique>`.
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

    /// Reserves `<temp>/<prefix>-<unique>` without creating it, for code under
    /// test that must create the directory itself.
    pub fn unique(prefix: &str) -> Self {
        Self::unique_in(&std::env::temp_dir(), prefix)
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
    fn a_reserved_directory_is_not_created_but_is_still_cleaned_up() {
        let reserved = TestTempDir::unique("sage-test-support-reserved");
        assert!(!reserved.exists());
        std::fs::create_dir_all(reserved.join("made-by-the-test")).unwrap();
        let path = reserved.path().to_path_buf();
        drop(reserved);
        assert!(!path.exists());
    }

    #[test]
    fn canonical_and_nested_directories_exist_until_removed_or_dropped() {
        let parent = TestTempDir::new_canonical("sage-test-support-canonical");
        assert!(parent.is_dir());
        assert_eq!(parent.path(), parent.canonicalize().unwrap());

        let child = TestTempDir::new_in(parent.path(), "nested");
        assert!(child.is_dir());
        assert!(child.starts_with(parent.path()));
        let child_path = child.path().to_path_buf();
        child.remove().unwrap();
        assert!(!child_path.exists());

        let parent_path = parent.path().to_path_buf();
        drop(parent);
        assert!(!parent_path.exists());
    }
}
