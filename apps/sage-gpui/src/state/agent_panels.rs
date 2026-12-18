//! Persistent non-modal Overview panel state, `Settings -> Chats -> Threads` Agent panel
//! preferences, and bounded right-pane Subagent tabs (owner decision 2026-12-18).

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::{AgentPanelPreferences, SubagentOpenTarget};

use super::subagent_ops::SubagentFrameSlot;
use super::{MAX_RIGHT_PANE_SUBAGENTS, RightPaneLens, SubagentTranscriptRequest, WorkbenchState};

impl WorkbenchState {
    /// Shows or hides Overview without touching `overlay`, so every other surface stays live.
    pub fn set_overview_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.overview_open != open {
            self.overview_open = open;
            cx.notify();
        }
    }

    /// Titlebar / `Ctrl+Alt+O` toggle: closes from any mode, opens only in Agent mode.
    pub fn toggle_overview(&mut self, cx: &mut Context<Self>) {
        let open = !self.overview_open && self.window_mode == WorkbenchWindowMode::Agent;
        self.set_overview_open(open, cx);
    }

    pub fn set_agent_panel_prefs(&mut self, prefs: AgentPanelPreferences, cx: &mut Context<Self>) {
        match self.runtime.settings().set_agent_panel_preferences(prefs) {
            Ok(saved) => self.agent_panel_prefs = saved,
            Err(err) => self.push_toast(format!("Failed to save thread setting: {err}"), true),
        }
        cx.notify();
    }

    /// Opens a subagent where `Settings -> Chats -> Threads` says (right-pane tab or center).
    pub fn open_subagent(&mut self, req: SubagentTranscriptRequest, cx: &mut Context<Self>) {
        match self.agent_panel_prefs.subagent_open_target {
            SubagentOpenTarget::RightPane => self.open_subagent_in_right_pane(req, cx),
            SubagentOpenTarget::Center => self.open_subagent_transcript(req, cx),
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
            for (_, tabs, active) in &mut self.right_pane_tabs_by_chat {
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
