use std::path::Path;

use sage_core::error::{AppError, AppResult};
use sage_db::{
    database::{Database, DatabaseOptions},
    physical_storage::StorageLimits,
};

pub(crate) fn open_database(path: &Path) -> AppResult<Database> {
    let (connection, live_path_anchor) = crate::migration::open_or_migrate(path)?.into_parts();
    crate::store::workspace_settle::invalidate_active(&connection)
        .map_err(|_| AppError::InvalidRequest("workspace summary recovery failed".into()))?;
    Database::open(
        path,
        connection,
        live_path_anchor,
        DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(250),
            storage_limits: StorageLimits::production(),
        },
    )
}
