use rusqlite::{Row, params};
use sage_db::database::Database;

use super::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub chat_id: String,
    pub chat_title: String,
    pub binding_id: String,
    pub edited_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedEdit {
    pub edited_at: i64,
    pub old_text: String,
    pub new_text: String,
}

macro_rules! completed_edits {
    () => {
        " FROM acp_file_change_snapshots f
          JOIN items i ON i.id=f.item_id AND i.lifecycle='completed'
          JOIN agent_sessions s ON s.id=f.session_id
          LEFT JOIN delegated_subthreads d
            ON d.project_id=f.project_id AND d.child_chat_id=f.chat_id
          JOIN chats c ON c.id=COALESCE(d.root_chat_id, f.chat_id)
          WHERE f.project_id=?1 AND f.root_id=?2 AND "
    };
}

pub fn last_edit_of_each_file(
    database: &Database,
    project: &str,
    root: &str,
    limit: usize,
) -> Result<Vec<(String, FileEdit)>, StoreError> {
    let connection = database.read_connection();
    let mut statement = connection.prepare(concat!(
        "SELECT c.id, c.title, s.binding_id, MAX(i.updated_at) AS edited_at, f.relative_path",
        completed_edits!(),
        super::turn_undo::visible_turn!("f.session_id", "f.turn_id"),
        " GROUP BY f.relative_path ORDER BY edited_at DESC LIMIT ?3"
    ))?;
    let edits = statement.query_map(params![project, root, limit as i64], |row| {
        Ok((row.get(4)?, read_edit(row)?))
    })?;
    edits.collect::<Result<_, _>>().map_err(StoreError::from)
}

fn read_edit(row: &Row) -> rusqlite::Result<FileEdit> {
    Ok(FileEdit {
        chat_id: row.get(0)?,
        chat_title: row.get(1)?,
        binding_id: row.get(2)?,
        edited_at: row.get(3)?,
    })
}

pub fn file_edits(
    database: &Database,
    project: &str,
    root: &str,
    path: &str,
    limit: usize,
) -> Result<Vec<FileEdit>, StoreError> {
    let connection = database.read_connection();
    let mut statement = connection.prepare(concat!(
        "SELECT c.id, c.title, s.binding_id, MAX(i.updated_at) AS edited_at",
        completed_edits!(),
        "f.relative_path=?3 AND ",
        super::turn_undo::visible_turn!("f.session_id", "f.turn_id"),
        " GROUP BY c.id ORDER BY edited_at DESC, c.id LIMIT ?4"
    ))?;
    let edits = statement.query_map(params![project, root, path, limit as i64], |row| {
        Ok(FileEdit {
            chat_id: row.get(0)?,
            chat_title: row.get(1)?,
            binding_id: row.get(2)?,
            edited_at: row.get(3)?,
        })
    })?;
    edits.collect::<Result<_, _>>().map_err(StoreError::from)
}

pub fn chat_file_edits(
    database: &Database,
    project: &str,
    root: &str,
    path: &str,
    chat: &str,
    turn: Option<&str>,
) -> Result<Vec<SavedEdit>, StoreError> {
    let connection = database.read_connection();
    let mut statement = connection.prepare(concat!(
        "SELECT i.updated_at, f.old_blob, f.new_blob, MAX(f.snapshot_revision)",
        completed_edits!(),
        "f.relative_path=?3 AND f.chat_id=?4 AND (?5 IS NULL OR f.turn_id=?5) AND ",
        super::turn_undo::visible_turn!("f.session_id", "f.turn_id"),
        " GROUP BY f.item_id ORDER BY i.created_at, i.ordinal"
    ))?;
    let mut rows = statement.query(params![project, root, path, chat, turn])?;
    let mut edits: Vec<SavedEdit> = Vec::new();
    while let Some(row) = rows.next()? {
        let text = |column| -> rusqlite::Result<String> {
            Ok(String::from_utf8_lossy(row.get_ref(column)?.as_bytes()?).into_owned())
        };
        let (old_text, new_text) = (text(1)?, text(2)?);
        match edits.last_mut() {
            Some(last) if last.new_text == old_text => last.new_text = new_text,
            _ => edits.push(SavedEdit {
                edited_at: row.get(0)?,
                old_text,
                new_text,
            }),
        }
    }
    Ok(edits)
}
