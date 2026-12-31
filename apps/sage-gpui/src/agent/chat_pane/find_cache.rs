use std::collections::HashMap;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Subscription};
use gpui_component::text::TextViewState;
use sage_acp_store::{ItemContent, TextRole, TurnProjection};
use sage_ui_model::TurnViewModel;

use super::ChatPane;
use super::find_registry::{RenderedFindRegistry, count_text_view_find_matches};
use super::md_preprocess::preprocess_chat_markdown;
use super::selection_scope::SelectionScope;
use super::user_bubble_body::count_user_bubble_find_matches;
use crate::mermaid::{MarkdownSegment, answer_segments};

const MAX_FIND_PARSE_CACHE: usize = 64;
const MAX_FIND_PARSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FindMatch {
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
    bytes: usize,
    segments: Vec<(usize, Entity<TextViewState>)>,
    _subscriptions: Vec<Subscription>,
}

/// The parsed text of answers that are not drawn, so that Find counts what they would show.
#[derive(Default)]
pub(super) struct UnmountedFindParseCache {
    items: HashMap<String, ParsedItem>,
    total_bytes: usize,
    pass: u64,
}

pub(super) struct UnreadItem {
    at: FindMatch,
    id: String,
    revision: u64,
    text: String,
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
    pub(super) fn clear(&mut self) {
        self.items.clear();
        self.total_bytes = 0;
    }

    fn views(&mut self, item: &str, revision: u64) -> Option<&[(usize, Entity<TextViewState>)]> {
        let item = self.items.get_mut(item)?;
        if item.revision != revision {
            return None;
        }
        item.last_pass = self.pass;
        Some(&item.segments)
    }

    /// Parses an item as the chat would draw it. It is kept unless this search needs all the room.
    pub(super) fn find_in(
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
        if self.items.len() >= MAX_FIND_PARSE_CACHE
            || self.total_bytes.saturating_add(item_bytes) > MAX_FIND_PARSE_BYTES
        {
            self.items.retain(|_, item| item.last_pass == self.pass);
            self.total_bytes = self.items.values().map(|v| v.bytes).sum();
        }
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
            let parsed = ParsedItem {
                revision: item.revision,
                last_pass: self.pass,
                bytes: item_bytes,
                segments,
                _subscriptions: subscriptions,
            };
            if let Some(old) = self.items.insert(item.id, parsed) {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
            }
            self.total_bytes = self.total_bytes.saturating_add(item_bytes);
        }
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
