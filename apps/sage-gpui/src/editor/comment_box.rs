//! The comment on lines of a diff: the `+` beside them, its box, and where it is sent.

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, prelude::*, px};
use gpui_component::input::{Input, InputEvent};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Sizable as _, StyledExt as _, h_flex, v_flex};

use crate::state::LINE_COMMENT_LABEL;
use crate::state::citation_format::line_comment_text;
use crate::theme::{SagePalette, harness_mark, ui_px};
use crate::ui::words;

use super::diff_render::GUTTER_PX;
use super::diff_surface::{DiffHost, DiffSurface};
use super::line_comment::LineComment;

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
        .justify_center()
        .cursor_pointer()
        .text_size(ui_px(10.5))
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

/// Submits the host's inline line comment when Enter is pressed in its input.
pub(crate) fn comment_enter_subscription<V: DiffHost>(
    surface: &DiffSurface,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Subscription {
    let input = &surface.comment_input;
    cx.subscribe_in(input, window, |this, _, event, window, cx| {
        if matches!(event, InputEvent::PressEnter { .. }) {
            submit_inline_comment(this, window, cx);
        }
    })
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
    let body = body.trim();
    if body.is_empty() {
        return;
    }
    let place = format!("{}:{lines}", host.comment_path(cx));
    let label = format!("{LINE_COMMENT_LABEL}{}:{lines}", host.comment_label(cx));
    let reader = host.note_reader().cloned();
    let is_taken = host.workbench().clone().update(cx, |state, cx| {
        if let Some(reader) = reader {
            let elsewhere = reader.elsewhere.as_deref().unwrap_or_default();
            state.push_toast(
                format!("Note goes to “{}”{elsewhere}.", reader.title),
                false,
            );
            let message = line_comment_text(&place, body);
            state.reply_to_thread(&reader.project_id, &reader.chat_id, message, cx);
        } else {
            let review = state.editor_review.session.as_ref();
            let review = review.filter(|_| V::IS_REVIEWED);
            let chat_key = review.map_or_else(|| state.active_chat_key(), |it| it.chat_id.clone());
            let payload = format!("{place}\n{body}");
            if !state.push_context_chip(&chat_key, label.clone(), payload, cx) {
                return false;
            }
            let to = if V::IS_REVIEWED {
                "review chat"
            } else {
                "composer"
            };
            state.push_toast(format!("Attached {label} to {to}."), false);
        }
        cx.notify();
        true
    });
    if is_taken {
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
    let s = if lines.contains('-') { "s" } else { "" };
    let lines = format!("Line{s} {}", lines.replace('-', "–"));
    let lines_changed = comment.is_some_and(LineComment::lines_changed);
    let reader = host.note_reader();
    let heading = match reader {
        _ if lines_changed => format!("{lines} · these lines changed"),
        Some(reader) => {
            let (agent, place) = (
                &reader.agent,
                reader.elsewhere.as_deref().unwrap_or_default(),
            );
            format!("Note for {agent}{place} · {lines} · {}", reader.title)
        }
        None if V::IS_REVIEWED => format!("{lines} · review"),
        None => format!("{lines} · agent"),
    };
    let submit = reader.map_or("Comment", |_| "Send to agent");
    // Bound the card to the visible pane (PR06-LIVE-P2): a narrow pane drops the gutter indent
    // and the fixed width keeps long typed text from pushing `Comment` past the pane edge.
    let vw = host.diff_surface().viewport_w.get();
    let vw = if vw > 0.0 { vw } else { 540.0 };
    let indent = if vw < 380.0 { 8.0 } else { 44.0 };
    let box_w = (vw - indent - 12.0).clamp(200.0, 720.0);
    let eid = ent.entity_id();
    let (e_escape, e_cancel, e_send) = (ent.clone(), ent.clone(), ent.clone());
    let button = |id: &'static str, label: &'static str, aria_label: &'static str| {
        h_flex()
            .id((id, eid))
            .h(px(26.0))
            .px(px(10.0))
            .rounded(px(7.0))
            .border_1()
            .cursor_pointer()
            .text_size(ui_px(12.0))
            .font_medium()
            .flex_shrink_0()
            .role(gpui::Role::Button)
            .aria_label(aria_label)
            .child(label)
    };
    let card = v_flex()
        .debug_selector(|| "diff-comment-box".into())
        .w(px(box_w))
        .px(px(14.0))
        .py(px(12.0))
        .gap(px(8.0))
        .overflow_hidden()
        .rounded(px(12.0))
        .bg(p.surface_elevated)
        .border_1()
        .border_color(p.hairline_strong)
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
            h_flex()
                .items_start()
                .gap(px(7.0))
                .children(reader.map(|reader| {
                    let mark = harness_mark(&reader.mark, 13.0, &p);
                    h_flex().h(px(18.0)).flex_shrink_0().child(mark)
                }))
                .child(
                    words(12.0, p.text_muted, heading)
                        .debug_selector(|| "diff-comment-heading".into())
                        .flex_1()
                        .min_w_0()
                        .line_height(ui_px(18.0))
                        .when(lines_changed, |heading| {
                            let heading = heading.text_color(p.warning);
                            heading.debug_selector(|| "diff-comment-lines-changed".into())
                        }),
                ),
        )
        .child(
            Input::new(&host.diff_surface().comment_input)
                .small()
                .px_0()
                .appearance(false),
        )
        .child(
            h_flex()
                .gap(px(8.0))
                .child(
                    button("diff-comment-submit", submit, submit)
                        .debug_selector(|| "diff-comment-submit".into())
                        .border_color(p.text_primary)
                        .bg(p.text_primary)
                        .text_color(p.text_inverse)
                        .hover(|s| s.opacity(0.85))
                        .on_click(move |_, w, cx| {
                            e_send.update(cx, |v, cx| submit_inline_comment(v, w, cx));
                        }),
                )
                .child(
                    button("diff-comment-cancel", "Cancel", "Cancel line comment")
                        .border_color(p.hairline_strong)
                        .bg(p.row_selected)
                        .text_color(p.text_primary)
                        .hover(move |s| s.bg(p.fill_soft))
                        .on_click(move |_, window, cx| {
                            e_cancel.update(cx, |host, cx| drop_comment(host, window, cx));
                        }),
                ),
        );
    div()
        .py(px(6.0))
        .pl(px(indent))
        .child(card)
        .into_any_element()
}
