use sage_acp_store::seed_empty_project;
use sage_core::error::AppResult;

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
