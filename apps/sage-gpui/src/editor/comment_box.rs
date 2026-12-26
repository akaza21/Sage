//! The comment on lines of a diff: the `+` beside them, its box, and where it is sent.

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use gpui_component::input::{Input, InputEvent};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Sizable as _, h_flex, v_flex};
use sage_ui_model::HarnessMark;

use crate::state::{LINE_COMMENT_LABEL, WorkbenchState};
use crate::theme::{SagePalette, harness_mark};

use super::diff_render::GUTTER_PX;
use super::diff_surface::{DiffHost, DiffSurface};
use super::line_comment::LineComment;

/// Which chat composer receives a diff line comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommentDestination {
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
        review.unwrap_or_else(|| st.active_chat_key())
    }

    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::ReviewChat => ("review", "review chat"),
            Self::ActiveChat => ("agent", "composer"),
        }
    }
}

/// The thread of a pull request. A note goes there as a message, never to GitHub.
#[derive(Clone)]
pub(crate) struct NoteReader {
    pub(crate) project_id: String,
    pub(crate) chat_id: String,
    pub(crate) title: String,
    pub(crate) agent: SharedString,
    pub(crate) mark: HarnessMark,
}

pub(super) fn comment_gutter_btn<V: DiffHost>(
    row_key: usize,
    row_idx: usize,
    commented: bool,
    row_grp: SharedString,
    ent: &Entity<V>,
    p: SagePalette,
) -> AnyElement {
    let ent = ent.clone();
    // S-026: keep the comment `+` gutter affordance hover-only unless commented so context and
    // removed lines never look like added lines.
    h_flex()
        .id(("diff-cmt", row_key))
        .debug_selector(move || format!("diff-cmt-{row_key}"))
        .w(px(GUTTER_PX))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(10.5))
        .text_color(if commented { p.accent } else { p.text_dim })
        .when(commented, |d| d.bg(p.accent_surface))
        .when(!commented, |d| {
            d.opacity(0.0).group_hover(row_grp, |s| s.opacity(1.0))
        })
        .hover(move |s| s.text_color(p.accent))
        .tooltip(|window, cx| {
            Tooltip::new("Comment on this line. Shift+click another line for all between.")
                .build(window, cx)
        })
        .on_click(move |click, _, cx| {
            cx.stop_propagation();
            ent.update(cx, |v, cx| {
                if click.modifiers().shift {
                    v.diff_surface_mut().extend_comment(row_idx, cx);
                } else {
                    v.diff_surface_mut().toggle_comment(row_idx, cx);
                }
                cx.notify();
            });
        })
        .child("+")
        .into_any_element()
}

/// Attaches `body` using a human-readable display `chip_name` (e.g. `alpha/lib.rs`) while keeping
/// `payload_path` strictly agent-resolvable (`src/lib.rs` on primary root or absolute path on
/// secondary roots) (`R1`).
fn attach_line_comment_with_label(
    state: &Entity<WorkbenchState>,
    chip_name: &str,
    payload_path: &str,
    lines: &str,
    body: &str,
    dest: CommentDestination,
    cx: &mut App,
) -> bool {
    let body = body.trim();
    if body.is_empty() {
        return false;
    }
    let label = format!("{LINE_COMMENT_LABEL}{chip_name}:{lines}");
    let payload = format!("{payload_path}:{lines}\n{body}");
    state.update(cx, |st, cx| {
        let chat_key = dest.chat_key(st);
        let ok = st.push_context_chip(&chat_key, label.clone(), payload, cx);
        if ok {
            st.push_toast(format!("Attached {label} to {}.", dest.names().1), false);
            cx.notify();
        }
        ok
    })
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
    let lines = comment.lines();
    let body = comment.message(&surface.comment_input.read(cx).value());
    let payload_path = host.comment_path(cx);
    if let Some(reader) = host.note_reader() {
        if body.trim().is_empty() {
            return;
        }
        let place = format!("{payload_path}:{lines}");
        let (reader, state) = (reader.clone(), host.workbench().clone());
        state.update(cx, |state, cx| {
            state.push_toast(format!("Note goes to “{}”.", reader.title), false);
            let (project_id, chat_id) = (&reader.project_id, &reader.chat_id);
            state.send_line_comment(project_id, chat_id, &place, body.trim(), cx);
            cx.notify();
        });
        drop_comment(host, window, cx);
        return;
    }
    let chip_name = host.comment_label(cx);
    let state = host.workbench().clone();
    if attach_line_comment_with_label(
        &state,
        &chip_name,
        &payload_path,
        &lines,
        &body,
        host.comment_destination(),
        cx,
    ) {
        drop_comment(host, window, cx);
    }
}

fn drop_comment<V: DiffHost>(host: &mut V, window: &mut Window, cx: &mut Context<V>) {
    let surface = host.diff_surface_mut();
    let input = &surface.comment_input;
    input.update(cx, |input, cx| input.set_value("", window, cx));
    surface.clear_comment();
    cx.notify();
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
    let lines = comment.map_or_else(String::new, LineComment::lines);
    let lines = if lines.contains('-') {
        format!("Lines {}", lines.replace('-', "–"))
    } else {
        format!("Line {lines}")
    };
    let lines_changed = comment.is_some_and(LineComment::lines_changed);
    let reader = host.note_reader();
    let hint = match reader {
        _ if lines_changed => format!("{lines} · these lines changed"),
        Some(reader) => format!("Note for {} · {lines} · {}", reader.agent, reader.title),
        None => format!("{lines} · {}", host.comment_destination().names().0),
    };
    let submit = reader.map_or("Comment", |_| "Send to agent");
    // Bound the card to the visible pane (PR06-LIVE-P2): a narrow pane drops the gutter indent
    // and the fixed width keeps long typed text from pushing `Comment` past the pane edge.
    let vw = Some(host.diff_surface().viewport_w.get())
        .filter(|w| *w > 0.0)
        .unwrap_or(540.0);
    let indent = if vw < 380.0 { 8.0 } else { 44.0 };
    let box_w = (vw - indent - 12.0).clamp(200.0, 480.0);
    let eid = ent.entity_id();
    let (e_escape, e_cancel, e_send) = (ent.clone(), ent.clone(), ent.clone());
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
        .capture_key_down(move |event, _, cx| {
            if event.keystroke.key == "escape" {
                e_escape.update(cx, |host, cx| {
                    host.diff_surface_mut().clear_comment();
                    cx.notify();
                });
                cx.stop_propagation();
            }
        })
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
                .children(reader.map(|reader| harness_mark(&reader.mark, 13.0, &p)))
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
                            e_cancel.update(cx, |host, cx| drop_comment(host, window, cx));
                        }),
                )
                .child(
                    button("diff-comment-submit", submit)
                        .debug_selector(|| "diff-comment-submit".into())
                        .role(gpui::Role::Button)
                        .aria_label(submit)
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
