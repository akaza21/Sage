//! Bounded sliding-window transcript pagination (`S-61`):
//! Loads older SQLite turn pages automatically on scroll-up without refusing past a fixed page
//! count, keeping memory bounded by unloading newer offscreen pages and reloading them on
//! scroll-down (or one-click Jump to latest).

use std::collections::{HashSet, VecDeque};

use gpui::{Context, Entity, Window, px};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::{AcpChatPage, TurnProjection};
use sage_ui_model::{ChatViewModel, TurnViewModel, project_chat_page};

use super::ChatPane;
use crate::state::LoadedChat;

/// Maximum number of earlier pages retained simultaneously in the sliding transcript window.
pub const MAX_EARLIER_WINDOW_PAGES: usize = 6;
/// Maximum number of unloaded newer page cursors retained for seamless scroll-down reload.
pub const MAX_UNLOADED_NEWER_CURSORS: usize = 256;
pub(super) const SCROLL_TOP_LOAD_THRESHOLD_PX: f32 = 160.0;
pub(super) const SCROLL_BOTTOM_RELOAD_THRESHOLD_PX: f32 = 160.0;

/// One loaded earlier transcript page together with the cursor that fetched it.
pub struct EarlierPageEntry {
    pub request_cursor: PageCursor,
    pub page: AcpChatPage,
    pub view: ChatViewModel,
}

/// Disposable per-pane sliding-window state for loaded older transcript pages.
/// Strictly bounded to `MAX_EARLIER_WINDOW_PAGES` in memory while supporting arbitrary history
/// depth by unloading the opposite end of the window.
#[derive(Default)]
pub struct EarlierTurnsState {
    pub pages: VecDeque<EarlierPageEntry>,
    pub next_cursor: Option<PageCursor>,
    pub unloaded_newer_cursors: Vec<PageCursor>,
    pub newest_unloaded: bool,
    pub has_loaded_any: bool,
    pub loading: bool,
    pub loading_newer: bool,
    pub revision: u64,
    pub pending_scroll_restore: Option<(f32, f32, bool)>,
}

impl EarlierTurnsState {
    pub fn clear(&mut self) {
        self.pages.clear();
        self.next_cursor = None;
        self.unloaded_newer_cursors.clear();
        self.newest_unloaded = false;
        self.has_loaded_any = false;
        self.loading = false;
        self.loading_newer = false;
        self.revision = self.revision.wrapping_add(1);
        self.pending_scroll_restore = None;
    }

    pub fn effective_next_cursor(&self, newest_page: &AcpChatPage) -> Option<PageCursor> {
        if self.has_loaded_any {
            self.next_cursor.clone()
        } else {
            newest_page.next_cursor.clone()
        }
    }

    pub fn has_load_button(&self, newest_page: &AcpChatPage) -> bool {
        self.loading || self.effective_next_cursor(newest_page).is_some()
    }

    pub fn has_newer_unloaded(&self) -> bool {
        self.newest_unloaded || !self.unloaded_newer_cursors.is_empty()
    }

