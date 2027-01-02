//! Shared diff surface state (prepared rows, virtual list, selected row, inline line comment)
//! of Editor Diff tabs and the Agent right-pane Changes diff.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, ListAlignment, ListOffset, ListState,
    SharedString, Window, px,
};
use gpui_component::input::InputState;

use sage_domain::editor::FileDiff;
use sage_ui_model::HarnessMark;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::diff_model::PreparedDiff;
use super::diff_syntax::DiffSyntax;
use super::line_comment::LineComment;

const ROWS_ABOVE_CHANGE: usize = 5;

/// The thread of a pull request. A note goes there as a message, never to GitHub.
#[derive(Clone)]
pub struct NoteReader {
    pub project_id: String,
    pub chat_id: String,
    pub title: String,
    pub elsewhere: Option<String>,
    pub agent: SharedString,
    pub mark: HarnessMark,
}

pub struct DiffSurface {
    /// Visible width of the hosting diff viewport, measured each prepaint so the inline comment
    /// box stays inside the pane even when long lines widen the scrollable content.
    pub viewport_w: Rc<Cell<f32>>,
    /// Right edge of the visible part, measured from the left edge of the scrolled rows.
    pub visible_right: Rc<Cell<f32>>,
    pub prepared: Option<PreparedDiff>,
    pub syntax: DiffSyntax,
    pub open_folds: BTreeSet<u32>,
    pub current_change: Option<usize>,
    pub list_state: ListState,
    pub diff_rows: Range<usize>,
    pub(crate) rows_after: usize,
    pub selected_row: Option<usize>,
    pub comment: Option<LineComment>,
    pub comment_input: Entity<InputState>,
    focus_comment_pending: bool,
}

