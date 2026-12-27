//! What must still reach other computers before Sage closes.

use gpui::{AsyncApp, Context, Entity};
use tokio::task::JoinHandle;

use crate::state::WorkbenchState;

type ChatText = (String, String);

#[derive(Default)]
pub(in crate::state) struct Quitting {
    is_on: bool,
    last_work: Vec<(JoinHandle<bool>, Option<ChatText>)>,
}

impl WorkbenchState {
    pub(crate) fn start_quitting(&mut self, cx: &mut Context<Self>) {
        self.async_refresh.quitting.is_on = true;
        self.send_held_answers_before_quit();
        cx.notify();
    }

    pub(crate) const fn is_quitting(&self) -> bool {
        self.async_refresh.quitting.is_on
    }

    pub(crate) fn wait_before_quit(&mut self, done: JoinHandle<bool>, unsent: Option<ChatText>) {
        self.async_refresh.quitting.last_work.push((done, unsent));
    }

    pub(crate) fn keep_unfinished_texts(&mut self) -> Vec<JoinHandle<bool>> {
        let last_work = std::mem::take(&mut self.async_refresh.quitting.last_work);
        let (done, unsent): (Vec<_>, Vec<_>) = last_work.into_iter().unzip();
        self.keep_texts(unsent.into_iter().flatten());
        done
    }

    fn keep_texts(&mut self, texts: impl Iterator<Item = ChatText>) {
        let mut any = false;
        for (chat_id, text) in texts {
            self.merge_restored_draft(chat_id, text);
            any = true;
        }
        if any {
            self.save_unsent_work_now();
        }
    }

    pub(crate) async fn finish_last_work(state: &Entity<Self>, cx: &mut AsyncApp) {
        let last_work = state.update(cx, |state, _| {
            std::mem::take(&mut state.async_refresh.quitting.last_work)
        });
        let mut unsent = Vec::new();
        for (done, text) in last_work {
            if !done.await.unwrap_or(false) {
                unsent.extend(text);
            }
        }
        state.update(cx, |state, _| state.keep_texts(unsent.into_iter()));
    }
}
