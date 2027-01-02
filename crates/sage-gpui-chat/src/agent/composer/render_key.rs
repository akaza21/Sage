//! Compact fingerprint for `ComposerView` state-observation gating (`#1422`).
//!
//! Prevents unrelated `WorkbenchState` notifications (streaming tokens, background polls,
//! or hidden-pane updates) from spuriously re-rendering `ComposerView`.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use sage_acp_protocol::access_mode::SessionAccessMode;

use super::context_popover::chat_context_usage;
use super::target::slot_project;
use crate::agent::{ChatSlot, resolve_slot_chat_id, slot_chat_key};
use sage_gpui_core::state::WorkbenchState;

/// Computes a fast fingerprint of every `WorkbenchState` slice rendered by `ComposerView`.
/// Returns `None` when the composer's slot is off-screen (hidden in another window mode).
pub(super) fn composer_state_fingerprint(state: &WorkbenchState, slot: ChatSlot) -> Option<u64> {
    let on_screen = match slot {
        ChatSlot::NewThread => {
            state.window_mode == sage_domain::chat::WorkbenchWindowMode::Surface
                || slot.is_on_screen(state)
        }
        _ => slot.is_on_screen(state),
    };
    if !on_screen {
        return None;
    }
    let chat_key = slot_chat_key(state, slot);
    let chat_id = resolve_slot_chat_id(state, slot);
    let project_id = slot_project(state, slot).map(|p| p.id);
    let sel = state.selection_for_chat(&chat_key);
    let cur_h = sel
        .harness_id
        .as_deref()
        .and_then(|hid| state.harnesses.iter().find(|h| h.id == hid))
        .or_else(|| state.selected_harness());
    let models = cur_h.map_or(&[][..], |h| state.cached_models_for_harness(&h.id));
    let access_mode: SessionAccessMode = state.effective_access_mode_for(&chat_key, false);
    let palette = state.palette();
    let usage = chat_context_usage(state, &chat_key);
    let mut h = DefaultHasher::new();
    (state.window_mode as u8).hash(&mut h);
    state.is_covered().hash(&mut h);
    palette.is_dark.hash(&mut h);
    palette.accent.h.to_bits().hash(&mut h);
    state.active_host_id().hash(&mut h);
    state.local_device_name().hash(&mut h);
    state.hosts.hosts_revision.hash(&mut h);
    state
        .is_host_connected(&state.host_id_for_chat(&chat_key))
        .hash(&mut h);
    state.right_pane_open.hash(&mut h);
    state.split_chats.is_some().hash(&mut h);
    chat_key.hash(&mut h);
    chat_id.hash(&mut h);
    project_id.hash(&mut h);
    state.composer_drafts.get(&chat_key).hash(&mut h);
    state.restored_drafts.get(&chat_key).hash(&mut h);
    state.is_chat_busy(&chat_key).hash(&mut h);
    for att in state.attachments_for(&chat_key) {
        att.id.hash(&mut h);
        att.label.hash(&mut h);
    }
    for chip in state.context_chips_for(&chat_key) {
        chip.id.hash(&mut h);
        chip.label.hash(&mut h);
    }
    for q in state.queued_prompts_for(&chat_key) {
        q.id.hash(&mut h);
        q.text.hash(&mut h);
    }
    state.last_send_errors.get(&chat_key).hash(&mut h);
    sel.harness_id.hash(&mut h);
    sel.model_id.hash(&mut h);
    sel.effort.hash(&mut h);
    sel.access_mode.map(|m| m as u8).hash(&mut h);
    (access_mode as u8).hash(&mut h);
    state.harnesses.len().hash(&mut h);
    if let Some(harness) = cur_h {
        harness.id.hash(&mut h);
        harness.install_state.hash(&mut h);
    }
    models.len().hash(&mut h);
    state.projects.len().hash(&mut h);
    state.git_revision.hash(&mut h);
    state.composer_focus_seq.hash(&mut h);
    state.voice_state.status_rev.hash(&mut h);
    state.voice_state.dictating_chat_id.hash(&mut h);
    state.voice_state.stopping.hash(&mut h);
    state.voice_dictation_insert.hash(&mut h);
    usage.used().hash(&mut h);
    usage.pct().hash(&mut h);
    Some(h.finish())
}

impl super::ComposerView {
    pub(super) fn replace_draft(
        &mut self,
        text: &str,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if text.is_empty() {
            let old_key = self.active_chat_key.clone();
            let cur_key = self.chat_key(cx);
            self.active_chat_key = cur_key.clone();
            self.state.update(cx, |s, _| {
                s.composer_drafts.remove(&old_key);
                s.composer_drafts.remove(&cur_key);
            });
            self.textarea
                .update(cx, |ta, cx| ta.set_value("", window, cx));
        } else {
            super::queued::set_textarea_value_at_end(&self.textarea, text.to_owned(), window, cx);
        }
        self.persist_current_draft(cx);
    }

    pub fn set_draft(
        &mut self,
        text: &str,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.replace_draft(text, window, cx);
        self.close_popover(window, cx);
    }

    pub(super) fn set_model_flyout(
        &mut self,
        flyout: super::ModelFlyout,
        from_hover: bool,
        cx: &mut gpui::Context<Self>,
    ) {
        let next_hover = from_hover && flyout != super::ModelFlyout::None;
        if self.model_flyout != flyout || self.flyout_from_hover != next_hover {
            self.model_flyout = flyout;
            self.flyout_from_hover = next_hover;
            cx.notify();
        }
    }

    pub(super) fn close_popover(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.close_popover_silent(cx);
        self.focus_text(window, cx);
    }

    pub(super) fn close_popover_silent(&mut self, cx: &mut gpui::Context<Self>) {
        self.reset_menus();
        cx.notify();
    }

    pub(super) fn reset_menus(&mut self) {
        self.active_popover = None;
        self.browsing_harness_id = None;
        self.project_anchor_hero = false;
        self.model_flyout = super::ModelFlyout::None;
        self.flyout_from_hover = false;
        self.confirm_full_access = false;
        self.inline_selected_idx = 0;
        self.inline_navigated = false;
    }

    pub(super) fn dismiss_popover_silent_if_open(&mut self, cx: &mut gpui::Context<Self>) -> bool {
        if self.active_popover.is_none() {
            return false;
        }
        self.close_popover_silent(cx);
        true
    }
}
