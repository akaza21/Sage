//! Bounded revision-keyed Find parse cache and zero-clone turn search (`S-86`, `S-96`, `S-101`, `S-102`).

use std::collections::{HashMap, VecDeque};

use gpui::{App, AppContext as _, Entity, Subscription};
use gpui_component::text::{RenderedText, TextViewState};
use sage_acp_store::{ItemContent, TextRole, TurnProjection};
use sage_ui_model::TurnViewModel;

use super::ChatPane;
use super::find_registry::{RenderedFindRegistry, count_text_view_find_matches};
use super::header::FindMatch;
use super::md_preprocess::preprocess_chat_markdown;
use super::selectable_md::{ChatScopeSlot, SelectionScope};
use super::user_bubble_body::count_user_bubble_find_matches;
use crate::mermaid::{MarkdownSegment, may_contain_diagram, needs_segments, split_mermaid_blocks};

pub(super) fn register_chat_find_invalidator(slot_tag: &str, cx: &mut gpui::Context<ChatPane>) {
    let weak = cx.weak_entity();
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    RenderedFindRegistry::set_invalidator(
        scope,
        std::rc::Rc::new(move |cx| {
            let _ = weak.update(cx, |this, cx| {
                this.rendered_find_rev = this.rendered_find_rev.wrapping_add(1);
                if this.was_find_open || !this.find_debounced_query.is_empty() {
                    cx.notify();
                }
            });
        }),
        cx,
    );
}

/// Bounded per-pane cache cap for unmounted Markdown items during Find (`S-101`).
/// Covers all items across the 7-page loaded sliding window without FIFO thrash.
pub const MAX_FIND_PARSE_CACHE: usize = 512;

struct CachedFindItem {
    revision: u64,
    last_pass: u64,
    segments: Vec<(usize, Entity<TextViewState>)>,
    _subs: Vec<Subscription>,
}

/// Bounded per-pane cache of `TextViewState::markdown` parses for loaded but currently unmounted
/// (collapsed or off-screen) transcript items (`S-86`, `S-101`, `S-102`).
///
/// Keyed by `(item_id, item_revision)` with pass-pinned eviction so a single Find pass over a
/// long chat can never thrash or trigger an async recount loop, and repeat keystrokes borrow
/// cached entities with zero text cloning.
#[derive(Default)]
pub struct UnmountedFindParseCache {
    entries: HashMap<String, CachedFindItem>,
    order: VecDeque<String>,
    pass_id: u64,
}

impl UnmountedFindParseCache {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn begin_pass(&mut self) {
        self.pass_id = self.pass_id.wrapping_add(1);
    }

    /// Zero-clone lookup for an already-parsed unmounted item matching `revision`.
    pub fn lookup_cached(
        &mut self,
        item_id: &str,
        revision: u64,
    ) -> Option<&[(usize, Entity<TextViewState>)]> {
        let entry = self.entries.get_mut(item_id)?;
        if entry.revision != revision {
            return None;
        }
        entry.last_pass = self.pass_id;
        Some(entry.segments.as_slice())
    }

    /// Parses and caches an unmounted `ItemContent::Text` item (on miss) using the exact same
    /// Mermaid split + `preprocess_chat_markdown` + `TextViewState::markdown` pipeline as
    /// rendered items. Returns `(seg_idx, match_count)` pairs.
    pub fn count_unmounted_markdown_matches(
        &mut self,
        item_id: &str,
        item_revision: u64,
        raw_text: &str,
        needle_lower: &str,
        scope: SelectionScope,
        cx: &mut App,
    ) -> Vec<(usize, usize)> {
        if needle_lower.is_empty() || raw_text.is_empty() {
            return Vec::new();
        }
        if let Some(segs) = self.lookup_cached(item_id, item_revision) {
            return segs
                .iter()
                .filter_map(|(seg_idx, tv)| {
                    let count = count_text_view_find_matches(tv, needle_lower, cx);
                    (count > 0).then_some((*seg_idx, count))
                })
                .collect();
        }

        let prose_segs: Vec<(usize, String)> = if may_contain_diagram(raw_text) {
            let segs = split_mermaid_blocks(raw_text);
            if needs_segments(&segs) {
                segs.into_iter()
                    .enumerate()
                    .filter_map(|(idx, seg)| match seg {
                        MarkdownSegment::Prose(p) | MarkdownSegment::Drawing(p)
                            if !p.trim().is_empty() =>
                        {
                            Some((idx, p))
                        }
                        _ => None,
                    })
                    .collect()
            } else {
                vec![(0, raw_text.to_owned())]
            }
        } else {
            vec![(0, raw_text.to_owned())]
        };

        let can_cache = self.make_room_for_pass(item_id);
        let mut parsed_segs = Vec::with_capacity(prose_segs.len());
        let mut subs = Vec::new();
        let mut out = Vec::new();

        for (seg_idx, prose) in prose_segs {
            let processed = preprocess_chat_markdown(&prose);
            let tv = cx.new(|cx| TextViewState::markdown(processed.as_str(), cx));
            let initial_rendered: RenderedText = tv.read(cx).rendered_text();
            let count = count_text_view_find_matches(&tv, needle_lower, cx);
            if count > 0 {
                out.push((seg_idx, count));
            }
            if can_cache {
                let mut last_rendered = initial_rendered;
                let sub = cx.observe(&tv, move |tv_entity, cx| {
                    let cur = tv_entity.read(cx).rendered_text();
                    if cur != last_rendered {
                        last_rendered = cur;
                        RenderedFindRegistry::notify_scope_dirty(scope, cx);
                    }
                });
                subs.push(sub);
                parsed_segs.push((seg_idx, tv));
            }
        }

        if can_cache {
            let key = item_id.to_owned();
            if !self.entries.contains_key(&key) {
                self.order.push_back(key.clone());
            }
            self.entries.insert(
                key,
                CachedFindItem {
                    revision: item_revision,
                    last_pass: self.pass_id,
                    segments: parsed_segs,
                    _subs: subs,
                },
            );
        }
        out
    }

