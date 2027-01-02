use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use gpui::{Context, Pixels, Task, Window, px};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::{AcpChatPage, TurnProjection};
use sage_ui_model::{ChatViewModel, TurnViewModel};

use super::ChatPane;
use super::scroll_owner::{ScrollWriteKind, TranscriptScrollOwner};
use sage_gpui_core::state::LoadedChat;

pub const MAX_EARLIER_WINDOW_PAGES: usize = 6;
pub const MAX_UNLOADED_NEWER_CURSORS: usize = 256;
pub const LOAD_ERROR_BACKOFF_SECS: u64 = 5;

/// The offset that keeps the same turn in view after the content above it grew or shrank.
pub(super) fn compute_scroll_offset_after_top_change(
    prev_max_y: f32,
    new_max_y: f32,
    prev_offset_y: f32,
) -> f32 {
    (prev_offset_y - (new_max_y - prev_max_y)).clamp(-new_max_y.max(0.0), 0.0)
}

/// Whether a prompt just sent or an answer just started brings a pane that shows old turns back
/// to the newest ones.
pub fn should_reattach_live_for_activity(
    has_newer_unloaded: bool,
    prev_had_pending: bool,
    has_pending: bool,
    prev_live_turn_id: Option<&str>,
    cur_live_turn_id: Option<&str>,
    cur_has_live_work: bool,
) -> bool {
    let has_new_answer =
        cur_has_live_work && cur_live_turn_id.is_some() && cur_live_turn_id != prev_live_turn_id;
    has_newer_unloaded && ((has_pending && !prev_had_pending) || has_new_answer)
}

pub(super) enum WindowChange {
    AddedAbove { max_y: Pixels, offset_y: Pixels },
    AddedBelow,
}

pub struct EarlierPageEntry {
    request_cursor: PageCursor,
    pub(super) page: AcpChatPage,
    view: ChatViewModel,
}

/// Loading in one direction, and why it last failed.
#[derive(Default)]
pub struct PageLoad {
    pub(super) is_running: bool,
    pub(super) error: Option<(&'static str, Instant)>,
    pub(super) task: Option<Task<()>>,
}

impl PageLoad {
    pub fn fail(&mut self, error: &'static str, now: Instant) {
        let retry_at = now + Duration::from_secs(LOAD_ERROR_BACKOFF_SECS);
        self.error = Some((error, retry_at));
    }

    pub fn may_start(&self, now: Instant) -> bool {
        !self.is_running && self.error.is_none_or(|(_, retry_at)| now >= retry_at)
    }
}

/// The older pages a pane shows. It holds `MAX_EARLIER_WINDOW_PAGES`, and reading on unloads the
/// other end.
#[derive(Default)]
pub struct EarlierTurnsState {
    pub pages: VecDeque<EarlierPageEntry>,
    next_cursor: Option<PageCursor>,
    pub unloaded_newer_cursors: Vec<PageCursor>,
    pub newest_unloaded: bool,
    pub newer_history_truncated: bool,
    has_loaded_any: bool,
    pub older: PageLoad,
    pub newer: PageLoad,
    pub(super) revision: u64,
    pub(super) change: Option<WindowChange>,
    pub(super) jump_load: Option<(String, Task<()>)>,
}

impl EarlierTurnsState {
    pub fn clear(&mut self) {
        *self = Self {
            revision: self.revision.wrapping_add(1),
            ..Self::default()
        };
    }

    pub fn effective_next_cursor(&self, newest_page: &AcpChatPage) -> Option<PageCursor> {
        if self.has_loaded_any {
            self.next_cursor.clone()
        } else {
            newest_page.next_cursor.clone()
        }
    }

    pub fn has_load_button(&self, newest_page: &AcpChatPage) -> bool {
        self.older.is_running
            || self.older.error.is_some()
            || self.effective_next_cursor(newest_page).is_some()
    }

    pub fn has_newer_unloaded(&self) -> bool {
        self.newest_unloaded
            || self.newer_history_truncated
            || !self.unloaded_newer_cursors.is_empty()
    }

    pub fn push_older_page(
        &mut self,
        request_cursor: PageCursor,
        page: AcpChatPage,
        view: ChatViewModel,
        trim_immediately: bool,
    ) {
        self.older.error = None;
        self.has_loaded_any = true;
        self.next_cursor.clone_from(&page.next_cursor);
        if page.turns.as_slice().is_empty() {
            return;
        }
        self.pages.push_back(EarlierPageEntry {
            request_cursor,
            page,
            view,
        });
        if trim_immediately {
            self.trim_newer();
        }
        self.revision = self.revision.wrapping_add(1);
    }

