use std::sync::Arc;

use super::ThreadRow;
use crate::shell::display_chat_title;
use crate::state::WorkbenchState;
use crate::ui::Status;

impl WorkbenchState {
    pub fn thread_of_chat(&self, chat_id: &str) -> Option<&Arc<ThreadRow>> {
        self.thread_list().row_of_chat(chat_id)
    }

    pub(in crate::state) fn is_side_chat(&self, chat_id: &str) -> bool {
        self.thread_of_chat(chat_id)
            .is_some_and(|row| row.side_chats.iter().any(|side| side.chat_id == chat_id))
    }

    pub fn shown_chat_title(&self, chat_id: &str) -> String {
        let listed = || {
            let row = self.thread_of_chat(chat_id)?;
            let mut side_chats = row.side_chats.iter();
            let side_chat = side_chats.find(|chat| chat.chat_id == chat_id);
            Some(
                side_chat
                    .map_or(&row.thread.title, |chat| &chat.title)
                    .as_str(),
            )
        };
        display_chat_title(self.chat_title(chat_id).or_else(listed).unwrap_or_default())
    }

    pub fn chat_status(&self, chat_id: &str) -> Option<Status> {
        let row = self.thread_of_chat(chat_id)?;
        let rail = if row.thread.thread_id == chat_id {
            row.main_chat_rail
        } else {
            let mut side_chats = row.side_chats.iter();
            side_chats.find(|chat| chat.chat_id == chat_id)?.rail
        };
        self.status_of_thread(&row.thread.thread_id, &[chat_id.to_owned()], rail)
    }

    pub fn thread_title(&self, chat_id: Option<&str>) -> String {
        chat_id.map_or_else(
            || display_chat_title(""),
            |chat_id| {
                let row = self.thread_of_chat(chat_id);
                self.shown_chat_title(row.map_or(chat_id, |row| &row.thread.thread_id))
            },
        )
    }

    pub fn name_in_thread(&self, chat_id: Option<&str>) -> Option<String> {
        let chat_id = chat_id?;
        match self.thread_of_chat(chat_id) {
            Some(row) => row.thread.thread_id != chat_id,
            None => !self.thread_list().loaded(),
        }
        .then(|| self.shown_chat_title(chat_id))
    }
}
