//! Chat-pane Find match cache, navigation, approval shortcut, and shimmer timer helpers.

use gpui::{Context, Window};

use super::ChatPane;
use super::approval::deny_and_send_alternative;
use super::find_registry::RenderedFindRegistry;
use super::scroll_owner::TranscriptScrollOwner;
use crate::agent::{ChatSlot, EDITOR_CHAT_WIDTH};
use sage_gpui_core::state::{PermissionTarget, WorkbenchState};

pub(super) fn resolve_pane_harness_brand(
    s: &sage_gpui_core::state::WorkbenchState,
    loaded: Option<&sage_gpui_core::state::LoadedChat>,
    chat_key: &str,
) -> Option<sage_domain::harness::HarnessBrand> {
    loaded
        .and_then(|l| l.page.sessions.as_slice().last())
        .and_then(|sess| {
            let bid = sess.binding_id.as_str();
            s.harnesses
                .iter()
                .find(|h| h.binding_id.as_deref() == Some(bid) || h.id == bid)
                .and_then(|h| h.brand)
        })
        .or_else(|| s.harness_for_chat(chat_key).and_then(|h| h.brand))
}

impl ChatPane {
    pub(super) fn submit_pending_approval_alternative(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.submit_pending_question_answer(win, cx) {
            return;
        }
        let target = self.drawn_request(cx);
        if let Some(target) = target.and_then(PermissionTarget::of_listed) {
            deny_and_send_alternative(&self.state, &target, &self.approval_input, win, cx);
        }
    }

    pub(super) fn clear_transient_state(&mut self, cx: &mut Context<Self>) {
        self.answering.missing_answer = None;
        self.thought_overrides.clear();
        self.expanded_prompts.clear();
        self.shell_overrides.clear();
        self.diff_overrides.clear();
        self.tool_group_overrides.clear();
        self.expanded_turns.clear();
        self.rewind_menu_turn_id = None;
        self.collapsed_image_strips.clear();
        self.images = Default::default();
        self.artifact_card_cache = Default::default();
        let scope = self.scope();
        self.earlier_turns.clear();
        self.prep_cache.clear();
        self.find.forget_chat(scope, cx);
        self.last_live_turn_id = None;
        self.had_pending_send = false;
        self.resize_anchor = Default::default();
        self.turn_window.release_scope(scope, cx);
        self.turn_window = Default::default();
        self.transcript_local_rev = self.transcript_local_rev.wrapping_add(1);
        self.question_choices.clear();
        self.question_inputs.clear();
        self.question_input_subs.clear();
        self.answering.selected = None;
        self.answering.picked = None;
        self.last_approval_request_id = None;
        self.selection.clear();
        self.follow_bottom.reset();
        self.room_below = Default::default();
        super::image_budget::release_image_scope(scope, None, cx);
        TranscriptScrollOwner::clear_scope(scope, cx);
        RenderedFindRegistry::clear_scope(scope, cx);
    }
    pub(super) fn wire_subscriptions(
        state: &gpui::Entity<WorkbenchState>,
        approval_input: &gpui::Entity<gpui_component::input::InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::Subscription> {
        let release_sub = cx.on_release(|this, cx| {
            let scope = this.scope();
            this.shimmer_clock
                .update(cx, |clock, cx| clock.sync(false, cx));
            this.age_clock.update(cx, |clock, cx| clock.sync(false, cx));
            this.turn_window.release_scope(scope, cx);
            this.find.forget_chat(scope, cx);
            super::image_budget::release_image_scope(scope, None, cx);
            TranscriptScrollOwner::clear_scope(scope, cx);
            RenderedFindRegistry::release_scope(scope, cx);
            super::selectable_md::ActiveSelectionScope::release_scope(scope, cx);
        });
        let state_sub = cx.observe_in(state, window, |this, st, win, cx| {
            let show_find = this.find_is_shown(cx);
            let next_sig = {
                let snap = st.read(cx);
                super::render_key::chat_pane_state_sig(snap, this.slot, show_find)
            };
            let Some(sig) = next_sig else {
                this.last_state_sig = None;
                this.shimmer_clock
                    .update(cx, |clock, cx| clock.sync(false, cx));
                this.age_clock.update(cx, |clock, cx| clock.sync(false, cx));
                return;
            };
            if this.last_state_sig == Some(sig) {
                return;
            }
            this.last_state_sig = Some(sig);
            this.sync_find_open(show_find, win, cx);
            cx.notify();
        });
        let focus_sub = cx.on_focus_lost(window, Self::keep_transcript_focus);
        let approval_sub = cx.subscribe_in(
            approval_input,
            window,
            |this, _, ev: &gpui_component::input::InputEvent, w, cx| match ev {
                gpui_component::input::InputEvent::Change => cx.notify(),
                gpui_component::input::InputEvent::PressEnter { .. } => {
                    this.submit_pending_approval_alternative(w, cx)
                }
                _ => {}
            },
        );
        vec![release_sub, state_sub, approval_sub, focus_sub]
    }

    pub(super) fn transcript_signature(
        &self,
        chat_id: Option<&str>,
        show_find: bool,
        cx: &gpui::App,
    ) -> u64 {
        let local = super::render_key::TranscriptLocalSig {
            earlier_revision: self.earlier_turns.revision,
            newest_unloaded: self.earlier_turns.newest_unloaded,
            older_running: self.earlier_turns.older.is_running,
            older_has_error: self.earlier_turns.older.error.is_some(),
            newer_running: self.earlier_turns.newer.is_running,
            newer_has_error: self.earlier_turns.newer.error.is_some(),
            rewind_menu_turn_id: self.rewind_menu_turn_id.as_deref(),
            measured_width_bits: self
                .resize_anchor
                .measured_width()
                .map(|w| f32::from(w).to_bits()),
            transcript_local_rev: self.transcript_local_rev,
            parent_exists_rev: self.prep_cache.parent_exists_rev,
            images_rev: self.images.revision,
            artifact_card_rev: self.artifact_card_cache.revision,
            thought_overrides: &self.thought_overrides,
            shell_overrides: &self.shell_overrides,
            diff_overrides: &self.diff_overrides,
            tool_group_overrides: &self.tool_group_overrides,
            expanded_prompts: &self.expanded_prompts,
            expanded_turns: &self.expanded_turns,
            collapsed_image_strips: &self.collapsed_image_strips,
            show_find,
            find_current: self.find.current(),
            find_query: self.find.query(),
            has_active_selection: self.selection.active_selection.is_some(),
            has_pending_mark: self.selection.pending.is_some(),
            has_selection_composer: self.selection.composer.is_some(),
            touched_turns_len: self.turn_window.touched.len(),
        };
        super::render_key::transcript_state_sig(&local, self.state.read(cx), chat_id)
    }
}

pub(super) fn slot_width(state: &WorkbenchState, slot: ChatSlot, viewport_w: f32) -> (bool, f32) {
    if slot == ChatSlot::Editor {
        return (false, EDITOR_CHAT_WIDTH);
    }
    let (sidebar_w, plan) = state.resolve_agent_layout_with_overrides(viewport_w, None, None);
    let right_w = match plan.right_mode {
        sage_gpui_core::state::AgentRightPaneMode::Inline { width } => width,
        _ => 0.0,
    };
    let center_w = (viewport_w - sidebar_w - right_w).max(0.0);
    let pane_w = if plan.show_split {
        center_w * 0.5
    } else {
        center_w
    };
    (plan.show_split, pane_w)
}
