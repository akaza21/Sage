use super::shell_classify::shell_command_may_mutate;

#[derive(Debug, PartialEq, Eq)]
pub enum TurnUntrackedEditScope {
    None,
    EditPaths(std::collections::HashSet<String>),
    WorkspaceDiff,
}

pub fn turn_untracked_edit_scope(
    connection: &rusqlite::Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
) -> Result<TurnUntrackedEditScope, sage_acp_store::store::StoreError> {
    let has_structured_diff: bool = connection.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM items d
            WHERE d.project_id=?1 AND d.chat_id=?2 AND d.session_id=?3 AND d.turn_id=?4
              AND d.kind = 'fileChangeDiff'
        )",
        rusqlite::params![project_id, chat_id, session_id, turn_id],
        |row| row.get(0),
    )?;
    let mut statement = connection.prepare(
        "SELECT
            COALESCE(
                json_extract(i.payload_json, '$.payload.category'),
                json_extract(i.payload_json, '$.category'),
                'other'
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.inputSummary'),
                json_extract(i.payload_json, '$.payload.label'),
                json_extract(i.payload_json, '$.payload.presentation.summary'),
                json_extract(i.payload_json, '$.payload.title'),
                json_extract(i.payload_json, '$.inputSummary'),
                json_extract(i.payload_json, '$.label'),
                json_extract(i.payload_json, '$.title'),
                ''
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.label'),
                json_extract(i.payload_json, '$.label'),
                ''
            ),
            COALESCE(
                json_extract(i.payload_json, '$.payload.path'),
                json_extract(i.payload_json, '$.payload.filePath'),
                json_extract(i.payload_json, '$.payload.targetPath'),
                json_extract(i.payload_json, '$.path'),
                ''
            )
         FROM items i
         WHERE i.project_id=?1 AND i.chat_id=?2 AND i.session_id=?3 AND i.turn_id=?4
           AND i.kind IN ('toolCall', 'toolUpdateResult')
           AND COALESCE(i.tool_state, '') NOT IN ('declined', 'cancelled')",
    )?;
    let rows = statement.query_map(
        rusqlite::params![project_id, chat_id, session_id, turn_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    )?;
    let mut edit_paths = std::collections::HashSet::new();
    let mut has_untracked_edit_without_path = false;
    for row in rows {
        let (category, summary, label, raw_path) = row?;
        let label_lower = label.to_ascii_lowercase();
        if label_lower.starts_with("sage-browser:")
            || label_lower.starts_with("mcp__sage-browser__")
            || matches!(
                label_lower.as_str(),
                "websearch" | "web search" | "imageview" | "view image" | "switchmode"
            )
        {
            continue;
        }
        match category.as_str() {
            "read" | "search" | "think" | "fetch" | "switchMode" => {}
            "edit" if has_structured_diff => {}
            "edit" => {
                let normalized = raw_path.trim().replace('\\', "/");
                let normalized = normalized.trim_start_matches("./");
                if !normalized.is_empty() && !normalized.starts_with('/') {
                    edit_paths.insert(normalized.to_owned());
                } else {
                    has_untracked_edit_without_path = true;
                }
            }
            "execute" => {
                if shell_command_may_mutate(&summary) {
                    return Ok(TurnUntrackedEditScope::WorkspaceDiff);
                }
            }
            _ => return Ok(TurnUntrackedEditScope::WorkspaceDiff),
        }
    }
    if has_untracked_edit_without_path {
        Ok(TurnUntrackedEditScope::WorkspaceDiff)
    } else if !edit_paths.is_empty() {
        Ok(TurnUntrackedEditScope::EditPaths(edit_paths))
    } else {
        Ok(TurnUntrackedEditScope::None)
    }
}
