//! Bounded sliding-window transcript pagination (`S-61`):
//! Loads older SQLite turn pages automatically on scroll-up without refusing past a fixed page
//! count, keeping memory bounded by unloading newer offscreen pages and reloading them on
//! scroll-down (or one-click Jump to latest).

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use gpui::{Entity, Window};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::{AcpChatPage, TurnProjection};
use sage_ui_model::{ChatViewModel, TurnViewModel};

use super::ChatPane;
use crate::state::LoadedChat;

/// Maximum number of earlier pages retained simultaneously in the sliding transcript window.
pub const MAX_EARLIER_WINDOW_PAGES: usize = 6;
/// Maximum number of unloaded newer page cursors retained for seamless scroll-down reload.
pub const MAX_UNLOADED_NEWER_CURSORS: usize = 256;
/// Backoff duration before auto-retrying a failed pagination fetch on scroll (`S-85`).
pub const LOAD_ERROR_BACKOFF_SECS: u64 = 5;
pub(super) const SCROLL_TOP_LOAD_THRESHOLD_PX: f32 = 160.0;
pub(super) const SCROLL_BOTTOM_RELOAD_THRESHOLD_PX: f32 = 160.0;

/// Computes the compensated scroll `offset.y` (in GPUI's `[-new_max_y, 0.0]` coordinate space)
/// after content is prepended above (`new_max_y > prev_max_y`) or evicted above
/// (`new_max_y < prev_max_y`) so the viewport remains locked to the same transcript turn (`S-84`).
pub fn compute_scroll_offset_after_top_change(
    prev_max_y: f32,
    new_max_y: f32,
    prev_offset_y: f32,
) -> f32 {
    let delta = new_max_y - prev_max_y;
    (prev_offset_y - delta).clamp(-new_max_y.max(0.0), 0.0)
}

/// Applies top-prepend / top-evict height compensation while preserving any in-flight user
/// wheel delta that arrived between queueing the restore and the post-layout frame (`V1`).
fn compensated_top_change_offset(
    prev_max_y: f32,
    new_max_y: f32,
    prev_offset_y: f32,
    cur_y: f32,
) -> f32 {
    let expected_before_delta = prev_offset_y.clamp(-new_max_y.max(0.0), 0.0);
    let in_flight_user_delta = cur_y - expected_before_delta;
    compute_scroll_offset_after_top_change(
        prev_max_y,
        new_max_y,
        prev_offset_y + in_flight_user_delta,
    )
}

/// Returns true when live chat activity (a newly sent prompt or newly started streaming turn)
/// should re-attach the transcript to the live newest page (`S-85`).
pub fn should_reattach_live_for_activity(
    has_newer_unloaded: bool,
    prev_had_pending: bool,
    has_pending: bool,
    prev_live_turn_id: Option<&str>,
    cur_live_turn_id: Option<&str>,
    cur_has_live_work: bool,
) -> bool {
    if !has_newer_unloaded {
        return false;
    }
    if !prev_had_pending && has_pending {
        return true;
    }
    cur_has_live_work && cur_live_turn_id.is_some() && cur_live_turn_id != prev_live_turn_id
}

/// Two-phase scroll compensation state for top-prepend and bottom-append + top-evict (`S-84`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PendingScrollRestore {
    AfterTopPrepend {
        prev_max_y: f32,
        prev_offset_y: f32,
        trim_bottom: bool,
    },
    AfterBottomAppendTrimTop {
        keep_live_slot: bool,
    },
    AfterTopEvict {
        prev_max_y: f32,
        prev_offset_y: f32,
    },
}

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
    pub jump_autoload_attempts: u8,
    pub newest_unloaded: bool,
    pub newer_history_truncated: bool,
    pub has_loaded_any: bool,
    pub loading: bool,
    pub loading_newer: bool,
    pub load_error: Option<String>,
    pub load_error_retry_at: Option<Instant>,
    pub load_newer_error: Option<String>,
    pub load_newer_retry_at: Option<Instant>,
    pub revision: u64,
    pub pending_scroll_restore: Option<PendingScrollRestore>,
}

