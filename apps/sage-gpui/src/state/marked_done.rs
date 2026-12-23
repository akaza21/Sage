use gpui::{Context, Task};

use super::WorkbenchState;

#[derive(Default)]
pub(super) struct MarkedDone {
    can_undo: Vec<String>,
    saving: Option<Task<()>>,
}

type DoneAt = (String, Option<i64>);

impl WorkbenchState {
    pub fn mark_all_done(&mut self, finished: Vec<(String, i64)>, cx: &mut Context<Self>) {
        if finished.is_empty() {
            return;
        }
        let threads = finished.iter().map(|(thread, _)| thread.clone());
        self.async_refresh.marked_done.can_undo = threads.collect();
        let marks = finished.into_iter().map(|(thread, at)| (thread, Some(at)));
        self.change_done(marks.collect(), cx);
    }

    pub fn marked_done_count(&self) -> Option<usize> {
        let count = self.async_refresh.marked_done.can_undo.len();
        (count > 0).then_some(count)
    }

    pub fn keep_marked_done(&mut self, cx: &mut Context<Self>) {
        self.async_refresh.marked_done.can_undo.clear();
        cx.notify();
    }

    pub fn undo_mark_all_done(&mut self, cx: &mut Context<Self>) {
        let threads = std::mem::take(&mut self.async_refresh.marked_done.can_undo);
        let marks = threads.into_iter().map(|thread| (thread, None));
        self.change_done(marks.collect(), cx);
    }

    pub(super) fn changed_done_by_hand(&mut self, thread_id: &str) {
        let marked = &mut self.async_refresh.marked_done;
        marked.can_undo.retain(|thread| thread != thread_id);
    }

    pub(super) fn show_done(&mut self, thread_id: &str, done: bool) {
        if done {
            self.done_chat_ids.insert(thread_id.to_owned());
        } else {
            self.done_chat_ids.remove(thread_id);
        }
    }

    fn change_done(&mut self, marks: Vec<DoneAt>, cx: &mut Context<Self>) {
        for (thread, at) in &marks {
            self.show_done(thread, at.is_some());
        }
        cx.notify();
        let before = self.async_refresh.marked_done.saving.take();
        let runtime = self.runtime.clone();
        self.async_refresh.marked_done.saving = Some(cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let (saved, marks) = cx
                .background_executor()
                .spawn(async move {
                    let chats = marks.iter().map(|(thread, at)| (thread.as_str(), *at));
                    (runtime.settings().set_done_at(chats), marks)
                })
                .await;
            if let Err(error) = saved {
                let _ = this.update(cx, |state, cx| {
                    state.async_refresh.marked_done.can_undo.clear();
                    for (thread, at) in &marks {
                        state.show_done(thread, at.is_none());
                    }
                    state.push_toast(format!("Couldn't change these threads: {error}"), true);
                    cx.notify();
                });
            }
        }));
    }
}