    fn trim_newer(&mut self) -> bool {
        let excess = self.pages.len().saturating_sub(MAX_EARLIER_WINDOW_PAGES);
        if excess == 0 {
            return false;
        }
        self.newest_unloaded = true;
        self.revision = self.revision.wrapping_add(1);
        for gone in self.pages.drain(..excess) {
            self.newer_history_truncated |=
                self.unloaded_newer_cursors.len() >= MAX_UNLOADED_NEWER_CURSORS;
            if self.newer_history_truncated {
                self.unloaded_newer_cursors.clear();
            } else {
                self.unloaded_newer_cursors.push(gone.request_cursor);
            }
        }
        true
    }

    fn trim_older(&mut self) -> bool {
        let max_pages = MAX_EARLIER_WINDOW_PAGES - usize::from(!self.newest_unloaded);
        let Some(first_gone) = self.pages.get(max_pages) else {
            return false;
        };
        self.next_cursor = Some(first_gone.request_cursor.clone());
        self.pages.truncate(max_pages);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub(super) fn push_reloaded_newer_page(
        &mut self,
        request_cursor: PageCursor,
        page: AcpChatPage,
        view: ChatViewModel,
    ) {
        self.newer.error = None;
        if !page.turns.as_slice().is_empty() {
            self.pages.push_front(EarlierPageEntry {
                request_cursor,
                page,
                view,
            });
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Shows the newest page again. Without the cursors of all pages before it, the older ones go,
    /// so that no gap can stay unseen.
    pub fn reattach_live_newest(&mut self) {
        if self.newer_history_truncated {
            self.clear();
        } else if self.newest_unloaded {
            self.newer.error = None;
            self.newest_unloaded = false;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// The turns of all shown pages, the oldest first, each with whether it is on the newest page.
    pub fn chronological_turns<'a>(
        &'a self,
        newest: &'a LoadedChat,
    ) -> Vec<(&'a TurnViewModel, &'a TurnProjection, bool)> {
        if self.pages.is_empty() {
            if self.newest_unloaded {
                return Vec::new();
            }
            let mut turns: Vec<_> = newest
                .view
                .turns
                .iter()
                .zip(newest.page.turns.as_slice())
                .map(|(vm, turn)| (vm.as_ref(), turn, true))
                .collect();
            turns.reverse();
            return turns;
        }
        let newest =
            (!self.newest_unloaded).then_some((newest.view.as_ref(), newest.page.as_ref(), true));
        let older = (self.pages.iter()).map(|entry| (&entry.view, &entry.page, false));
        let mut seen = HashSet::new();
        let mut turns: Vec<_> = newest
            .into_iter()
            .chain(older)
            .flat_map(|(view, page, is_newest)| {
                let turns = view.turns.iter().zip(page.turns.as_slice());
                turns.map(move |(vm, turn)| (vm.as_ref(), turn, is_newest))
            })
            .filter(|(_, turn, _)| seen.insert(turn.id.as_str()))
            .collect();
        turns.reverse();
        turns
    }
}

impl ChatPane {
    /// Keeps what you read in place after pages were added, and then unloads the other end.
    pub(super) fn follow_window_change(&mut self, window: &mut Window, cx: &Context<Self>) {
        let Some(change) = self.earlier_turns.change.take() else {
            return;
        };
        cx.on_next_frame(window, move |pane, _, cx| {
            let offset_y = pane.scroll_handle.offset().y;
            let (next_y, has_trimmed) = match change {
                WindowChange::AddedAbove {
                    max_y,
                    offset_y: before,
                } => {
                    let new_max_y = pane.scroll_handle.max_offset().y;
                    let scrolled_since = offset_y - before.clamp(-new_max_y, px(0.0));
                    let next_y = compute_scroll_offset_after_top_change(
                        f32::from(max_y),
                        f32::from(new_max_y),
                        f32::from(before + scrolled_since),
                    );
                    (px(next_y), pane.earlier_turns.trim_newer())
                }
                WindowChange::AddedBelow if pane.earlier_turns.trim_older() => {
                    let gone = pane.height_above_oldest_turn(cx).unwrap_or_default();
                    (offset_y + gone, true)
                }
                WindowChange::AddedBelow => return,
            };
            let moved = TranscriptScrollOwner::apply_offset(
                pane.scope(),
                &pane.scroll_handle,
                ScrollWriteKind::WindowingCompensate,
                next_y,
                cx,
            );
            if has_trimmed || moved {
                pane.transcript.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
        });
    }
}
