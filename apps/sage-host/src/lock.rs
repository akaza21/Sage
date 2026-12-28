//! Fail-closed single-instance profile lock (`<profile_dir>/sage-instance.lock`),
//! shared with the Sage desktop app so daemon and desktop never open the same
//! SQLite databases concurrently.
//!
//! Refuses symlinks and fails closed on `ENOLCK` / `EOPNOTSUPP` / any OS lock error
//! (never falls back to a noop lock on network filesystems).

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("Sage desktop app or another sage-host daemon is already running for this profile")]
    AlreadyRunning,
    #[error("refusing symlinked lock path")]
    SymlinkRefused,
    #[error("single-instance lock failed closed: {0}")]
    Unavailable(#[from] std::io::Error),
}

pub struct DaemonLock {
    lock_file: Option<File>,
    lock_path: PathBuf,
}

impl DaemonLock {
    pub fn acquire(profile_dir: &Path) -> Result<Self, LockError> {
        create_private_dir(profile_dir)?;
        if fs::symlink_metadata(profile_dir)?.file_type().is_symlink() {
            return Err(LockError::SymlinkRefused);
        }
        let run_dir = profile_dir.join("run");
        create_private_dir(&run_dir)?;
        if fs::symlink_metadata(&run_dir)?.file_type().is_symlink() {
            return Err(LockError::SymlinkRefused);
        }

        let lock_path = profile_dir.join("sage-instance.lock");
        if fs::symlink_metadata(&lock_path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(LockError::SymlinkRefused);
        }

        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let mut file = options.open(&lock_path)?;
        if !file.metadata()?.is_file() {
            return Err(LockError::SymlinkRefused);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }

        match file.try_lock() {
            Ok(()) => {
                let _ = file.set_len(0);
                let _ = writeln!(file, "{}", std::process::id());
                let _ = file.flush();
                Ok(Self {
                    lock_file: Some(file),
                    lock_path,
                })
            }
            Err(TryLockError::WouldBlock) => Err(LockError::AlreadyRunning),
            Err(TryLockError::Error(err)) => Err(LockError::Unavailable(err)),
        }
    }

    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }
}

pub fn is_held(profile_dir: &Path) -> bool {
    File::open(profile_dir.join("sage-instance.lock"))
        .is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

impl Drop for DaemonLock {
    fn drop(&mut self) {
        if let Some(file) = self.lock_file.take() {
            let _ = file.unlock();
        }
    }
}

pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}
