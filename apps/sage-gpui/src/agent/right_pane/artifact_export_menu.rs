//! `Copy ⌄` header menu: Save to workspace, Export file, Jump to message, Table of contents, and
//! Browse all artifacts, plus Version history and Reset once an ultra-compact header folds them
//! in so they stay reachable at every pane width.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::popover_surface;
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_menus::{HeaderMenuCtx, menu_row};
use super::artifact_model::{ArtifactMenuKind, is_media};

/// `Copy ⌄` menu: every secondary header action, so the header itself stays uncluttered.
pub(super) fn render_export_menu(
    pane: &AgentRightPane,
    ctx: &HeaderMenuCtx<'_>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let row = |id: &'static str, icon: Icon, label: SharedString| {
        menu_row(id, false, p)
            .debug_selector(move || id.into())
            .role(Role::Button)
            .aria_label(label.clone())
            .child(icon.size(px(13.0)).text_color(p.text_muted))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(p.text_primary)
                    .child(label),
            )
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
            "Jump to message".into(),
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
    let version_row = ctx.version_row.clone().map(|label| {
        row(
            "rp-art-export-versions",
            Icon::new(AssetIcon::Layers),
            label.into(),
        )
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.open_menu = Some(ArtifactMenuKind::Versions);
            cx.notify();
        }))
    });
    popover_surface(p)
        .w(px(220.0))
        .max_w(px(ctx.card_max_w))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id("rp-art-export-menu")
        .child(
            row(
                "rp-art-export-save-ws",
                Icon::new(AssetIcon::Folder),
                "Save to workspace\u{2026}".into(),
            )
            .on_click(cx.listener(|t, _, _, cx| t.open_artifact_save_form(cx))),
        )
        .child(
            row(
                "rp-art-export-file",
                Icon::new(AssetIcon::Download),
                "Export file\u{2026}".into(),
            )
            .on_click(cx.listener(|t, _, win, cx| t.export_artifact_file(win, cx))),
        )
        .when(!is_media(ctx.selected.kind), |d| {
            d.child(
                row(
                    "rp-art-export-reference",
                    Icon::new(IconName::Plus),
                    "Reference in chat".into(),
                )
                .on_click(cx.listener(|t, _, _, cx| t.reference_artifact_in_chat(cx))),
            )
        })
        .when_some(jump, |d, jump| d.child(jump))
        .when_some(version_row, |d, row| d.child(row))
        .when(ctx.show_toc, |d| {
            d.child(
                row(
                    "rp-art-export-toc",
                    Icon::new(AssetIcon::ListTree),
                    "Table of contents".into(),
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
                "Browse all artifacts".into(),
            )
            .on_click(cx.listener(|t, _, _, cx| {
                t.artifact_editor.open_menu = None;
                t.artifact_explorer.open = true;
                cx.notify();
            })),
        )
        .when(ctx.show_reset, |d| {
            d.child(
                row(
                    "rp-art-export-reset",
                    Icon::new(IconName::Undo2),
                    "Reset edits and comments".into(),
                )
                .on_click(cx.listener(|t, _, _, cx| {
                    t.artifact_editor.open_menu = None;
                    t.reset_artifact_draft(cx);
                })),
            )
        })
        .into_any_element()
}
