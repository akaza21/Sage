use gpui::{AppContext as _, Context};
use sage_acp_core::MAX_CHAT_TITLE_BYTES;
use sage_core::error::AppResult;
use sage_core::text::clip_utf8;
use sage_domain::chat::WorkbenchWindowMode;

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;

impl WorkbenchState {
    pub fn rename_thread(
        &self,
        project_id: &str,
        thread_id: &str,
        title: &str,
        cx: &Context<Self>,
    ) {
        let title = clip_utf8(title.trim(), MAX_CHAT_TITLE_BYTES).to_owned();
        if title.is_empty() {
            return;
        }
        let (project_id, thread_id) = (project_id.to_owned(), thread_id.to_owned());
        self.change_thread(
            move |runtime| runtime.rename_chat(&project_id, &thread_id, &title),
            |state, renamed, _| match renamed {
                Ok(()) => state.reload_bootstrap(),
                Err(error) => {
                    let message = error.public_message();
                    state.push_toast(format!("Couldn't rename this thread: {message}"), true);
                }
            },
            cx,
        );
    }

    pub fn move_thread(
        &self,
        from: &str,
        to: &str,
        name: &str,
        thread_id: &str,
        cx: &Context<Self>,
    ) {
        let (from, to, name) = (from.to_owned(), to.to_owned(), name.to_owned());
        let thread_id = thread_id.to_owned();
        let (source, target, moved_id) = (from.clone(), to.clone(), thread_id.clone());
        self.change_thread(
            move |runtime| runtime.move_chat(&source, &target, &moved_id),
            move |state, moved, cx| match moved {
                Ok(()) => {
                    let row = state.thread_of_chat(&thread_id);
                    let row = row.filter(|row| row.thread.thread_id == thread_id);
                    let moved = row.map_or_else(|| vec![thread_id], |row| row.chat_ids.clone());
                    for chat_id in &moved {
                        state.clear_project_split_if_contains(&from, chat_id);
                        state.move_browser_tabs(chat_id, chat_id, &to);
                    }
                    let active = state.active_chat_id.clone();
                    let active = active.filter(|chat_id| moved.contains(chat_id));
                    state.keep_new_thread_project();
                    let project = state.active_project.as_ref().map(|open| open.id.clone());
                    match (active, project) {
                        (Some(chat_id), _) if state.window_mode == WorkbenchWindowMode::Agent => {
                            state.reload_bootstrap();
                            state.select_chat_in_project(&to, chat_id, cx);
                        }
                        (None, Some(project)) => match state.runtime.switch_project(&project) {
                            Ok(unmoved) => state.apply_bootstrap_snapshot(unmoved, None),
                            Err(_) => state.reload_bootstrap(),
                        },
                        (active, _) => state.reload_bootstrap_selecting(active),
                    }
                    state.push_toast(format!("Moved to {name}"), false);
                }
                Err(error) => state.push_toast(error.public_message(), true),
            },
            cx,
        );
    }

    fn change_thread(
        &self,
        change: impl FnOnce(&BackendRuntime) -> AppResult<()> + Send + 'static,
        show: impl FnOnce(&mut Self, AppResult<()>, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let change = cx.background_spawn(async move { change(&runtime) });
        cx.spawn(async move |state, cx| {
            let changed = change.await;
            let _ = state.update(cx, |state, cx| {
                show(state, changed, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
