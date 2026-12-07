use std::path::Path;

use sage_acp_store::{
    active_project_in as store_active_project_in, insert_root as store_insert_root,
    seed_empty_project as store_seed_empty_project,
};
use sage_core::error::AppResult;

pub(crate) fn insert_root(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    root_id: &str,
    canonical: &Path,
    ordinal: i64,
) -> AppResult<()> {
    store_insert_root(transaction, project_id, root_id, canonical, ordinal)
}

pub(crate) fn seed_project(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    tab_id: &str,
    root_id: Option<&str>,
    now: i64,
) -> AppResult<()> {
    seed_empty_project(transaction, project_id, root_id, now)?;
    crate::chat::lifecycle::create::insert_chat_with_identity(
        transaction,
        project_id,
        false,
        None,
        Some(tab_id),
    )?;
    Ok(())
}

pub(crate) fn seed_empty_project(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    root_id: Option<&str>,
    now: i64,
) -> AppResult<()> {
    store_seed_empty_project(transaction, project_id, root_id, now)
}

pub(super) fn active_project_in(
    transaction: &rusqlite::Transaction<'_>,
) -> AppResult<Option<String>> {
    store_active_project_in(transaction)
}

#[cfg(test)]
mod tests;
