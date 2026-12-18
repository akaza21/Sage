//! Floating Claude Artifacts header popovers: Selector, Versions, TOC, and the `Copy ⌄` actions
//! menu (Save to workspace, Export file, Jump to message, Table of contents, Browse all).

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, div,
    prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::{popover_surface, render_anchored_popover};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_model::{
    ArtifactMenuKind, ArtifactOrigin, artifact_kind_icon, extract_markdown_headings,
};
use super::artifacts::ChatArtifact;
use super::popovers::pill_badge;
use crate::ui::toast;

pub(super) struct HeaderMenuCtx<'a> {
    pub menu: ArtifactMenuKind,
    pub artifacts: &'a [ChatArtifact],
    pub selected: &'a ChatArtifact,
    pub current: &'a str,
    pub chat_id: &'a str,
    pub show_toc: bool,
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
        ArtifactMenuKind::Export => render_export_menu(pane, ctx, p, cx),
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
    let header_text = super::artifact_model::format_selector_menu_header(artifacts.len());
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
    const MAX_SELECTOR_MENU_ITEMS: usize = 12;
    let mut shown: Vec<&ChatArtifact> = artifacts.iter().take(MAX_SELECTOR_MENU_ITEMS).collect();
    if !shown.iter().any(|a| a.id == selected_id)
        && let Some(sel) = artifacts.iter().find(|a| a.id == selected_id)
    {
        if shown.len() == MAX_SELECTOR_MENU_ITEMS {
            shown.pop();
        }
        shown.push(sel);
    }
    for art in shown {
        let (is_sel, aid) = (art.id == selected_id, art.id.clone());
        let draft = pane.artifact_editor.draft_for(chat_id, &art.id);
        let dirty = draft.is_some_and(|d| d.is_dirty());
        let notes = draft.map_or(0, |d| d.comments.len())
            + pane.artifact_annotations.open_count_for(&art.id);
        let row = menu_row(
            SharedString::from(format!("rp-art-pick-{}", art.id)),
            is_sel,
            p,
        );
        let row = match &art.origin {
            ArtifactOrigin::WorkspaceFile { resource, .. } => {
                let (res, st) = (resource.clone(), pane.state.clone());
                row.on_click(cx.listener(move |t, _, _, cx| {
                    t.artifact_editor.open_menu = None;
                    st.update(cx, |s, cx| s.open_file_in_editor(res.clone(), cx));
                }))
            }
            _ => row.on_click(cx.listener(move |t, _, _, cx| t.select_artifact(aid.clone(), cx))),
        };
        list = list.child(
            row.child(
                Icon::new(artifact_kind_icon(art.kind, &art.lang))
                    .size(px(13.0))
                    .text_color(p.accent_text)
                    .flex_shrink_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.text_primary)
                    .child(art.title.clone()),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .text_color(p.text_muted)
                    .flex_shrink_0()
                    .child(format!("v{}", art.version.max(1))),
            )
            .when(dirty, |d| {
                d.child(
                    div()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(p.accent)
                        .flex_shrink_0(),
                )
            })
            .when(notes > 0, |d| d.child(pill_badge(format!("{notes}"), p))),
        );
    }
    list.child(
        menu_row("rp-art-selector-browse", false, p)
            .debug_selector(|| "rp-art-selector-browse".into())
            .on_click(cx.listener(|t, _, _, cx| {
                t.artifact_editor.open_menu = None;
                t.artifact_explorer.open = true;
                cx.notify();
            }))
            .child(
                Icon::new(AssetIcon::LayoutGrid)
                    .size(px(13.0))
                    .text_color(p.text_muted),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.text_primary)
                    .child("Browse & search all…"),
            ),
    )
    .into_any_element()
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
                        toast(&t.state, format!("Section L{ln}: {text}"), false, cx);
                    }))
                    .child(title)
                    .child(badge),
            );
        }
    }
    card.into_any_element()
}

/// `Copy ⌄` menu: every secondary header action, so the header itself stays uncluttered.
fn render_export_menu(
    pane: &AgentRightPane,
    ctx: &HeaderMenuCtx<'_>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let row = |id: &'static str, icon: Icon, label: &'static str| {
        menu_row(id, false, p)
            .debug_selector(move || id.into())
            .role(Role::Button)
            .aria_label(label)
            .child(icon.size(px(13.0)).text_color(p.text_muted))
            .child(div().text_xs().text_color(p.text_primary).child(label))
    };
    let jump = ctx.selected.origin_turn.as_ref().map(|(turn_id, _)| {
        let (tid, anchor, st) = (
            turn_id.clone(),
            ctx.selected.origin_anchor.clone(),
            pane.state.clone(),
        );
        row(
            "rp-art-export-jump",
            Icon::new(AssetIcon::CornerUpLeft),
            "Jump to message",
        )
        .on_click(cx.listener(move |t, _, _, cx| {
            t.artifact_editor.open_menu = None;
            st.update(cx, |s, cx| {
                if let Some(cid) = s.active_chat_id.clone() {
                    s.jump_to_chat_turn(cid, tid.clone(), anchor.clone(), cx);
                }
            });
        }))
    });
    popover_surface(p)
        .w(px(220.0))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id("rp-art-export-menu")
        .child(
            row(
                "rp-art-export-save-ws",
                Icon::new(AssetIcon::Folder),
                "Save to workspace\u{2026}",
            )
            .on_click(cx.listener(|t, _, _, cx| t.open_artifact_save_form(cx))),
        )
        .child(
            row(
                "rp-art-export-file",
                Icon::new(AssetIcon::Download),
                "Export file\u{2026}",
            )
            .on_click(cx.listener(|t, _, win, cx| t.export_artifact_file(win, cx))),
        )
        .when_some(jump, |d, jump| d.child(jump))
        .when(ctx.show_toc, |d| {
            d.child(
                row(
                    "rp-art-export-toc",
                    Icon::new(AssetIcon::ListTree),
                    "Table of contents",
                )
                .on_click(cx.listener(|t, _, _, cx| {
                    t.artifact_editor.open_menu = Some(ArtifactMenuKind::Toc);
                    cx.notify();
                })),
            )
        })
        .child(
            row(
                "rp-art-export-catalog",
                Icon::new(AssetIcon::LayoutGrid),
                "Browse all artifacts",
            )
            .on_click(cx.listener(|t, _, _, cx| {
                t.artifact_editor.open_menu = None;
                t.artifact_explorer.open = true;
                cx.notify();
            })),
        )
        .into_any_element()
}
