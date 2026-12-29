use gpui::{AppContext as _, Context};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::AppResult;
use sage_core::time::now_millis;
use sage_host_protocol::id::HostId;
use sage_workbench_store::CrossHostSideThread;

use super::cross_host::host_id_to_key;
use crate::state::{WorkbenchState, composer::resolve_harness_access_mode};

impl WorkbenchState {
    pub(crate) fn start_side_thread(&mut self, cx: &mut Context<Self>) {
        let Some(opened_from) = self.active_chat_id.clone() else {
            return;
        };
        let Some(row) = self.thread_of_chat(&opened_from) else {
            return;
        };
        let parent_host = row.host_id;
        self.start_side_thread_on_host(parent_host, cx);
    }

    pub fn start_side_thread_on_host(&mut self, target_host: HostId, cx: &mut Context<Self>) {
        let Some(opened_from) = self.active_chat_id.clone() else {
            return;
        };
        let Some(row) = self.thread_of_chat(&opened_from).cloned() else {
            return;
        };
        let parent_host = row.host_id;
        if target_host != parent_host && !self.is_host_connected(&target_host) {
            let notice = self.not_connected_words(&target_host);
            self.push_toast(notice, true);
            cx.notify();
            return;
        }
        let main_chat_id = row.thread.thread_id.clone();
        let is_cross_host = target_host != parent_host;
        let (target_project_id, target_project_name) = if is_cross_host {
            self.pick_project_on_host(target_host, row.thread.project_name.as_deref())
        } else {
            (
                Some(row.thread.project_id.clone()),
                row.thread.project_name.clone(),
            )
        };
        let empty = row
            .side_chats
            .iter()
            .filter(|chat| chat.host_id == target_host)
            .map(|chat| &chat.chat_id)
            .find(|id| self.is_unstarted_draft_chat(id) && !self.holds_unsent_content(id))
            .cloned();
        if !self.fork_rewind_in_flight.insert(main_chat_id.clone()) {
            return;
        }
        self.seed_chat_selection_from_page(&main_chat_id);
        let mut selection = self.selection_for_chat(&main_chat_id);
        let is_shown =
            opened_from == main_chat_id || self.chat_selections.contains_key(&main_chat_id);
        let shown_access = is_shown.then(|| self.effective_access_mode_for(&main_chat_id, false));
        let chosen_access = selection.access_mode.and(shown_access);
        let harness = selection.harness_id.as_ref();
        let harness = self
            .harnesses_on(target_host)
            .iter()
            .find(|h| Some(&h.id) == harness);
        let binding = harness.and_then(|h| h.binding_id.clone());
        let runtime = self.runtime.clone();
        let parent_id = main_chat_id.clone();
        let parent_project_id = row.thread.project_id.clone();
        let create_project_id = target_project_id.clone();
        cx.spawn(async move |this, cx| {
            let created = if target_host.is_local() {
                cx.background_spawn(async move {
                    let access = chosen_access
                        .or_else(|| {
                            (!is_cross_host).then(|| {
                                let binding = binding.unwrap_or_default();
                                runtime.saved_access_mode_for_host(
                                    target_host,
                                    &parent_project_id,
                                    &parent_id,
                                    &binding,
                                )
                            })?
                        })
                        .or(shown_access);
                    let is_new = empty.is_none();
                    let chat_id = match empty {
                        Some(chat_id) => chat_id,
                        None => runtime.create_chat_for_host(
                            target_host,
                            create_project_id.as_deref(),
                            (!is_cross_host).then_some(parent_id.as_str()),
                        )?,
                    };
                    if is_cross_host && is_new {
                        runtime
                            .settings()
                            .link_cross_host_side_thread(&CrossHostSideThread {
                                chat_id: chat_id.clone(),
                                child_host_id: host_id_to_key(target_host),
                                parent_thread_id: parent_id.clone(),
                                parent_host_id: host_id_to_key(parent_host),
                                created_at_ms: now_millis(),
                            })?;
                    }
                    AppResult::Ok((chat_id, is_new, access))
                })
                .await
            } else {
                let is_new = empty.is_none();
                let res = match empty {
                    Some(chat_id) => Ok(chat_id),
                    None => {
                        runtime
                            .create_chat_on_host(
                                target_host,
                                create_project_id.as_deref(),
                                (!is_cross_host).then_some(parent_id.as_str()),
                            )
                            .await
                    }
                };
                match res {
                    Ok(chat_id) => {
                        if is_cross_host && is_new {
                            let link = CrossHostSideThread {
                                chat_id: chat_id.clone(),
                                child_host_id: host_id_to_key(target_host),
                                parent_thread_id: parent_id.clone(),
                                parent_host_id: host_id_to_key(parent_host),
                                created_at_ms: now_millis(),
                            };
                            if let Err(err) = runtime.settings().link_cross_host_side_thread(&link)
                            {
                                Err(err)
                            } else {
                                Ok((chat_id, is_new, chosen_access.or(shown_access)))
                            }
                        } else {
                            Ok((chat_id, is_new, chosen_access.or(shown_access)))
                        }
                    }
                    Err(err) => Err(err),
                }
            };
            let _ = this.update(cx, |state, cx| {
                state.fork_rewind_in_flight.remove(&main_chat_id);
                match created {
                    Ok((chat_id, is_new, access)) => {
                        let harness = selection.harness_id.as_ref();
                        let harness = state
                            .harnesses_on(target_host)
                            .iter()
                            .find(|h| Some(&h.id) == harness);
                        let admitted = harness.map_or(&[][..], |h| &h.access_modes);
                        let access = access.unwrap_or(SessionAccessMode::ReadOnly);
                        let access = resolve_harness_access_mode(admitted, Some(access), false);
                        let access = state.clamp_access_mode_for_host(target_host, access);
                        selection.access_mode = Some(access);
                        state.insert_chat_selection(chat_id.clone(), selection);
                        if is_new {
                            if is_cross_host {
                                let link = CrossHostSideThread {
                                    chat_id: chat_id.clone(),
                                    child_host_id: host_id_to_key(target_host),
                                    parent_thread_id: main_chat_id.clone(),
                                    parent_host_id: host_id_to_key(parent_host),
                                    created_at_ms: now_millis(),
                                };
                                let pid = target_project_id.clone().unwrap_or_default();
                                state.async_refresh.threads.list.add_cross_host_side_chat(
                                    link,
                                    pid,
                                    target_project_name.clone(),
                                    target_host,
                                );
                            } else {
                                state
                                    .async_refresh
                                    .threads
                                    .list
                                    .add_side_chat(&main_chat_id, &chat_id);
                            }
                        }
                        let still_open = state.active_chat_id == Some(opened_from);
                        if let HostId::Remote(iid) = target_host {
                            state.spawn_remote_resync(iid, cx);
                        } else if state.active_host_id() == HostId::Local {
                            state.reload_bootstrap_selecting(state.active_chat_id.clone());
                        } else {
                            state.reload_bootstrap_async(None, cx);
                        }
                        state.select_access_mode_for_chat(&chat_id, Some(access), cx);
                        if still_open {
                            if is_cross_host {
                                if let Some(pid) = target_project_id.as_deref() {
                                    state.open_chat_of_host(target_host, pid, chat_id, cx);
                                } else {
                                    state.switch_host(target_host, cx);
                                    state.select_chat(chat_id, cx);
                                }
                            } else {
                                state.select_chat(chat_id, cx);
                            }
                        }
                    }
                    Err(error) => {
                        state.push_toast(
                            format!("Could not start a side thread. {}", error.public_message()),
                            true,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick_project_on_host(
        &self,
        host_id: HostId,
        preferred_name: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        let projects = self.projects_on(host_id);
        let chosen = preferred_name
            .and_then(|name| {
                projects
                    .iter()
                    .find(|p| !p.worktree_deleted && p.name == name)
            })
            .or_else(|| {
                if host_id == self.active_host_id() {
                    self.active_project.as_ref().and_then(|active| {
                        projects
                            .iter()
                            .find(|p| p.id == active.id && !p.worktree_deleted)
                    })
                } else {
                    self.hosts
                        .workspaces
                        .get(&host_id)
                        .and_then(|ws| ws.active_project.as_ref())
                        .and_then(|active| {
                            projects
                                .iter()
                                .find(|p| p.id == active.id && !p.worktree_deleted)
                        })
                }
            })
            .or_else(|| projects.iter().find(|p| !p.worktree_deleted));
        if let Some(p) = chosen {
            return (Some(p.id.clone()), Some(p.name.clone()));
        }
        if let HostId::Remote(iid) = host_id
            && let Some(rows) = self.hosts.cached_threads.get(&iid)
        {
            let matched = preferred_name
                .and_then(|name| {
                    rows.iter()
                        .find(|r| r.thread.project_name.as_deref() == Some(name))
                })
                .or_else(|| rows.iter().find(|r| r.thread.project_name.is_some()))
                .or_else(|| rows.first());
            if let Some(r) = matched {
                return (
                    Some(r.thread.project_id.clone()),
                    r.thread.project_name.clone(),
                );
            }
        }
        (None, None)
    }
}
