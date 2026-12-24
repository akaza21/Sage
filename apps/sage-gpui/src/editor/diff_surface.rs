//! Shared diff surface state (prepared rows, virtual list, selected row, inline line comment)
//! plus the single inline-comment box and submission path used by Editor Diff tabs and the
//! Agent right-pane Changes diff.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, ListAlignment, ListOffset,
    ListState, Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Sizable as _, h_flex, v_flex};

use sage_domain::editor::FileDiff;

use crate::state::{DRAFT_CHAT_KEY, LINE_COMMENT_LABEL, WorkbenchState};
use crate::theme::SagePalette;

use super::diff_model::PreparedDiff;
use super::diff_syntax::DiffSyntax;
use super::line_comment::LineComment;

const ROWS_ABOVE_CHANGE: usize = 5;

/// Which chat composer receives a diff line comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentDestination {
    /// The Editor review session's chat, falling back to the active chat.
    ReviewChat,
    /// The active Agent chat.
    ActiveChat,
}

impl CommentDestination {
    fn chat_key(self, st: &WorkbenchState) -> String {
        let review = match self {
            Self::ReviewChat => st.editor_review.session.as_ref().map(|r| r.chat_id.clone()),
            Self::ActiveChat => None,
        };
        review
            .or_else(|| st.active_chat_id.clone())
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned())
    }

    fn hint(self, line_no: u32) -> String {
        match self {
            Self::ReviewChat => format!("Line {line_no} · review"),
            Self::ActiveChat => format!("Line {line_no} · agent"),
        }
    }

    fn toast_target(self) -> &'static str {
        match self {
            Self::ReviewChat => "review chat",
            Self::ActiveChat => "composer",
        }
    }
}

/// Attaches `body` for `rel_path:line_no` as a composer context chip labelled
/// `Comment · <file>:<line>`; returns whether the chip was attached.
pub fn attach_line_comment(
    state: &Entity<WorkbenchState>,
    rel_path: &str,
    line_no: u32,
    body: &str,
    dest: CommentDestination,
    cx: &mut App,
) -> bool {
    let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
    attach_line_comment_with_label(state, base, rel_path, line_no, body, dest, cx)
}

/// Attaches `body` using a human-readable display `chip_name` (e.g. `alpha/lib.rs`) while keeping
/// `payload_path` strictly agent-resolvable (`src/lib.rs` on primary root or absolute path on
/// secondary roots) (`R1`).
pub fn attach_line_comment_with_label(
    state: &Entity<WorkbenchState>,
    chip_name: &str,
    payload_path: &str,
    line_no: u32,
    body: &str,
    dest: CommentDestination,
    cx: &mut App,
) -> bool {
    let body = body.trim();
    if body.is_empty() {
        return false;
    }
    let label = format!("{LINE_COMMENT_LABEL}{chip_name}:{line_no}");
    let payload = format!("{payload_path}:{line_no}\n{body}");
    state.update(cx, |st, cx| {
        let chat_key = dest.chat_key(st);
        let ok = st.push_context_chip(&chat_key, label.clone(), payload, cx);
        if ok {
            st.push_toast(
                format!("Attached {label} to {}.", dest.toast_target()),
                false,
            );
            cx.notify();
        }
        ok
    })
}

pub(crate) struct DiffSurface {
    /// Visible width of the hosting diff viewport, measured each prepaint so the inline comment
    /// box stays inside the pane even when long lines widen the scrollable content.
    pub(crate) viewport_w: Rc<Cell<f32>>,
    /// Right edge of the visible part, measured from the left edge of the scrolled rows.
    pub(crate) visible_right: Rc<Cell<f32>>,
    pub(crate) prepared: Option<PreparedDiff>,
    pub(crate) syntax: DiffSyntax,
    pub(crate) open_folds: BTreeSet<u32>,
    pub(crate) current_change: Option<usize>,
    pub(crate) list_state: ListState,
    pub(crate) diff_rows: Range<usize>,
    rows_after: usize,
    pub(crate) selected_row: Option<usize>,
    pub(crate) comment: Option<LineComment>,
    pub(crate) comment_input: Entity<InputState>,
    focus_comment_pending: bool,
}