impl EarlierTurnsState {
    pub fn clear(&mut self) {
        self.pages.clear();
        self.next_cursor = None;
        self.unloaded_newer_cursors.clear();
        self.newest_unloaded = false;
        self.newer_history_truncated = false;
        self.has_loaded_any = false;
        self.loading = false;
        self.loading_newer = false;
        self.load_error = None;
        self.load_error_retry_at = None;
        self.load_newer_error = None;
        self.load_newer_retry_at = None;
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
        self.loading
            || self.load_error.is_some()
            || self.effective_next_cursor(newest_page).is_some()
    }

    pub fn has_newer_unloaded(&self) -> bool {
        self.newest_unloaded
            || self.newer_history_truncated
            || !self.unloaded_newer_cursors.is_empty()
    }

    pub fn can_auto_load_older(&self, now: Instant) -> bool {
        !self.loading
            && self
                .load_error_retry_at
                .is_none_or(|retry_at| now >= retry_at)
    }

    pub fn can_auto_load_newer(&self, now: Instant) -> bool {
        !self.loading_newer
            && !self.newer_history_truncated
            && self
                .load_newer_retry_at
                .is_none_or(|retry_at| now >= retry_at)
    }

    pub fn record_load_older_error(&mut self, msg: String, now: Instant) {
        self.load_error = Some(msg);
        self.load_error_retry_at = Some(now + Duration::from_secs(LOAD_ERROR_BACKOFF_SECS));
    }

    pub fn clear_load_older_error(&mut self) {
        self.load_error = None;
        self.load_error_retry_at = None;
    }

    pub fn record_load_newer_error(&mut self, msg: String, now: Instant) {
        self.load_newer_error = Some(msg);
        self.load_newer_retry_at = Some(now + Duration::from_secs(LOAD_ERROR_BACKOFF_SECS));
    }

