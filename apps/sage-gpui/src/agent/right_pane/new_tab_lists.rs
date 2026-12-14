//! Real Pinned Apps and Home file-search match lists for the `New tab` launcher (`F5`, `A7`).

use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_workbench_store::PinnedAppRecord;

use crate::file_icons::render_file_icon;
use crate::theme::SagePalette;

use super::{AgentRightPane, split_path};

pub(super) fn render_new_tab_file_matches(
    pane: &AgentRightPane,
    query: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let matches: Vec<_> = pane
        .file_tree
        .flat_index
        .iter()
        .filter(|e| e.resource.relative_path.to_lowercase().contains(query))
        .take(8)
        .collect();
    if matches.is_empty() {
        return div().into_any_element();
    }
    let selected_idx = pane.new_tab_search_idx.min(matches.len().saturating_sub(1));
    let hover = p.row_hover;
    let mut box_el = v_flex()
        .p(px(6.0))
        .gap(px(2.0))
        .rounded(px(10.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline);
    for (idx, entry) in matches.into_iter().enumerate() {
        let res = entry.resource.clone();
        let st = pane.state.clone();
        let ent = cx.entity();
        let (name, dir) = split_path(&entry.resource.relative_path);
        let is_selected = idx == selected_idx;
        box_el = box_el.child(
            h_flex()
                .id(SharedString::from(format!("rp-nt-hit-{idx}")))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .rounded(px(6.0))
                .items_center()
                .cursor_pointer()
                .when(is_selected, |s| s.bg(p.row_selected))
                .hover(move |s| s.bg(hover))
                .on_mouse_move(move |_, _, cx| {
                    ent.update(cx, |this, cx| {
                        if this.new_tab_search_idx != idx {
                            this.new_tab_search_idx = idx;
                            cx.notify();
                        }
                    });
                })
                .on_click(move |_, _, cx| {
                    let r = res.clone();
                    st.update(cx, |s, cx| s.peek_file_in_right_pane(r, cx));
                })
                .child(render_file_icon(&entry.resource.relative_path, 13.0, p))
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.text_primary)
                        .truncate()
                        .child(name.to_owned()),
                )
                .when(!dir.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(p.text_muted)
                            .child(dir.to_owned()),
                    )
                }),
        );
    }
    box_el.into_any_element()
}

pub(super) fn render_pinned_apps(
    pinned_apps: &[PinnedAppRecord],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Div {
    let mut section = v_flex().gap(px(4.0));
    if pinned_apps.is_empty() {
        return section.child(
            div()
                .px(px(10.0))
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child("No pinned URLs yet — enter a URL above."),
        );
    }
    for (idx, app) in pinned_apps.iter().take(8).enumerate() {
        let url = app.url.clone();
        let ent = cx.entity();
        section = section.child(
            h_flex()
                .id(SharedString::from(format!("rp-nt-pin-{idx}")))
                .h(px(36.0))
                .px(px(10.0))
                .gap(px(10.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(|h| h.bg(p.row_hover))
                .on_click(move |_, window, cx| {
                    let target = url.clone();
                    ent.update(cx, |pane, cx| pane.open_preview_url(target, window, cx));
                })
                .child(
                    Icon::new(IconName::Globe)
                        .size(px(14.0))
                        .text_color(p.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(p.text_body)
                        .child(app.title.clone()),
                )
                .child(
                    div()
                        .max_w(px(180.0))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(app.url.clone()),
                ),
        );
    }
    section
}
