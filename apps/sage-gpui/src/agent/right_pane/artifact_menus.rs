//! Floating Claude Artifacts header popovers (Selector, Versions, TOC, Export) and Save-to-File bar.

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::{popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_model::{ArtifactMenuKind, artifact_kind_icon, extract_markdown_headings};
use super::artifacts::ChatArtifact;
use super::popovers::pill_badge;

pub(super) struct HeaderMenuCtx<'a> {
    pub menu: ArtifactMenuKind,
    pub artifacts: &'a [ChatArtifact],
    pub selected: &'a ChatArtifact,
    pub current: &'a str,
    pub chat_id: &'a str,
}

pub(super) fn artifact_menu_popover_id(menu: ArtifactMenuKind) -> String {
    format!("rp-art-menu-{menu:?}")
}

pub(super) fn render_header_menu_overlay(
    pane: &AgentRightPane,
    ctx: &HeaderMenuCtx<'_>,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> AnyElement {
    let card = match ctx.menu {
        ArtifactMenuKind::Selector => {
            render_selector_menu(pane, ctx.artifacts, &ctx.selected.id, ctx.chat_id, p, cx)
        }
        ArtifactMenuKind::Versions => render_versions_menu(pane, ctx.selected, p, cx),
        ArtifactMenuKind::Toc => render_toc_menu(ctx.current, p, cx),
        ArtifactMenuKind::Export => render_export_menu(p, cx),
    };
    let align_left = matches!(
        ctx.menu,
        ArtifactMenuKind::Selector | ArtifactMenuKind::Versions
    );
    let anchor = div()
        .absolute()
        .top(px(4.0))
        .when(align_left, |d| d.left(px(8.0)))
        .when(!align_left, |d| d.right(px(8.0)));
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        artifact_menu_popover_id(ctx.menu),
        anchor,
        card,
        move |cx| {
            dismiss_ent.update(cx, |t, cx| {
                if t.artifact_editor.open_menu.take().is_some() {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
        cx,
    )
}

fn menu_row(id: impl Into<ElementId>, selected: bool, p: &SagePalette) -> Stateful<Div> {
    crate::popover::popover_menu_row_shell(id, p)
        .h_auto()
        .py(px(5.5))
        .w_full()
        .when(selected, |d| d.bg(p.row_selected))
}

fn render_selector_menu(
    pane: &AgentRightPane,
    artifacts: &[ChatArtifact],
    selected_id: &str,
    chat_id: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let header_text = if artifacts.len() == 1 {
        "1 artifact".to_owned()
    } else {
        format!("{} artifacts", artifacts.len())
    };
    let mut list = popover_surface(p)
        .w(px(296.0))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id("rp-art-selector-menu")
        .overflow_y_scrollbar()
        .child(
            div()
                .debug_selector(|| "rp-art-selector-menu-header".into())
                .px(px(8.0))
                .py(px(4.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child(header_text),
        );
    for art in artifacts {
        let (is_sel, aid) = (art.id == selected_id, art.id.clone());
        let draft = pane.artifact_editor.draft_for(chat_id, &art.id);
        let dirty = draft.is_some_and(|d| d.is_dirty());
        let notes = draft.map_or(0, |d| d.comments.len())
            + pane.artifact_annotations.open_count_for(&art.id);
        let icon = Icon::new(artifact_kind_icon(art.kind, art.lang.as_str()))
            .size(px(13.0))
            .text_color(p.accent_text)
            .flex_shrink_0();
        let title = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(p.text_primary)
            .child(art.title.clone());
        let ver = div()
            .text_size(px(10.0))
            .text_color(p.text_muted)
            .flex_shrink_0()
            .child(format!("v{}", art.version.max(1)));
        let dot = div()
            .size(px(6.0))
            .rounded_full()
            .bg(p.accent)
            .flex_shrink_0();
        list = list.child(
            menu_row(
                SharedString::from(format!("rp-art-pick-{}", art.id)),
                is_sel,
                p,
            )
            .on_click(cx.listener(move |t, _, _, cx| t.select_artifact(aid.clone(), cx)))
            .child(icon)
            .child(title)
            .child(ver)
            .when(dirty, |d| d.child(dot))
            .when(notes > 0, |d| d.child(pill_badge(format!("{notes}"), p))),
        );
    }
    list.into_any_element()
}

fn render_versions_menu(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let active_v = pane
        .artifact_editor
        .selected_version
        .unwrap_or(sel.version)
        .max(1);
    let total = sel.version_count.max(active_v);
    let mut list = popover_surface(p)
        .w(px(180.0))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id("rp-art-versions-menu")
        .overflow_y_scrollbar();
    for v in (1..=total).rev() {
        let is_cur = v == active_v;
        let label = if v == total {
            format!("v{v} (latest)")
        } else {
            format!("v{v}")
        };
        list = list.child(
            menu_row(SharedString::from(format!("rp-art-ver-{v}")), is_cur, p)
                .justify_between()
                .on_click(cx.listener(move |t, _, _, cx| t.select_artifact_version(v, cx)))
                .child(div().text_xs().text_color(p.text_primary).child(label))
                .when(is_cur, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(12.0))
                            .text_color(p.accent),
                    )
                }),
        );
    }
    list.into_any_element()
}

fn render_toc_menu(current: &str, p: &SagePalette, cx: &Context<AgentRightPane>) -> AnyElement {
    let headings = extract_markdown_headings(current);
    let mut card = popover_surface(p)
        .w(px(248.0))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id("rp-art-toc-menu")
        .overflow_y_scrollbar()
        .child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child("Outline"),
        );
    if headings.is_empty() {
        card = card.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_xs()
                .text_color(p.text_muted)
                .child("No Markdown headings in this artifact."),
        );
    } else {
        for (idx, h) in headings.iter().enumerate() {
            let indent = f32::from(h.level.saturating_sub(1)) * 10.0;
            let (text, ln) = (h.text.clone(), h.line);
            let title = div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(p.text_primary)
                .child(h.text.clone());
            let badge = div()
                .text_size(px(10.0))
                .text_color(p.text_dim)
                .flex_shrink_0()
                .child(format!("L{ln}"));
            card = card.child(
                menu_row(("rp-art-toc-item", idx), false, p)
                    .pl(px(8.0 + indent))
                    .py(px(4.0))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.close_artifact_menus(cx);
                        t.artifact_toast(format!("Section L{ln}: {text}"), false, cx);
                    }))
                    .child(title)
                    .child(badge),
            );
        }
    }
    card.into_any_element()
}

