//! Chat-pane Find match cache, navigation, approval shortcut, and shimmer timer helpers.

use gpui::{Context, Window};

use super::ChatPane;
use super::approval::deny_and_send_alternative;
use super::find_registry::RenderedFindRegistry;
use super::pending_turn::chat_has_live_work;
use super::scroll_owner::TranscriptScrollOwner;
use crate::agent::{ChatSlot, EDITOR_CHAT_WIDTH, resolve_slot_chat_id};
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

    pub(super) fn sync_shimmer_timer(&mut self, live: bool, cx: &mut Context<Self>) {
        if live {
            if self.shimmer_task.is_none() {
                self.shimmer_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        super::pending_turn::next_shimmer_frame(cx).await;
                        let keep = this
                            .update(cx, |pane, cx| {
                                let s = pane.state.read(cx);
                                let on_screen = pane.slot.is_on_screen(s);
                                let cid = resolve_slot_chat_id(s, pane.slot);
                                let still_live = on_screen
                                    && cid
                                        .as_deref()
                                        .and_then(|id| s.chat_pages.get(id))
                                        .is_some_and(chat_has_live_work);
                                if still_live {
                                    cx.notify();
                                } else {
                                    pane.shimmer_task = None;
                                }
                                still_live
                            })
                            .unwrap_or(false);
                        if !keep {
                            break;
                        }
                    }
                }));
            }
        } else {
            self.shimmer_task = None;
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
        self.earlier_turns.clear();
        self.find.forget_chat();
        self.last_live_turn_id = None;
        self.had_pending_send = false;
        self.resize_anchor = Default::default();
        self.turn_window = Default::default();
        self.question_choices.clear();
        self.question_inputs.clear();
        self.question_input_subs.clear();
        self.answering.selected = None;
        self.answering.picked = None;
        self.last_approval_request_id = None;
        self.selection.clear();
        self.follow_bottom.reset();
        self.room_below = Default::default();
        let scope = self.scope();
        TranscriptScrollOwner::clear_scope(scope, cx);
        RenderedFindRegistry::clear_scope(scope, cx);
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