    /// Appends a newly fetched older page (moving upward into history) and trims the newer end
    /// when `trim_immediately` is true so `pages.len()` never exceeds `MAX_EARLIER_WINDOW_PAGES`.
    pub fn push_older_page(
        &mut self,
        request_cursor: PageCursor,
        page: AcpChatPage,
        view: ChatViewModel,
        trim_immediately: bool,
    ) {
        self.has_loaded_any = true;
        self.next_cursor = page.next_cursor.clone();
        if page.turns.as_slice().is_empty() {
            return;
        }
        self.pages.push_back(EarlierPageEntry {
            request_cursor,
            page,
            view,
        });
        if trim_immediately {
            self.trim_newer_to_window_cap();
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// Trims excess newer pages from the bottom of the sliding window to enforce
    /// `MAX_EARLIER_WINDOW_PAGES`, recording their cursors for scroll-down reload.
    pub fn trim_newer_to_window_cap(&mut self) -> bool {
        let mut trimmed = false;
        if self.pages.len() > MAX_EARLIER_WINDOW_PAGES && !self.newest_unloaded {
            self.newest_unloaded = true;
            trimmed = true;
        }
        while self.pages.len() > MAX_EARLIER_WINDOW_PAGES {
            if let Some(evicted) = self.pages.pop_front() {
                if self.unloaded_newer_cursors.len() >= MAX_UNLOADED_NEWER_CURSORS {
                    self.unloaded_newer_cursors.remove(0);
                }
                self.unloaded_newer_cursors.push(evicted.request_cursor);
                trimmed = true;
            }
        }
        if trimmed {
            self.revision = self.revision.wrapping_add(1);
        }
        trimmed
    }

    /// Re-attaches a reloaded newer page (moving downward back toward live turns) and trims the
    /// oldest page at the top so the window remains bounded.
    pub fn push_reloaded_newer_page(
        &mut self,
        request_cursor: PageCursor,
        page: AcpChatPage,
        view: ChatViewModel,
    ) {
        if !page.turns.as_slice().is_empty() {
            self.pages.push_front(EarlierPageEntry {
                request_cursor,
                page,
                view,
            });
            while self.pages.len() > MAX_EARLIER_WINDOW_PAGES {
                if let Some(evicted_old) = self.pages.pop_back() {
                    self.next_cursor = Some(evicted_old.request_cursor);
                }
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Re-attaches the live newest page (`LoadedChat`) once intermediate unloaded pages restore.
    pub fn reattach_live_newest(&mut self) {
        if self.newest_unloaded {
            self.newest_unloaded = false;
            while self.pages.len() >= MAX_EARLIER_WINDOW_PAGES {
                if let Some(evicted_old) = self.pages.pop_back() {
                    self.next_cursor = Some(evicted_old.request_cursor);
                }
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Returns all currently mounted window turns in chronological (oldest-first) order.
    pub fn chronological_turns<'a>(
        &'a self,
        newest: &'a LoadedChat,
    ) -> Vec<(&'a TurnViewModel, &'a TurnProjection, bool)> {
        let mut seen: HashSet<&'a str> = HashSet::new();
        let mut newest_first: Vec<(&'a TurnViewModel, &'a TurnProjection, bool)> = Vec::new();
        if !self.newest_unloaded {
            for (vm, proj) in newest
                .view
                .turns
                .iter()
                .zip(newest.page.turns.as_slice().iter())
            {
                if seen.insert(proj.id.as_str()) {
                    newest_first.push((vm, proj, true));
                }
            }
        }
        for entry in &self.pages {
            for (vm, proj) in entry
                .view
                .turns
                .iter()
                .zip(entry.page.turns.as_slice().iter())
            {
                if seen.insert(proj.id.as_str()) {
                    newest_first.push((vm, proj, false));
                }
            }
        }
        newest_first.reverse();
        newest_first
    }

    /// Adjusts scroll offset after prepending older turns, then trims excess offscreen newer
    /// pages from the bottom without shifting the top-relative viewport offset.
    pub(super) fn flush_scroll_restore(
        &mut self,
        scroll_handle: &gpui::ScrollHandle,
        pane: &Entity<ChatPane>,
        window: &mut Window,
    ) {
        let Some((prev_max_y, prev_offset_y, needs_trim)) = self.pending_scroll_restore.take()
        else {
            return;
        };
        let handle = scroll_handle.clone();
        let trim_pane = pane.clone();
        window.on_next_frame(move |_, cx| {
            let new_max_y = f32::from(handle.max_offset().y).abs();
            let delta = (new_max_y - prev_max_y).max(0.0);
            if delta > 0.5 {
                let cur = handle.offset();
                let next_y = (prev_offset_y - delta).clamp(-new_max_y, 0.0);
                handle.set_offset(gpui::point(cur.x, px(next_y)));
            }
            if needs_trim {
                trim_pane.update(cx, |this, cx| {
                    if this.earlier_turns.trim_newer_to_window_cap() {
                        cx.notify();
                    }
                });
            }
        });
    }
}

impl ChatPane {
    pub(super) fn maybe_load_on_scroll(&mut self, cx: &mut Context<Self>) {
        let max_y = f32::from(self.scroll_handle.max_offset().y).abs();
        if max_y <= 1.0 {
            return;
        }
        let cur_y = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
        let Some(cid) = self.last_chat_id.clone() else {
            return;
        };
        if cur_y <= SCROLL_TOP_LOAD_THRESHOLD_PX
            && !self.earlier_turns.loading
            && !self.follow_bottom.is_following()
        {
            let target = {
                let s = self.state.read(cx);
                s.chat_pages.get(&cid).and_then(|loaded| {
                    let cursor = self.earlier_turns.effective_next_cursor(&loaded.page)?;
                    Some((
                        loaded.page.project_id.as_str().to_owned(),
                        loaded.page.chat_id.as_str().to_owned(),
                        cursor,
                    ))
                })
            };
            if let Some((pid, chat_id, cursor)) = target {
                self.load_earlier_turns(pid, chat_id, cursor, cx);
                return;
            }
        }
        if (max_y - cur_y) <= SCROLL_BOTTOM_RELOAD_THRESHOLD_PX
            && self.earlier_turns.has_newer_unloaded()
            && !self.earlier_turns.loading_newer
        {
            self.load_newer_turns(cx);
        }
    }

    pub(super) fn load_earlier_turns(
        &mut self,
        project_id: String,
        chat_id: String,
        cursor: PageCursor,
        cx: &mut Context<Self>,
    ) {
        if self.earlier_turns.loading {
            return;
        }
        self.earlier_turns.loading = true;
        let runtime = self.state.read(cx).runtime.clone();
        let expected_chat_id = chat_id.clone();
        let req_cursor = cursor.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let pid = SageProjectId::parse(&project_id).ok()?;
                    let cid = SageChatId::parse(&chat_id).ok()?;
                    let page = runtime.acp().load_chat_page(pid, cid, Some(cursor)).ok()?;
                    let vm = project_chat_page(&page);
                    Some((page, vm))
                })
                .await;

            let _ = this.update(cx, |pane, cx| {
                if pane.last_chat_id.as_deref() != Some(expected_chat_id.as_str()) {
                    return;
                }
                pane.earlier_turns.loading = false;
                if let Some((page, vm)) = fetched {
                    let prev_max_y = f32::from(pane.scroll_handle.max_offset().y).abs();
                    let prev_offset_y = f32::from(pane.scroll_handle.offset().y);
                    let had_turns = !page.turns.as_slice().is_empty();
                    pane.earlier_turns
                        .push_older_page(req_cursor, page, vm, false);
                    if had_turns {
                        pane.follow_bottom.pause();
                        let needs_trim = pane.earlier_turns.pages.len() > MAX_EARLIER_WINDOW_PAGES;
                        pane.earlier_turns.pending_scroll_restore =
                            Some((prev_max_y, prev_offset_y, needs_trim));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn load_newer_turns(&mut self, cx: &mut Context<Self>) {
        if self.earlier_turns.loading_newer || !self.earlier_turns.has_newer_unloaded() {
            return;
        }
        let Some(cursor) = self.earlier_turns.unloaded_newer_cursors.pop() else {
            self.earlier_turns.reattach_live_newest();
            cx.notify();
            return;
        };
        let Some(cid) = self.last_chat_id.clone() else {
            return;
        };
        let Some((project_id, chat_id, runtime)) = ({
            let s = self.state.read(cx);
            s.chat_pages.get(&cid).map(|loaded| {
                (
                    loaded.page.project_id.as_str().to_owned(),
                    loaded.page.chat_id.as_str().to_owned(),
                    s.runtime.clone(),
                )
            })
        }) else {
            return;
        };
        self.earlier_turns.loading_newer = true;
        let expected_chat_id = chat_id.clone();
        let req_cursor = cursor.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let pid = SageProjectId::parse(&project_id).ok()?;
                    let cid = SageChatId::parse(&chat_id).ok()?;
                    let page = runtime.acp().load_chat_page(pid, cid, Some(cursor)).ok()?;
                    let vm = project_chat_page(&page);
                    Some((page, vm))
                })
                .await;

            let _ = this.update(cx, |pane, cx| {
                if pane.last_chat_id.as_deref() != Some(expected_chat_id.as_str()) {
                    return;
                }
                pane.earlier_turns.loading_newer = false;
                if let Some((page, vm)) = fetched {
                    pane.earlier_turns
                        .push_reloaded_newer_page(req_cursor, page, vm);
                } else {
                    pane.earlier_turns.unloaded_newer_cursors.push(req_cursor);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn jump_to_latest_turns(&mut self, cx: &mut Context<Self>) {
        self.earlier_turns.clear();
        self.follow_bottom.reset();
        self.scroll_handle.scroll_to_bottom();
        cx.notify();
    }
}
