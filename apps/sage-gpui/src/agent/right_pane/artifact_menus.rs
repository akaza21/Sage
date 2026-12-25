//! Floating Claude Artifacts header popovers: Versions and TOC, plus the shared overlay
//! host for the `Copy ⌄` menu (`artifact_export_menu`). Every card is clamped to the pane width
//! so a narrow pane never pushes a menu past its edge.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;

use crate::popover::{closing, popover_menu_row_shell, popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_model::{ArtifactMenuKind, extract_markdown_headings};
use super::artifacts::ChatArtifact;
use crate::ui::{MenuRow, toast};

pub(super) struct HeaderMenuCtx<'a> {
    pub menu: ArtifactMenuKind,
    pub selected: &'a ChatArtifact,
    pub current: &'a str,
    pub show_toc: bool,
    /// `Version history (vN)` row label when the header folded its version pill into the menu.
    pub version_row: Option<String>,
    /// Whether the header folded Reset into the menu.
    pub show_reset: bool,
    /// Widest card (px) that fits inside the pane.
    pub card_max_w: f32,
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
    let max_w = px(ctx.card_max_w);
    let card = match ctx.menu {
        ArtifactMenuKind::Versions => render_versions_menu(pane, ctx.selected, max_w, p, cx),
        ArtifactMenuKind::Toc => render_toc_menu(ctx.current, max_w, p, cx),
        ArtifactMenuKind::Export => super::artifact_export_menu::render_export_menu(ctx, p, cx),
    };
    let align_left = ctx.menu == ArtifactMenuKind::Versions;
    let anchor = div()
        .absolute()
        .top(px(4.0))
        .when(align_left, |d| d.left(px(8.0)))
        .when(!align_left, |d| d.right(px(8.0)));
    render_anchored_popover(
        artifact_menu_popover_id(ctx.menu),
        anchor,
        card,
        closing(&cx.entity(), |pane| {
            pane.artifact_editor.open_menu.take().is_some()
        }),
        cx,
    )
}

fn render_versions_menu(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    max_w: Pixels,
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
        .max_w(max_w)
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id("rp-art-versions-menu")
        .debug_selector(|| "rp-art-versions-menu".into())
        .overflow_y_scrollbar();
    for v in (1..=total).rev() {
        let is_cur = v == active_v;
        let label = if v == total {
            format!("v{v} (latest)")
        } else {
            format!("v{v}")
        };
        let row = MenuRow::new(format!("rp-art-ver-{v}"), label).checked(is_cur);
        let row = row.on_pick(p, &cx.entity(), move |t, _, cx| {
            t.select_artifact_version(v, cx);
        });
        list = list.child(row.when(is_cur, |row| row.bg(p.row_selected)));
    }
    list.into_any_element()
}

fn render_toc_menu(
    current: &str,
    max_w: Pixels,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let headings = extract_markdown_headings(current);
    let mut card = popover_surface(p)
        .w(px(248.0))
        .max_w(max_w)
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
                popover_menu_row_shell(("rp-art-toc-item", idx), p)
                    .h_auto()
                    .w_full()
                    .pl(px(8.0 + indent))
                    .py(px(4.0))
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.close_artifact_menus(cx);
                        toast(&t.state, format!("Section L{ln}: {text}"), false, cx);
                    }))
                    .child(title)
                    .child(badge),
            );
        }
    }
    card.into_any_element()
}
