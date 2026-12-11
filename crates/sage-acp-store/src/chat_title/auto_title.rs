use rusqlite::{Transaction, params};
use sage_acp_core::{ChatTitleSource, prompt_title};

pub fn auto_title_first_prompt_in(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    prompt: &str,
    now: i64,
) -> rusqlite::Result<()> {
    let eligible: bool = transaction.query_row(
        concat!(
            "SELECT EXISTS(SELECT 1 FROM chats c
             WHERE c.project_id=?1 AND c.id=?2 AND c.title_source=?3
             AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.project_id=?1 AND t.chat_id=?2 AND ",
            crate::store::turn_undo::visible_turn!("t.session_id", "t.id"),
            " LIMIT 1))"
        ),
        params![project_id, chat_id, ChatTitleSource::Default.as_str()],
        |row| row.get(0),
    )?;
    if !eligible {
        return Ok(());
    }
    let Some(title) = prompt_title(prompt) else {
        return Ok(());
    };
    transaction.execute(
        "UPDATE chats SET title=?3,updated_at=?4,title_source=?5 WHERE project_id=?1 AND id=?2",
        params![
            project_id,
            chat_id,
            title,
            now,
            ChatTitleSource::Prompt.as_str()
        ],
    )?;
    super::title_source::retitle_attached_tab_in(transaction, project_id, chat_id, &title, now)
}
