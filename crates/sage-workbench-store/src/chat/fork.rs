use rusqlite::params;
use sage_acp_core::chat_title::{CHAT_TITLE_PREFIX, MAX_CHAT_TITLE_BYTES, chat_display_title};
use sage_acp_protocol::{contract::SageChatId, intent::ExternalId};
use sage_acp_store::persisted_limits::MAX_RESTORED_TABS;
use sage_acp_store::store::chat_fork::{ForkSource, install_fork};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::{database::Database, error::SqliteResultExt};
use sage_domain::chat::ProjectLayoutRequest;

use crate::{
    chat::lifecycle::{insert_new_chat, validate_chat_identifier},
    workbench::persistence::persist_layout_in,
};

const MAX_FORK_NUMBER: u32 = 10_000;

pub const FORK_UNFINISHED: &str = "The fork did not finish; try again";

pub fn fork_title<'a>(parent_title: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let parent = chat_display_title(parent_title);
    for number in 2..=MAX_FORK_NUMBER {
        let suffix = format!(" ({number})");
        let mut end = parent.len().min(MAX_CHAT_TITLE_BYTES - suffix.len());
        while !parent.is_char_boundary(end) {
            end -= 1;
        }
        let title = format!("{CHAT_TITLE_PREFIX}{}{suffix}", parent[..end].trim_end());
        if !taken.clone().any(|existing| existing == title) {
            return title;
        }
    }
    format!("{CHAT_TITLE_PREFIX}{parent}")
}

#[derive(Debug)]
pub enum ForkChatError {
    Refused(AppError),
    CommitUnknown(AppError),
}

impl std::fmt::Display for ForkChatError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(error) => error.fmt(formatter),
            Self::CommitUnknown(_) => formatter.write_str(FORK_UNFINISHED),
        }
    }
}

pub trait ChatForkStore {
    fn create_fork_chat(
        &self,
        current_layout: &ProjectLayoutRequest,
        source: &ForkSource,
        external_session_id: &ExternalId,
    ) -> Result<String, ForkChatError>;
}

impl ChatForkStore for Database {
    fn create_fork_chat(
        &self,
        current_layout: &ProjectLayoutRequest,
        source: &ForkSource,
        external_session_id: &ExternalId,
    ) -> Result<String, ForkChatError> {
        let mut connection = self.write_connection().map_err(ForkChatError::Refused)?;
        let transaction = connection
            .transaction()
            .map_err(|error| ForkChatError::Refused(sage_db::error::app_error(error)))?;
        let chat_id = stage_fork_chat(&transaction, current_layout, source, external_session_id)
            .map_err(ForkChatError::Refused)?;
        transaction
            .commit()
            .map_err(|error| ForkChatError::CommitUnknown(sage_db::error::app_error(error)))?;
        Ok(chat_id)
    }
}

fn stage_fork_chat(
    transaction: &rusqlite::Transaction<'_>,
    current_layout: &ProjectLayoutRequest,
    source: &ForkSource,
    external_session_id: &ExternalId,
) -> AppResult<String> {
    let project = source.project_id.as_str();
    validate_chat_identifier("Project ID", project)?;
    if current_layout.project_id != project
        || !current_layout
            .tabs
            .iter()
            .any(|tab| tab.kind == "chat" && tab.id == source.chat_id.as_str())
    {
        return Err(AppError::InvalidRequest(
            "The forked Chat is not in the current Project layout".into(),
        ));
    }
    let chat_id = insert_layout_chat(
        transaction,
        current_layout,
        "Fork a Chat from its own active Project",
    )?;
    let titles = {
        let mut statement = transaction
            .prepare("SELECT title FROM chats WHERE project_id=?1 ORDER BY ordinal LIMIT 4097")
            .db()?;
        statement
            .query_map([project], |row| row.get::<_, String>(0))
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?
    };
    let parent_title: String = transaction
        .query_row(
            "SELECT title FROM chats WHERE project_id=?1 AND id=?2",
            params![project, source.chat_id.as_str()],
            |row| row.get(0),
        )
        .db()?;
    let title = fork_title(&parent_title, titles.iter().map(String::as_str));
    let now = now_millis();
    transaction
        .execute(
            "UPDATE chats SET title=?3,title_source=?4 WHERE project_id=?1 AND id=?2",
            params![
                project,
                chat_id,
                title,
                sage_acp_core::chat_title::ChatTitleSource::Fork.as_str()
            ],
        )
        .db()?;
    place_above_parent(
        transaction,
        project,
        &chat_id,
        source.chat_id.as_str(),
        &title,
    )?;
    let child = SageChatId::parse(chat_id.clone())
        .map_err(|_| AppError::InvalidRequest("fork Chat id is invalid".into()))?;
    install_fork(transaction, source, &child, external_session_id, now)
        .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
    Ok(chat_id)
}

pub fn insert_layout_chat(
    transaction: &rusqlite::Transaction<'_>,
    current_layout: &ProjectLayoutRequest,
    inactive: &str,
) -> AppResult<String> {
    let project = current_layout.project_id.as_str();
    if current_layout.tabs.len() >= MAX_RESTORED_TABS {
        return Err(AppError::ResourceLimit(format!(
            "project layout has reached its {MAX_RESTORED_TABS}-tab limit"
        )));
    }
    let active: Option<String> = transaction
        .query_row(
            "SELECT active_project_id FROM app_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .db()?;
    if active.as_deref() != Some(project) {
        return Err(AppError::InvalidRequest(inactive.into()));
    }
    persist_layout_in(transaction, current_layout)?;
    insert_new_chat(transaction, project, true, None)
}

fn place_above_parent(
    transaction: &rusqlite::Transaction<'_>,
    project: &str,
    child: &str,
    parent: &str,
    title: &str,
) -> AppResult<()> {
    let parent_position: i64 = transaction
        .query_row(
            "SELECT position FROM workbench_tabs WHERE project_id=?1 AND id=?2",
            params![project, parent],
            |row| row.get(0),
        )
        .db()?;
    transaction
        .execute(
            "UPDATE workbench_tabs SET position=-position-1
         WHERE project_id=?1 AND position>=?2 AND id<>?3",
            params![project, parent_position, child],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE workbench_tabs SET position=?3,title=?4 WHERE project_id=?1 AND id=?2",
            params![project, child, parent_position, title],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE workbench_tabs SET position=-position WHERE project_id=?1 AND position<0",
            [project],
        )
        .db()?;
    Ok(())
}

pub fn stale(epoch: u64, expected: u64, action: &str) -> Result<(), String> {
    if epoch != expected || epoch >= 9_007_199_254_740_991 {
        return Err(format!("Project changed before {action}"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "fork_tests.rs"]
mod tests;
