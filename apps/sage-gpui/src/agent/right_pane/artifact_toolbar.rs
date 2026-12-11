//! Toolbar, Save-to-File bar, inline comment composer, and pinned note cards for Chat Artifacts.

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::AgentRightPane;
use super::artifact_editor::{ArtifactComment, ArtifactViewMode, CommentSide};

pub(super) fn render_toolbar(
    pane: &AgentRightPane,
    is_dirty: bool,
    has_feedback: bool,
    comment_count: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    use ArtifactViewMode as M;
    use IconName as I;

    let cur_mode = pane.artifact_editor.mode;
    let send_label = if comment_count > 0 {
        format!("Send ({comment_count})")
    } else {
        "Send to Chat".into()
    };

    let mode_specs = [
        ("rp-art-mode-preview", M::Preview, I::Eye, "Preview"),
        ("rp-art-mode-edit", M::Edit, I::FileText, "Edit"),
        ("rp-art-mode-diff", M::Diff, I::Replace, "Diff"),
    ];
    let mut modes = h_flex()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(p.card)
        .border_1()
        .border_color(p.hairline);
    for (id, target, icon, label) in mode_specs {
        let active = cur_mode == target;
        let dot = is_dirty && target != M::Preview;
        modes = modes.child(
            h_flex()
                .id(id)
                .h(px(24.0))
                .px(px(8.0))
                .gap(px(4.0))
                .rounded(px(6.0))
                .items_center()
                .cursor_pointer()
                .when(active, |d| d.bg(p.row_selected).text_color(p.text_primary))
                .when(!active, |d| {
                    d.text_color(p.text_muted).hover(|h| h.bg(p.row_hover))
                })
                .on_click(cx.listener(move |t, _, _, cx| t.set_artifact_mode(target, cx)))
                .child(Icon::new(icon).size(px(12.0)))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .when(dot, |d| {
                    d.child(div().size(px(5.0)).rounded_full().bg(p.accent))
                }),
        );
    }

    let actions = h_flex()
        .flex_wrap()
        .items_center()
        .gap(px(4.0))
        .child(
            ghost_label_btn("rp-art-add-note", I::Plus, "Note", "Add review note").on_click(
                cx.listener(|t, _, _, cx| t.start_artifact_comment(CommentSide::New, 0, cx)),
            ),
        )
        .child(
            ghost_label_btn(
                "rp-art-save-toggle",
                I::HardDrive,
                "Save",
                "Save artifact to workspace",
            )
            .on_click(cx.listener(|t, _, _, cx| {
                let open = !t.artifact_editor.save_form_open;
                t.artifact_editor.save_form_open = open;
                t.artifact_editor.focus_save_pending = open;
                t.artifact_editor.pending_overwrite_path = None;
                if open {
                    t.pin_active_artifact(cx);
                }
                cx.notify();
            })),
        )
        .child(
            ghost_icon_btn("rp-art-copy", I::Copy, "Copy artifact")
                .on_click(cx.listener(|t, _, _, cx| t.copy_artifact_content(cx))),
        )
        .when(has_feedback, |d| {
            d.child(
                ghost_icon_btn("rp-art-reset", I::Undo2, "Reset edits and notes")
                    .on_click(cx.listener(|t, _, _, cx| t.reset_artifact_draft(cx))),
            )
        })
        .child(
            Button::new("rp-art-send")
                .xsmall()
                .primary()
                .disabled(!has_feedback)
                .icon(I::ArrowUp)
                .label(send_label)
                .tooltip("Send edits and review notes to active chat")
                .on_click(cx.listener(|t, _, _, cx| t.send_artifact_feedback_to_chat(cx))),
        );

    h_flex()
        .w_full()
        .flex_shrink_0()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .bg(p.subcard)
        .child(modes)
        .child(actions)
        .into_any_element()
}

pub(super) fn render_save_bar(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let saving = pane.artifact_editor.save_task.is_some();
    let confirm = Button::new("rp-art-save-confirm")
        .xsmall()
        .primary()
        .disabled(saving)
        .icon(IconName::Check)
        .label(if saving { "Saving…" } else { "Save" })
        .on_click(cx.listener(|t, _, _, cx| {
            t.save_artifact_to_workspace_with_overwrite(false, cx);
        }));
    let close = ghost_icon_btn("rp-art-save-close", IconName::Close, "Cancel save").on_click(
        cx.listener(|t, _, _, cx| {
            t.artifact_editor.save_form_open = false;
            t.artifact_editor.pending_overwrite_path = None;
            cx.notify();
        }),
    );
    let path_row = h_flex()
        .w_full()
        .items_center()
        .gap(px(6.0))
        .child(muted_text("Path", p).flex_shrink_0())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&pane.artifact_editor.save_path_input).xsmall()),
        )
        .child(confirm)
        .child(close);
    let banner = pane
        .artifact_editor
        .pending_overwrite_path
        .as_ref()
        .map(|path| render_overwrite_banner(path, saving, p, cx));
    v_flex()
        .w_full()
        .flex_shrink_0()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(6.0))
        .bg(p.composer)
        .border_b_1()
        .border_color(p.hairline)
        .child(path_row)
        .when_some(banner, |d, b| d.child(b))
        .into_any_element()
}

