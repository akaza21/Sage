//! What Git would use in a repository when the person runs it: their system
//! and global settings, included files, the repository and the worktree.

use std::path::Path;

use sage_core::error::{AppError, AppResult};

use super::repository_config::{AdmittedRepository, admit};

pub(crate) struct PersonsConfig(String);

impl PersonsConfig {
    pub(crate) async fn read(root: &Path) -> AppResult<Self> {
        let repository = admit(root, None).await?;
        let config = match &repository {
            Some(repository) => Self::read_admitted(root, repository).await,
            None => None,
        };
        config.ok_or_else(|| {
            AppError::InvalidRequest(
                "Sage could not read your Git settings. Check them with “git config --list”."
                    .into(),
            )
        })
    }

    pub(super) async fn read_admitted(
        root: &Path,
        repository: &AdmittedRepository,
    ) -> Option<Self> {
        let listing = super::read_host_config(&["--includes"], Some((root, repository))).await;
        Some(Self(String::from_utf8_lossy(&listing.ok()?).into_owned()))
    }

    /// `key` is written as Git lists it. A key without a value means `true`.
    pub(crate) fn value(&self, key: &str) -> Option<&str> {
        self.0
            .rsplit('\0')
            .map(|record| record.split_once('\n').unwrap_or((record, "true")))
            .find(|(listed, _)| *listed == key)
            .map(|(_, value)| value)
    }
}
