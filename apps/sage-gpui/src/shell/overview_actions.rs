//! Async background-terminal refresh and stop actions for `Overview`.

use gpui::{App, AppContext as _, Entity};
use sage_acp_core::TerminalAction;
use sage_acp_protocol::scheduler::RuntimeOwner;

use crate::state::WorkbenchState;

#[derive(Clone, PartialEq)]
pub(super) enum BgTaskStopAction {
    Activity(RuntimeOwner, String),
    Terminal(RuntimeOwner, String),
}

pub(crate) fn refresh_overview_terminals(state: &Entity<WorkbenchState>, cx: &mut App) {
    state.update(cx, |state, cx| {
        let chat = (state.active_chat_id.as_deref()).and_then(|id| state.chat_pages.get(id));
        let session = chat.and_then(|chat| chat.page.current_session());
        let owner = session
            .filter(|session| session.capabilities.native_background_terminals)
            .and_then(|_| chat?.page.current_owner());
        let Some(owner) = owner else {
            let had_chat = state.overview_terminals_chat_id.take().is_some();
            if had_chat || !state.overview_terminals.is_empty() {
                state.overview_terminals.clear();
                cx.notify();
            }
            return;
        };
        let runtime = state.runtime.clone();
        let chat_id = owner.chat_id.as_str().to_owned();
        cx.spawn(async move |this, cx| {
            let list = cx.background_spawn(async move {
                runtime
                    .background_terminals(owner, TerminalAction::List)
                    .unwrap_or_default()
            });
            let list = list.await;
            this.update(cx, |state, cx| {
                if state.active_chat_id.as_ref() == Some(&chat_id) {
                    state.overview_terminals = list;
                    state.overview_terminals_chat_id = Some(chat_id);
                    cx.notify();
                }
            })
        })
        .detach();
    });
}

pub(super) fn execute_stop_bg_task(
    state: &Entity<WorkbenchState>,
    action: BgTaskStopAction,
    cx: &mut App,
) {
    let runtime = state.read(cx).runtime.clone();
    let state = state.clone();
    cx.spawn(async move |cx| {
        let stopped = cx.background_spawn(async move {
            match action {
                BgTaskStopAction::Activity(owner, key) => runtime
                    .stop_session_activity(owner, &key)
                    .map_err(|error| error.to_string()),
                BgTaskStopAction::Terminal(owner, handle) => runtime
                    .background_terminals(owner, TerminalAction::Stop(handle))
                    .map(|_| ())
                    .map_err(|error| format!("{error:?}")),
            }
        });
        let stopped = stopped.await;
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                match stopped {
                    Ok(()) => state.push_toast("Stop requested", false),
                    Err(error) => state.push_toast(format!("Stop task failed: {error}"), true),
                }
                cx.notify();
            });
            refresh_overview_terminals(&state, cx);
        });
    })
    .detach();
}