impl DiffSurface {
    pub(crate) fn new<V: 'static>(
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

    pub(crate) fn set_prepared(&mut self, prepared: Option<PreparedDiff>) {
        self.prepared = prepared;
        let changes = self.prepared.as_ref().map_or(0, |p| p.changes.len());
        self.current_change = match (self.current_change, changes) {
            (None, _) | (_, 0) => None,
            (Some(current), _) => Some(current.min(changes - 1)),
        };
        self.sync_list_len();
    }

    pub(crate) fn set_rows_around(&mut self, before: usize, after: usize) {
        if (self.diff_rows.start, self.rows_after) == (before, after) {
            return;
        }
        let mut top = self.list_state.logical_scroll_top();
        if top.item_ix >= self.diff_rows.start {
            top.item_ix = top.item_ix - self.diff_rows.start + before;
        }
        (self.diff_rows.start, self.rows_after) = (before, after);
        self.sync_list_len();
        self.list_state.scroll_to(top);
    }

    pub(crate) fn sync_list_len(&mut self) {
        let mut top = self.list_state.logical_scroll_top();
        let mut len = self.prepared.as_ref().map_or(0, |p| p.rows.len());
        if let (Some(prepared), Some(comment)) = (&self.prepared, &mut self.comment) {
            len += 1;
            if let Some(left) = comment.place(prepared) {
                top.item_ix = (top.item_ix + comment.row).saturating_sub(left);
            }
        }
        self.diff_rows.end = self.diff_rows.start + len;
        self.list_state.reset(self.diff_rows.end + self.rows_after);
        self.list_state.scroll_to(top);
    }

    /// Moves to the next or previous change, around the ends, and brings it into view.
    pub(crate) fn step_change(&mut self, forward: bool) {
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

    /// Opens the comment box on a row, or moves the open one there. A box with text stays open.
    pub(crate) fn toggle_comment(&mut self, row: usize, cx: &App) {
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

    pub(crate) fn follow_comment(&mut self, old: Option<FileDiff>, new: Option<&FileDiff>) {
        if let Some(comment) = &mut self.comment {
            comment.follow(old, new);
        }
    }

    pub(crate) fn clear_comment(&mut self) {
        if self.comment.take().is_some() {
            self.sync_list_len();
        }
    }

    /// Drops the selected row and change (scope / layout / file switches).
    pub(crate) fn reset_interaction(&mut self) {
        self.selected_row = None;
        self.current_change = None;
        self.list_state.scroll_to(ListOffset::default());
    }

    pub(crate) fn focus_pending_comment(&mut self, window: &mut Window, cx: &mut App) {
        if std::mem::take(&mut self.focus_comment_pending) {
            self.comment_input
                .update(cx, |inp, cx| inp.focus(window, cx));
        }
    }
}

/// A view hosting a [`DiffSurface`] rendered by the shared diff row renderers.
pub(crate) trait DiffHost: 'static + Sized {
    fn diff_surface(&self) -> &DiffSurface;
    fn diff_surface_mut(&mut self) -> &mut DiffSurface;
    fn workbench(&self) -> &Entity<WorkbenchState>;
    fn comment_destination(&self) -> CommentDestination;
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

/// Submits the host's inline line comment when Enter is pressed in its input.
pub(crate) fn comment_enter_subscription<V: DiffHost>(
    surface: &DiffSurface,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Subscription {
    cx.subscribe_in(
        &surface.comment_input,
        window,
        |this, _, ev: &InputEvent, w, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                submit_inline_comment(this, w, cx);
            }
        },
    )
}

pub(crate) fn submit_inline_comment<V: DiffHost>(
    host: &mut V,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let surface = host.diff_surface();
    let Some(comment) = &surface.comment else {
        return;
    };
    let line_no = comment.line;
    let body = comment.message(&surface.comment_input.read(cx).value());
    let payload_path = host.comment_path(cx);
    let chip_name = host.comment_label(cx);
    let state = host.workbench().clone();
    if attach_line_comment_with_label(
        &state,
        &chip_name,
        &payload_path,
        line_no,
        &body,
        host.comment_destination(),
        cx,
    ) {
        let surface = host.diff_surface_mut();
        surface
            .comment_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        surface.clear_comment();
        cx.notify();
    }
}

pub(super) fn with_open_comment<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    notice: AnyElement,
    palette: SagePalette,
) -> AnyElement {
    if host.diff_surface().comment.is_none() {
        return notice;
    }
    v_flex()
        .size_full()
        .bg(palette.card)
        .child(render_inline_comment_box(host, ent, palette))
        .child(notice)
        .into_any_element()
}

