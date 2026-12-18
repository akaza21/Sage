//! Single-row 40px Claude Artifacts header (kind icon + title switcher + version pill on the left;
//! mode switch, `Copy ⌄` split control, and Comments toggle on the right, every control labeled
//! for tooltips and UI Automation), plus the inline comment composer.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_model::{
    ArtifactHeaderModel, ArtifactMenuKind, ArtifactViewMode, CommentSide, artifact_kind_icon,
    comment_badge_label,
};
use super::artifacts::ChatArtifact;
use crate::ui::{Labeled as _, SegmentSize, ghost_icon_button, segment_pill, segmented_bar};

/// Renders the compact single-row (`40px`) Claude Artifacts header with zero wasted vertical gap.
pub(super) fn render_artifact_header(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    header: &ArtifactHeaderModel,
    is_dirty: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    h_flex()
        .id("rp-art-header")
        .w_full()
        .h(px(header.height_px))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .border_b_1()
        .border_color(p.hairline)
        .bg(p.subcard)
        .child(render_selector_pill(pane, sel, header, p, cx))
        .child(render_header_controls(pane, header, is_dirty, p, cx))
        .into_any_element()
}

fn render_selector_pill(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    header: &ArtifactHeaderModel,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let selector_open = pane.artifact_editor.open_menu == Some(ArtifactMenuKind::Selector);
    let versions_open = pane.artifact_editor.open_menu == Some(ArtifactMenuKind::Versions);
    let switcher_tip = header.switcher_tooltip.clone();
    let title_switcher = h_flex()
        .id("rp-art-selector")
        .debug_selector(|| "rp-art-selector".into())
        .min_w_0()
        .flex_shrink(1.0)
        .h(px(28.0))
        .px(px(7.0))
        .gap(px(6.0))
        .rounded(px(7.0))
        .items_center()
        .when(selector_open, |d| d.bg(p.row_selected))
        .when(header.show_artifact_switcher, |d| {
            d.cursor_pointer()
                .hover(|h| h.bg(p.row_hover))
                .on_click(cx.listener(|t, _, win, cx| {
                    t.toggle_artifact_menu(ArtifactMenuKind::Selector, win, cx);
                }))
        })
        .when_some(switcher_tip, |d, tip| d.labeled(tip))
        .child(
            Icon::new(artifact_kind_icon(sel.kind, sel.lang.as_str()))
                .size(px(13.5))
                .text_color(p.accent_text)
                .flex_shrink_0(),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .child(sel.title.clone()),
        )
        .when(header.show_artifact_switcher, |d| {
            d.child(
                div()
                    .debug_selector(|| "rp-art-selector-chevron".into())
                    .flex_shrink_0()
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(11.0))
                            .text_color(p.text_muted),
                    ),
            )
        });

    let version_chip = header.version_chip_label.as_ref().map(|ver_label| {
        let ver_tip = header.version_tooltip.unwrap_or("Version history");
        h_flex()
            .id("rp-art-version-pill")
            .debug_selector(|| "rp-art-version-pill".into())
            .h(px(22.0))
            .px(px(6.0))
            .gap(px(3.0))
            .rounded(px(5.0))
            .items_center()
            .flex_shrink_0()
            .bg(if versions_open {
                p.row_selected
            } else {
                p.card
            })
            .border_1()
            .border_color(p.hairline)
            .text_size(px(10.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(|h| h.bg(p.row_hover).text_color(p.text_primary))
            .labeled(ver_tip)
            .on_click(cx.listener(|t, _, win, cx| {
                cx.stop_propagation();
                t.toggle_artifact_menu(ArtifactMenuKind::Versions, win, cx);
            }))
            .child(ver_label.clone())
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(10.0))
                    .text_color(p.text_muted),
            )
    });

    h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(8.0))
        .child(title_switcher)
        .when_some(version_chip, |row, chip| row.child(chip))
        .into_any_element()
}

fn render_mode_segment(
    pane: &AgentRightPane,
    show_diff: bool,
    is_dirty: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    use ArtifactViewMode as M;
    let cur = pane.artifact_editor.mode;
    let mut modes = segmented_bar(*p).flex_nowrap().flex_shrink_0();
    for &(id, target, label, visible) in &[
        ("rp-art-mode-preview", M::Preview, "Preview", true),
        ("rp-art-mode-code", M::Code, "Code", true),
        ("rp-art-mode-diff", M::Diff, "Diff", show_diff),
    ] {
        if !visible {
            continue;
        }
        let dot = is_dirty && target != M::Preview;
        let click = cx.listener(move |t, _, _, cx| t.set_artifact_mode(target, cx));
        let pill = segment_pill(
            id,
            label,
            None,
            cur == target,
            SegmentSize::Compact,
            *p,
            click,
        )
        .debug_selector(move || id.to_owned());
        modes = modes.child(pill.when(dot, |d| {
            d.child(div().size(px(5.0)).rounded_full().bg(p.accent))
        }));
    }
    modes
}

/// Pane width (px) below which header buttons render icon-only.
const COMPACT_HEADER_WIDTH: f32 = 560.0;

