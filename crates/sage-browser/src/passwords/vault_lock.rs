use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

pub(crate) struct VaultLock(File);

pub(crate) struct VaultLockGuard<'a>(&'a File);

impl VaultLock {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map(Self)
    }

    pub(crate) fn acquire(&self) -> io::Result<VaultLockGuard<'_>> {
        self.0.lock()?;
        Ok(VaultLockGuard(&self.0))
    }
}

impl Drop for VaultLockGuard<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
