use std::sync::Arc;

use sage_acp_store::{ListedThread, OpenRequest};
use sage_ui_model::{ChatRailStatusViewModel, RailSessionStatus};

use super::{ChatWork, SideChat, ThreadRow};
use crate::shell::{display_chat_title, named_by_text};
use crate::state::WorkbenchState;
use crate::ui::Status;

impl WorkbenchState {
    pub fn thread_of_chat(&self, chat_id: &str) -> Option<&Arc<ThreadRow>> {
        self.thread_list().row_of_chat(chat_id)
    }

    pub(crate) fn chat_to_open(&self, thread_id: &str, request: Option<&OpenRequest>) -> String {
        let is_side_chat = |chat_id: &&str| {
            let row = self.thread_of_chat(thread_id);
            row.is_some_and(|row| row.side_chats.iter().any(|side| side.chat_id == *chat_id))
        };
        let answered = || {
            let result = self.thread_summary(thread_id)?.result.as_ref()?;
            (!self.last_send_errors.contains_key(thread_id)).then_some(result.chat_id.as_str())
        };
        let shown = request.map_or_else(answered, |request| Some(request.item.chat_id.as_str()));
        shown.filter(is_side_chat).unwrap_or(thread_id).to_owned()
    }

    pub(crate) fn reply_note(&self, thread_id: &str, shown: &str, goes_to: &str) -> Option<String> {
        (shown != thread_id || goes_to != thread_id)
            .then(|| format!("Your reply goes to {}", self.shown_chat_title(goes_to)))
    }

    pub(crate) fn chat_that(&self, is: RailSessionStatus, thread_id: &str) -> String {
        let matches = |work: &ChatWork| work.rail.is_some_and(|rail| rail.status == is);
        let row = self.thread_of_chat(thread_id);
        let row = row.filter(|row| !matches(&row.main_chat));
        let side = row.and_then(|row| row.side_chats.iter().find(|side| matches(&side.work)));
        side.map_or(thread_id, |side| &side.chat_id).to_owned()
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

    pub(crate) fn listed_title(&self, thread: &ListedThread) -> String {
        named_by_text(&thread.title, &self.typed_text(&thread.thread_id))
    }

    pub(crate) fn spoken_title(&self, row: &ThreadRow) -> String {
        let title = display_chat_title(&row.thread.title);
        let listed = self.listed_title(&row.thread);
        if row.rail.is_some() || !row.ever_loaded || listed == title {
            listed
        } else {
            format!("{title}, not sent: {listed}")
        }
    }

    pub(crate) fn unsent_side_text(&self, side: &SideChat) -> Option<String> {
        let text = self.typed_text(&side.chat_id);
        let line = text.trim().lines().next()?;
        (side.work.rail.is_none()).then(|| format!("Not sent: {line}"))
    }

    fn listed_work<'a>(row: &'a ThreadRow, chat_id: &str) -> Option<&'a ChatWork> {
        if row.thread.thread_id == chat_id {
            return Some(&row.main_chat);
        }
        let mut side_chats = row.side_chats.iter();
        Some(&side_chats.find(|chat| chat.chat_id == chat_id)?.work)
    }

    pub(crate) fn listed_rail(&self, chat_id: &str) -> Option<ChatRailStatusViewModel> {
        Self::listed_work(self.thread_of_chat(chat_id)?, chat_id)?.rail
    }

    pub fn chat_status(&self, chat_id: &str) -> Option<Status> {
        let row = self.thread_of_chat(chat_id)?;
        let work = Self::listed_work(row, chat_id)?;
        self.status_of_thread_on_host(
            row.host_id_for_chat(chat_id),
            &row.thread.thread_id,
            &work.chat_ids,
            work.rail,
        )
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
}