    pub fn clear_load_newer_error(&mut self) {
        self.load_newer_error = None;
        self.load_newer_retry_at = None;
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
        self.clear_load_older_error();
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
    /// `MAX_EARLIER_WINDOW_PAGES`, recording their cursors for scroll-down reload without
    /// silently dropping cursors past `MAX_UNLOADED_NEWER_CURSORS` (`S-85`).
    pub fn trim_newer_to_window_cap(&mut self) -> bool {
        let mut trimmed = false;
        if self.pages.len() > MAX_EARLIER_WINDOW_PAGES && !self.newest_unloaded {
            self.newest_unloaded = true;
            trimmed = true;
        }
        while self.pages.len() > MAX_EARLIER_WINDOW_PAGES {
            if let Some(evicted) = self.pages.pop_front() {
                if self.newer_history_truncated
                    || self.unloaded_newer_cursors.len() >= MAX_UNLOADED_NEWER_CURSORS
                {
                    self.newer_history_truncated = true;
                    self.unloaded_newer_cursors.clear();
                } else {
                    self.unloaded_newer_cursors.push(evicted.request_cursor);
                }
                trimmed = true;
            }
        }
        if trimmed {
            self.revision = self.revision.wrapping_add(1);
        }
        trimmed
    }

    /// Trims excess older pages from the top of the sliding window after appending newer turns
    /// at the bottom, preserving `next_cursor` so scrolling back up seamlessly reloads them.
    pub fn trim_older_to_window_cap(&mut self, keep_live_slot: bool) -> bool {
        let max_pages = if keep_live_slot {
            MAX_EARLIER_WINDOW_PAGES.saturating_sub(1)
        } else {
            MAX_EARLIER_WINDOW_PAGES
        };
        let mut trimmed = false;
        while self.pages.len() > max_pages {
            if let Some(evicted_old) = self.pages.pop_back() {
                self.next_cursor = Some(evicted_old.request_cursor);
                trimmed = true;
            }
        }
        if trimmed {
            self.revision = self.revision.wrapping_add(1);
        }
        trimmed
    }

    /// Re-attaches a reloaded newer page (moving downward back toward live turns). When
    /// `trim_immediately` is false, defers top-eviction to `flush_scroll_restore` so scroll
    /// offset is compensated without jumping (`S-84`).
    pub fn push_reloaded_newer_page(
        &mut self,
        request_cursor: PageCursor,
        page: AcpChatPage,
        view: ChatViewModel,
        trim_immediately: bool,
    ) {
        self.clear_load_newer_error();
        if !page.turns.as_slice().is_empty() {
            self.pages.push_front(EarlierPageEntry {
                request_cursor,
                page,
                view,
            });
            if trim_immediately {
                self.trim_older_to_window_cap(false);
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Re-attaches the live newest page (`LoadedChat`) once intermediate unloaded pages restore.
    /// If cursor history exceeded `MAX_UNLOADED_NEWER_CURSORS`, clears stale older pages instead
    /// of creating a silent gap.
    pub fn reattach_live_newest(&mut self, trim_immediately: bool) {
        if self.newer_history_truncated {
            self.clear();
            return;
        }
        if self.newest_unloaded {
            self.clear_load_newer_error();
            self.newest_unloaded = false;
            if trim_immediately {
                self.trim_older_to_window_cap(true);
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

    /// Compensates scroll offset after top-prepend or bottom-append + top-eviction (`S-84`, `S1`).
    pub(super) fn flush_scroll_restore(
        &mut self,
        scroll_handle: &gpui::ScrollHandle,
        pane: &Entity<ChatPane>,
        window: &mut Window,
    ) {
        let Some(restore) = self.pending_scroll_restore.take() else {
            return;
        };
        let handle = scroll_handle.clone();
        let trim_pane = pane.clone();
        window.on_next_frame(move |_, cx| {
            let scope = super::selectable_md::SelectionScope::ChatPane(
                super::selectable_md::ChatScopeSlot::from_tag(trim_pane.read(cx).slot.tag()),
            );
            match restore {
                PendingScrollRestore::AfterTopPrepend {
                    prev_max_y,
                    prev_offset_y,
                    trim_bottom,
                } => {
                    let new_max_y = f32::from(handle.max_offset().y).abs();
                    if (new_max_y - prev_max_y).abs() > 0.5 {
                        let cur_y = f32::from(handle.offset().y);
                        let next_y = compensated_top_change_offset(
                            prev_max_y,
                            new_max_y,
                            prev_offset_y,
                            cur_y,
                        );
                        super::scroll_owner::TranscriptScrollOwner::apply_offset(
                            scope,
                            &handle,
                            super::scroll_owner::ScrollWriteKind::WindowingCompensate,
                            next_y,
                            cx,
                        );
                    }
                    if trim_bottom {
                        trim_pane.update(cx, |this, cx| {
                            if this.earlier_turns.trim_newer_to_window_cap() {
                                cx.notify();
                            }
                        });
                    }
                }
                PendingScrollRestore::AfterBottomAppendTrimTop { keep_live_slot } => {
                    let prev_max_y = f32::from(handle.max_offset().y).abs();
                    let prev_offset_y = f32::from(handle.offset().y);
                    trim_pane.update(cx, |this, cx| {
                        if this.earlier_turns.trim_older_to_window_cap(keep_live_slot) {
                            this.earlier_turns.pending_scroll_restore =
                                Some(PendingScrollRestore::AfterTopEvict {
                                    prev_max_y,
                                    prev_offset_y,
                                });
                            cx.notify();
                        }
                    });
                }
                PendingScrollRestore::AfterTopEvict {
                    prev_max_y,
                    prev_offset_y,
                } => {
                    let new_max_y = f32::from(handle.max_offset().y).abs();
                    if (new_max_y - prev_max_y).abs() > 0.5 {
                        let cur_y = f32::from(handle.offset().y);
                        let next_y = compensated_top_change_offset(
                            prev_max_y,
                            new_max_y,
                            prev_offset_y,
                            cur_y,
                        );
                        super::scroll_owner::TranscriptScrollOwner::apply_offset(
                            scope,
                            &handle,
                            super::scroll_owner::ScrollWriteKind::WindowingCompensate,
                            next_y,
                            cx,
                        );
                    }
                }
            }
        });
    }
}
