//! Bounded concurrent remote-host drain and local unsent-work preservation on quit (`#1443`).

use std::time::Duration;

use gpui::{AsyncApp, Context, Entity};
use tokio::task::JoinHandle;

use crate::state::WorkbenchState;

type ChatText = (String, String);

/// Total upper bound spent waiting for in-flight remote work across ALL peers on quit (`#1443`).
const TOTAL_QUIT_REMOTE_BUDGET: Duration = Duration::from_secs(2);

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

    /// Awaits all in-flight remote quit tasks CONCURRENTLY under one bounded budget (`#1443`).
    /// Any task that fails or misses the deadline preserves its unsent text locally, and all
    /// coalesced local durable writers are flushed before returning.
    pub(crate) async fn finish_last_work(state: &Entity<Self>, cx: &mut AsyncApp) {
        let (last_work, runtime) = state.update(cx, |state, _| {
            (
                std::mem::take(&mut state.async_refresh.quitting.last_work),
                state.runtime.clone(),
            )
        });
        let unsent = if last_work.is_empty() {
            Vec::new()
        } else {
            let tokio = runtime.tokio_handle();
            tokio
                .spawn(async move {
                    let mut remaining: Vec<Option<ChatText>> =
                        last_work.iter().map(|(_, text)| text.clone()).collect();
                    let mut set = tokio::task::JoinSet::new();
                    for (idx, (done, _)) in last_work.into_iter().enumerate() {
                        set.spawn(async move { (idx, done.await.unwrap_or(false)) });
                    }
                    let _ = tokio::time::timeout(TOTAL_QUIT_REMOTE_BUDGET, async {
                        while let Some(res) = set.join_next().await {
                            if let Ok((idx, true)) = res
                                && let Some(slot) = remaining.get_mut(idx)
                            {
                                *slot = None;
                            }
                        }
                    })
                    .await;
                    set.abort_all();
                    remaining.into_iter().flatten().collect::<Vec<ChatText>>()
                })
                .await
                .unwrap_or_default()
        };
        state.update(cx, |state, _| {
            state.keep_texts(unsent.into_iter());
            state.runtime.flush_durable_writers();
        });
    }
}
