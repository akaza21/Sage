//! Bounded per-chat scroll position memory shared by F1 (Editor Back-to-chat)
//! and F2 (Subagent breadcrumb return) without mutating `WorkbenchState` on scroll.

use std::collections::{HashMap, VecDeque};

use gpui::{App, Global};

const MAX_REMEMBERED_CHAT_SCROLLS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedChatScroll {
    pub scroll_y: f32,
    pub following: bool,
}

#[derive(Default)]
pub struct ChatScrollMemory {
    last: HashMap<String, SavedChatScroll>,
    order: VecDeque<String>,
    pending_restore: HashMap<String, SavedChatScroll>,
}

impl Global for ChatScrollMemory {}

impl ChatScrollMemory {
    fn ensure(cx: &mut App) -> &mut Self {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>()
    }

    pub fn record(chat_id: &str, scroll_y: f32, following: bool, cx: &mut App) {
        if !scroll_y.is_finite() {
            return;
        }
        let mem = Self::ensure(cx);
        if mem.pending_restore.contains_key(chat_id) {
            return;
        }
        if !mem.last.contains_key(chat_id) {
            if mem.order.len() >= MAX_REMEMBERED_CHAT_SCROLLS
                && let Some(evicted) = mem.order.pop_front()
            {
                mem.last.remove(&evicted);
            }
            mem.order.push_back(chat_id.to_owned());
        }
        mem.last.insert(
            chat_id.to_owned(),
            SavedChatScroll {
                scroll_y,
                following,
            },
        );
    }

    pub fn last_for_chat(chat_id: &str, cx: &App) -> Option<SavedChatScroll> {
        cx.try_global::<Self>()
            .and_then(|mem| mem.last.get(chat_id).copied())
    }

    pub fn queue_restore(chat_id: String, saved: SavedChatScroll, cx: &mut App) {
        let mem = Self::ensure(cx);
        if mem.pending_restore.len() >= MAX_REMEMBERED_CHAT_SCROLLS
            && !mem.pending_restore.contains_key(&chat_id)
            && let Some(key) = mem.pending_restore.keys().next().cloned()
        {
            mem.pending_restore.remove(&key);
        }
        mem.pending_restore.insert(chat_id, saved);
    }

    pub fn take_pending_restore(chat_id: &str, cx: &mut App) -> Option<SavedChatScroll> {
        cx.try_global::<Self>()?;
        cx.global_mut::<Self>().pending_restore.remove(chat_id)
    }

    pub fn clear_chat(chat_id: &str, cx: &mut App) {
        if cx.has_global::<Self>() {
            let mem = cx.global_mut::<Self>();
            mem.last.remove(chat_id);
            mem.pending_restore.remove(chat_id);
            mem.order.retain(|id| id != chat_id);
        }
    }
}
