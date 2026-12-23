use gpui::{AppContext as _, Context};

use crate::state::WorkbenchState;

impl WorkbenchState {
    pub(crate) fn start_side_thread(&mut self, cx: &mut Context<Self>) {
        let Some(opened_from) = self.active_chat_id.clone() else {
            return;
        };
        let Some(row) = self.thread_of_chat(&opened_from) else {
            return;
        };
        let project_id = row.thread.project_id.clone();
        let main_chat_id = row.thread.thread_id.clone();
        if !self.fork_rewind_in_flight.insert(main_chat_id.clone()) {
            return;
        }
        let selection = self.selection_for_chat(&main_chat_id);
        let runtime = self.runtime.clone();
        let parent_id = main_chat_id.clone();
        let created =
            cx.background_spawn(async move { runtime.create_side_thread(&project_id, &parent_id) });
        cx.spawn(async move |this, cx| {
            let created = created.await;
            let _ = this.update(cx, |state, cx| {
                state.fork_rewind_in_flight.remove(&main_chat_id);
                match created {
                    Ok(chat_id) => {
                        state.insert_chat_selection(chat_id.clone(), selection);
                        let list = &mut state.async_refresh.threads.list;
                        list.add_side_chat(&main_chat_id, &chat_id);
                        if state.active_chat_id.as_ref() == Some(&opened_from) {
                            state.reload_bootstrap_selecting(Some(chat_id.clone()));
                            state.select_chat(chat_id, cx);
                            state.request_composer_focus();
                        } else {
                            state.reload_bootstrap();
                        }
                    }
                    Err(error) => {
                        state.push_toast(format!("Couldn't start a side thread: {error}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
