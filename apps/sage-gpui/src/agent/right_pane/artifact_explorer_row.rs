//! Single catalog row renderer for the explorable per-chat Artifacts view (`AR1`).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, Sizable as _, v_flex};

use crate::file_icons::render_file_icon;
use crate::popover::popover_menu_row_shell;
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::artifact_model::{ArtifactOrigin, artifact_kind_icon};
use super::artifacts::ChatArtifact;
use super::popovers::pill_badge;

pub(super) fn render_catalog_row(
    pane: &AgentRightPane,
    art: &ChatArtifact,
    is_selected: bool,
    chat_id: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let row_id = format!("rp-art-row-{}", art.id);
    let row_dbg = match &art.origin {
        ArtifactOrigin::WorkspaceFile { resource, .. } => {
            format!("rp-art-row-file-{}", resource.relative_path)
        }
        _ => row_id.clone(),
    };
    let st = pane.state.clone();
    let is_file = matches!(art.origin, ArtifactOrigin::WorkspaceFile { .. });

    let leading = match &art.origin {
        ArtifactOrigin::WorkspaceFile { resource, .. } => {
            render_file_icon(&resource.relative_path, 13.0, p)
        }
        _ => Icon::new(artifact_kind_icon(art.kind, &art.lang))
            .size(px(13.0))
            .text_color(p.accent_text)
            .flex_shrink_0()
            .into_any_element(),
    };
    let subtitle = match &art.origin {
        ArtifactOrigin::WorkspaceFile {
            resource, turn_num, ..
        } => Some(format!(
            "Edited in turn {turn_num} · {}",
            resource.relative_path
        )),
        ArtifactOrigin::Transcript { turn_num, .. } => Some(format!("Turn {turn_num}")),
        ArtifactOrigin::Db => art
            .summary
            .clone()
            .or_else(|| art.origin_turn.as_ref().map(|(_, n)| format!("Turn {n}"))),
    };
    let jump_btn = (!is_file)
        .then_some(art.origin_turn.as_ref())
        .flatten()
        .map(|(turn_id, _)| {
            let jump_id = format!("rp-art-jump-{}", art.id);
            let jump_dbg = jump_id.clone();
            let (cid, tid, anchor, jump_st) = (
                chat_id.to_owned(),
                turn_id.clone(),
                art.origin_anchor.clone(),
                st.clone(),
            );
            Button::new(SharedString::from(jump_id))
                .debug_selector(move || jump_dbg.clone())
                .xsmall()
                .ghost()
                .label("Jump to message")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    jump_st.update(cx, |s, cx| {
                        s.jump_to_chat_turn(cid.clone(), tid.clone(), anchor.clone(), cx)
                    });
                })
        });

    let row = popover_menu_row_shell(SharedString::from(row_id), p)
        .debug_selector(move || row_dbg.clone())
        .h_auto()
        .py(px(6.0))
        .w_full()
        .when(is_selected && !is_file, |d| d.bg(p.row_selected));
    let row = match &art.origin {
        ArtifactOrigin::WorkspaceFile { resource, .. } => {
            let res = resource.clone();
            row.on_click(move |_, _, cx| {
                st.update(cx, |s, cx| s.open_file_in_editor(res.clone(), cx))
            })
        }
        _ => {
            let aid = art.id.clone();
            row.on_click(cx.listener(move |t, _, _, cx| {
                t.select_artifact(aid.clone(), cx);
                t.artifact_explorer.open = false;
            }))
        }
    };
    row.child(leading)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(art.title.clone()),
                )
                .when_some(subtitle, |col, sub| {
                    col.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.5))
                            .text_color(p.text_muted)
                            .child(sub),
                    )
                }),
        )
        .when(art.version_count >= 2, |r| {
            r.child(pill_badge(format!("v{}", art.version.max(1)), p))
        })
        .when_some(jump_btn, |r, btn| r.child(btn))
        .into_any_element()
}