    fn make_room_for_pass(&mut self, item_id: &str) -> bool {
        if self.entries.contains_key(item_id) || self.entries.len() < MAX_FIND_PARSE_CACHE {
            return true;
        }
        let mut scanned = 0usize;
        let total = self.order.len();
        while self.entries.len() >= MAX_FIND_PARSE_CACHE && scanned < total {
            scanned += 1;
            let Some(candidate) = self.order.pop_front() else {
                break;
            };
            let in_current_pass = self
                .entries
                .get(&candidate)
                .is_some_and(|e| e.last_pass == self.pass_id);
            if in_current_pass {
                self.order.push_back(candidate);
            } else {
                self.entries.remove(&candidate);
            }
        }
        self.entries.len() < MAX_FIND_PARSE_CACHE
    }
}

pub(super) struct UnmountedFindMiss {
    pub turn_idx: usize,
    pub item_idx: usize,
    pub item_id: String,
    pub revision: u64,
    pub text: String,
}

/// Pass 1 (zero-clone): counts all user prompts (`UserPrompt` AND `Text { role: User }` /
/// `vm.prompt_item_ids`, fixing `S-96`), mounted markdown views, and cached unmounted items by
/// borrowing directly from loaded turns. Returns `(hits_so_far, unmounted_cache_misses)`.
pub(super) fn collect_find_pass_zero_clone(
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
    needle: &str,
    scope: SelectionScope,
    parse_cache: &mut UnmountedFindParseCache,
    cx: &App,
) -> (Vec<FindMatch>, Vec<UnmountedFindMiss>) {
    let mut matches = Vec::new();
    let mut misses = Vec::new();
    let mut item_idx = 0usize;
    for (turn_idx, (vm, turn, _)) in turns.iter().enumerate() {
        for item in turn.items.as_slice() {
            let is_prompt_id = vm.prompt_item_ids.iter().any(|pid| pid == &item.id);
            match &item.content {
                ItemContent::UserPrompt { text } if !text.as_str().is_empty() => {
                    let count = count_user_bubble_find_matches(text.as_str(), needle);
                    for occurrence_in_item in 0..count {
                        matches.push(FindMatch {
                            turn_idx,
                            item_idx,
                            seg_idx: 0,
                            occurrence_in_item,
                            is_user_prompt: true,
                        });
                    }
                }
                ItemContent::Text { role, text, .. }
                    if !text.as_str().is_empty() && (*role == TextRole::User || is_prompt_id) =>
                {
                    let count = count_user_bubble_find_matches(text.as_str(), needle);
                    for occurrence_in_item in 0..count {
                        matches.push(FindMatch {
                            turn_idx,
                            item_idx,
                            seg_idx: 0,
                            occurrence_in_item,
                            is_user_prompt: true,
                        });
                    }
                }
                ItemContent::Text { text, .. } if !text.as_str().is_empty() => {
                    let item_id = item.id.as_str();
                    let mounted = RenderedFindRegistry::views_for_item(scope, item_id, cx);
                    if !mounted.is_empty() {
                        for (seg_idx, tv_state) in mounted {
                            let count = count_text_view_find_matches(&tv_state, needle, cx);
                            for occurrence_in_item in 0..count {
                                matches.push(FindMatch {
                                    turn_idx,
                                    item_idx,
                                    seg_idx,
                                    occurrence_in_item,
                                    is_user_prompt: false,
                                });
                            }
                        }
                    } else if let Some(cached) =
                        parse_cache.lookup_cached(item_id, item.revision.get())
                    {
                        for (seg_idx, tv_state) in cached {
                            let count = count_text_view_find_matches(tv_state, needle, cx);
                            for occurrence_in_item in 0..count {
                                matches.push(FindMatch {
                                    turn_idx,
                                    item_idx,
                                    seg_idx: *seg_idx,
                                    occurrence_in_item,
                                    is_user_prompt: false,
                                });
                            }
                        }
                    } else {
                        misses.push(UnmountedFindMiss {
                            turn_idx,
                            item_idx,
                            item_id: item_id.to_owned(),
                            revision: item.revision.get(),
                            text: text.as_str().to_owned(),
                        });
                    }
                }
                _ => {}
            }
            item_idx += 1;
        }
    }
    (matches, misses)
}

/// Counts Find matches across loaded `(TurnViewModel, TurnProjection)` slices using the exact
/// production two-pass user-bubble + `TextViewState` pipeline (`S-86`, `S-96`, `S-101`).
pub fn count_loaded_turns_find_matches(
    turns: &[(&TurnViewModel, &TurnProjection)],
    needle_lower: &str,
    scope: SelectionScope,
    parse_cache: &mut UnmountedFindParseCache,
    cx: &mut App,
) -> usize {
    if needle_lower.is_empty() {
        return 0;
    }
    parse_cache.begin_pass();
    let wrapped: Vec<(&TurnViewModel, &TurnProjection, bool)> =
        turns.iter().map(|&(vm, p)| (vm, p, true)).collect();
    let (mut matches, misses) =
        collect_find_pass_zero_clone(&wrapped, needle_lower, scope, parse_cache, cx);
    for miss in misses {
        for (seg_idx, count) in parse_cache.count_unmounted_markdown_matches(
            &miss.item_id,
            miss.revision,
            &miss.text,
            needle_lower,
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
    matches.len()
}
