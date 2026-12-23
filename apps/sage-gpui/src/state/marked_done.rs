use std::sync::Arc;

use gpui::{Context, Task};

use super::WorkbenchState;

#[derive(Default)]
pub(super) struct MarkedDone {
    can_undo: Option<Arc<[String]>>,
    saving: Option<Task<()>>,
}

impl WorkbenchState {
    pub fn mark_all_done(&mut self, threads: Vec<String>, cx: &mut Context<Self>) {
        if threads.is_empty() {
            return;
        }
        let threads: Arc<[String]> = threads.into();
        self.async_refresh.marked_done.can_undo = Some(threads.clone());
        self.show_done(&threads, true, cx);
        self.save_done(threads, true, cx);
    }

    pub fn marked_done_count(&self) -> Option<usize> {
        self.async_refresh
            .marked_done
            .can_undo
            .as_ref()
            .map(|it| it.len())
    }

    pub fn keep_marked_done(&mut self, cx: &mut Context<Self>) {
        self.async_refresh.marked_done.can_undo = None;
        cx.notify();
    }

    pub fn undo_mark_all_done(&mut self, cx: &mut Context<Self>) {
        if let Some(threads) = self.async_refresh.marked_done.can_undo.take() {
            self.show_done(&threads, false, cx);
            self.save_done(threads, false, cx);
        }
    }

    fn show_done(&mut self, threads: &[String], done: bool, cx: &mut Context<Self>) {
        if done {
            self.done_chat_ids.extend(threads.iter().cloned());
        } else {
            for thread in threads {
                self.done_chat_ids.remove(thread);
            }
        }
        cx.notify();
    }

    fn save_done(&mut self, threads: Arc<[String]>, done: bool, cx: &mut Context<Self>) {
        let before = self.async_refresh.marked_done.saving.take();
        let runtime = self.runtime.clone();
        self.async_refresh.marked_done.saving = Some(cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let ids = threads.clone();
            let saved = cx
                .background_executor()
                .spawn(async move { runtime.settings().set_chats_done(&ids, done) })
                .await;
            if let Err(error) = saved {
                let _ = this.update(cx, |state, cx| {
                    state.async_refresh.marked_done.can_undo = None;
                    state.show_done(&threads, !done, cx);
                    state.push_toast(format!("Couldn't change these threads: {error}"), true);
                });
            }
        }));
    }
}
