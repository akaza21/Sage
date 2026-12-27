use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, StyledExt as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::file_icons::render_file_icon;
use crate::popover::popover_menu_row_shell;
use crate::theme::{SagePalette, ui_px};
use crate::ui::words;

use super::AgentRightPane;
use super::artifact_model::{ArtifactOrigin, artifact_kind_icon};
use super::artifacts::ChatArtifact;
use super::popovers::pill_badge;

const MAX_LISTED: usize = 12;
const MAX_HEIGHT: f32 = 204.0;

pub(super) fn render_artifact_list(
    pane: &AgentRightPane,
    artifacts: &[ChatArtifact],
    selected_id: &str,
    chat_id: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Option<impl IntoElement + use<>> {
    if artifacts.len() < 2 {
        return None;
    }
    let listed = artifacts
        .iter()
        .enumerate()
        .filter(|(at, a)| *at < MAX_LISTED || a.id == selected_id)
        .map(|(_, artifact)| {
            artifact_row(pane, artifact, artifact.id == selected_id, chat_id, p, cx)
        });
    let list = v_flex()
        .id("rp-art-list")
        .debug_selector(|| "rp-art-list".into())
        .w_full()
        .max_h(px(MAX_HEIGHT))
        .px(px(14.0))
        .py(px(12.0))
        .children(listed)
        .when(artifacts.len() > MAX_LISTED, |list| {
            list.child(
                row("rp-art-browse", "Browse all artifacts", false, p)
                    .on_click(cx.listener(|t, _, _, cx| {
                        t.artifact_explorer.open = true;
                        cx.notify();
                    }))
                    .child(Icon::new(AssetIcon::LayoutDashboard).size(px(14.0)))
                    .child(format!("Browse all {}", artifacts.len())),
            )
        })
        .overflow_y_scrollbar();
    Some(
        div()
            .w_full()
            .flex_shrink_0()
            .border_b_1()
            .border_color(p.hairline)
            .child(list),
    )
}

fn row(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    selected: bool,
    p: &SagePalette,
) -> Stateful<Div> {
    let (id, focus) = (id.into(), p.accent);
    popover_menu_row_shell(id.clone(), p)
        .debug_selector(move || id.to_string())
        .h(px(36.0))
        .flex_shrink_0()
        .px(px(10.0))
        .gap(px(10.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .tab_index(0)
        .focus_visible(move |row| row.border_color(focus))
        .role(Role::Button)
        .aria_label(name)
        .aria_selected(selected)
        .text_size(ui_px(13.0))
        .font_medium()
        .text_color(p.text_secondary)
        .when(selected, |row| {
            row.bg(p.row_selected).text_color(p.text_primary)
        })
}

pub(super) fn opens_artifact(
    row: Stateful<Div>,
    pane: &AgentRightPane,
    artifact: &ChatArtifact,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    if let ArtifactOrigin::WorkspaceFile { resource, .. } = &artifact.origin {
        let (file, state) = (resource.clone(), pane.state.clone());
        return row.on_click(move |_, _, cx| {
            state.update(cx, |s, cx| s.open_file_in_editor(file.clone(), cx));
        });
    }
    let id = artifact.id.clone();
    row.on_click(cx.listener(move |t, _, _, cx| {
        t.artifact_explorer.open = false;
        t.select_artifact(id.clone(), cx);
    }))
}

fn artifact_row(
    pane: &AgentRightPane,
    artifact: &ChatArtifact,
    selected: bool,
    chat_id: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let draft = pane.artifact_editor.draft_for(chat_id, &artifact.id);
    let dirty = draft.is_some_and(|d| d.is_dirty());
    let notes = pane.open_comments_on(chat_id, &artifact.id);
    let row = row(
        format!("rp-art-pick-{}", artifact.id),
        artifact.title.clone(),
        selected,
        p,
    );
    let row = opens_artifact(row, pane, artifact, cx).child(match &artifact.origin {
        ArtifactOrigin::WorkspaceFile { resource, .. } => {
            render_file_icon(&resource.relative_path, 14.0, p)
        }
        _ => Icon::new(artifact_kind_icon(artifact.kind, &artifact.lang))
            .size(px(14.0))
            .flex_shrink_0()
            .into_any_element(),
    });
    let kind = if artifact.version_count >= 2 {
        format!("{} · v{}", artifact.kind, artifact.version.max(1))
    } else {
        artifact.kind.to_owned()
    };
    row.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .child(artifact.title.clone()),
    )
    .when(dirty, |row| {
        row.child(
            div()
                .size(px(6.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(p.accent),
        )
    })
    .when(notes > 0, |row| row.child(pill_badge(notes.to_string(), p)))
    .child(
        words(12.0, p.text_muted, kind)
            .flex_shrink_0()
            .font_weight(FontWeight::NORMAL),
    )
    .into_any_element()
}
