use std::ops::Range;

use rusqlite::{Row, params};
use sage_db::database::Database;

use super::StoreError;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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
    let edits = statement.query_map(params![project, root, path, limit as i64], read_edit)?;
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
        let edited_at = row.get(0)?;
        match edits.last_mut() {
            Some(last) if last.new_text == old_text => last.new_text = new_text,
            _ => edits.push(SavedEdit {
                edited_at,
                old_text,
                new_text,
            }),
        }
    }
    Ok(edits)
}

#[derive(Debug, Default)]
pub struct EditedFileTexts {
    pub root_id: String,
    pub relative_path: String,
    pub is_created: bool,
    pub is_deleted: bool,
    pub edits: Vec<SavedEdit>,
    is_whole: bool,
}

impl EditedFileTexts {
    fn add(&mut self, edited_at: i64, mut old_text: String, new_text: String) {
        let holds = |edit: &&mut SavedEdit| {
            edit.new_text == old_text
                || !old_text.is_empty() && edit.new_text.matches(&old_text).count() == 1
        };
        let mut holders = self.edits.iter_mut().filter(holds);
        if let (Some(edit), None) = (holders.next(), holders.next()) {
            edit.new_text = edit.new_text.replacen(&old_text, &new_text, 1);
            return;
        }
        self.edits.retain(|edit| {
            let Some(place) = place_of_lines(&old_text, &edit.new_text) else {
                return true;
            };
            old_text.replace_range(place, &edit.old_text);
            false
        });
        self.edits.push(SavedEdit {
            edited_at,
            old_text,
            new_text,
        });
    }
}

fn place_of_lines(text: &str, lines: &str) -> Option<Range<usize>> {
    let mut places = text
        .match_indices(lines)
        .filter(|_| !lines.trim().is_empty());
    let (Some((start, _)), None) = (places.next(), places.next()) else {
        return None;
    };
    let end = start + lines.len();
    let starts_line = start == 0 || text[..start].ends_with('\n');
    let ends_line = end == text.len() || lines.ends_with('\n') || text[end..].starts_with('\n');
    (starts_line && ends_line).then_some(start..end)
}

/// The files whose edits by the chat are all saved, with edits of the same text joined.
pub fn edited_files_of_chat(
    database: &Database,
    project: &str,
    chat: &str,
) -> Result<Vec<EditedFileTexts>, StoreError> {
    let connection = database.read_connection();
    let mut statement = connection.prepare(concat!(
        "SELECT json_extract(i.payload_json,'$.payload.resource.resource.rootId') AS root,
           json_extract(i.payload_json,'$.payload.resource.resource.relativePath') AS path,
           json_extract(i.payload_json,'$.payload.operation'), i.updated_at, f.old_blob, f.new_blob
         FROM items i LEFT JOIN acp_file_change_snapshots f ON f.item_id=i.id
           AND f.snapshot_revision=(SELECT MAX(s.snapshot_revision)
             FROM acp_file_change_snapshots s WHERE s.item_id=i.id)
         WHERE i.project_id=?1 AND i.chat_id=?2 AND i.kind='fileChangeDiff'
           AND i.lifecycle='completed'
           AND (i.tool_state IS NULL OR i.tool_state IN ('completed','cancelled'))
           AND root IS NOT NULL AND path IS NOT NULL AND ",
        super::turn_undo::visible_turn!("i.session_id", "i.turn_id"),
        " ORDER BY root, path, i.created_at, i.ordinal"
    ))?;
    let mut rows = statement.query([project, chat])?;
    let mut files: Vec<EditedFileTexts> = Vec::new();
    while let Some(row) = rows.next()? {
        let (root_id, relative_path): (String, String) = (row.get(0)?, row.get(1)?);
        let operation: Option<String> = row.get(2)?;
        let is_same = |file: &EditedFileTexts| {
            (&root_id, &relative_path) == (&file.root_id, &file.relative_path)
        };
        if !files.last().is_some_and(is_same) {
            files.push(EditedFileTexts {
                root_id,
                relative_path,
                is_created: operation.as_deref() == Some("created"),
                is_whole: true,
                ..EditedFileTexts::default()
            });
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        file.is_deleted = operation.as_deref() == Some("deleted");
        let texts: (Option<Vec<u8>>, Option<Vec<u8>>) = (row.get(4)?, row.get(5)?);
        let (Some(old), Some(new)) = texts else {
            file.is_whole = false;
            continue;
        };
        let text = |blob: Vec<u8>| String::from_utf8_lossy(&blob).replace("\r\n", "\n");
        file.add(row.get(3)?, text(old), text(new));
    }
    files.retain(|file| file.is_whole);
    Ok(files)
}
