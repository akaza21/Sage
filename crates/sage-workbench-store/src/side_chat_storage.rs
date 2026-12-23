use crate::chat::purge::ChatPurgeStore;
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use rusqlite::{OptionalExtension, params};
use sage_db::database::Database;

pub(crate) fn validate_parent(
    transaction: &rusqlite::Transaction<'_>,
    project: &str,
    parent: &str,
) -> AppResult<()> {
    crate::chat_rows::validate_chat_identifier("Parent Chat ID", parent)?;
    let count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM chats WHERE id IN (SELECT id FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1)",
        [],
        |row| row.get(0),
    ).db()?;
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?2 AND id NOT IN (SELECT id FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1))",
        params![project, parent],
        |row| row.get(0),
    ).db()?;
    let project_has_side: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id IN (SELECT id FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1))",
        [project],
        |row| row.get(0),
    ).db()?;
    if !exists || project_has_side || count >= 8 {
        return Err(AppError::InvalidRequest("Close the existing side chat before opening another; up to eight Projects may own a temporary Chat".into()));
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
        return Err(AppError::InvalidRequest(
            "Side chats are temporary and cannot be persisted".into(),
        ));
    }
    Ok(())
}

pub(crate) fn refuse_parent_removal(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
) -> AppResult<()> {
    let owns_side: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM workbench_tabs WHERE project_id=?1 AND id IN (SELECT id FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1) AND json_extract(metadata_json,'$.parentChatId')=?2)",
        params![project, chat], |row| row.get(0),
    ).db()?;
    if owns_side {
        return Err(AppError::InvalidRequest(
            "Close this Chat's side chat before moving or archiving it".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_layout(
    connection: &rusqlite::Connection,
    layout: &sage_domain::chat::ProjectLayoutRequest,
) -> AppResult<()> {
    let rows = connection.prepare("SELECT id,json_extract(metadata_json,'$.parentChatId') FROM workbench_tabs WHERE project_id=?1 AND id IN (SELECT id FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1) LIMIT 9").db()?
        .query_map([&layout.project_id], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).db()?
        .collect::<Result<Vec<_>,_>>().db()?;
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
        return Err(AppError::InvalidRequest(
            "Close the side chat before removing it or its parent from the layout".into(),
        ));
    }
    Ok(())
}

pub(crate) fn link_side_thread_in(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    main_chat: &str,
) -> AppResult<usize> {
    connection
        .execute(
            "UPDATE workbench_tabs SET metadata_json=json_object('parentChatId',?3)
             WHERE project_id=?1 AND id=?2
               AND EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?3)",
            params![project, chat, main_chat],
        )
        .db()
}

pub(crate) type SideChatRow = (String, String, Option<String>, bool);

pub trait SideChatStore {
    fn purge_side_chats(&self) -> AppResult<()>;

    fn remove_side_chat(&self, project: &str, chat: &str) -> AppResult<()>;

    fn chat_has_live_runtime_epoch(&self, project: &str, chat: &str) -> AppResult<bool>;

    fn list_side_chat_rows(&self) -> AppResult<Vec<SideChatRow>>;

    fn main_chat_of(&self, project: &str, chat: &str) -> AppResult<Option<String>>;

    fn link_side_thread(&self, project: &str, chat: &str, main_chat: &str) -> AppResult<()>;
}

impl SideChatStore for Database {
    fn main_chat_of(&self, project: &str, chat: &str) -> AppResult<Option<String>> {
        let main_chat = self
            .connection()
            .query_row(
                "SELECT json_extract(metadata_json,'$.parentChatId') FROM workbench_tabs
                 WHERE project_id=?1 AND id=?2",
                params![project, chat],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        Ok(main_chat.flatten())
    }

    fn link_side_thread(&self, project: &str, chat: &str, main_chat: &str) -> AppResult<()> {
        link_side_thread_in(&*self.write_connection()?, project, chat, main_chat)?;
        Ok(())
    }

    fn chat_has_live_runtime_epoch(&self, project: &str, chat: &str) -> AppResult<bool> {
        self.connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_runtime_epochs WHERE project_id=?1 AND chat_id=?2 AND state IN ('starting','running','terminating'))",
                params![project, chat],
                |row| row.get(0),
            )
            .db()
    }

    fn list_side_chat_rows(&self) -> AppResult<Vec<SideChatRow>> {
        let connection = self.connection();
        let mut statement = connection
            .prepare("SELECT w.id,w.project_id,json_extract(w.metadata_json,'$.parentChatId'),EXISTS(SELECT 1 FROM turns t WHERE t.project_id=w.project_id AND t.chat_id=w.id AND t.state NOT IN ('completed','cancelled','failed','interrupted','deliveryUnknown')) FROM workbench_tabs w WHERE w.kind='chat' AND json_extract(w.metadata_json,'$.ephemeral')=1 ORDER BY w.id LIMIT 9")
            .db()?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, bool>(3)?,
                ))
            })
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()
    }
    fn purge_side_chats(&self) -> AppResult<()> {
        let rows = self
            .connection()
            .prepare("SELECT project_id,id FROM chats WHERE id IN (SELECT id FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1) ORDER BY id LIMIT 9").db()?
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            }).db()?
            .collect::<Result<Vec<_>, _>>().db()?;
        let mut failure = (rows.len() > 8)
            .then(|| AppError::ResourceLimit("temporary Chat registry exceeds eight".into()));
        for (project, chat) in rows.into_iter().take(8) {
            if let Err(error) = self.remove_side_chat(&project, &chat) {
                tracing::warn!(?error, "temporary Chat purge failed; it will retry later");
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    fn remove_side_chat(&self, project: &str, chat: &str) -> AppResult<()> {
        let exists: bool = self
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?2)",
                params![project, chat],
                |row| row.get(0),
            )
            .db()?;
        if !exists {
            return Ok(());
        }
        self.purge_chat(project, chat, |connection| {
            if is_temporary(connection, chat)? {
                Ok(())
            } else {
                Err(AppError::InvalidRequest("not a temporary Chat".into()))
            }
        })
    }
}