fn render_overwrite_banner(
    path: &str,
    saving: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    let overwrite = Button::new("rp-art-overwrite-confirm")
        .xsmall()
        .danger()
        .disabled(saving)
        .label("Overwrite")
        .on_click(cx.listener(|t, _, _, cx| {
            t.save_artifact_to_workspace_with_overwrite(true, cx);
        }));
    let cancel = Button::new("rp-art-overwrite-cancel")
        .xsmall()
        .ghost()
        .label("Cancel")
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.pending_overwrite_path = None;
            cx.notify();
        }));
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.danger)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.0))
                .text_color(p.danger)
                .child(format!("File already exists: {path}")),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(px(4.0))
                .child(overwrite)
                .child(cancel),
        )
}

pub(super) fn render_comment_box(
    pane: &AgentRightPane,
    side: CommentSide,
    line: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let badge = if line == 0 {
        "General note".into()
    } else if side == CommentSide::Old {
        format!("Removed L{line}")
    } else {
        format!("Line L{line}")
    };
    let cancel = Button::new("rp-art-note-cancel")
        .xsmall()
        .ghost()
        .label("Cancel")
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.commenting_target = None;
            cx.notify();
        }));
    let submit = Button::new("rp-art-note-submit")
        .xsmall()
        .primary()
        .label("Add note")
        .on_click(cx.listener(|t, _, win, cx| t.submit_artifact_comment(win, cx)));
    let footer = h_flex()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .px(px(10.0))
        .pb(px(6.0))
        .child(muted_text(badge, p))
        .child(h_flex().gap(px(4.0)).child(cancel).child(submit));

    v_flex()
        .mx(px(10.0))
        .my(px(6.0))
        .rounded(px(8.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.accent)
        .child(
            div().px(px(10.0)).pt(px(6.0)).pb(px(2.0)).child(
                Input::new(&pane.artifact_editor.comment_input)
                    .small()
                    .appearance(false),
            ),
        )
        .child(footer)
        .into_any_element()
}

pub(super) fn render_comment_refs(
    comments: &[&ArtifactComment],
    id_prefix: &'static str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let mut stack = v_flex().w_full().gap(px(5.0));
    for c in comments {
        let cid = c.id;
        let badge = if c.line == 0 {
            "Note".into()
        } else if c.side == CommentSide::Old {
            format!("-L{}", c.line)
        } else {
            format!("L{}", c.line)
        };
        let meta = h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(6.0))
            .items_center()
            .child(pill_badge(badge, p))
            .when(!c.quote.is_empty(), |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(px(10.5))
                        .text_color(p.text_dim)
                        .child(c.quote.clone()),
                )
            });
        let rm = ghost_icon_btn(
            SharedString::from(format!("rp-art-rm-{id_prefix}-{cid}")),
            IconName::Close,
            "Remove note",
        )
        .on_click(cx.listener(move |t, _, _, cx| t.remove_artifact_comment(cid, cx)));
        let header = h_flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(meta)
            .child(rm);
        stack = stack.child(
            v_flex()
                .w_full()
                .p(px(8.0))
                .gap(px(4.0))
                .rounded(px(7.0))
                .bg(p.subcard)
                .border_1()
                .border_color(p.hairline_strong)
                .child(header)
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_primary)
                        .child(c.body.clone()),
                ),
        );
    }
    stack.into_any_element()
}

pub(super) fn pill_badge(label: String, p: &SagePalette) -> Div {
    div()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(p.accent_surface)
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.accent_text)
        .flex_shrink_0()
        .child(label)
}

fn muted_text(text: impl Into<SharedString>, p: &SagePalette) -> Div {
    div()
        .text_size(px(11.0))
        .text_color(p.text_muted)
        .child(text.into())
}

fn ghost_icon_btn(id: impl Into<ElementId>, icon: IconName, tip: &'static str) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .compact()
        .icon(icon)
        .tooltip(tip)
}

fn ghost_label_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
    tip: &'static str,
) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .icon(icon)
        .label(label)
        .tooltip(tip)
}
