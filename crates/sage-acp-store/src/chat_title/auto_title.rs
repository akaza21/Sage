use rusqlite::{Transaction, params};
use sage_acp_core::chat_title::{ChatTitleSource, prompt_title};

pub use sage_acp_core::chat_title::generated_title;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_only_an_untitled_first_prompt_and_rolls_back_with_the_turn() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        connection.execute_batch("CREATE TABLE chats(id TEXT,project_id TEXT,title TEXT,updated_at INTEGER,title_source TEXT);
            CREATE TABLE turns(id TEXT,project_id TEXT,chat_id TEXT,session_id TEXT);
            CREATE TABLE session_facts(session_id TEXT,turn_id TEXT,kind TEXT);
            CREATE TABLE workbench_tabs(id TEXT,project_id TEXT,kind TEXT,title TEXT,updated_at INTEGER,metadata_json TEXT);
            CREATE TABLE chat_tabs(project_id TEXT,chat_id TEXT,tab_id TEXT);
            INSERT INTO chat_tabs VALUES('project','chat','chat');
            INSERT INTO chats VALUES('chat','project','Chat: Chat',0,'default');
            INSERT INTO workbench_tabs VALUES('chat','project','chat','Chat: Chat',0,'{}');").unwrap();
        {
            let transaction = connection.transaction().unwrap();
            auto_title_first_prompt_in(&transaction, "project", "chat", "Fix sidebar\nDetails", 1)
                .unwrap();
        }
        let read = |connection: &rusqlite::Connection| -> String {
            connection
                .query_row("SELECT title FROM chats", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(read(&connection), "Chat: Chat");
        let transaction = connection.transaction().unwrap();
        auto_title_first_prompt_in(&transaction, "project", "chat", "Fix sidebar", 1).unwrap();
        transaction.commit().unwrap();
        assert_eq!(read(&connection), "Chat: Fix sidebar");
        let attached: String = connection
            .query_row("SELECT title FROM workbench_tabs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(attached, "Chat: Fix sidebar");
        connection
            .execute(
                "UPDATE chats SET title='Chat: Custom',title_source='user'",
                [],
            )
            .unwrap();
        let transaction = connection.transaction().unwrap();
        auto_title_first_prompt_in(&transaction, "project", "chat", "Do not rename", 2).unwrap();
        transaction.commit().unwrap();
        assert_eq!(read(&connection), "Chat: Custom");
        connection
            .execute_batch(
                "UPDATE chats SET title='Chat: Chat';
                 INSERT INTO turns VALUES('turn','project','chat','session');",
            )
            .unwrap();
        connection
            .execute("UPDATE chats SET title_source='default'", [])
            .unwrap();
        let transaction = connection.transaction().unwrap();
        auto_title_first_prompt_in(&transaction, "project", "chat", "Second prompt", 3).unwrap();
        transaction.commit().unwrap();
        assert_eq!(read(&connection), "Chat: Chat");
    }
}
