//! Chat-pane Find match cache, navigation, approval shortcut, and shimmer timer helpers.

use std::time::Duration;

use gpui::{App, Context, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::ChatPane;
use super::approval::{
    deny_and_send_alternative, latest_pending_permission, latest_pending_permission_item,
};
use super::find_registry::{
    RenderedFindRegistry, UnmountedFindParseCache, count_text_view_find_matches,
};
use super::header::FindMatch;
use super::items::FindHighlight;
use super::return_banner::chat_has_live_work;
use super::selectable_md::{ChatScopeSlot, SelectionScope};
use super::user_bubble_body::count_user_bubble_find_matches;
use crate::agent::resolve_slot_chat_id;

pub(super) fn resolve_pane_harness_brand(
    s: &crate::state::WorkbenchState,
    loaded: Option<&crate::state::LoadedChat>,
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
    pub(super) fn has_unloaded_history(&self, cx: &App) -> bool {
        self.earlier_turns.has_newer_unloaded()
            || self
                .state
                .read(cx)
                .chat_pages
                .get(self.last_chat_id.as_deref().unwrap_or_default())
                .is_some_and(|l| self.earlier_turns.effective_next_cursor(&l.page).is_some())
    }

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
        self.find_parse_cache.clear();
        self.last_live_turn_id = None;
        self.had_pending_send = false;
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
        if let Some(found) = self.find_matches.get(next).copied() {
            self.expand_turn_for_find_match(found.turn_idx, cx);
            self.follow_bottom.pause();
            self.scroll_handle
                .scroll_to_item(found.turn_idx + self.scroll_turn_offset);
        }
        cx.notify();
    }

    fn expand_turn_for_find_match(&mut self, turn_idx: usize, cx: &App) {
        let turn_id = {
            let s = self.state.read(cx);
            self.last_chat_id
                .as_deref()
                .and_then(|cid| s.chat_pages.get(cid))
                .and_then(|loaded| {
                    let turns = self.earlier_turns.chronological_turns(loaded);
                    turns
                        .get(turn_idx)
                        .map(|(_, p, _)| p.id.as_str().to_owned())
                })
        };
        if let Some(tid) = turn_id {
            self.expanded_turns
                .insert(format!("{}-turn-{tid}", self.slot.tag()));
        }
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
        query: &str,
        cx: &mut Context<Self>,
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
        let items = {
            let s = self.state.read(cx);
            chat_id
                .and_then(|id| s.chat_pages.get(id))
                .map(|chat| {
                    let turns = self.earlier_turns.chronological_turns(chat);
                    extract_searchable_find_items(turns.iter().map(|&(_, p, _)| p))
                })
                .unwrap_or_default()
        };
        let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag()));
        self.find_matches =
            collect_find_matches_from_items(&items, query, scope, &mut self.find_parse_cache, cx);
        self.find_cache_key = Some(key);
        if self.find_match_idx >= self.find_matches.len() {
            self.find_match_idx = 0;
        }
        if should_scroll && let Some(found) = self.find_matches.get(self.find_match_idx).copied() {
            self.expand_turn_for_find_match(found.turn_idx, cx);
            self.follow_bottom.pause();
            self.scroll_handle
                .scroll_to_item(found.turn_idx + self.scroll_turn_offset);
        }
    }
}

enum SearchableFindItem {
    UserPrompt {
        turn_idx: usize,
        item_idx: usize,
        text: String,
    },
    Markdown {
        turn_idx: usize,
        item_idx: usize,
        item_id: String,
        text: String,
    },
}

fn extract_searchable_find_items<'a>(
    turns: impl Iterator<Item = &'a sage_acp_store::TurnProjection>,
) -> Vec<SearchableFindItem> {
    let mut out = Vec::new();
    let mut item_idx = 0usize;
    for (turn_idx, turn) in turns.enumerate() {
        for item in turn.items.as_slice() {
            match &item.content {
                sage_acp_store::ItemContent::UserPrompt { text } if !text.as_str().is_empty() => {
                    out.push(SearchableFindItem::UserPrompt {
                        turn_idx,
                        item_idx,
                        text: text.as_str().to_owned(),
                    });
                }
                sage_acp_store::ItemContent::Text { text, .. } if !text.as_str().is_empty() => {
                    out.push(SearchableFindItem::Markdown {
                        turn_idx,
                        item_idx,
                        item_id: item.id.as_str().to_owned(),
                        text: text.as_str().to_owned(),
                    });
                }
                _ => {}
            }
            item_idx += 1;
        }
    }
    out
}

fn collect_find_matches_from_items(
    items: &[SearchableFindItem],
    needle: &str,
    scope: SelectionScope,
    parse_cache: &mut UnmountedFindParseCache,
    cx: &mut App,
) -> Vec<FindMatch> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for item in items {
        match item {
            SearchableFindItem::UserPrompt {
                turn_idx,
                item_idx,
                text,
            } => {
                let count = count_user_bubble_find_matches(text, needle);
                for occurrence_in_item in 0..count {
                    matches.push(FindMatch {
                        turn_idx: *turn_idx,
                        item_idx: *item_idx,
                        seg_idx: 0,
                        occurrence_in_item,
                    });
                }
            }
            SearchableFindItem::Markdown {
                turn_idx,
                item_idx,
                item_id,
                text,
            } => {
                let mounted = RenderedFindRegistry::views_for_item(scope, item_id, cx);
                if !mounted.is_empty() {
                    for (seg_idx, tv_state) in mounted {
                        let count = count_text_view_find_matches(&tv_state, needle, cx);
                        for occurrence_in_item in 0..count {
                            matches.push(FindMatch {
                                turn_idx: *turn_idx,
                                item_idx: *item_idx,
                                seg_idx,
                                occurrence_in_item,
                            });
                        }
                    }
                } else {
                    for (seg_idx, count) in parse_cache
                        .count_unmounted_markdown_matches(item_id, text, needle, scope, cx)
                    {
                        for occurrence_in_item in 0..count {
                            matches.push(FindMatch {
                                turn_idx: *turn_idx,
                                item_idx: *item_idx,
                                seg_idx,
                                occurrence_in_item,
                            });
                        }
                    }
                }
            }
        }
    }
    matches
}
