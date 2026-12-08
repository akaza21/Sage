use std::path::Path;

use rusqlite::Transaction;
use sage_acp_protocol::{
    contract::SageAgentSessionId,
    session_config::{ConfigMutation, SessionConfig},
};
use sage_core::error::{AppError, AppResult};
use sage_db::{
    database::{Database, DatabaseOptions, PinnedReader},
    error::SqliteResultExt,
};

pub use crate::store::{session_head::EndedHead, turn_undo::ThreadRewind};
use crate::{RepositoryPause, SessionMutation, StoreError};
pub use sage_acp_protocol::session_control::ConversationTarget;

pub struct SnapshotPin(pub(crate) PinnedReader);

fn with_write_tx<T>(
    database: &Database,
    f: impl FnOnce(&Transaction<'_>) -> AppResult<T>,
) -> AppResult<T> {
    let mut connection = database.write_connection()?;
    let tx = connection.transaction().db()?;
    let out = f(&tx)?;
    tx.commit().db()?;
    Ok(out)
}

pub fn open_migrated_database(path: &Path, options: DatabaseOptions) -> AppResult<Database> {
    let (connection, anchor) = crate::open_or_migrate(path)?.into_parts();
    crate::invalidate_active(&connection)
        .map_err(|_| AppError::InvalidRequest("workspace summary recovery failed".into()))?;
    Database::open(path, connection, anchor, options)
}

pub fn pin_snapshot(database: &Database) -> AppResult<Option<SnapshotPin>> {
    Ok(database.pinned_reader()?.map(SnapshotPin))
}

pub fn is_temporary(database: &Database, chat_id: &str) -> AppResult<bool> {
    crate::is_temporary(&database.connection(), chat_id).db()
}

pub fn ended_head(
    database: &Database,
    project: &str,
    chat: &str,
) -> Result<Option<EndedHead>, StoreError> {
    crate::ended_head(&database.connection(), project, chat)
}

pub fn unstarted_continuation(
    database: &Database,
    project: &str,
    chat: &str,
    earlier: &str,
) -> Result<Option<SessionMutation>, StoreError> {
    crate::unstarted_continuation(&database.connection(), project, chat, earlier)
}

pub fn project_pause(
    database: &Database,
    project_id: &str,
) -> Result<Option<RepositoryPause>, StoreError> {
    Ok(crate::project_pause(&database.connection(), project_id)?)
}

pub fn store_session_config_choice(
    database: &Database,
    session: &SageAgentSessionId,
    choice: &ConfigMutation,
    now_millis: i64,
    require_next_send: bool,
) -> AppResult<Option<bool>> {
    with_write_tx(database, |tx| {
        if require_next_send && !crate::runs_next_send(tx, session).db()? {
            return Ok(None);
        }
        crate::clear_session_config_notice(tx, session, choice).db()?;
        Ok(Some(
            crate::record_session_config_choice(tx, session, choice, now_millis).db()?,
        ))
    })
}

pub fn remember_start_session_config_choice(
    database: &Database,
    session: &SageAgentSessionId,
    choice: &ConfigMutation,
    shown: Option<&SessionConfig>,
    now_millis: i64,
) -> AppResult<bool> {
    with_write_tx(database, |tx| {
        if crate::session_config::choices::get_in(tx, session, choice)
            .db()?
            .is_some()
        {
            return Ok(true);
        }
        let written = crate::record_session_config_choice(tx, session, choice, now_millis).db()?;
        if written && let Some(shown) = shown {
            crate::session_config::choices::write_snapshot(tx, session, shown, now_millis, false)
                .db()?;
        }
        Ok(written)
    })
}

pub fn load_session_config_choices(
    database: &Database,
    session: &SageAgentSessionId,
) -> AppResult<Vec<ConfigMutation>> {
    crate::load_session_config_choices(&database.connection(), session).db()
}

pub fn rewind_target(
    database: &Database,
    project: &str,
    chat: &str,
    session: &str,
    turn: &str,
) -> Result<ConversationTarget, StoreError> {
    crate::rewind_target(&database.connection(), project, chat, session, turn)
}

pub fn pending_thread_rewind(
    database: &Database,
    session: &str,
) -> Result<Option<ThreadRewind>, StoreError> {
    crate::pending_thread_rewind(&database.connection(), session)
}
