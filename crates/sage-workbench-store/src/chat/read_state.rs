use sage_core::error::AppResult;

use crate::{
    project_registry::rail_chat_ids,
    settings_store::{ChatReadMark, ChatReadMarkWrite, SettingsStore},
};
use sage_db::database::Database;

pub fn mark_read(
    database: &Database,
    settings: &SettingsStore,
    mark: &ChatReadMark,
) -> AppResult<ChatReadMarkWrite> {
    let retained = rail_chat_ids(&database.connection())?;
    settings.mark_chat_read(mark, &retained)
}

#[cfg(test)]
mod tests;
