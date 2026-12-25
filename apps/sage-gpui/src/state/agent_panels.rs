//! Persistent non-modal Overview panel state, `Settings -> Chats -> Threads` Agent panel
//! preferences, and bounded right-pane Subagent tabs (owner decision 2026-12-18).

use std::collections::HashSet;

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_ui_model::{SubagentOrigin, transcript_subagents};
use sage_workbench_store::{AgentPanelPreferences, SubagentOpenTarget};

use super::subagent_ops::SubagentFrameSlot;
use super::{MAX_RIGHT_PANE_SUBAGENTS, RightPaneLens, SubagentTranscriptRequest, WorkbenchState};

impl WorkbenchState {
    /// Shows or hides Overview without touching `overlay`, so every other surface stays live.
    pub fn set_overview_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.overview_open != open {
            self.overview_open = open;
            self.sync_branch_pull_requests();
            cx.notify();
        }
    }

    /// Shows or hides the floating Overview popover of a narrow (collapsed) chat pane.
    pub fn set_overview_popover_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.overview_dock.popover_open != open {
            self.overview_dock.popover_open = open;
            self.sync_branch_pull_requests();
            cx.notify();
        }
    }

    /// Whether Overview is currently on screen: the floating popover while the owning chat is
    /// too narrow to dock it, otherwise the persistent docked panel.
    pub fn overview_visible(&self) -> bool {
        if self.window_mode != WorkbenchWindowMode::Agent {
            false
        } else if self.overview_dock.collapsed {
            self.overview_dock.popover_open
        } else {
            self.overview_open
        }
    }

    /// Titlebar / `Ctrl+Alt+O` toggle: closes from any mode, opens only in Agent mode. While
    /// the owning chat is collapsed it toggles the floating popover instead of the docked panel.
    pub fn toggle_overview(&mut self, cx: &mut Context<Self>) {
        let open_if_collapsed = !self.overview_dock.popover_open;
        self.toggle_overview_with(open_if_collapsed, cx);
    }

    /// Unified Overview toggle shared by `Ctrl+Alt+O` and the titlebar click (which supplies
    /// `PopoverDismissRegistry::should_open_on_toggle` so clicking the button closes an open
    /// floating popover cleanly instead of re-opening it on mouse-up).
    pub fn toggle_overview_with(
        &mut self,
        open_popover_if_collapsed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.window_mode == WorkbenchWindowMode::Surface {
            return;
        }
        let in_agent = self.window_mode == WorkbenchWindowMode::Agent;
        if in_agent && self.overview_dock.collapsed {
            self.set_overview_popover_open(open_popover_if_collapsed, cx);
            return;
        }
        self.set_overview_popover_open(false, cx);
        self.set_overview_open(!self.overview_open && in_agent, cx);
    }

    pub fn set_agent_panel_prefs(&mut self, prefs: AgentPanelPreferences, cx: &mut Context<Self>) {
        match self.runtime.settings().set_agent_panel_preferences(prefs) {
            Ok(saved) => self.agent_panel_prefs = saved,
            Err(err) => self.push_toast(format!("Failed to save thread setting: {err}"), true),
        }
        cx.notify();
    }

    pub(super) fn sync_open_native_subagents(&mut self, parent_chat_id: &str) {
        let tabs = self.right_pane_subagents.tabs.iter_mut();
        let mut open: Vec<_> = (self.subagent_stack.iter_mut())
            .chain(tabs.map(|(_, frame)| frame))
            .filter(|frame| {
                frame.parent_chat_id == parent_chat_id
                    && frame.identity.origin == SubagentOrigin::Native
            })
            .collect();
        let Some(parent) = self.chat_pages.get(parent_chat_id) else {
            return;
        };
        if open.is_empty() {
            return;
        }
        let turns = parent.page.turns.as_slice().iter();
        let listed = transcript_subagents(turns.map(|turn| turn.items.as_slice()), HashSet::new());
        for frame in &mut open {
            let child = Some(frame.child_thread_id.as_str());
            if let Some(row) = listed
                .iter()
                .find(|row| row.child_thread_id.as_deref() == child)
            {
                frame.ui_state = row.state;
            }
        }
    }

    /// Opens a subagent where `Settings -> Chats -> Threads` says (right-pane tab or center).
    pub fn open_subagent(&mut self, req: SubagentTranscriptRequest, cx: &mut Context<Self>) {
        match self.agent_panel_prefs.subagent_open_target {
            SubagentOpenTarget::RightPane => self.open_subagent_in_right_pane(req, cx),
            SubagentOpenTarget::Center => self.open_subagent_transcript(req, cx),
        }
    }

    pub fn open_right_pane_lens(&mut self, lens: RightPaneLens, cx: &mut Context<Self>) {
        self.prepare_right_pane_lens(lens, cx);
        if self.window_mode == WorkbenchWindowMode::Editor {
            self.switch_window_mode_preserving_origin(WorkbenchWindowMode::Agent, cx);
        }
    }

    /// Opens or focuses a closable right-pane Subagent tab; the center chat is left untouched.
    pub fn open_subagent_in_right_pane(
        &mut self,
        req: SubagentTranscriptRequest,
        cx: &mut Context<Self>,
    ) {
        let existing = self.right_pane_subagents.tabs.iter().find(|(_, v)| {
            v.parent_chat_id == req.parent_chat_id && v.child_thread_id == req.child_thread_id
        });
        if let Some(&(id, _)) = existing {
            self.open_right_pane_lens(RightPaneLens::Subagent(id), cx);
            return;
        }
        if self.right_pane_subagents.tabs.len() >= MAX_RIGHT_PANE_SUBAGENTS {
            let oldest = RightPaneLens::Subagent(self.right_pane_subagents.tabs[0].0);
            for (_, tabs, active) in &mut self.chat_right_pane_tabs.saved {
                tabs.retain(|l| *l != oldest);
                active.take_if(|l| *l == oldest);
            }
            self.close_right_pane_tab(oldest, cx);
        }
        let (frame, load) = self.build_subagent_frame(req, None);
        self.right_pane_subagents.next_id += 1;
        let id = self.right_pane_subagents.next_id;
        self.right_pane_subagents.tabs.push((id, frame));
        self.open_right_pane_lens(RightPaneLens::Subagent(id), cx);
        if let Some(load) = load {
            self.spawn_child_transcript_load(load, SubagentFrameSlot::RightPane(id), cx);
        }
    }
}
