use std::fs::File;

use sage_core::error::{AppError, AppResult};

use sage_workspace::{RootIdentity, Workspace};

pub(crate) struct HeldParent;

fn unavailable() -> AppError {
    AppError::Unsupported("safe editor saves are unavailable on this platform".into())
}

impl HeldParent {
    pub(crate) fn open(_workspace: &Workspace, _parent: &str) -> AppResult<Self> {
        Err(unavailable())
    }

    pub(crate) fn identity(&self) -> AppResult<RootIdentity> {
        Err(unavailable())
    }

    pub(crate) fn open_file(&self, _name: &str) -> AppResult<File> {
        Err(unavailable())
    }

    pub(super) fn create_new(&self, _name: &str) -> AppResult<File> {
        Err(unavailable())
    }

    pub(crate) fn replace(&self, _temp: &str, _target: &str) -> AppResult<()> {
        Err(unavailable())
    }

    pub(super) fn create_new_document(&self, _name: &str) -> AppResult<File> {
        Err(unavailable())
    }

    pub(crate) fn rename_new(&self, _temp: &str, _target: &str) -> AppResult<bool> {
        Err(unavailable())
    }

    pub(crate) fn create_folder(&self, _name: &str) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    pub(crate) fn remove_folder(&self, _name: &str) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    pub(crate) fn remove(&self, _name: &str) -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }

    pub(crate) fn sync(&self) -> AppResult<()> {
        Err(unavailable())
    }
}
