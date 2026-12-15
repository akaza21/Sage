//! Chat-pane Find match cache, navigation, approval shortcut, and shimmer timer helpers.

use std::time::Duration;

use gpui::{App, Context, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::ChatPane;
use super::approval::{
    deny_and_send_alternative, latest_pending_permission, latest_pending_permission_item,
};
use super::find_cache::collect_find_pass_zero_clone;
use super::find_registry::RenderedFindRegistry;
use super::header::FindMatch;
use super::items::FindHighlight;
use super::pending_turn::chat_has_live_work;
use super::selectable_md::{ChatScopeSlot, SelectionScope};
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
        let pending_info = {
            let s = self.state.read(cx);
            chat_id
                .and_then(|id| s.chat_pages.get(id))
                .and_then(latest_pending_permission_item)
                .map(|item| {
                    (
                        item.id.as_str().to_owned(),
                        super::approval::default_selection_for_item(item),
                    )
                })
        };
        let pending_approval_id = pending_info.as_ref().map(|(id, _)| id.clone());
        if self.last_approval_request_id != pending_approval_id {
            let has_new = pending_approval_id.is_some();
            self.last_approval_request_id = pending_approval_id;
            self.selected_approval_idx = pending_info.map_or(0, |(_, idx)| idx);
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
        self.find_match_items.clear();
        self.find_temp_expanded_turn = None;
        self.find_has_jumped = false;
        self.find_pending_enter_jump = false;
        self.find_jump_nonce = 0;
        self.find_debounce_task = None;
        self.find_debounced_query.clear();
        self.last_live_turn_id = None;
        self.had_pending_send = false;
        self.scroll_turn_offset = 0;
        self.resize_anchor.clear();
        self.question_choices.clear();
        self.question_inputs.clear();
        self.question_input_subs.clear();
        self.selected_approval_idx = 0;
        self.last_approval_request_id = None;
        self.selection.clear();
        self.follow_bottom.reset();
        let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag()));
        super::scroll_owner::TranscriptScrollOwner::clear_scope(scope, cx);
        RenderedFindRegistry::clear_scope(scope, cx);
    }

    pub(super) fn schedule_find_query_change(&mut self, cx: &mut Context<Self>) {
        let next = self.find_input.read(cx).value().trim().to_lowercase();
        if next == self.find_debounced_query && self.find_debounce_task.is_none() {
            return;
        }
        let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag()));
        super::scroll_owner::TranscriptScrollOwner::disarm_find_reveal(scope, cx);
        self.find_match_idx = 0;
        self.find_has_jumped = false;
        self.find_pending_enter_jump = false;
        self.find_jump_nonce = 0;
        self.find_temp_expanded_turn = None;
        if next.is_empty() {
            self.find_debounce_task = None;
            self.find_debounced_query.clear();
            self.find_matches.clear();
            self.find_cache_key = None;
            cx.notify();
            return;
        }
        self.find_debounce_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.find_debounce_task = None;
                let latest = this.find_input.read(cx).value().trim().to_lowercase();
                if this.find_debounced_query != latest {
                    this.find_debounced_query = latest;
                    this.find_match_idx = 0;
                    this.find_has_jumped = false;
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn submit_find_enter(&mut self, cx: &mut Context<Self>) {
        self.find_debounce_task = None;
        let latest = self.find_input.read(cx).value().trim().to_lowercase();
        let query_changed = self.find_debounced_query != latest;
        if query_changed {
            self.find_debounced_query = latest.clone();
            self.find_match_idx = 0;
            self.find_has_jumped = false;
            self.find_jump_nonce = 0;
        }
        let (chat_id, revision) = {
            let s = self.state.read(cx);
            (resolve_slot_chat_id(s, self.slot), s.projection_revision)
        };
        self.sync_find_cache(chat_id.as_deref(), revision, &latest, cx);
        if self.find_matches.is_empty() {
            self.find_pending_enter_jump = !latest.is_empty();
            cx.notify();
            return;
        }
        self.find_pending_enter_jump = false;
        if !self.find_has_jumped {
            self.find_has_jumped = true;
            self.jump_to_current_find_match(cx);
        } else {
            self.step_find_match(1, cx);
        }
    }

    pub(super) fn flush_pending_find_enter_jump(&mut self, cx: &mut Context<Self>) {
        if !self.find_pending_enter_jump {
            return;
        }
        // Always consume on the settled post-Enter render so a zero-match query never leaves a
        // stale jump armed for later streaming turns (`Y3`).
        self.find_pending_enter_jump = false;
        if !self.find_matches.is_empty() {
            self.find_has_jumped = true;
            self.jump_to_current_find_match(cx);
        }
    }

    pub(super) fn step_find_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        let total = self.find_matches.len();
        if total == 0 {
            return;
        }
        let next = if !self.find_has_jumped && delta >= 0 {
            self.find_match_idx.min(total - 1)
        } else if delta >= 0 {
            (self.find_match_idx + 1) % total
        } else {
            (self.find_match_idx + total - 1) % total
        };
        self.find_match_idx = next;
        self.find_has_jumped = true;
        self.jump_to_current_find_match(cx);
    }

    fn jump_to_current_find_match(&mut self, cx: &mut Context<Self>) {
        if let Some(found) = self.find_matches.get(self.find_match_idx).copied() {
            self.temp_expand_turn_for_find_match(found, cx);
            self.follow_bottom.pause();
            self.resize_anchor.clear_anchor();
            self.find_jump_nonce = self.find_jump_nonce.wrapping_add(1);
            let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag()));
            if found.is_user_prompt {
                super::scroll_owner::TranscriptScrollOwner::apply_scroll_to_item(
                    scope,
                    &self.scroll_handle,
                    found.turn_idx + self.scroll_turn_offset,
                    cx,
                );
            } else {
                super::scroll_owner::TranscriptScrollOwner::arm_find_reveal(scope, cx);
            }
        }
        cx.notify();
    }

    fn temp_expand_turn_for_find_match(&mut self, found: FindMatch, cx: &App) {
        let turn_id = (!found.is_user_prompt)
            .then(|| {
                let s = self.state.read(cx);
                let loaded = s.chat_pages.get(self.last_chat_id.as_deref()?)?;
                let mut base = 0usize;
                for (idx, (vm, p, _)) in self
                    .earlier_turns
                    .chronological_turns(loaded)
                    .iter()
                    .enumerate()
                {
                    let count = p.items.as_slice().len();
                    if idx == found.turn_idx {
                        let item = p.items.as_slice().get(found.item_idx.checked_sub(base)?)?;
                        let in_working = vm.final_answer_id.as_ref() != Some(&item.id)
                            && vm.working_item_ids.iter().any(|w| w == &item.id);
                        return in_working.then(|| p.id.as_str().to_owned());
                    }
                    base += count;
                }
                None
            })
            .flatten();
        self.find_temp_expanded_turn = turn_id.map(|tid| format!("{}-turn-{tid}", self.slot.tag()));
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
        let is_match = self.find_match_items.contains(&item_idx);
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
            jump_nonce: self.find_jump_nonce,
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
            self.find_match_items.clear();
            self.find_cache_key = None;
            return;
        }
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
        self.find_parse_cache.begin_pass();

        // Pass 1 (zero-clone): count all user prompts (including TextRole::User), mounted
        // markdown views, and already-cached unmounted items directly by borrowing from state.
        let (mut matches, misses) = {
            let s = self.state.read(cx);
            chat_id
                .and_then(|id| s.chat_pages.get(id))
                .map(|chat| {
                    let turns = self.earlier_turns.chronological_turns(chat);
                    collect_find_pass_zero_clone(
                        &turns,
                        query,
                        scope,
                        &mut self.find_parse_cache,
                        cx,
                    )
                })
                .unwrap_or_default()
        };

        // Pass 2 (cache misses only): parse newly encountered unmounted markdown items once.
        if !misses.is_empty() {
            for miss in misses {
                for (seg_idx, count) in self.find_parse_cache.count_unmounted_markdown_matches(
                    &miss.item_id,
                    miss.revision,
                    &miss.text,
                    query,
                    scope,
                    cx,
                ) {
                    for occurrence_in_item in 0..count {
                        matches.push(FindMatch {
                            turn_idx: miss.turn_idx,
                            item_idx: miss.item_idx,
                            seg_idx,
                            occurrence_in_item,
                            is_user_prompt: false,
                        });
                    }
                }
            }
            matches.sort_by_key(|m| (m.turn_idx, m.item_idx, m.seg_idx, m.occurrence_in_item));
        }

        self.find_match_items = matches.iter().map(|m| m.item_idx).collect();
        self.find_matches = matches;
        self.find_cache_key = Some(key);
        if self.find_match_idx >= self.find_matches.len() {
            self.find_match_idx = 0;
        }
        if self.find_matches.is_empty() {
            self.find_temp_expanded_turn = None;
        }
    }
}
