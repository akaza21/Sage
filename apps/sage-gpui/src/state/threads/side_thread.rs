use gpui::{AppContext as _, Context};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::AppResult;
use sage_host_protocol::id::HostId;

use crate::state::{WorkbenchState, composer::resolve_harness_access_mode};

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
        let mut side_chats = row.side_chats.iter().map(|chat| &chat.chat_id);
        let empty = side_chats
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
        let harness = self.harnesses.iter().find(|h| Some(&h.id) == harness);
        let binding = harness.and_then(|h| h.binding_id.clone());
        let runtime = self.runtime.clone();
        let host_id = self.host_id_for_chat(&main_chat_id);
        let parent_id = main_chat_id.clone();
        cx.spawn(async move |this, cx| {
            let created = if host_id.is_local() {
                cx.background_spawn(async move {
                    let access = chosen_access
                        .or_else(|| {
                            let binding = binding.unwrap_or_default();
                            runtime.saved_access_mode_for_host(
                                host_id,
                                &project_id,
                                &parent_id,
                                &binding,
                            )
                        })
                        .or(shown_access);
                    let is_new = empty.is_none();
                    let chat_id = match empty {
                        Some(chat_id) => chat_id,
                        None => runtime.create_chat_for_host(
                            host_id,
                            Some(&project_id),
                            Some(&parent_id),
                        )?,
                    };
                    AppResult::Ok((chat_id, is_new, access))
                })
                .await
            } else {
                let is_new = empty.is_none();
                let res = match empty {
                    Some(chat_id) => Ok(chat_id),
                    None => {
                        runtime
                            .create_chat_on_host(host_id, Some(&project_id), Some(&parent_id))
                            .await
                    }
                };
                res.map(|chat_id| (chat_id, is_new, chosen_access.or(shown_access)))
            };
            let _ = this.update(cx, |state, cx| {
                state.fork_rewind_in_flight.remove(&main_chat_id);
                match created {
                    Ok((chat_id, is_new, access)) => {
                        let harness = selection.harness_id.as_ref();
                        let harness = state.harnesses.iter().find(|h| Some(&h.id) == harness);
                        let admitted = harness.map_or(&[][..], |h| &h.access_modes);
                        let access = access.unwrap_or(SessionAccessMode::ReadOnly);
                        let access = resolve_harness_access_mode(admitted, Some(access), false);
                        let access = state.clamp_access_mode_for_host(host_id, access);
                        selection.access_mode = Some(access);
                        state.insert_chat_selection(chat_id.clone(), selection);
                        if is_new {
                            let list = &mut state.async_refresh.threads.list;
                            list.add_side_chat(&main_chat_id, &chat_id);
                        }
                        let still_open = state.active_chat_id == Some(opened_from);
                        if let HostId::Remote(iid) = host_id {
                            state.spawn_remote_resync(iid, cx);
                        } else {
                            state.reload_bootstrap_selecting(state.active_chat_id.clone());
                        }
                        state.select_access_mode_for_chat(&chat_id, Some(access), cx);
                        if still_open {
                            state.select_chat(chat_id, cx);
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
}
