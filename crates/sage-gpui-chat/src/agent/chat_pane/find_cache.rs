use std::collections::HashMap;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Global, Subscription};
use gpui_component::text::TextViewState;
use sage_acp_store::{ItemContent, TextRole, TurnProjection};
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};
use sage_ui_model::TurnViewModel;

use super::ChatPane;
use super::find_registry::{RenderedFindRegistry, count_text_view_find_matches};
use super::md_preprocess::preprocess_chat_markdown;
use super::selection_scope::SelectionScope;
use super::user_bubble_body::count_user_bubble_find_matches;
use crate::markdown::answer_segments;
use sage_gpui_core::mermaid_fence::MarkdownSegment;

pub const MAX_FIND_PARSE_CACHE: usize = 64;
pub const MAX_FIND_PARSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct ScopeFindParseStats {
    bytes: usize,
    items: usize,
}

#[derive(Default)]
struct FindParseCacheRegistry {
    scopes: HashMap<SelectionScope, ScopeFindParseStats>,
}

impl Global for FindParseCacheRegistry {}

/// `#1385` / `#1421` memory owner stat for unmounted Find Markdown parse caches across panes.
pub fn find_parse_memory_stat(cx: &App) -> OwnerMemoryStat {
    let (bytes, items) = cx
        .try_global::<FindParseCacheRegistry>()
        .map_or((0, 0), |reg| {
            reg.scopes.values().fold((0usize, 0usize), |(b, c), s| {
                (b.saturating_add(s.bytes), c.saturating_add(s.items))
            })
        });
    OwnerMemoryStat {
        owner_key: "agent.find_parse_cache".to_owned(),
        class: OwnerRetentionClass::IntentionalWarmCache,
        live_bytes: bytes as u64,
        live_count: items,
        cap_bytes: Some(MAX_FIND_PARSE_BYTES as u64),
        cap_count: Some(MAX_FIND_PARSE_CACHE),
        active_jobs: 0,
        active_subscriptions: 0,
    }
}