impl DiffSurface {
    pub fn new<V: 'static>(
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        Self {
            viewport_w: Rc::default(),
            visible_right: Rc::default(),
            prepared: None,
            syntax: DiffSyntax::default(),
            open_folds: BTreeSet::new(),
            current_change: None,
            list_state: ListState::new(0, ListAlignment::Top, px(240.0)),
            diff_rows: 0..0,
            rows_after: 0,
            selected_row: None,
            comment: None,
            comment_input: cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)),
            focus_comment_pending: false,
        }
    }

    pub fn set_prepared(&mut self, prepared: Option<PreparedDiff>) {
        let selected =
            |prepared: &Option<PreparedDiff>| prepared.as_ref()?.row_raw_text(self.selected_row?);
        if selected(&self.prepared) != selected(&prepared) {
            self.selected_row = None;
        }
        self.prepared = prepared;
        let changes = self.prepared.as_ref().map_or(0, |p| p.changes.len());
        self.current_change = match (self.current_change, changes) {
            (None, _) | (_, 0) => None,
            (Some(current), _) => Some(current.min(changes - 1)),
        };
        self.sync_list_len();
    }

    pub fn sync_list_len(&mut self) {
        let mut top = self.list_state.logical_scroll_top();
        let is_below = self.rows_after > 0 && top.item_ix >= self.diff_rows.end;
        let mut len = self.prepared.as_ref().map_or(0, |p| p.rows.len());
        if let (Some(prepared), Some(comment)) = (&self.prepared, &mut self.comment) {
            len += 1;
            if let Some(left) = comment.place(prepared).filter(|_| !is_below) {
                top.item_ix = (top.item_ix + comment.row).saturating_sub(left);
            }
        }
        let end = self.diff_rows.start + len;
        if is_below {
            top.item_ix = top.item_ix - self.diff_rows.end + end;
        }
        self.diff_rows.end = end;
        self.list_state.reset(self.diff_rows.end + self.rows_after);
        self.list_state.scroll_to(top);
    }

    pub fn set_rows_around(&mut self, before: usize, after: usize) {
        if (self.diff_rows.start, self.rows_after) == (before, after) {
            return;
        }
        let mut top = self.list_state.logical_scroll_top();
        if top.item_ix >= self.diff_rows.start {
            top.item_ix = top.item_ix - self.diff_rows.start + before;
        } else if before == 0 {
            top = ListOffset::default();
        }
        (self.diff_rows.start, self.rows_after) = (before, after);
        self.sync_list_len();
        self.list_state.scroll_to(top);
    }

    /// Moves to the next or previous change, around the ends, and brings it into view.
    pub fn step_change(&mut self, forward: bool) {
        let Some(prepared) = &self.prepared else {
            return;
        };
        let count = prepared.changes.len();
        let next = match self.current_change {
            _ if count == 0 => return,
            None if forward => 0,
            None => count - 1,
            Some(current) if forward => (current + 1) % count,
            Some(current) => (current + count - 1) % count,
        };
        let first_row = prepared.changes[next].rows.start;
        self.current_change = Some(next);
        self.list_state.scroll_to(ListOffset {
            item_ix: first_row.saturating_sub(ROWS_ABOVE_CHANGE),
            offset_in_item: px(0.0),
        });
    }

    pub fn extend_comment(&mut self, row: usize, cx: &App) {
        let open = self.comment.as_ref().zip(self.prepared.as_ref());
        let Some(longer) = open.and_then(|(comment, rows)| comment.extended_to(rows, row)) else {
            return self.toggle_comment(row, cx);
        };
        self.comment = Some(longer);
        self.focus_comment_pending = true;
        self.sync_list_len();
    }

    /// Opens the comment box on a row, or moves the open one there. A box with text stays open.
    pub fn toggle_comment(&mut self, row: usize, cx: &App) {
        let is_empty = self.comment_input.read(cx).value().is_empty();
        let open = self
            .comment
            .take_if(|comment| is_empty || comment.row != row);
        if self.comment.is_some() {
            self.focus_comment_pending = true;
        } else if open.is_none_or(|comment| comment.row != row) {
            let prepared = self.prepared.as_ref();
            self.comment = prepared.and_then(|prepared| LineComment::at_row(prepared, row));
            self.focus_comment_pending = true;
        }
        self.sync_list_len();
    }

    pub fn follow_comment_patch(
        &mut self,
        old: Option<std::sync::Arc<super::diff_patch::PreparedPatch>>,
        new: Option<&FileDiff>,
    ) {
        if let Some(comment) = &mut self.comment {
            comment.follow_patch(old, new);
        }
    }

    pub fn estimated_bytes(&self) -> usize {
        self.prepared
            .as_ref()
            .map_or(0, super::diff_model::PreparedDiff::estimated_bytes)
            + self.syntax.estimated_bytes()
    }

    pub fn clear_comment(&mut self) {
        if self.comment.take().is_some() {
            self.sync_list_len();
        }
    }

    /// Drops the selected row and change (scope / layout / file switches).
    pub fn reset_interaction(&mut self) {
        self.selected_row = None;
        self.current_change = None;
        self.list_state.scroll_to(ListOffset::default());
    }

    pub fn focus_pending_comment(&mut self, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.focus_comment_pending) {
            self.comment_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
    }
}

/// A view hosting a [`DiffSurface`] rendered by the shared diff row renderers.
pub trait DiffHost: 'static + Sized {
    /// Comments go to the chat of the review, if there is one, and not to the open chat.
    const IS_REVIEWED: bool;

    fn diff_surface(&self) -> &DiffSurface;
    fn diff_surface_mut(&mut self) -> &mut DiffSurface;
    fn workbench(&self) -> &Entity<WorkbenchState>;

    fn note_reader(&self) -> Option<&NoteReader> {
        None
    }
    fn open_fold(&mut self, _first_line: u32, _window: &mut Window, _cx: &mut Context<Self>) {}
    fn change_buttons(
        &self,
        _change: usize,
        _ent: &Entity<Self>,
        _palette: SagePalette,
    ) -> Option<AnyElement> {
        None
    }
    /// Agent-resolvable path included in the prompt payload sent to harnesses.
    fn comment_path(&self, cx: &App) -> String;
    /// Display-only short label for the composer context chip (may carry a multi-root prefix).
    fn comment_label(&self, cx: &App) -> String {
        let path = self.comment_path(cx);
        path.rsplit('/').next().unwrap_or(&path).to_owned()
    }
}
