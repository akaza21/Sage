//! Async background-terminal refresh and stop actions for `Overview`.

use gpui::{App, Entity};
use sage_acp_core::TerminalAction;
use sage_acp_protocol::scheduler::RuntimeOwner;

use crate::state::WorkbenchState;

#[derive(Clone, PartialEq)]
pub(super) enum BgTaskStopAction {
    Activity(RuntimeOwner, String),
    Terminal(RuntimeOwner, String),
}

/// Refreshes active Codex/ACP background terminals asynchronously whenever `Overview` opens.
pub(crate) fn refresh_overview_terminals(state: &Entity<WorkbenchState>, cx: &mut App) {
    let s = state.read(cx);
    let owner = s
        .active_chat_id
        .as_deref()
        .and_then(|cid| s.chat_pages.get(cid))
        .filter(|loaded| {
            loaded
                .page
                .current_session()
                .is_some_and(|session| session.capabilities.native_background_terminals)
        })
        .and_then(|loaded| loaded.page.current_owner());
    let Some(owner) = owner else {
        state.update(cx, |s, cx| {
            if !s.overview_terminals.is_empty() || s.overview_terminals_chat_id.is_some() {
                s.overview_terminals.clear();
                s.overview_terminals_chat_id = None;
                cx.notify();
            }
        });
        return;
    };
    let rt = s.runtime.clone();
    let st = state.clone();
    let expected_cid = owner.chat_id.as_str().to_owned();
    cx.spawn(async move |cx| {
        let list = cx
            .background_executor()
            .spawn(async move {
                rt.background_terminals(owner, TerminalAction::List)
                    .unwrap_or_default()
            })
            .await;
        cx.update(|cx| {
            st.update(cx, |s, cx| {
                if s.active_chat_id.as_deref() == Some(expected_cid.as_str()) {
                    s.overview_terminals = list;
                    s.overview_terminals_chat_id = Some(expected_cid);
                    cx.notify();
                }
            });
        });
    })
    .detach();
}

pub(super) fn execute_stop_bg_task(
    state: &Entity<WorkbenchState>,
    action: BgTaskStopAction,
    cx: &mut App,
) {
    let rt = state.read(cx).runtime.clone();
    let st = state.clone();
    cx.spawn(async move |cx| {
        let res: Result<(), String> = cx
            .background_executor()
            .spawn(async move {
                match action {
                    BgTaskStopAction::Activity(owner, key) => rt
                        .stop_session_activity(owner, &key)
                        .map_err(|e| e.to_string()),
                    BgTaskStopAction::Terminal(owner, handle) => rt
                        .background_terminals(owner, TerminalAction::Stop(handle))
                        .map(|_| ())
                        .map_err(|e| format!("{e:?}")),
                }
            })
            .await;
        cx.update(|cx| {
            st.update(cx, |s, cx| {
                if let Err(err) = res {
                    s.push_toast(format!("Stop task failed: {err}"), true);
                } else {
                    s.push_toast("Stop requested", false);
                }
                cx.notify();
            });
            refresh_overview_terminals(&st, cx);
        });
    })
    .detach();
}
