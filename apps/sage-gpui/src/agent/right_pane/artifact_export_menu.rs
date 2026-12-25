//! `Copy ⌄` header menu: Save to workspace, Export file, Jump to message, Table of contents, and
//! Browse all artifacts, plus Version history and Reset once an ultra-compact header folds them
//! in so they stay reachable at every pane width.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, SharedString, Styled, Window, prelude::*,
    px,
};
use gpui_component::{Icon, IconName};
use gpui_kit_assets::IconName as AssetIcon;

use crate::popover::popover_surface;
use crate::theme::SagePalette;
use crate::ui::MenuRow;

use super::AgentRightPane;
use super::artifact_menus::HeaderMenuCtx;
use super::artifact_model::{ArtifactMenuKind, is_media};

/// `Copy ⌄` menu: every secondary header action, so the header itself stays uncluttered.
pub(super) fn render_export_menu(
    ctx: &HeaderMenuCtx<'_>,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    type Run = fn(&mut AgentRightPane, &mut Window, &mut Context<AgentRightPane>);
    let view = cx.entity();
    let row = |id: &'static str, icon: Icon, label: SharedString, run: Run| {
        MenuRow::new(id, label).icon(icon).on_pick(p, &view, run)
    };
    let jump = ctx.selected.origin_turn.as_ref().map(|(turn_id, _)| {
        let (turn_id, anchor) = (turn_id.clone(), ctx.selected.origin_anchor.clone());
        MenuRow::new("rp-art-export-jump", "Jump to message")
            .icon(AssetIcon::CornerUpLeft)
            .on_pick(p, &view, move |t, _, cx| {
                t.artifact_editor.open_menu = None;
                t.state.update(cx, |s, cx| {
                    if let Some(cid) = s.active_chat_id.clone() {
                        s.jump_to_chat_turn(cid, turn_id.clone(), anchor.clone(), cx);
                    }
                });
            })
    });
    let reference = (!is_media(ctx.selected.kind)).then(|| {
        row(
            "rp-art-export-reference",
            Icon::new(IconName::Plus),
            "Reference in chat".into(),
            |t, _, cx| t.reference_artifact_in_chat(cx),
        )
    });
    let versions = ctx.version_row.clone().map(|label| {
        row(
            "rp-art-export-versions",
            Icon::new(AssetIcon::Layers),
            label.into(),
            |t, _, cx| {
                t.artifact_editor.open_menu = Some(ArtifactMenuKind::Versions);
                cx.notify();
            },
        )
    });
    let toc = ctx.show_toc.then(|| {
        row(
            "rp-art-export-toc",
            Icon::new(AssetIcon::ListTree),
            "Table of contents".into(),
            |t, _, cx| {
                t.artifact_editor.open_menu = Some(ArtifactMenuKind::Toc);
                cx.notify();
            },
        )
    });
    let reset = ctx.show_reset.then(|| {
        row(
            "rp-art-export-reset",
            Icon::new(IconName::Undo2),
            "Reset edits and comments".into(),
            |t, _, cx| {
                t.artifact_editor.open_menu = None;
                t.reset_artifact_draft(cx);
            },
        )
    });
    popover_surface(p)
        .w(px(220.0))
        .max_w(px(ctx.card_max_w))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .id("rp-art-export-menu")
        .child(row(
            "rp-art-export-save-ws",
            Icon::new(AssetIcon::Folder),
            "Save to workspace\u{2026}".into(),
            |t, _, cx| t.open_artifact_save_form(cx),
        ))
        .child(row(
            "rp-art-export-file",
            Icon::new(AssetIcon::Download),
            "Export file\u{2026}".into(),
            |t, window, cx| t.export_artifact_file(window, cx),
        ))
        .children(reference)
        .children(jump)
        .children(versions)
        .children(toc)
        .child(row(
            "rp-art-export-catalog",
            Icon::new(AssetIcon::LayoutGrid),
            "Browse all artifacts".into(),
            |t, _, cx| {
                t.artifact_editor.open_menu = None;
                t.artifact_explorer.open = true;
                cx.notify();
            },
        ))
        .children(reset)
        .into_any_element()
}
