//! Chat-pane Find match cache, navigation, approval shortcut, and shimmer timer helpers.

use std::time::Duration;

use gpui::{Context, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::ChatPane;
use super::approval::{deny_and_send_alternative, latest_pending_permission};
use super::header::collect_find_matches;
use super::items::FindHighlight;
use super::return_banner::chat_has_live_work;
use crate::agent::resolve_slot_chat_id;
use crate::state::LoadedChat;

impl ChatPane {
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

    pub(super) fn clear_transient_state(&mut self) {
        self.thought_overrides.clear();
        self.expanded_prompts.clear();
        self.shell_overrides.clear();
        self.expanded_diffs.clear();
        self.tool_group_overrides.clear();
        self.expanded_turns.clear();
        self.collapsed_image_strips.clear();
        self.image_cache.clear();
        self.image_cache_order.clear();
        self.question_choices.clear();
        self.question_inputs.clear();
        self.question_input_subs.clear();
        self.selected_approval_idx = 0;
        self.last_approval_request_id = None;
        self.selection.clear();
        self.follow_bottom.reset();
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
            self.scroll_handle.scroll_to_item(found.turn_idx);
        }
        cx.notify();
    }

    pub(super) fn highlight_for(
        &self,
        item_idx: usize,
        active_item_idx: Option<usize>,
    ) -> FindHighlight {
        if self.find_matches.is_empty() {
            return FindHighlight::default();
        }
        let is_match = self.find_matches.iter().any(|m| m.item_idx == item_idx);
        FindHighlight {
            is_match,
            is_active: is_match && active_item_idx == Some(item_idx),
        }
    }

    pub(super) fn sync_find_cache(
        &mut self,
        chat_id: Option<&str>,
        revision: u64,
        loaded: Option<&LoadedChat>,
        query: &str,
    ) {
        if query.is_empty() {
            self.find_matches.clear();
            self.find_cache_key = None;
            return;
        }
        let should_scroll = match &self.find_cache_key {
            Some((prev_chat, _, prev_query)) => {
                prev_chat.as_deref() != chat_id || prev_query != query
            }
            None => true,
        };
        let key = (chat_id.map(str::to_owned), revision, query.to_owned());
        if self.find_cache_key.as_ref() == Some(&key) {
            return;
        }
        self.find_matches = collect_find_matches(loaded, query);
        self.find_cache_key = Some(key);
        if self.find_match_idx >= self.find_matches.len() {
            self.find_match_idx = 0;
        }
        if should_scroll && let Some(found) = self.find_matches.get(self.find_match_idx) {
            self.follow_bottom.pause();
            self.scroll_handle.scroll_to_item(found.turn_idx);
        }
    }
}
