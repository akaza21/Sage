use std::{fs::File, path::PathBuf};

use super::{VaultError, VaultResult, file_identity::FileIdentity};

#[cfg(unix)]
pub(crate) mod unix;
#[cfg(unix)]
use unix::delete_if_same;
#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
use windows::delete_if_same;

pub(crate) struct ImportedFile {
    path: PathBuf,
    identity: FileIdentity,
}

impl ImportedFile {
    pub(crate) fn open(path: PathBuf) -> VaultResult<(File, Self)> {
        let file = File::open(&path)?;
        let identity = FileIdentity::of(&file)?;
        Ok((file, Self { path, identity }))
    }

    pub(crate) fn delete(&self) -> VaultResult<()> {
        delete_if_same(&self.path, |file| self.check(file))
    }

    fn check(&self, file: &File) -> VaultResult<()> {
        if FileIdentity::of(file)? == self.identity {
            Ok(())
        } else {
            Err(VaultError::ImportedFileChanged)
        }
    }
}

#[cfg(test)]
mod tests;
