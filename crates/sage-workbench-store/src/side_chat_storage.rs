use crate::chat::purge::purge_chats;
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::error::SqliteResultExt;
use sage_db::query::Query;

use rusqlite::params;
use sage_db::database::Database;

pub(crate) fn validate_parent(
    transaction: &rusqlite::Transaction<'_>,
    project: &str,
    parent: &str,
) -> AppResult<()> {
    crate::chat_rows::validate_chat_identifier("Parent Chat ID", parent)?;
    let count: i64 = transaction.value(
        "SELECT COUNT(*) FROM chats WHERE id IN (SELECT id FROM workbench_tabs
            WHERE json_extract(metadata_json,'$.ephemeral')=1)",
        [],
    )?;
    let exists: bool = transaction.value(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?2 AND id
            NOT IN (SELECT id FROM workbench_tabs
            WHERE json_extract(metadata_json,'$.ephemeral')=1))",
        params![project, parent],
    )?;
    let project_has_side: bool = transaction.value(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id IN (SELECT id
            FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1))",
        [project],
    )?;
    if !exists || project_has_side || count >= 8 {
        return refuse(
            "Close the existing side chat before opening another; up to eight Projects may own a temporary Chat",
        );
    }
    Ok(())
}

pub(crate) fn is_temporary(connection: &rusqlite::Connection, chat_id: &str) -> AppResult<bool> {
    sage_acp_store::is_temporary(connection, chat_id).db()
}

pub(crate) fn refuse_persistence(
    connection: &rusqlite::Connection,
    chat_id: &str,
) -> AppResult<()> {
    if is_temporary(connection, chat_id)? {
        return refuse("Side chats are temporary and cannot be persisted");
    }
    Ok(())
}

pub(crate) fn refuse_parent_removal(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
) -> AppResult<()> {
    let owns_side: bool = connection.value(
        "SELECT EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id IN (SELECT id
            FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1)
            AND json_extract(metadata_json,'$.parentChatId')=?2)",
        params![project, chat],
    )?;
    if owns_side {
        return refuse("Close this Chat's side chat before moving or archiving it");
    }
    Ok(())
}

pub(crate) fn validate_layout(
    connection: &rusqlite::Connection,
    layout: &sage_domain::chat::ProjectLayoutRequest,
) -> AppResult<()> {
    let rows = connection.rows(
        "SELECT id,json_extract(metadata_json,'$.parentChatId') FROM workbench_tabs
            WHERE project_id=?1 AND id IN (SELECT id FROM workbench_tabs
            WHERE json_extract(metadata_json,'$.ephemeral')=1) LIMIT 9",
        [&layout.project_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    if rows.len() > 8
        || rows.iter().any(|(side, parent)| {
            [side, parent].iter().any(|id| {
                !layout
                    .tabs
                    .iter()
                    .any(|tab| tab.kind == "chat" && &tab.id == *id)
            })
        })
    {
        return refuse("Close the side chat before removing it or its parent from the layout");
    }
    Ok(())
}

pub(crate) fn link_side_thread_in(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    main_chat: &str,
) -> AppResult<usize> {
    connection.run(
        "UPDATE workbench_tabs SET metadata_json=json_object('parentChatId',?3)
             WHERE project_id=?1 AND id=?2
               AND EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?3)",
        params![project, chat, main_chat],
    )
}

pub fn main_chat_of(database: &Database, project: &str, chat: &str) -> AppResult<Option<String>> {
    let main_chat = database.connection().maybe(
        "SELECT json_extract(metadata_json,'$.parentChatId') FROM workbench_tabs
             WHERE project_id=?1 AND id=?2",
        params![project, chat],
        |row| row.get(0),
    )?;
    Ok(main_chat.flatten())
}

pub fn purge_side_chats(database: &Database) -> AppResult<()> {
    let rows = database.connection().rows(
        "SELECT project_id,id FROM chats WHERE id IN (SELECT id FROM workbench_tabs
        WHERE json_extract(metadata_json,'$.ephemeral')=1) ORDER BY id LIMIT 9",
        [],
        |row| <(String, String)>::try_from(row),
    )?;
    let mut failure = (rows.len() > 8)
        .then(|| AppError::ResourceLimit("temporary Chat registry exceeds eight".into()));
    for (project, chat) in rows.into_iter().take(8) {
        if let Err(error) = remove_side_chat(database, &project, &chat) {
            tracing::warn!(?error, "temporary Chat purge failed; it will retry later");
            failure.get_or_insert(error);
        }
    }
    failure.map_or(Ok(()), Err)
}

pub(crate) fn remove_side_chat(database: &Database, project: &str, chat: &str) -> AppResult<()> {
    let exists: bool = database.connection().value(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?2)",
        params![project, chat],
    )?;
    if !exists {
        return Ok(());
    }
    purge_chats(database, project, &[chat], |connection| {
        if is_temporary(connection, chat)? {
            Ok(())
        } else {
            refuse("not a temporary Chat")
        }
    })
}
