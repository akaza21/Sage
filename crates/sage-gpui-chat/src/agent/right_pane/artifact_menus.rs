use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels,
    Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::popover::{
    closing, popover_menu_row_shell, popover_surface, render_anchored_popover,
};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Labeled as _, MenuRow, words};

use super::AgentRightPane;
use super::artifact_model::{
    ArtifactMenuKind, ArtifactViewMode, extract_markdown_headings, is_media,
};
use super::artifact_toolbar::{ArtifactHeader, HeaderTier, artifact_pane_width, header_tier};
use super::artifacts::ChatArtifact;

pub(super) fn artifact_menu_popover_id(menu: ArtifactMenuKind) -> String {
    format!("rp-art-menu-{menu:?}")
}

fn menu_card(id: &'static str, width: f32, p: &SagePalette) -> Stateful<Div> {
    popover_surface(p)
        .w(px(width))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id(id)
        .debug_selector(move || id.into())
}

pub(super) fn render_header_menu_overlay(
    pane: &AgentRightPane,
    menu: ArtifactMenuKind,
    sel: &ChatArtifact,
    current: &str,
    header: &ArtifactHeader,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> AnyElement {
    let pane_width = artifact_pane_width(pane);
    let max_width = px(if pane_width > 0.0 {
        (pane_width - 16.0).max(160.0)
    } else {
        320.0
    });
    let card = match menu {
        ArtifactMenuKind::Versions => render_versions_menu(pane, sel, max_width, p, cx),
        ArtifactMenuKind::Toc => render_toc_menu(current, max_width, p, cx),
        ArtifactMenuKind::Export => {
            let folded = header_tier(pane) == HeaderTier::UltraCompact;
            render_export_menu(sel, header, folded, max_width, p, cx)
        }
    };
    let anchor = div().absolute().top(px(4.0));
    let anchor = if menu == ArtifactMenuKind::Versions {
        anchor.left(px(8.0))
    } else {
        anchor.right(px(8.0))
    };
    render_anchored_popover(
        artifact_menu_popover_id(menu),
        anchor,
        card,
        closing(&cx.entity(), |pane| {
            pane.artifact_editor.open_menu.take().is_some()
        }),
        cx,
    )
}

fn render_export_menu(
    sel: &ChatArtifact,
    header: &ArtifactHeader,
    folded: bool,
    max_width: Pixels,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    type Run = fn(&mut AgentRightPane, &mut Window, &mut Context<AgentRightPane>);
    let view = cx.entity();
    let row = |id, icon: Icon, label: &str, run: Run| {
        MenuRow::new(id, label.to_owned())
            .icon(icon)
            .on_pick(p, &view, run)
    };
    let save = row(
        "rp-art-export-save-ws",
        AssetIcon::Folder.into(),
        "Save to workspace…",
        |t, _, cx| t.open_artifact_save_form(cx),
    );
    let export = row(
        "rp-art-export-file",
        AssetIcon::Download.into(),
        "Export file…",
        |t, window, cx| t.export_artifact_file(window, cx),
    );
    let reference = (!is_media(sel.kind)).then(|| {
        row(
            "rp-art-export-reference",
            IconName::Plus.into(),
            "Reference in chat",
            |t, _, cx| t.reference_artifact_in_chat(cx),
        )
    });
    let jump = sel.origin_turn.as_ref().map(|(turn_id, _)| {
        let (turn_id, anchor) = (turn_id.clone(), sel.origin_anchor.clone());
        MenuRow::new("rp-art-export-jump", "Jump to message")
            .icon(AssetIcon::CornerUpLeft)
            .on_pick(p, &view, move |t, _, cx| {
                t.artifact_editor.open_menu = None;
                t.state.update(cx, |s, cx| {
                    if let Some(chat_id) = s.active_chat_id.clone() {
                        s.jump_to_chat_turn(chat_id, turn_id.clone(), anchor.clone(), cx);
                    }
                });
            })
    });
    let versions = header.version_label.as_ref().filter(|_| folded);
    let versions = versions.map(|version| {
        row(
            "rp-art-export-versions",
            AssetIcon::Layers.into(),
            &format!("Version history ({version})"),
            |t, _, cx| {
                t.artifact_editor.open_menu = Some(ArtifactMenuKind::Versions);
                cx.notify();
            },
        )
    });
    let outline = header.show_toc.then(|| {
        row(
            "rp-art-export-toc",
            AssetIcon::ListTree.into(),
            "Table of contents",
            |t, _, cx| {
                t.artifact_editor.open_menu = Some(ArtifactMenuKind::Toc);
                cx.notify();
            },
        )
    });
    let catalog = row(
        "rp-art-export-catalog",
        AssetIcon::LayoutDashboard.into(),
        "Browse all artifacts",
        |t, _, cx| {
            t.artifact_editor.open_menu = None;
            t.artifact_explorer.open = true;
            cx.notify();
        },
    );
    let reset = (folded && header.can_reset).then(|| {
        row(
            "rp-art-export-reset",
            IconName::Undo2.into(),
            "Reset edits and comments",
            |t, _, cx| {
                t.artifact_editor.open_menu = None;
                t.reset_artifact_draft(cx);
            },
        )
    });
    menu_card("rp-art-export-menu", 220.0, p)
        .max_w(max_width)
        .children([save, export])
        .children(reference)
        .children(jump)
        .children(versions)
        .children(outline)
        .child(catalog)
        .children(reset)
        .into_any_element()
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
    let rows = (1..=total).rev().map(|v| {
        let label = if v == total {
            format!("v{v} (latest)")
        } else {
            format!("v{v}")
        };
        MenuRow::new(format!("rp-art-ver-{v}"), label)
            .checked(v == active_v)
            .on_pick(p, &cx.entity(), move |t, _, cx| {
                t.select_artifact_version(v, cx)
            })
            .when(v == active_v, |row| row.bg(p.row_selected))
    });
    menu_card("rp-art-versions-menu", 180.0, p)
        .max_w(max_w)
        .child(
            v_flex()
                .id("rp-art-versions-list")
                .w_full()
                .max_h(px(272.0))
                .gap(px(2.0))
                .overflow_y_scrollbar()
                .children(rows),
        )
        .into_any_element()
}

fn render_toc_menu(
    current: &str,
    max_w: Pixels,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let headings = extract_markdown_headings(current);
    let rows = headings.iter().enumerate().map(|(idx, heading)| {
        let indent = f32::from(heading.level.saturating_sub(1)) * 10.0;
        let line = format!("L{}", heading.line);
        let target_line = heading.line;
        popover_menu_row_shell(("rp-art-toc-item", idx), p)
            .debug_selector(move || format!("rp-art-toc-item-{idx}"))
            .labeled(heading.text.clone())
            .h_auto()
            .w_full()
            .pl(px(8.0 + indent))
            .py(px(4.0))
            .on_click(cx.listener(move |t, _, _, cx| {
                t.artifact_editor.open_menu = None;
                t.artifact_editor.mode = ArtifactViewMode::Preview;
                t.reading.jump_to_heading(target_line);
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.text_primary)
                    .child(heading.text.clone()),
            )
            .child(words(10.0, p.text_dim, line).flex_shrink_0())
    });
    let empty = div()
        .px(px(8.0))
        .py(px(6.0))
        .text_size(ui_px(12.0))
        .text_color(p.text_muted)
        .child("No Markdown headings in this artifact.");
    menu_card("rp-art-toc-menu", 248.0, p)
        .max_w(max_w)
        .child(
            words(10.5, p.text_muted, "Outline")
                .px(px(8.0))
                .py(px(4.0))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            v_flex()
                .id("rp-art-toc-list")
                .w_full()
                .max_h(px(248.0))
                .gap(px(2.0))
                .overflow_y_scrollbar()
                .children(rows)
                .when(headings.is_empty(), |list| list.child(empty)),
        )
        .into_any_element()
}
