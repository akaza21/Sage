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
use super::artifact_drag::{ArtifactDragPayload, new_artifact_drag_ghost};
use super::artifact_model::{ArtifactOrigin, artifact_kind_icon};
use super::artifact_toolbar::artifact_pane_width;
use super::artifacts::ChatArtifact;
use super::popovers::pill_badge;
use super::tab_strip::scroll_tabs;

const MAX_LISTED: usize = 12;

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
    let listed: Vec<&ChatArtifact> = artifacts
        .iter()
        .enumerate()
        .filter(|(at, a)| *at < MAX_LISTED || a.id == selected_id)
        .map(|(_, a)| a)
        .collect();
    let active_idx = listed.iter().position(|a| a.id == selected_id);
    let shown_key = Some((
        selected_id.to_owned(),
        listed.len(),
        artifact_pane_width(pane).round() as i32,
    ));
    let mut last = pane.artifact_explorer.last_revealed_tab.borrow_mut();
    if std::mem::replace(&mut *last, shown_key) != *last
        && let Some(idx) = active_idx
    {
        pane.artifact_explorer.tab_scroll.scroll_to_item(idx);
    }
    drop(last);
    let tabs = listed.into_iter().map(|art| {
        let selected = art.id == selected_id;
        let dirty = pane
            .artifact_editor
            .draft_for(chat_id, &art.id)
            .is_some_and(|d| d.is_dirty());
        let notes = pane.open_comments_on(chat_id, &art.id);
        let tab = tab_shell(
            format!("rp-art-pick-{}", art.id),
            art.title.clone(),
            selected,
            p,
        );
        opens_artifact(tab, pane, art, p, cx)
            .child(artifact_row_icon(art, 13.0, selected, p))
            .child(
                div()
                    .max_w(px(164.0))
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
    let wheel_scroll = pane.artifact_explorer.tab_scroll.clone();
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
                    .id("rp-art-tabs-scroll")
                    .debug_selector(|| "rp-art-tabs-scroll".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(4.0))
                    .overflow_x_scroll()
                    .track_scroll(&pane.artifact_explorer.tab_scroll)
                    .on_scroll(move |event, _, cx| scroll_tabs(&wheel_scroll, event, cx))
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
    _pane: &AgentRightPane,
    artifact: &ChatArtifact,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let id = artifact.id.clone();
    let payload = ArtifactDragPayload::from_chat_artifact(artifact);
    let palette = *p;
    row.on_drag(payload, move |drag, _, _, cx| {
        new_artifact_drag_ghost(drag, palette, cx)
    })
    .on_click(cx.listener(move |t, _, _, cx| {
        t.artifact_explorer.open = false;
        t.select_artifact(id.clone(), cx);
    }))
}
