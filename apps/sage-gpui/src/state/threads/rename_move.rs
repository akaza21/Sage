use gpui::{AppContext as _, Context};
use sage_acp_core::MAX_CHAT_TITLE_BYTES;
use sage_core::error::AppResult;
use sage_core::text::clip_utf8;
use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::HostId;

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
        let host_id = self.host_id_for_chat(thread_id);
        let (project_id, thread_id) = (project_id.to_owned(), thread_id.to_owned());
        self.change_thread(
            move |runtime| runtime.rename_chat_for_host(host_id, &project_id, &thread_id, &title),
            move |state, renamed, cx| match renamed {
                Ok(()) => state.reread_threads(host_id, cx),
                Err(error) => {
                    let message = error.public_message();
                    state.push_toast(format!("Could not rename this thread: {message}"), true);
                }
            },
            cx,
        );
    }

    pub(crate) fn toggle_remote_pin(
        &self,
        host_id: HostId,
        project_id: &str,
        thread_id: &str,
        cx: &Context<Self>,
    ) {
        let (project_id, thread_id) = (project_id.to_owned(), thread_id.to_owned());
        let shown_id = thread_id.clone();
        self.change_thread(
            move |runtime| runtime.toggle_pin_for_host(host_id, &project_id, &thread_id),
            move |state, pinned, cx| match pinned {
                Ok(()) => {
                    state.flip_listed_pin(&shown_id);
                    state.reread_threads(host_id, cx);
                }
                Err(error) => {
                    let message = error.public_message();
                    state.push_toast(format!("Couldn't pin this thread: {message}"), true);
                }
            },
            cx,
        );
    }

    pub(crate) fn reread_threads(&mut self, host_id: HostId, cx: &mut Context<Self>) {
        match host_id {
            HostId::Local => self.reload_bootstrap(),
            HostId::Remote(iid) => {
                self.async_refresh.threads.host_changed(host_id);
                self.spawn_remote_resync(iid, cx);
            }
        }
    }

    pub fn move_thread(
        &self,
        from: &str,
        to: &str,
        name: &str,
        thread_id: &str,
        cx: &Context<Self>,
    ) {
        let host_id = self.host_id_for_chat(thread_id);
        let (from, to, name) = (from.to_owned(), to.to_owned(), name.to_owned());
        let thread_id = thread_id.to_owned();
        let (source, target, moved_id) = (from.clone(), to.clone(), thread_id.clone());
        let finish_move =
            move |state: &mut Self, moved: AppResult<()>, cx: &mut Context<Self>| match moved {
                Ok(()) => {
                    state.async_refresh.threads.host_changed(host_id);
                    let row = state.thread_of_chat(&thread_id);
                    let row = row.filter(|row| row.thread.thread_id == thread_id);
                    let moved: Vec<String> = row.map_or_else(
                        || vec![thread_id],
                        |row| {
                            row.chat_ids
                                .iter()
                                .filter(|id| row.host_id_for_chat(id) == host_id)
                                .cloned()
                                .collect()
                        },
                    );
                    for chat_id in &moved {
                        state.clear_project_split_if_contains(&from, chat_id);
                        state.move_browser_tabs(chat_id, chat_id, &to);
                    }
                    let active = state.active_chat_id.clone();
                    let active = active.filter(|chat_id| moved.contains(chat_id));
                    state.keep_new_thread_project();
                    let project = state.active_project.as_ref().map(|open| open.id.clone());
                    if let HostId::Remote(iid) = host_id {
                        state.spawn_remote_resync(iid, cx);
                        if let Some(chat_id) = active
                            && state.window_mode == WorkbenchWindowMode::Agent
                        {
                            state.select_chat_in_project(&to, chat_id, cx);
                        }
                    } else {
                        match (active, project) {
                            (Some(chat_id), _)
                                if state.window_mode == WorkbenchWindowMode::Agent =>
                            {
                                state.reload_bootstrap();
                                state.select_chat_in_project(&to, chat_id, cx);
                            }
                            (None, Some(project)) => {
                                state.switch_project_async_or_bootstrap(&project, cx);
                            }
                            (active, _) => state.reload_bootstrap_selecting(active),
                        }
                    }
                    state.push_toast(format!("Moved to {name}"), false);
                }
                Err(error) => state.push_toast(error.public_message(), true),
            };
        if host_id.is_remote() {
            let runtime = self.runtime.clone();
            cx.spawn(async move |state, cx| {
                let moved = runtime
                    .move_chat_on_host(host_id, &source, &target, &moved_id)
                    .await;
                let _ = state.update(cx, |state, cx| {
                    finish_move(state, moved, cx);
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.change_thread(
                move |runtime| runtime.move_chat_for_host(host_id, &source, &target, &moved_id),
                finish_move,
                cx,
            );
        }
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

    pub(in crate::state) fn spawn_remote_chat_creation(
        &self,
        host_id: HostId,
        project_id: Option<String>,
        from_draft: bool,
        cx: &mut Context<Self>,
    ) {
        let draft_tabs = if from_draft {
            self.browser_tabs_of_draft()
        } else {
            Vec::new()
        };
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = async {
                let chat_id = rt
                    .create_chat_on_host(host_id, project_id.as_deref(), None)
                    .await?;
                let snap = rt
                    .resync_snapshot_for_host(host_id, project_id, vec![chat_id.clone()])
                    .await
                    .ok();
                Ok::<_, sage_core::error::AppError>((chat_id, snap))
            }
            .await;
            let _ = this.update(cx, |s, cx| {
                if s.active_host_id() != host_id {
                    return;
                }
                match res {
                    Ok((chat_id, snap)) => {
                        if let (HostId::Remote(iid), Some(snap)) = (host_id, snap) {
                            s.apply_remote_resync_snapshot(iid, snap, cx);
                        }
                        s.finish_created_chat(from_draft, draft_tabs, chat_id, cx);
                    }
                    Err(err) => s.push_toast(format!("Could not create chat: {err}"), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::state) fn spawn_remote_attach_chat(
        &self,
        host_id: HostId,
        src_pid: String,
        target_pid: String,
        move_cid: String,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = async {
                rt.move_chat_on_host(host_id, &src_pid, &target_pid, &move_cid)
                    .await?;
                rt.resync_snapshot_for_host(
                    host_id,
                    Some(target_pid.clone()),
                    vec![move_cid.clone()],
                )
                .await
            }
            .await;
            let _ = this.update(cx, |s, cx| {
                if s.active_host_id() != host_id {
                    return;
                }
                match res {
                    Ok(snap) => {
                        if let HostId::Remote(iid) = host_id {
                            s.apply_remote_resync_snapshot(iid, snap, cx);
                        }
                        s.select_chat_in_project(&target_pid, move_cid, cx);
                    }
                    Err(err) => {
                        s.push_toast(format!("Could not attach chat to project: {err}"), true)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::state) fn resolve_draft_project(
        snap: &sage_domain::project::BootstrapSnapshot,
        chat_id: &str,
    ) -> AppResult<String> {
        snap.projects
            .iter()
            .chain(snap.unscoped_chats.iter())
            .find(|p| p.rail_chats.iter().any(|c| c.id == chat_id))
            .or(snap.project.as_ref().and_then(|ap| {
                snap.projects
                    .iter()
                    .chain(snap.unscoped_chats.iter())
                    .find(|p| p.id == ap.id)
            }))
            .map(|p| p.id.clone())
            .or_else(|| snap.project.as_ref().map(|p| p.id.clone()))
            .ok_or_else(|| {
                sage_core::error::AppError::InvalidRequest(
                    "Open a project folder before sending a prompt.".into(),
                )
            })
    }
}