fn render_export_menu(p: &SagePalette, cx: &Context<AgentRightPane>) -> AnyElement {
    let save_row = menu_row("rp-art-export-save-ws", false, p)
        .on_click(cx.listener(|t, _, _, cx| t.open_artifact_save_form(cx)))
        .child(
            Icon::new(AssetIcon::Folder)
                .size(px(13.0))
                .text_color(p.text_muted),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_primary)
                .child("Save to workspace file…"),
        );
    let copy_row = menu_row("rp-art-export-copy", false, p)
        .on_click(cx.listener(|t, _, _, cx| t.copy_artifact_content(cx)))
        .child(
            Icon::new(IconName::Copy)
                .size(px(13.0))
                .text_color(p.text_muted),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_primary)
                .child("Copy artifact content"),
        );
    popover_surface(p)
        .w(px(214.0))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id("rp-art-export-menu")
        .child(save_row)
        .child(copy_row)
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
        .label(if saving { "Saving…" } else { "Save file" })
        .on_click(cx.listener(|t, _, _, cx| {
            t.save_artifact_to_workspace_with_overwrite(false, cx);
        }));
    let close = Button::new("rp-art-save-close")
        .xsmall()
        .ghost()
        .compact()
        .icon(IconName::Close)
        .tooltip("Close save bar")
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.save_form_open = false;
            t.artifact_editor.pending_overwrite_path = None;
            cx.notify();
        }));
    let label = div()
        .text_size(px(11.0))
        .text_color(p.text_muted)
        .flex_shrink_0()
        .child("Workspace path");
    let path_row = h_flex()
        .w_full()
        .items_center()
        .gap(px(6.0))
        .child(label)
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
    let msg = div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(px(11.0))
        .text_color(p.danger)
        .child(format!("File already exists: {path}"));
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
        .child(msg)
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(px(4.0))
                .child(overwrite)
                .child(cancel),
        )
}
