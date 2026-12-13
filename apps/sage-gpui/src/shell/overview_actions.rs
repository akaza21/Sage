//! Async background-terminal refresh and stop actions for the floating `Overview` popover.

use gpui::{App, Entity};
use sage_acp_core::TerminalAction;
use sage_acp_protocol::contract::RuntimeEpoch;

use crate::state::WorkbenchState;

#[derive(Clone)]
pub(super) enum BgTaskStopAction {
    Activity {
        project_id: String,
        chat_id: String,
        session_id: String,
        epoch: RuntimeEpoch,
        key: String,
    },
    Terminal {
        project_id: String,
        chat_id: String,
        session_id: String,
        epoch: RuntimeEpoch,
        handle: String,
    },
}

/// Refreshes active Codex/ACP background terminals asynchronously whenever `Overview` opens.
pub(crate) fn refresh_overview_terminals(state: &Entity<WorkbenchState>, cx: &mut App) {
    let params = {
        let s = state.read(cx);
        let active = s
            .active_chat_id
            .as_deref()
            .and_then(|cid| s.chat_pages.get(cid));
        active.and_then(|loaded| {
            let sid = loaded.page.current_session_id.as_ref()?;
            let sess = loaded
                .page
                .sessions
                .as_slice()
                .iter()
                .find(|se| &se.id == sid)?;
            if !sess.capabilities.native_background_terminals {
                return None;
            }
            let epoch = sess.runtime_epoch?;
            Some((
                s.runtime.clone(),
                loaded.view.project_id.as_str().to_owned(),
                loaded.view.chat_id.as_str().to_owned(),
                sid.as_str().to_owned(),
                epoch,
            ))
        })
    };
    let Some((rt, pid, cid, sid, epoch)) = params else {
        state.update(cx, |s, cx| {
            if !s.overview_terminals.is_empty() || s.overview_terminals_chat_id.is_some() {
                s.overview_terminals.clear();
                s.overview_terminals_chat_id = None;
                cx.notify();
            }
        });
        return;
    };
    let st = state.clone();
    let expected_cid = cid.clone();
    cx.spawn(async move |cx| {
        let list = cx
            .background_executor()
            .spawn(async move {
                rt.background_terminals(&pid, &cid, &sid, epoch, TerminalAction::List)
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
                    BgTaskStopAction::Activity {
                        project_id,
                        chat_id,
                        session_id,
                        epoch,
                        key,
                    } => rt
                        .stop_session_activity(&project_id, &chat_id, &session_id, epoch, &key)
                        .map_err(|e| e.to_string()),
                    BgTaskStopAction::Terminal {
                        project_id,
                        chat_id,
                        session_id,
                        epoch,
                        handle,
                    } => rt
                        .background_terminals(
                            &project_id,
                            &chat_id,
                            &session_id,
                            epoch,
                            TerminalAction::Stop(handle),
                        )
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
