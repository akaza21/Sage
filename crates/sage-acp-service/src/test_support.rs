use std::{future::Future, path::Path};

use sage_core::error::AppResult;
use sage_db::database::Database;

#[cfg(test)]
pub mod rewind_history;
pub mod runtime;
mod seed;
#[cfg(test)]
pub mod turn_undo_fixture;
pub use seed::{Bootstrap, BootstrapProject, ChatCreateStore, ProjectCreateStore, WorkbenchStore};

pub fn block_on<F: Future>(future: F) -> F::Output {
    sage_core::rt::block_on(future)
}

pub fn open_database(path: &Path) -> AppResult<Database> {
    let database = sage_acp_store::test_database::open_database(path)?;
    if let Ok(root) = database.image_artifact_root() {
        let _ = sage_workbench_store::image_artifacts::reconcile_image_artifacts(
            &database.connection(),
            root,
        );
    }
    Ok(database)
}

#[cfg(all(test, windows, feature = "fixture", debug_assertions))]
pub(crate) struct BrowserDocumentFixture;

#[cfg(all(test, windows, feature = "fixture", debug_assertions))]
impl BrowserDocumentFixture {
    pub(crate) fn settled_tab(&self, label: &str) -> Result<(String, u64), String> {
        (label == "browser-1")
            .then(|| ("https://example.com/".to_owned(), 2))
            .ok_or_else(|| "browser tab unavailable".to_owned())
    }

    pub(crate) fn late_metadata(&self) {}
}
