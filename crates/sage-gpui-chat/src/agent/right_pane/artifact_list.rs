use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use gpui::{
    AccessibleAction, AnyElement, App, Context, Div, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::*, px,
};
use gpui_component::{StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::file_icons::render_file_icon;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, Named as _, tinted_icon, words};

use super::AgentRightPane;
use super::artifact_drag::{ArtifactDragPayload, new_artifact_drag_ghost};
use super::artifact_model::{ArtifactOrigin, artifact_kind_icon, workspace_file_has_preview};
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
    artifacts: &[std::sync::Arc<ChatArtifact>],
    selected_id: &str,
    chat_id: &str,
    p: &SagePalette,
    window: &mut Window,
    cx: &mut Context<AgentRightPane>,
) -> Option<impl IntoElement + use<>> {
    if artifacts.len() < 2 {
        return None;
    }
    let count = artifacts.len();
    let listed = artifacts.iter().enumerate().filter_map(|(at, art)| {
        let draft = pane.artifact_editor.draft_for(chat_id, &art.id);
        let is_unsent = draft.is_some_and(|draft| draft.has_feedback());
        (at < MAX_LISTED || art.id == selected_id || is_unsent).then(|| {
            let dirty = draft.is_some_and(|draft| draft.is_dirty());
            (art, dirty, pane.open_comments_on(&art.id))
        })
    });
    let listed: Vec<_> = listed.collect();
    if let Some(active) = listed.iter().position(|(art, ..)| art.id == selected_id) {
        let mut places = DefaultHasher::new();
        (count, artifact_pane_width(pane).round() as i32).hash(&mut places);
        for (art, dirty, notes) in &listed[..=active] {
            (&art.id, &art.title, art.badge_label(), dirty, notes).hash(&mut places);
        }
        let places = Some(places.finish());
        if pane.artifact_explorer.last_revealed_tab.replace(places) != places {
            pane.artifact_explorer.tab_scroll.scroll_to_item(active);
        }
    }
    let handles: Vec<FocusHandle> = listed
        .iter()
        .map(|(art, ..)| {
            let key = SharedString::from(format!("rp-art-tab-focus-{}", art.id));
            let handle = window.use_keyed_state(key, cx, |_, cx| {
                cx.focus_handle().tab_index(0).tab_stop(true)
            });
            handle.read(cx).clone()
        })
        .collect();
    let focused = handles.iter().position(|handle| handle.is_focused(window));
    let focus = focused.map(|at| handles[at].clone());
    let explorer = &pane.artifact_explorer;
    if explorer.last_focused_tab.replace(focus.clone()) != focus
        && let Some(at) = focused
    {
        explorer.tab_scroll.scroll_to_item(at);
    }
    let listed = listed.into_iter().zip(handles);
    let tabs = listed.map(|((art, dirty, notes), focus)| {
        let selected = art.id == selected_id;
        let tab = tab_shell(
            format!("rp-art-pick-{}", art.id),
            art.title.clone(),
            selected,
            p,
        )
        .role(Role::Tab)
        .aria_selected(selected)
        .track_focus(&focus);
        opens_artifact(tab, art, p, cx)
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
                    .role(Role::TabList)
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
        (p.hairline_strong, p.row_selected, p.text_primary)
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
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(fg)
        .when(!selected, |t| {
            t.hover(move |h| h.bg(hover_bg).text_color(hover_fg))
        })
}

pub(super) fn opens_artifact(
    row: Stateful<Div>,
    artifact: &ChatArtifact,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let editor_file = match &artifact.origin {
        ArtifactOrigin::WorkspaceFile { resource, .. }
            if !workspace_file_has_preview(artifact.kind) =>
        {
            Some(resource.clone())
        }
        _ => None,
    };
    let id = artifact.id.clone();
    let view = cx.entity().downgrade();
    let payload = ArtifactDragPayload::from_chat_artifact(artifact);
    let palette = *p;
    let open = move |cx: &mut App| {
        let _ = view.update(cx, |t, cx| match &editor_file {
            Some(file) => t
                .state
                .update(cx, |s, cx| s.open_file_in_editor(file.clone(), cx)),
            None => {
                t.artifact_explorer.open = false;
                t.select_artifact(id.clone(), cx);
            }
        });
    };
    let clicked = open.clone();
    row.on_drag(payload, move |drag, _, _, cx| {
        new_artifact_drag_ghost(drag, palette, cx)
    })
    .on_click(move |_, _, cx| clicked(cx))
    .on_a11y_action(AccessibleAction::Click, move |_, _, cx| open(cx))
}
