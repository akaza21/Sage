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
        let empty = row
            .side_chats
            .iter()
            .find(|chat| {
                chat.host_id == target_host
                    && self.is_unstarted_draft_chat(&chat.chat_id)
                    && !self.holds_unsent_content(&chat.chat_id)
            })
            .cloned();
        let (target_project_id, target_project_name) = if let Some(side) = &empty {
            let pid = (!side.project_id.is_empty()).then(|| side.project_id.clone());
            (pid, None)
        } else if is_cross_host {
            self.pick_project_on_host(target_host, row.thread.project_name.as_deref())
        } else {
            (
                Some(row.thread.project_id.clone()),
                row.thread.project_name.clone(),
            )
        };
        let empty_chat_id = empty.map(|side| side.chat_id);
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
            let is_new = empty_chat_id.is_none();
            let created = if target_host.is_local() {
                let rt = runtime.clone();
                let pid = create_project_id.clone();
                let parent = parent_id.clone();
                cx.background_spawn(async move {
                    let access = chosen_access
                        .or_else(|| {
                            (!is_cross_host).then(|| {
                                let binding = binding.unwrap_or_default();
                                rt.saved_access_mode_for_host(
                                    target_host,
                                    &parent_project_id,
                                    &parent,
                                    &binding,
                                )
                            })?
                        })
                        .or(shown_access);
                    let chat_id = match empty_chat_id {
                        Some(chat_id) => chat_id,
                        None => rt.create_chat_for_host(
                            target_host,
                            pid.as_deref(),
                            (!is_cross_host).then_some(parent.as_str()),
                        )?,
                    };
                    AppResult::Ok((chat_id, access))
                })
                .await
            } else {
                let res = match empty_chat_id {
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
                res.map(|chat_id| (chat_id, chosen_access.or(shown_access)))
            };
            let (resolved_project_id, resolved_project_name) = match &created {
                Ok((chat_id, _)) => match create_project_id {
                    Some(pid) => (Some(pid), target_project_name),
                    None => {
                        let rt = runtime.clone();
                        let cid = chat_id.clone();
                        cx.background_spawn(async move {
                            rt.list_threads_for_host(target_host, Some(&[cid]))
                                .ok()
                                .and_then(|mut rows| rows.pop())
                                .map(|r| (Some(r.project_id), r.project_name))
                                .unwrap_or((None, None))
                        })
                        .await
                    }
                },
                Err(_) => (None, None),
            };
            let created = match created {
                Ok((chat_id, access)) if is_cross_host && is_new => {
                    let link = CrossHostSideThread {
                        chat_id: chat_id.clone(),
                        child_host_id: host_id_to_key(target_host),
                        parent_thread_id: parent_id.clone(),
                        parent_host_id: host_id_to_key(parent_host),
                        created_at_ms: now_millis(),
                    };
                    let rt = runtime.clone();
                    let to_save = link.clone();
                    let saved = cx
                        .background_spawn(async move {
                            rt.settings().link_cross_host_side_thread(&to_save)
                        })
                        .await;
                    match saved {
                        Ok(()) => Ok((chat_id, access, Some(link))),
                        Err(err) => {
                            if let Some(pid) = resolved_project_id.clone() {
                                if target_host.is_local() {
                                    let rt = runtime.clone();
                                    let cid = chat_id.clone();
                                    let _ = cx
                                        .background_spawn(async move {
                                            rt.archive_chat_for_host(target_host, &pid, &cid)
                                        })
                                        .await;
                                } else {
                                    let _ = runtime
                                        .archive_chat_on_host(target_host, &pid, &chat_id)
                                        .await;
                                }
                            }
                            Err(err)
                        }
                    }
                }
                Ok((chat_id, access)) => Ok((chat_id, access, None)),
                Err(err) => Err(err),
            };
            let _ = this.update(cx, |state, cx| {
                state.fork_rewind_in_flight.remove(&main_chat_id);
                match created {
                    Ok((chat_id, access, saved_link)) => {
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
                            if let Some(link) = saved_link {
                                state.ensure_cross_host_links_loaded();
                                let pid = resolved_project_id.clone().unwrap_or_default();
                                state.async_refresh.threads.list.add_cross_host_side_chat(
                                    link,
                                    pid,
                                    resolved_project_name.clone(),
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
                                if let Some(pid) = resolved_project_id.as_deref() {
                                    state.open_chat_of_host(target_host, pid, chat_id, cx);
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
        let Some(name) = preferred_name else {
            return (None, None);
        };
        if let Some(p) = self
            .projects_on(host_id)
            .iter()
            .find(|p| !p.worktree_deleted && p.name == name)
        {
            return (Some(p.id.clone()), Some(p.name.clone()));
        }
        if let HostId::Remote(iid) = host_id
            && let Some(rows) = self.hosts.cached_threads.get(&iid)
            && let Some(r) = rows
                .iter()
                .find(|r| r.thread.project_name.as_deref() == Some(name))
        {
            return (
                Some(r.thread.project_id.clone()),
                r.thread.project_name.clone(),
            );
        }
        (None, None)
    }
}
