use std::path::Path;

use sage_core::error::AppResult;
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};

use crate::side_chat_storage::SideChatStore;

pub(crate) fn open_database(path: &Path) -> AppResult<Database> {
    let (connection, live_path_anchor) =
        sage_acp_store::migration::open_or_migrate(path)?.into_parts();
    let database = Database::open(
        path,
        connection,
        live_path_anchor,
        DatabaseOptions {
            reader_busy_timeout: crate::chat::search::READER_BUSY_TIMEOUT,
            storage_limits: StorageLimits::production(),
        },
    )?;
    let _ = database.purge_side_chats();
    crate::private_chat::cleanup_empty(&database);
    Ok(database)
}