fn sync_scope_stats(scope: SelectionScope, bytes: usize, items: usize, cx: &mut App) {
    let reg = cx.default_global::<FindParseCacheRegistry>();
    if bytes == 0 && items == 0 {
        reg.scopes.remove(&scope);
    } else {
        reg.scopes
            .insert(scope, ScopeFindParseStats { bytes, items });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FindMatch {
    pub turn_idx: usize,
    pub item_idx: usize,
    pub seg_idx: usize,
    pub occurrence_in_item: usize,
    pub is_user_prompt: bool,
}

pub(super) fn register_chat_find_invalidator(slot_tag: &str, cx: &mut Context<ChatPane>) {
    let pane = cx.weak_entity();
    let invalidate = move |cx: &mut App| {
        let _ = pane.update(cx, |pane, cx| {
            if pane.find.note_new_text() {
                cx.notify();
            }
        });
    };
    RenderedFindRegistry::set_invalidator(SelectionScope::chat(slot_tag), Rc::new(invalidate), cx);
}

struct ParsedItem {
    revision: u64,
    last_pass: u64,
    last_used_seq: u64,
    bytes: usize,
    segments: Vec<(usize, Entity<TextViewState>)>,
    _subscriptions: Vec<Subscription>,
}

/// The parsed text of answers that are not drawn, so that Find counts what they would show.
/// Bounded by both `MAX_FIND_PARSE_CACHE` entries and `MAX_FIND_PARSE_BYTES` with intra-pass LRU.
#[derive(Default)]
pub struct UnmountedFindParseCache {
    items: HashMap<String, ParsedItem>,
    total_bytes: usize,
    pass: u64,
    use_seq: u64,
}

pub struct UnreadItem {
    pub at: FindMatch,
    pub id: String,
    pub revision: u64,
    pub text: String,
}

impl FindMatch {
    fn all(self, segment: usize, count: usize) -> impl Iterator<Item = Self> {
        (0..count).map(move |occurrence_in_item| Self {
            seg_idx: segment,
            occurrence_in_item,
            ..self
        })
    }
}

impl UnmountedFindParseCache {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn contains_item(&self, item_id: &str) -> bool {
        self.items.contains_key(item_id)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.total_bytes = 0;
    }

    pub fn clear_scope(&mut self, scope: SelectionScope, cx: &mut App) {
        self.clear();
        if cx.has_global::<FindParseCacheRegistry>() {
            cx.global_mut::<FindParseCacheRegistry>()
                .scopes
                .remove(&scope);
        }
    }

    fn views(&mut self, item: &str, revision: u64) -> Option<&[(usize, Entity<TextViewState>)]> {
        let item = self.items.get_mut(item)?;
        if item.revision != revision {
            return None;
        }
        self.use_seq = self.use_seq.wrapping_add(1);
        item.last_pass = self.pass;
        item.last_used_seq = self.use_seq;
        Some(&item.segments)
    }

    fn evict_for(&mut self, incoming_bytes: usize) {
        if self.items.len() < MAX_FIND_PARSE_CACHE
            && self.total_bytes.saturating_add(incoming_bytes) <= MAX_FIND_PARSE_BYTES
        {
            return;
        }
        // Phase 1: drop items from previous passes first.
        self.items.retain(|_, item| item.last_pass == self.pass);
        self.total_bytes = self.items.values().map(|v| v.bytes).sum();

        // Phase 2: intra-pass LRU eviction so trailing items in large passes still fit.
        while (self.items.len() >= MAX_FIND_PARSE_CACHE
            || self.total_bytes.saturating_add(incoming_bytes) > MAX_FIND_PARSE_BYTES)
            && !self.items.is_empty()
        {
            let Some(oldest_key) = self
                .items
                .iter()
                .min_by_key(|(_, item)| item.last_used_seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(removed) = self.items.remove(&oldest_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    /// Parses an item as the chat would draw it. Keeps it under strict count + byte LRU caps.
    pub fn find_in(
        &mut self,
        item: UnreadItem,
        needle: &str,
        scope: SelectionScope,
        cx: &mut App,
    ) -> Vec<FindMatch> {
        let item_bytes = item.text.len().saturating_mul(4);
        let segments = answer_segments(&item.text).into_iter().enumerate();
        let segments: Vec<_> = segments
            .filter_map(|(ix, segment)| match segment {
                MarkdownSegment::Prose(text) | MarkdownSegment::Drawing(text) => Some((ix, text)),
                MarkdownSegment::Mermaid(_) | MarkdownSegment::Svg(_) => None,
            })
            .map(|(ix, text)| {
                let text = preprocess_chat_markdown(&text);
                (ix, cx.new(|cx| TextViewState::markdown(&text, cx)))
            })
            .collect();
        let found = (segments.iter())
            .flat_map(|(ix, view)| {
                (item.at).all(*ix, count_text_view_find_matches(view, needle, cx))
            })
            .collect();
        if let Some(existing) = self.items.remove(&item.id) {
            self.total_bytes = self.total_bytes.saturating_sub(existing.bytes);
        }
        if item_bytes <= MAX_FIND_PARSE_BYTES {
            self.evict_for(item_bytes);
            if self.items.len() < MAX_FIND_PARSE_CACHE
                && self.total_bytes.saturating_add(item_bytes) <= MAX_FIND_PARSE_BYTES
            {
                let subscriptions = (segments.iter())
                    .map(|(_, view)| {
                        let mut last = view.read(cx).rendered_text();
                        cx.observe(view, move |view, cx| {
                            let shown = view.read(cx).rendered_text();
                            if shown != last {
                                last = shown;
                                RenderedFindRegistry::notify_scope_dirty(scope, cx);
                            }
                        })
                    })
                    .collect();
                self.use_seq = self.use_seq.wrapping_add(1);
                let parsed = ParsedItem {
                    revision: item.revision,
                    last_pass: self.pass,
                    last_used_seq: self.use_seq,
                    bytes: item_bytes,
                    segments,
                    _subscriptions: subscriptions,
                };
                self.items.insert(item.id, parsed);
                self.total_bytes = self.total_bytes.saturating_add(item_bytes);
            }
        }
        sync_scope_stats(scope, self.total_bytes, self.items.len(), cx);
        found
    }
}

/// The matches in your messages and in the answers that are drawn or already parsed, and the
/// answers that still have to be parsed.
pub(super) fn find_in_turns(
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
    needle: &str,
    scope: SelectionScope,
    parsed: &mut UnmountedFindParseCache,
    cx: &App,
) -> (Vec<FindMatch>, Vec<UnreadItem>) {
    parsed.pass = parsed.pass.wrapping_add(1);
    let (mut matches, mut unread) = (Vec::new(), Vec::new());
    let items = turns.iter().enumerate().flat_map(|(ix, (view, turn, _))| {
        let items = turn.items.as_slice().iter();
        items.map(move |item| (ix, view, item))
    });
    for (item_idx, (turn_idx, view, item)) in items.enumerate() {
        let (text, is_user_prompt) = match &item.content {
            ItemContent::UserPrompt { text } => (text.as_str(), true),
            ItemContent::Text { role, text, .. } => {
                let is_prompt = *role == TextRole::User || view.prompt_item_ids.contains(&item.id);
                (text.as_str(), is_prompt)
            }
            _ => continue,
        };
        if text.is_empty() {
            continue;
        }
        let at = FindMatch {
            turn_idx,
            item_idx,
            seg_idx: 0,
            occurrence_in_item: 0,
            is_user_prompt,
        };
        if is_user_prompt {
            matches.extend(at.all(0, count_user_bubble_find_matches(text, needle)));
            continue;
        }
        let (id, revision) = (item.id.as_str(), item.revision.get());
        let drawn = RenderedFindRegistry::views_for_item(scope, id, cx);
        let views = if drawn.is_empty() {
            parsed.views(id, revision)
        } else {
            Some(drawn.as_slice())
        };
        if let Some(views) = views {
            for (segment, view) in views {
                let count = count_text_view_find_matches(view, needle, cx);
                matches.extend(at.all(*segment, count));
            }
        } else {
            unread.push(UnreadItem {
                at,
                id: id.to_owned(),
                revision,
                text: text.to_owned(),
            });
        }
    }
    (matches, unread)
}
