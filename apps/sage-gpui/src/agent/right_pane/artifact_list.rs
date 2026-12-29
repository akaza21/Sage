use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::file_icons::render_file_icon;
use crate::theme::{SagePalette, ui_px};
use crate::ui::{KeyboardStop as _, Named as _, tinted_icon, words};

use super::AgentRightPane;
use super::artifact_model::{ArtifactOrigin, artifact_kind_icon};
use super::artifact_toolbar::artifact_pane_width;
use super::artifacts::ChatArtifact;
use super::popovers::pill_badge;

const MAX_LISTED: usize = 12;
const BROWSE_RESERVE_PX: f32 = 104.0;
const DEFAULT_PANE_WIDTH_PX: f32 = 560.0;
const TAB_GAP_PX: f32 = 4.0;
const MAX_TAB_WIDTH_PX: f32 = 216.0;

fn estimated_tab_width(art: &ChatArtifact, notes: usize) -> f32 {
    let chars = art.title.chars().count().min(20) as f32;
    let badge = art.badge_label().map_or(0.0, |(label, _)| {
        16.0 + (label.chars().count() as f32) * 6.5
    });
    let notes_w = if notes > 0 { 24.0 } else { 0.0 };
    (42.0 + chars * 7.2 + badge + notes_w).min(MAX_TAB_WIDTH_PX)
}

pub(super) fn artifact_row_icon(
    art: &ChatArtifact,
    size: f32,
    active: bool,
    p: &SagePalette,
) -> AnyElement {
    if let ArtifactOrigin::WorkspaceFile { resource, .. } = &art.origin {
        return render_file_icon(&resource.relative_path, size, p);
    }
    let color = if active || matches!(art.origin, ArtifactOrigin::Writing { .. }) {
        p.accent_text
    } else {
        p.text_muted
    };
    tinted_icon(artifact_kind_icon(art.kind, &art.lang), size, color).into_any_element()
}

pub(super) fn artifact_badge(art: &ChatArtifact, p: &SagePalette) -> Option<Div> {
    let (label, live) = art.badge_label()?;
    let pill = pill_badge(label, p);
    Some(if live {
        pill
    } else {
        pill.bg(p.card).text_color(p.text_muted)
    })
}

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
    let count = artifacts.len();
    let pane_w = artifact_pane_width(pane);
    let avail_w = ((if pane_w > 0.0 {
        pane_w
    } else {
        DEFAULT_PANE_WIDTH_PX
    }) - BROWSE_RESERVE_PX)
        .max(120.0);
    let selected = artifacts.iter().find(|a| a.id == selected_id);
    let siblings = artifacts
        .iter()
        .filter(|a| a.id != selected_id)
        .take(MAX_LISTED);
    let mut visible = Vec::new();
    let mut used_w = 0.0;
    for art in selected.into_iter().chain(siblings) {
        let notes = pane.open_comments_on(chat_id, &art.id);
        let est_w = estimated_tab_width(art, notes);
        let is_selected = art.id == selected_id;
        let next_w = if visible.is_empty() {
            est_w
        } else {
            used_w + TAB_GAP_PX + est_w
        };
        if !visible.is_empty() && next_w > avail_w {
            if is_selected {
                visible.push((art, notes));
            }
            continue;
        }
        used_w = next_w;
        visible.push((art, notes));
    }
    let single_max = avail_w.min(MAX_TAB_WIDTH_PX);
    let tabs = visible.into_iter().map(|(art, notes)| {
        let is_selected = art.id == selected_id;
        let dirty = pane
            .artifact_editor
            .draft_for(chat_id, &art.id)
            .is_some_and(|d| d.is_dirty());
        let tab = tab_shell(
            format!("rp-art-pick-{}", art.id),
            art.title.clone(),
            is_selected,
            p,
        )
        .when(is_selected, |t| t.min_w_0().max_w(px(single_max)));
        opens_artifact(tab, pane, art, cx)
            .child(artifact_row_icon(art, 13.0, is_selected, p))
            .child(
                div()
                    .max_w(px(156.0))
                    .min_w_0()
                    .truncate()
                    .child(art.title.clone()),
            )
            .children(artifact_badge(art, p))
            .children(dirty.then(|| {
                div()
                    .size(px(5.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(p.accent)
            }))
            .children((notes > 0).then(|| pill_badge(notes.to_string(), p)))
    });
    let browse = tab_shell("rp-art-browse", format!("Browse all {count}"), false, p)
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_explorer.open = true;
            cx.notify();
        }))
        .child(tinted_icon(AssetIcon::LayoutDashboard, 12.5, p.text_muted))
        .child(words(11.5, p.text_secondary, format!("All ({count})")));
    Some(
        h_flex()
            .named("rp-art-list")
            .w_full()
            .h(px(36.0))
            .flex_shrink_0()
            .px(px(8.0))
            .gap(px(6.0))
            .bg(p.subcard)
            .border_b_1()
            .border_color(p.hairline)
            .child(
                h_flex()
                    .id("rp-art-tabs-strip")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(TAB_GAP_PX))
                    .children(tabs),
            )
            .child(browse),
    )
}

fn tab_shell(
    id: impl Into<SharedString>,
    name: impl Into<SharedString>,
    selected: bool,
    p: &SagePalette,
) -> Stateful<Div> {
    let (hover_bg, hover_fg, clear) = (p.row_hover, p.text_primary, gpui::transparent_black());
    let (border, bg, fg) = if selected {
        (p.accent, p.row_selected, p.text_primary)
    } else {
        (clear, clear, p.text_secondary)
    };
    let tab = h_flex()
        .named(id)
        .h(px(26.0))
        .flex_shrink_0()
        .px(px(8.0))
        .gap(px(5.0));
    tab.rounded(px(6.0))
        .border_1()
        .border_color(border)
        .bg(bg)
        .cursor_pointer()
        .button_stop(name, p)
        .aria_selected(selected)
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(fg)
        .when(!selected, |t| {
            t.hover(move |h| h.bg(hover_bg).text_color(hover_fg))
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
            state.update(cx, |s, cx| s.open_file_in_editor(file.clone(), cx))
        });
    }
    let id = artifact.id.clone();
    row.on_click(cx.listener(move |t, _, _, cx| {
        t.artifact_explorer.open = false;
        t.select_artifact(id.clone(), cx);
    }))
}
