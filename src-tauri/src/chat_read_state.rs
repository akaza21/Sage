use sage_core::error::AppResult;

use crate::{
    project_registry::rail_chat_ids,
    settings_store::{ChatReadMark, ChatReadMarkWrite, SettingsStore},
};
use sage_db::database::Database;

/// Records a read mark. The rail's chats are read first and the project
/// database released before the settings store is locked, so the two locks
/// are never held together.
pub(crate) fn mark_read(
    database: &Database,
    settings: &SettingsStore,
    mark: &ChatReadMark,
) -> AppResult<ChatReadMarkWrite> {
    let retained = rail_chat_ids(&database.connection())?;
    settings.mark_chat_read(mark, &retained)
}

#[cfg(test)]
mod tests;
