//! Chat-pane Find match cache, navigation, approval shortcut, and shimmer timer helpers.

use std::time::Duration;

use gpui::{App, Context, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::ChatPane;
use super::approval::{
    deny_and_send_alternative, latest_pending_permission, latest_pending_permission_item,
};
use super::find_registry::RenderedFindRegistry;
use super::header::{FindMatch, collect_find_matches_across_turns};
use super::items::FindHighlight;
use super::return_banner::chat_has_live_work;
use super::selectable_md::{ChatScopeSlot, SelectionScope};
use crate::agent::resolve_slot_chat_id;
use crate::state::LoadedChat;

pub(super) fn register_chat_find_invalidator(slot_tag: &str, cx: &mut Context<ChatPane>) {
    let weak = cx.weak_entity();
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    RenderedFindRegistry::set_invalidator(
        scope,
        std::rc::Rc::new(move |cx| {
            let _ = weak.update(cx, |this, cx| {
                this.rendered_find_rev = this.rendered_find_rev.wrapping_add(1);
                cx.notify();
            });
        }),
        cx,
    );
}

impl ChatPane {
    pub(super) fn sync_pending_approval_state(
        &mut self,
        chat_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pending_approval_id = {
            let s = self.state.read(cx);
            chat_id
                .and_then(|id| s.chat_pages.get(id))
                .and_then(latest_pending_permission_item)
                .map(|item| item.id.as_str().to_owned())
        };
        if self.last_approval_request_id != pending_approval_id {
            let has_new = pending_approval_id.is_some();
            self.last_approval_request_id = pending_approval_id;
            self.selected_approval_idx = 0;
            self.question_choices.clear();
            self.approval_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.sync_question_inputs(chat_id, window, cx);
            if has_new && self.state.read(cx).overlay.is_none() && self.question_inputs.is_empty() {
                window.focus(&self.approval_focus, cx);
            }
        }
    }

    pub(super) fn submit_pending_approval_alternative(
        &mut self,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.submit_pending_question_answer(win, cx) {
            return;
        }
        let target = {
            let s = self.state.read(cx);
            let chat_id = resolve_slot_chat_id(s, self.slot);
            chat_id
                .as_deref()
                .and_then(|id| s.chat_pages.get(id))
                .and_then(latest_pending_permission)
        };
        if let Some(target) = target {
            deny_and_send_alternative(&self.state, &target, &self.approval_input, win, cx);
        }
    }

    pub(super) fn sync_shimmer_timer(&mut self, live: bool, cx: &mut Context<Self>) {
        if live {
            if self.shimmer_task.is_none() {
                self.shimmer_task = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(60))
                            .await;
                        let keep = this
                            .update(cx, |pane, cx| {
                                let s = pane.state.read(cx);
                                let in_agent = s.window_mode == WorkbenchWindowMode::Agent;
                                let cid = resolve_slot_chat_id(s, pane.slot);
                                let still_live = in_agent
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

    pub(super) fn clear_transient_state(&mut self, cx: &mut App) {
        self.thought_overrides.clear();
        self.expanded_prompts.clear();
        self.shell_overrides.clear();
        self.expanded_diffs.clear();
        self.tool_group_overrides.clear();
        self.expanded_turns.clear();
        self.collapsed_image_strips.clear();
        self.image_cache.clear();
        self.image_cache_order.clear();
        self.attachment_name_cache.clear();
        self.earlier_turns.clear();
        self.scroll_turn_offset = 0;
        self.question_choices.clear();
        self.question_inputs.clear();
        self.question_input_subs.clear();
        self.selected_approval_idx = 0;
        self.last_approval_request_id = None;
        self.selection.clear();
        self.follow_bottom.reset();
        let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag()));
        RenderedFindRegistry::clear_scope(scope, cx);
    }

    pub(super) fn step_find_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self.find_matches.len();
        if total == 0 {
            return;
        }
        let next = if delta >= 0 {
            (self.find_match_idx + 1) % total
        } else {
            (self.find_match_idx + total - 1) % total
        };
        self.find_match_idx = next;
        if let Some(found) = self.find_matches.get(next) {
            self.follow_bottom.pause();
            self.scroll_handle
                .scroll_to_item(found.turn_idx + self.scroll_turn_offset);
        }
        cx.notify();
    }

    pub(super) fn highlight_for<'a>(
        &self,
        item_idx: usize,
        active_find: Option<FindMatch>,
        query: Option<&'a str>,
    ) -> FindHighlight<'a> {
        if self.find_matches.is_empty() {
            return FindHighlight::default();
        }
        let is_match = self.find_matches.iter().any(|m| m.item_idx == item_idx);
        let active_seg = active_find
            .filter(|m| m.item_idx == item_idx)
            .map(|m| m.seg_idx);
        let active_occurrence = active_find
            .filter(|m| m.item_idx == item_idx)
            .map(|m| m.occurrence_in_item);
        FindHighlight {
            is_match,
            is_active: is_match && active_occurrence.is_some(),
            query: is_match.then_some(query).flatten(),
            active_seg,
            active_occurrence,
        }
    }

    pub(super) fn sync_find_cache(
        &mut self,
        chat_id: Option<&str>,
        revision: u64,
        loaded: Option<&LoadedChat>,
        query: &str,
        cx: &App,
    ) {
        if query.is_empty() {
            self.find_matches.clear();
            self.find_cache_key = None;
            return;
        }
        let should_scroll = match &self.find_cache_key {
            Some((prev_chat, _, _, _, prev_query)) => {
                prev_chat.as_deref() != chat_id || prev_query != query
            }
            None => true,
        };
        let earlier_rev = self.earlier_turns.revision;
        let key = (
            chat_id.map(str::to_owned),
            revision,
            earlier_rev,
            self.rendered_find_rev,
            query.to_owned(),
        );
        if self.find_cache_key.as_ref() == Some(&key) {
            return;
        }
        let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag()));
        self.find_matches = match loaded {
            Some(chat) => {
                let turns = self.earlier_turns.chronological_turns(chat);
                collect_find_matches_across_turns(
                    turns.iter().map(|&(_, p, _)| p),
                    query,
                    scope,
                    cx,
                )
            }
            None => Vec::new(),
        };
        self.find_cache_key = Some(key);
        if self.find_match_idx >= self.find_matches.len() {
            self.find_match_idx = 0;
        }
        if should_scroll && let Some(found) = self.find_matches.get(self.find_match_idx) {
            self.follow_bottom.pause();
            self.scroll_handle
                .scroll_to_item(found.turn_idx + self.scroll_turn_offset);
        }
    }
}