pub(crate) fn render_inline_comment_box<V: DiffHost>(
    host: &V,
    ent: &Entity<V>,
    p: SagePalette,
) -> AnyElement {
    let comment = host.diff_surface().comment.as_ref();
    let line_no = comment.map_or(1, |comment| comment.line);
    let lines_changed = comment.is_some_and(LineComment::lines_changed);
    let hint = if lines_changed {
        format!("Line {line_no} · these lines changed")
    } else {
        host.comment_destination().hint(line_no)
    };
    // Bound the card to the visible pane (PR06-LIVE-P2): a narrow pane drops the gutter indent
    // and the fixed width keeps long typed text from pushing `Comment` past the pane edge.
    let vw = Some(host.diff_surface().viewport_w.get())
        .filter(|w| *w > 0.0)
        .unwrap_or(540.0);
    let indent = if vw < 380.0 { 8.0 } else { 44.0 };
    let box_w = (vw - indent - 12.0).clamp(200.0, 480.0);
    let eid = ent.entity_id();
    let (e_cancel, e_send) = (ent.clone(), ent.clone());
    let button = |id: &'static str, label: &'static str| {
        div()
            .id((id, eid))
            .h(px(26.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .flex()
            .items_center()
            .cursor_pointer()
            .text_xs()
            .child(label)
    };
    v_flex()
        .my(px(6.0))
        .ml(px(indent))
        .w(px(box_w))
        .max_w(px(box_w))
        .overflow_hidden()
        .rounded(px(10.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.accent)
        .child(
            div().px(px(10.0)).pt(px(8.0)).pb(px(4.0)).child(
                Input::new(&host.diff_surface().comment_input)
                    .small()
                    .appearance(false),
            ),
        )
        .child(
            h_flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .pb(px(8.0))
                .pt(px(2.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(if lines_changed {
                            p.warning
                        } else {
                            p.text_muted
                        })
                        .when(lines_changed, |hint| {
                            hint.debug_selector(|| "diff-comment-lines-changed".into())
                        })
                        .child(hint),
                )
                .child(
                    button("diff-comment-cancel", "Cancel")
                        .role(gpui::Role::Button)
                        .aria_label("Cancel line comment")
                        .flex_shrink_0()
                        .text_color(p.text_secondary)
                        .hover(move |s| s.bg(p.row_hover))
                        .on_click(move |_, window, cx| {
                            e_cancel.update(cx, |v, cx| {
                                let surface = v.diff_surface_mut();
                                surface
                                    .comment_input
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                surface.clear_comment();
                                cx.notify();
                            });
                        }),
                )
                .child(
                    button("diff-comment-submit", "Comment")
                        .debug_selector(|| "diff-comment-submit".into())
                        .role(gpui::Role::Button)
                        .aria_label("Submit line comment")
                        .flex_shrink_0()
                        .px(px(12.0))
                        .bg(p.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_inverse)
                        .on_click(move |_, w, cx| {
                            e_send.update(cx, |v, cx| submit_inline_comment(v, w, cx));
                        }),
                ),
        )
        .into_any_element()
}
