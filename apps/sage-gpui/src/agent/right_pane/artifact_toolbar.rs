//! Single-row 40px Claude Artifacts header, inline comment composer, and staged comment cards.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_model::{
    ArtifactHeaderModel, ArtifactMenuKind, ArtifactViewMode, CommentSide, artifact_kind_icon,
    comment_badge_label,
};
use super::artifacts::ChatArtifact;
use super::popovers::ghost_icon_btn;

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
        .child(render_header_controls(pane, sel, header, is_dirty, p, cx))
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
        .when_some(switcher_tip, |d, tip| {
            d.tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
        })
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
            .tooltip(move |w, cx| Tooltip::new(ver_tip).build(w, cx))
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
    let mut modes = h_flex()
        .flex_shrink_0()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(p.card)
        .border_1()
        .border_color(p.hairline);
    for &(id, target, label, visible) in &[
        ("rp-art-mode-preview", M::Preview, "Preview", true),
        ("rp-art-mode-code", M::Code, "Code", true),
        ("rp-art-mode-diff", M::Diff, "Diff", show_diff),
    ] {
        if !visible {
            continue;
        }
        let active = cur == target;
        let dot = is_dirty && target != M::Preview;
        modes = modes.child(
            h_flex()
                .id(id)
                .h(px(22.0))
                .px(px(7.0))
                .gap(px(4.0))
                .rounded(px(5.0))
                .items_center()
                .cursor_pointer()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .when(active, |d| d.bg(p.row_selected).text_color(p.text_primary))
                .when(!active, |d| {
                    d.text_color(p.text_muted).hover(|h| h.bg(p.row_hover))
                })
                .on_click(cx.listener(move |t, _, _, cx| t.set_artifact_mode(target, cx)))
                .child(label)
                .when(dot, |d| {
                    d.child(div().size(px(5.0)).rounded_full().bg(p.accent))
                }),
        );
    }
    modes
}

fn render_header_controls(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    header: &ArtifactHeaderModel,
    is_dirty: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let browse_btn = Button::new("rp-art-explorer-toggle")
        .debug_selector(|| "rp-art-explorer-toggle".into())
        .xsmall()
        .ghost()
        .compact()
        .icon(AssetIcon::LayoutGrid)
        .tooltip("Browse all artifacts in this chat")
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.open_menu = None;
            t.artifact_explorer.open = true;
            cx.notify();
        }));
    let jump_btn = sel.origin_turn.as_ref().map(|(turn_id, _)| {
        let tid = turn_id.clone();
        let anchor = sel.origin_anchor.clone();
        let st = pane.state.clone();
        Button::new("rp-art-detail-jump")
            .debug_selector(|| "rp-art-detail-jump".into())
            .xsmall()
            .ghost()
            .compact()
            .icon(AssetIcon::MessageSquare)
            .tooltip("Jump to message")
            .on_click(move |_, _, cx| {
                st.update(cx, |s, cx| {
                    if let Some(cid) = s.active_chat_id.clone() {
                        s.jump_to_chat_turn(cid, tid.clone(), anchor.clone(), cx);
                    }
                });
            })
    });
    let comments_active = pane.artifact_editor.comments_open;
    let comments_pill = h_flex()
        .id("rp-art-comments-toggle")
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(4.0))
        .rounded(px(6.0))
        .items_center()
        .cursor_pointer()
        .when(comments_active, |d| {
            d.bg(p.accent_surface).text_color(p.accent_text)
        })
        .when(!comments_active, |d| {
            d.text_color(p.text_muted).hover(|h| h.bg(p.row_hover))
        })
        .on_click(cx.listener(|t, _, _, cx| t.toggle_artifact_comments(cx)))
        .child(Icon::new(AssetIcon::MessageSquare).size(px(12.5)))
        .when(header.comments_count > 0, |d| {
            d.child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(header.comments_count.to_string()),
            )
        });

    let toc_btn = Button::new("rp-art-toc-toggle")
        .xsmall()
        .ghost()
        .compact()
        .icon(AssetIcon::ListTree)
        .tooltip("Table of contents")
        .on_click(
            cx.listener(|t, _, win, cx| t.toggle_artifact_menu(ArtifactMenuKind::Toc, win, cx)),
        );
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(4.0))
        .child(render_mode_segment(
            pane,
            header.show_diff_tab,
            is_dirty,
            p,
            cx,
        ))
        .child(browse_btn)
        .when_some(jump_btn, |d, btn| d.child(btn))
        .when(header.show_toc_toggle, |d| d.child(toc_btn))
        .child(
            ghost_icon_btn("rp-art-copy", IconName::Copy, "Copy artifact content")
                .on_click(cx.listener(|t, _, _, cx| t.copy_artifact_content(cx))),
        )
        .child(
            ghost_icon_btn(
                "rp-art-export-toggle",
                IconName::HardDrive,
                "Save artifact to workspace file or copy",
            )
            .on_click(cx.listener(|t, _, win, cx| {
                t.toggle_artifact_menu(ArtifactMenuKind::Export, win, cx)
            })),
        )
        .child(comments_pill)
        .when(header.show_send_to_chat, |d| {
            d.child(
                ghost_icon_btn("rp-art-reset", IconName::Undo2, "Reset edits and comments")
                    .on_click(cx.listener(|t, _, _, cx| t.reset_artifact_draft(cx))),
            )
        })
        .when_some(header.send_label.clone(), |d, label| {
            d.child(
                Button::new("rp-art-send")
                    .xsmall()
                    .primary()
                    .icon(IconName::ArrowUp)
                    .label(label)
                    .tooltip("Send staged comments and edits to active chat")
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
