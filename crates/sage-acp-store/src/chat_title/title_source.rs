use rusqlite::{OptionalExtension, Transaction, params};
use sage_acp_core::chat_title::prompt_title;
pub use sage_acp_core::chat_title::{
    ChatTitleSource, SIDE_CHAT_ID_PREFIX, harness_title, placeholder_chat_title,
};

pub fn apply_harness_title_in(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    raw_harness_title: &str,
    now: i64,
) -> rusqlite::Result<()> {
    let Some(title) = harness_title(raw_harness_title) else {
        return Ok(());
    };
    let changed = transaction.execute(
        "UPDATE chats SET title=?3,updated_at=?4,title_source=?5
         WHERE project_id=?1 AND id=?2 AND title_source IN (?6,?7,?5)
           AND NOT (title=?3 AND title_source=?5)",
        params![
            project_id,
            chat_id,
            title,
            now,
            ChatTitleSource::Harness.as_str(),
            ChatTitleSource::Default.as_str(),
            ChatTitleSource::Prompt.as_str(),
        ],
    )?;
    if changed == 0 {
        return Ok(());
    }
    retitle_attached_tab_in(transaction, project_id, chat_id, &title, now)
}

pub fn clear_harness_title_in(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    now: i64,
) -> rusqlite::Result<()> {
    let (title, source) = match first_prompt_title(transaction, project_id, chat_id)? {
        Some(title) => (title, ChatTitleSource::Prompt),
        None => (
            placeholder_chat_title(chat_id).to_owned(),
            ChatTitleSource::Default,
        ),
    };
    let changed = transaction.execute(
        "UPDATE chats SET title=?3,updated_at=?4,title_source=?5
         WHERE project_id=?1 AND id=?2 AND title_source=?6",
        params![
            project_id,
            chat_id,
            title,
            now,
            source.as_str(),
            ChatTitleSource::Harness.as_str(),
        ],
    )?;
    if changed == 0 {
        return Ok(());
    }
    retitle_attached_tab_in(transaction, project_id, chat_id, &title, now)
}

fn first_prompt_title(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
) -> rusqlite::Result<Option<String>> {
    let payload: Option<String> = transaction
        .query_row(
            concat!(
                "SELECT i.payload_json FROM items i
                 WHERE i.project_id=?1 AND i.chat_id=?2 AND i.ordinal=0 AND i.origin='primary'
                   AND i.turn_id=(SELECT t.id FROM turns t WHERE t.project_id=?1 AND t.chat_id=?2 AND ",
                crate::store::turn_undo::visible_turn!("t.session_id", "t.id"),
                " AND ",
                crate::store::prompted_turn!("t.session_id", "t.id"),
                " ORDER BY t.created_at,t.ordinal LIMIT 1)"
            ),
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(payload) = payload else {
        return Ok(None);
    };
    let Ok(item) = serde_json::from_str::<serde_json::Value>(&payload) else {
        return Ok(None);
    };
    if item["kind"] != "text" {
        return Ok(None);
    }
    Ok(item["payload"]["text"].as_str().and_then(prompt_title))
}

pub(super) fn retitle_attached_tab_in(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    title: &str,
    now: i64,
) -> rusqlite::Result<()> {
    transaction.execute(
        "UPDATE workbench_tabs SET title=?3,updated_at=?4
         WHERE project_id=?1 AND kind='chat'
           AND id=(SELECT tab_id FROM chat_tabs WHERE project_id=?1 AND chat_id=?2)",
        params![project_id, chat_id, title, now],
    )?;
    Ok(())
}
