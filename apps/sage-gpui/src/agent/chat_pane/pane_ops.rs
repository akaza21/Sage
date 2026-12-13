//! Chat-pane Find match cache and navigation helpers extracted from `chat_pane.rs`.

use gpui::Context;

use super::ChatPane;
use super::header::collect_find_matches;
use super::items::FindHighlight;
use crate::state::LoadedChat;

impl ChatPane {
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
