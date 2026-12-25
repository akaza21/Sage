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
        let _ = sage_workbench_store::reconcile_image_artifacts(&database, root);
    }
    Ok(database)
}
