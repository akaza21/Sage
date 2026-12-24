use rusqlite::params;
use sage_db::database::Database;

use super::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEdit {
    pub chat_id: String,
    pub chat_title: String,
    pub binding_id: String,
    pub edited_at: i64,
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
        "SELECT c.id, c.title, s.binding_id, MAX(i.updated_at) AS edited_at
         FROM acp_file_change_snapshots f
         JOIN items i ON i.id=f.item_id AND i.lifecycle='completed'
         JOIN agent_sessions s ON s.id=f.session_id
         LEFT JOIN delegated_subthreads d
           ON d.project_id=f.project_id AND d.child_chat_id=f.chat_id
         JOIN chats c ON c.id=COALESCE(d.root_chat_id, f.chat_id)
         WHERE f.project_id=?1 AND f.root_id=?2 AND f.relative_path=?3 AND ",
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
