use gpui::{AppContext as _, Context, Task};
use sage_acp_store::{AcpChatPage, ItemContent};
use sage_domain::repository::FileChange;
use sage_host_runtime::edited_files::EditedLines;

use super::is_edit_made;
use crate::state::WorkbenchState;

#[derive(Default)]
pub(crate) struct ChatLines {
    edits: (usize, Option<String>),
    lines: Vec<EditedLines>,
    read: Option<Task<()>>,
}

impl ChatLines {
    pub(in crate::state) fn show_on(&self, files: &mut Vec<FileChange>) {
        EditedLines::show_on(&self.lines, files);
    }
}

fn edits_on(page: &AcpChatPage) -> (usize, Option<String>) {
    let turns = page.turns.as_slice().iter();
    let mut edits = turns
        .flat_map(|turn| turn.items.as_slice().iter().rev())
        .filter(|item| matches!(item.content, ItemContent::FileChangeDiff { .. }))
        .filter(|item| is_edit_made(item));
    let newest = edits.next().map(|item| item.id.as_str().to_owned());
    (edits.count(), newest)
}

impl WorkbenchState {
    pub(in crate::state) fn keep_edited_lines(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let Some(page) = self.chat_pages.get(chat_id).map(|loaded| &loaded.page) else {
            self.async_refresh.chat_lines.remove(chat_id);
            return;
        };
        if page.forked_from.is_some() {
            return;
        }
        let (edits, project_id) = (edits_on(page), page.project_id.as_str().to_owned());
        let (host_id, runtime) = (self.active_host_id(), self.runtime.clone());
        let chat_lines = &mut self.async_refresh.chat_lines;
        let known = chat_lines.entry(chat_id.to_owned()).or_default();
        if known.read.is_some() || known.edits == edits {
            return;
        }
        let chat_id = chat_id.to_owned();
        known.edits = edits;
        known.read = Some(cx.spawn(async move |this, cx| {
            let of_chat = chat_id.clone();
            let read =
                cx.background_spawn(
                    async move { runtime.edited_lines(host_id, &project_id, &of_chat) },
                );
            let read = read.await;
            let _ = this.update(cx, |s, cx| {
                let Some(known) = s.async_refresh.chat_lines.get_mut(&chat_id) else {
                    return;
                };
                known.read = None;
                match read {
                    Ok(lines) => known.lines = lines,
                    Err(error) => tracing::warn!(%error, "edited lines of a chat were not read"),
                }
                s.keep_edited_lines(&chat_id, cx);
                s.sync_editor_review_for_chat(&chat_id, false);
                cx.notify();
            });
        }));
    }
}
