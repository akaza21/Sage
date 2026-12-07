use sage_acp_core::chat_title::{CHAT_TITLE_PREFIX, MAX_CHAT_TITLE_BYTES, canonical_chat_title};
use sage_acp_protocol::{contract::SageChatId, intent::ExternalId, scheduler::RuntimeOwner};
use sage_acp_store::store::{StoreError, native_import::install_import};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_domain::chat::ProjectLayoutRequest;

use crate::chat::fork::insert_layout_chat;

pub(crate) const UNTITLED_IMPORT: &str = "Imported session";

pub(crate) fn import_title(title: &str) -> String {
    let mut chat = String::new();
    for word in title
        .split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
    {
        let separator = usize::from(!chat.is_empty());
        if chat.len() + separator + word.len() > MAX_CHAT_TITLE_BYTES {
            break;
        }
        if separator == 1 {
            chat.push(' ');
        }
        chat.push_str(word);
    }
    canonical_chat_title(&chat).unwrap_or_else(|_| format!("{CHAT_TITLE_PREFIX}{UNTITLED_IMPORT}"))
}

pub trait ImportChatStore {
    fn create_import_chat(
        &self,
        current_layout: &ProjectLayoutRequest,
        lister: &RuntimeOwner,
        thread: &ExternalId,
        title: &str,
        history_json: &str,
    ) -> AppResult<String>;
}

impl ImportChatStore for Database {
    fn create_import_chat(
        &self,
        current_layout: &ProjectLayoutRequest,
        lister: &RuntimeOwner,
        thread: &ExternalId,
        title: &str,
        history_json: &str,
    ) -> AppResult<String> {
        if current_layout.project_id != lister.project_id.as_str() {
            return Err(AppError::InvalidRequest(
                "The session belongs to another Project".into(),
            ));
        }
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let chat_id = insert_layout_chat(
            &transaction,
            current_layout,
            "Open a session in its own active Project",
        )?;
        let title = import_title(title);
        transaction
            .execute(
                "UPDATE chats SET title=?3,title_source=?4 WHERE project_id=?1 AND id=?2",
                rusqlite::params![
                    current_layout.project_id,
                    chat_id,
                    title,
                    sage_acp_core::chat_title::ChatTitleSource::Harness.as_str()
                ],
            )
            .db()?;
        transaction
            .execute(
                "UPDATE workbench_tabs SET title=?3 WHERE project_id=?1 AND id=?2",
                rusqlite::params![current_layout.project_id, chat_id, title],
            )
            .db()?;
        let chat = SageChatId::parse(chat_id.clone())
            .map_err(|_| AppError::InvalidRequest("imported Chat id is invalid".into()))?;
        install_import(
            &transaction,
            lister,
            &chat,
            thread,
            history_json,
            now_millis(),
        )
        .map_err(|error| {
            AppError::InvalidRequest(match error {
                StoreError::Conflict {
                    resource: "importedSession",
                } => "This session is already open in a Sage chat".into(),
                error => error.to_string(),
            })
        })?;
        transaction.commit().db()?;
        Ok(chat_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_core::chat_title::chat_display_title;

    #[test]
    fn import_titles_collapse_whitespace_and_stay_within_the_title_limit() {
        let shown = |title: &str| chat_display_title(&import_title(title)).to_owned();
        assert_eq!(import_title("  Fix\n the   build "), "Chat: Fix the build");
        assert_eq!(shown(" \t"), UNTITLED_IMPORT);
        assert_eq!(shown("\u{feff}"), UNTITLED_IMPORT);
        assert_eq!(shown("Fix\u{7}the build"), "Fix the build");
        let long = shown(&"word ".repeat(MAX_CHAT_TITLE_BYTES));
        assert!(long.len() <= MAX_CHAT_TITLE_BYTES && long.ends_with("word"));
    }

    #[test]
    fn an_imported_title_that_starts_like_the_stored_prefix_shows_whole() {
        assert_eq!(import_title("Chat: notes"), "Chat: Chat: notes");
        assert_eq!(
            chat_display_title(&import_title("Chat: notes")),
            "Chat: notes"
        );
    }
}