/// Right cluster: `Preview | Code (| Diff)`, the `Copy ⌄` split control (Save / Export / Jump to
/// message / Outline / Catalog live in its menu), the Comments toggle, and staged-feedback actions.
fn render_header_controls(
    pane: &AgentRightPane,
    header: &ArtifactHeaderModel,
    is_dirty: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let menu_open = pane.artifact_editor.open_menu == Some(ArtifactMenuKind::Export);
    // Narrow panes drop the Copy / Send captions (names and tooltips stay) so the title keeps room.
    let pane_w = pane.artifact_annotations.preview_bounds.get().size.width;
    let compact = pane_w > px(0.0) && pane_w < px(COMPACT_HEADER_WIDTH);
    let copy_split = h_flex()
        .flex_shrink_0()
        .items_center()
        .rounded(px(6.0))
        .border_1()
        .border_color(p.hairline)
        .child(
            Button::new("rp-art-copy")
                .xsmall()
                .ghost()
                .icon(IconName::Copy)
                .when(!compact, |b| b.label("Copy"))
                .labeled("Copy artifact content")
                .on_click(cx.listener(|t, _, _, cx| t.copy_artifact_content(cx))),
        )
        .child(div().w(px(1.0)).h(px(14.0)).bg(p.hairline))
        .child(
            ghost_icon_button(
                "rp-art-export-toggle",
                IconName::ChevronDown,
                "Save, export, and more",
            )
            .selected(menu_open)
            .debug_selector(|| "rp-art-export-toggle".into())
            .on_click(cx.listener(|t, _, win, cx| {
                t.toggle_artifact_menu(ArtifactMenuKind::Export, win, cx)
            })),
        );
    let comments_active = pane.artifact_editor.comments_open;
    let comments_toggle = h_flex()
        .id("rp-art-comments-toggle")
        .debug_selector(|| "rp-art-comments-toggle".into())
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(4.0))
        .rounded(px(6.0))
        .items_center()
        .flex_shrink_0()
        .cursor_pointer()
        .when(comments_active, |d| {
            d.bg(p.accent_surface).text_color(p.accent_text)
        })
        .when(!comments_active, |d| {
            d.text_color(p.text_muted)
                .hover(|h| h.bg(p.row_hover).text_color(p.text_primary))
        })
        .labeled("Comments")
        .on_click(cx.listener(|t, _, _, cx| t.toggle_artifact_comments(cx)))
        .child(Icon::new(AssetIcon::MessageSquareText).size(px(13.0)))
        .when(header.comments_count > 0, |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(header.comments_count.to_string()),
            )
        });
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.0))
        .child(render_mode_segment(
            pane,
            header.show_diff_tab,
            is_dirty,
            p,
            cx,
        ))
        .child(copy_split)
        .child(comments_toggle)
        .when(header.show_send_to_chat, |d| {
            d.child(
                ghost_icon_button("rp-art-reset", IconName::Undo2, "Reset edits and comments")
                    .on_click(cx.listener(|t, _, _, cx| t.reset_artifact_draft(cx))),
            )
        })
        .when_some(header.send_label.clone(), |d, label| {
            d.child(
                Button::new("rp-art-send")
                    .xsmall()
                    .primary()
                    .icon(IconName::ArrowUp)
                    .when(!compact, |b| {
                        b.label(label.clone())
                            .tooltip("Send staged comments and edits to active chat")
                    })
                    .when(compact, |b| b.labeled(label))
                    .on_click(cx.listener(|t, _, _, cx| t.send_artifact_feedback_to_chat(cx))),
            )
        })
        .into_any_element()
}

pub(super) fn render_comment_box(
    pane: &AgentRightPane,
    side: CommentSide,
    line: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let quote = pane.artifact_editor.commenting_quote.as_deref();
    let badge = comment_badge_label(side, line, quote.is_some(), true);
    let actions = h_flex()
        .gap(px(4.0))
        .child(
            Button::new("rp-art-note-cancel")
                .xsmall()
                .ghost()
                .label("Cancel")
                .on_click(cx.listener(|t, _, _, cx| {
                    t.artifact_editor.commenting_target = None;
                    t.artifact_editor.commenting_quote = None;
                    cx.notify();
                })),
        )
        .child(
            Button::new("rp-art-note-submit")
                .xsmall()
                .primary()
                .label("Save comment")
                .on_click(cx.listener(|t, _, win, cx| t.submit_artifact_comment(win, cx))),
        );
    v_flex()
        .mx(px(10.0))
        .my(px(6.0))
        .rounded(px(8.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.accent)
        .when_some(quote, |d, q| {
            d.child(
                div()
                    .mx(px(10.0))
                    .mt(px(8.0))
                    .pl(px(8.0))
                    .border_l_2()
                    .border_color(p.accent)
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .truncate()
                    .child(q.to_owned()),
            )
        })
        .child(
            div().px(px(10.0)).pt(px(6.0)).pb(px(2.0)).child(
                Input::new(&pane.artifact_editor.comment_input)
                    .small()
                    .appearance(false),
            ),
        )
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .px(px(10.0))
                .pb(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child(badge),
                )
                .child(actions),
        )
        .into_any_element()
}
