//! Two-chat split pane reducer wiring and persistence for `WorkbenchState`.

use gpui::Context;
use sage_ui_model::{AgentChatSplitIntent, reduce_agent_chat_split};

use super::WorkbenchState;

impl WorkbenchState {
    /// Opens `chat_id` in the secondary split slot. Refuses private/1-chat projects without
    /// destroying the user's current project view.
    pub fn open_chat_to_side_in_project(
        &mut self,
        project_id: &str,
        chat_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        let same_project = self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id);
        if !same_project {
            let sibling = self
                .all_chat_containers()
                .find(|p| p.id == project_id)
                .and_then(|p| p.rail_chats.iter().find(|c| c.id != chat_id))
                .map(|c| c.id.clone());
            let Some(primary_sibling) = sibling else {
                self.push_toast(
                    "Split view needs at least two chats in the same project.",
                    false,
                );
                cx.notify();
                return false;
            };
            if !self.ensure_project_active_selecting(project_id, Some(primary_sibling), cx) {
                return false;
            }
        }
        self.open_chat_to_side(chat_id.clone(), cx);
        self.select_chat(chat_id, cx);
        true
    }

    pub(super) fn apply_chat_focus(&mut self, chat_id: String, cx: &mut Context<Self>) {
        if let (Some(project), Some(split)) = (&self.active_project, &self.split_chats) {
            let next = reduce_agent_chat_split(
                &project.id,
                Some(split),
                AgentChatSplitIntent::ReplaceFocused {
                    focused_chat_id: self.active_chat_id.clone(),
                    next_chat_id: chat_id.clone(),
                },
            );
            if next.changed {
                self.split_chats = next.pair.clone();
                if let Some(pair) = next.pair
                    && !self.is_transient_delegated_child(&pair.primary_chat_id)
                    && !self.is_transient_delegated_child(&pair.secondary_chat_id)
                {
                    let _ = self.runtime.settings().set_agent_chat_split(pair);
                }
            }
        }
        if let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone())
            && !self.is_transient_delegated_child(&chat_id)
        {
            self.runtime.persist_active_chat_id(&pid, &chat_id);
        }
        self.active_chat_id = Some(chat_id);
        self.sync_right_pane_tabs();
        self.reload_visible_chats(cx);
        self.refresh_visible_delegated_subthreads_async(cx);
        self.sync_active_selection_fields();
    }

    /// Clears a project's persisted split whenever a chat inside that split is archived, moved,
    /// or deleted — even if that project is not currently active.
    pub fn clear_project_split_if_contains(&mut self, project_id: &str, chat_id: &str) {
        if let Ok(Some(pair)) = self.runtime.settings().agent_chat_split(project_id)
            && (pair.primary_chat_id == chat_id || pair.secondary_chat_id == chat_id)
        {
            let _ = self.runtime.settings().clear_agent_chat_split(project_id);
        }
        if self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id)
            && self
                .split_chats
                .as_ref()
                .is_some_and(|s| s.primary_chat_id == chat_id || s.secondary_chat_id == chat_id)
        {
            let survivor = self.split_chats.as_ref().map(|s| {
                if s.primary_chat_id == chat_id {
                    s.secondary_chat_id.clone()
                } else {
                    s.primary_chat_id.clone()
                }
            });
            self.split_chats = None;
            if let Some(surv) = survivor {
                self.active_chat_id = Some(surv);
            }
        }
    }

    pub fn open_chat_to_side(&mut self, target_chat_id: String, cx: &mut Context<Self>) {
        let Some(project) = &self.active_project else {
            return;
        };
        let Some(focused) = self.active_chat_id.clone() else {
            self.select_chat(target_chat_id, cx);
            return;
        };
        let transition = reduce_agent_chat_split(
            &project.id,
            self.split_chats.as_ref(),
            AgentChatSplitIntent::OpenToSide {
                focused_chat_id: focused,
                target_chat_id,
            },
        );
        if transition.changed {
            self.split_chats = transition.pair.clone();
            if let Some(pair) = transition.pair
                && !self.is_transient_delegated_child(&pair.primary_chat_id)
                && !self.is_transient_delegated_child(&pair.secondary_chat_id)
                && let Err(err) = self.runtime.settings().set_agent_chat_split(pair)
            {
                self.push_toast(format!("Could not persist split: {err}"), true);
            }
            self.set_right_pane(self.right_pane_open, false, cx);
            self.reload_visible_chats(cx);
            self.refresh_visible_delegated_subthreads_async(cx);
            cx.notify();
        }
    }

    pub fn swap_split_chats(&mut self, cx: &mut Context<Self>) {
        let Some(project) = &self.active_project else {
            return;
        };
        let transition = reduce_agent_chat_split(
            &project.id,
            self.split_chats.as_ref(),
            AgentChatSplitIntent::SwapPanes,
        );
        if transition.changed {
            self.split_chats = transition.pair.clone();
            if let Some(pair) = transition.pair
                && !self.is_transient_delegated_child(&pair.primary_chat_id)
                && !self.is_transient_delegated_child(&pair.secondary_chat_id)
                && let Err(err) = self.runtime.settings().set_agent_chat_split(pair)
            {
                self.push_toast(format!("Could not persist split: {err}"), true);
            }
            cx.notify();
        }
    }

    pub fn close_split_slot(&mut self, closing_chat_id: &str, cx: &mut Context<Self>) {
        let Some(project) = &self.active_project else {
            self.split_chats = None;
            cx.notify();
            return;
        };
        let transition = reduce_agent_chat_split(
            &project.id,
            self.split_chats.as_ref(),
            AgentChatSplitIntent::CloseSlot {
                closing_chat_id: closing_chat_id.to_owned(),
            },
        );
        if transition.changed {
            self.split_chats = transition.pair;
            if let Err(err) = self.runtime.settings().clear_agent_chat_split(&project.id) {
                self.push_toast(format!("Could not clear split: {err}"), true);
            }
            if let Some(survivor) = transition.survivor {
                self.reset_per_chat_transients(&survivor);
                self.active_chat_id = Some(survivor);
                self.sync_right_pane_tabs();
            }
            self.reload_visible_chats(cx);
            self.refresh_visible_delegated_subthreads_async(cx);
            self.sync_active_selection_fields();
            cx.notify();
        }
    }
}
