//! Sidebar popover host and shared popover UI primitives (`#262624`, `12px` radius).

use gpui::{
    AnyElement, App, ClickEvent, Div, Entity, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window,
    deferred, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};

use crate::state::{SidebarGroupBy, SidebarSortBy, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::chat_menu::render_chat_menu;
use super::options_menu::render_options;
use super::project_menu::render_project_menu;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChatActionTarget {
    pub(super) project_id: String,
    pub(super) chat_id: String,
    pub(super) title: String,
    pub(super) pinned: bool,
    pub(super) done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SidebarPopover {
    Options {
        advanced_open: bool,
    },
    ChatActions {
        target: ChatActionTarget,
        move_sub: bool,
    },
    ProjectActions {
        project_id: String,
        project_name: String,
        confirm_remove: bool,
    },
}

pub(super) struct OptionsSnapshot {
    pub(super) group_by: SidebarGroupBy,
    pub(super) sort_by: SidebarSortBy,
    pub(super) archived_only: bool,
    pub(super) show_subtitle: bool,
    pub(super) show_timestamps: bool,
    pub(super) show_badges: bool,
    pub(super) auto_pin: bool,
    pub(super) narrow: bool,
}

pub(super) fn render_popover(
    popover: &SidebarPopover,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    options: &OptionsSnapshot,
    projects: &[(String, String)],
    palette: SagePalette,
) -> AnyElement {
    let close_sb = sidebar.clone();
    let box_el = match popover {
        SidebarPopover::Options { advanced_open } => {
            render_options(state, sidebar, options, *advanced_open, palette).into_any_element()
        }
        SidebarPopover::ChatActions { target, move_sub } => {
            render_chat_menu(target, *move_sub, state, sidebar, projects, palette)
                .into_any_element()
        }
        SidebarPopover::ProjectActions {
            project_id,
            project_name,
            confirm_remove,
        } => render_project_menu(
            project_id,
            project_name,
            *confirm_remove,
            state,
            sidebar,
            palette,
        )
        .into_any_element(),
    };

    let top_px = if options.archived_only { 40.0 } else { 112.0 };
    let anchor = if options.narrow {
        div().absolute().top(px(top_px)).left(px(48.0))
    } else {
        div().absolute().top(px(top_px)).left(px(52.0))
    };

    let is_options = matches!(popover, SidebarPopover::Options { .. });
    deferred(
        anchor
            .id("sidebar-popover-anchor")
            .occlude()
            .on_mouse_down_out(move |_, _, cx| {
                close_sb.update(cx, |this, cx| {
                    if is_options {
                        this.suppress_options_press = true;
                        let weak = cx.weak_entity();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |this, _| this.suppress_options_press = false);
                        });
                    }
                    this.close_popover(cx);
                });
            })
            .child(box_el),
    )
    .with_priority(2)
    .into_any_element()
}

pub(super) fn card(width: f32, palette: SagePalette) -> Div {
    v_flex()
        .w(px(width))
        .rounded(px(12.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .p(px(5.0))
        .gap(px(2.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub(super) fn sep(palette: SagePalette) -> Div {
    div()
        .h(px(1.0))
        .mx(px(6.0))
        .my(px(4.0))
        .bg(palette.hairline)
}

pub(super) fn menu_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    tail: &'static str,
    fg: Hsla,
    palette: SagePalette,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(30.0))
        .px(px(8.0))
        .gap(px(9.0))
        .rounded(px(6.0))
        .items_center()
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(click)
        .child(Icon::new(icon).size(px(13.0)).text_color(fg))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(fg)
                .child(label),
        )
        .when(!tail.is_empty(), |d| {
            d.child(div().text_xs().text_color(palette.text_muted).child(tail))
        })
}

pub(super) fn switch_row(
    id: &'static str,
    label: &'static str,
    on: bool,
    palette: SagePalette,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .h(px(30.0))
        .px(px(8.0))
        .justify_between()
        .items_center()
        .child(div().text_xs().text_color(palette.text_body).child(label))
        .child(
            div()
                .id(id)
                .w(px(28.0))
                .h(px(16.0))
                .flex_shrink_0()
                .rounded_full()
                .p(px(2.0))
                .bg(if on {
                    palette.accent
                } else {
                    palette.hairline_strong
                })
                .flex()
                .items_center()
                .when(on, |d| d.justify_end())
                .cursor_pointer()
                .on_click(click)
                .child(div().size(px(12.0)).rounded_full().bg(if on {
                    palette.text_inverse
                } else {
                    palette.text_secondary
                })),
        )
}

pub(super) fn bool_switch_row(
    id: &'static str,
    label: &'static str,
    on: bool,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    field: fn(&mut WorkbenchState) -> &mut bool,
) -> impl IntoElement {
    let st = state.clone();
    switch_row(id, label, on, palette, move |_, _, cx| {
        st.update(cx, |s, cx| {
            let slot = field(s);
            *slot = !*slot;
            cx.notify();
        });
    })
}
