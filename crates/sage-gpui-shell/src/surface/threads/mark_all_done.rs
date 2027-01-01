use gpui::Context;

use super::{ThreadsPage, filter::ThreadFilter};
use crate::surface::row_list::ListPage as _;
use sage_gpui_core::state::{ThreadRow, WorkbenchState};
use sage_gpui_core::ui::Status;

impl ThreadsPage {
    pub(super) fn finished_threads<'a>(
        &'a self,
        state: &'a WorkbenchState,
    ) -> impl Iterator<Item = &'a ThreadRow> {
        let shown = (self.filter == ThreadFilter::Inbox).then_some(&self.table.threads);
        let finished = shown
            .into_iter()
            .flatten()
            .filter(|thread| matches!(thread.status, Some(Status::Review | Status::Failed)));
        finished.map(|thread| &*thread.row).filter(|row| {
            !row.chat_ids.iter().any(|id| {
                state.pending_send_turns.contains_key(id)
                    || !state.queued_prompts_for(id).is_empty()
            })
        })
    }

    pub(super) fn mark_all_done(&mut self, cx: &mut Context<Self>) {
        let finished: Vec<_> = self
            .finished_threads(self.state.read(cx))
            .map(|row| (row.thread.thread_id.clone(), row.settled_at))
            .collect();
        if !finished.is_empty() {
            self.take_keyboard(cx);
        }
        self.state
            .update(cx, |state, cx| state.mark_all_done(finished, cx));
    }
}
