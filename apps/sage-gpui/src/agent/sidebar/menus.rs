//! Sidebar popover host (cursor-anchored Chat context menu with cascading `Move` &
//! `Sidebar enrichment` submenus, Project actions, and Headerless per-provider Usage popovers).

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Div, Entity, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    Window, deferred, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_workbench_store::SidebarEnrichment;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::actions::{
    archive_chat_with_undo, mark_chat_unread_action, open_chat_to_side_in_project, toggle_pin_chat,
};
use super::chat_menu::{ChatMenuCtx, render_chat_menu};
use super::filter_popover::{FilterPopoverProps, render_inbox_filter_popover};
use super::project_menu::render_project_menu;
use super::usage_popover::{build_provider_quota_view, render_provider_usage_popover};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChatSubmenu {
    None,
    Move,
    Enrichment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChatActionTarget {
    pub(super) project_id: String,
    pub(super) chat_id: String,
    pub(super) title: String,
    pub(super) pinned: bool,
    pub(super) done: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum SidebarPopover {
    ChatActions {
        target: ChatActionTarget,
        submenu: ChatSubmenu,
        anchor: (f32, f32),
    },
    ProjectActions {
        project_id: String,
        project_name: String,
        confirm_remove: bool,
        anchor: (f32, f32),
    },
    ProviderUsage {
        brand: HarnessBrand,
    },
    InboxFilter,
}

pub(super) struct PopoverRenderCtx<'a> {
    pub(super) narrow: bool,
    pub(super) viewport_h: f32,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) inbox_prefs: (&'static str, &'static str, &'static str, bool),
    pub(super) show_timestamps: bool,
    pub(super) show_badges: bool,
    pub(super) harnesses: &'a [HarnessDefinition],
    pub(super) provider_usage: Option<&'a ProviderUsageSummaryDto>,
    pub(super) proj_chat_counts: &'a std::collections::HashMap<String, usize>,
    pub(super) split_pair: Option<&'a AgentChatSplit>,
    pub(super) now_ms: i64,
}

pub(super) fn render_popover(
    popover: &SidebarPopover,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    ctx: &PopoverRenderCtx<'_>,
    projects: &[(String, String)],
    palette: SagePalette,
) -> AnyElement {
    let close_sb = sidebar.clone();
    let (box_el, anchor) = match popover {
        SidebarPopover::ProviderUsage { brand } => {
            let qv =
                build_provider_quota_view(*brand, ctx.harnesses, ctx.provider_usage, ctx.now_ms);
            let max_bottom = (ctx.viewport_h - 240.0).max(16.0);
            let bottom_px = match brand {
                HarnessBrand::Codex => 148.0_f32,
                HarnessBrand::Claude => 114.0_f32,
                HarnessBrand::Antigravity => 80.0_f32,
                _ => 114.0_f32,
            }
            .min(max_bottom);
            (
                render_provider_usage_popover(&qv, state, Some(sidebar), palette),
                div().absolute().bottom(px(bottom_px)).left(px(52.0)),
            )
        }
        SidebarPopover::ChatActions {
            target,
            submenu,
            anchor: (ax, ay),
        } => {
            // Sidebar origin sits below the 40px TitleBar; clamp using real menu + submenu height.
            let sidebar_h = (ctx.viewport_h - 40.0).max(200.0);
            let menu_h = match submenu {
                ChatSubmenu::Enrichment if !ctx.narrow => 448.0,
                ChatSubmenu::Move if !ctx.narrow => 404.0,
                _ => 348.0,
            };
            let max_top = (sidebar_h - menu_h - 8.0).max(8.0);
            let top_px = (ay - 40.0).clamp(8.0, max_top);
            let left_px = if ctx.narrow {
                48.0
            } else {
                ax.clamp(54.0, 260.0)
            };
            let can_split = ctx
                .proj_chat_counts
                .get(&target.project_id)
                .is_some_and(|&n| n >= 2);
            let side_action = match ctx.split_pair {
                Some(p)
                    if p.primary_chat_id == target.chat_id
                        || p.secondary_chat_id == target.chat_id =>
                {
                    Some(("Close split pane", ChatOp::CloseSide))
                }
                Some(_) if can_split => Some(("Replace side chat", ChatOp::OpenSide)),
                None if can_split => Some(("Open to the side", ChatOp::OpenSide)),
                _ => None,
            };
            (
                render_chat_menu(
                    &ChatMenuCtx {
                        target,
                        submenu: *submenu,
                        anchor: (*ax, *ay),
                        narrow: ctx.narrow,
                        side_action,
                        enrichment: ctx.enrichment,
                        show_branches: ctx.inbox_prefs.3,
                        projects,
                    },
                    state,
                    sidebar,
                    palette,
                )
                .into_any_element(),
                div().absolute().top(px(top_px)).left(px(left_px)),
            )
        }
        SidebarPopover::ProjectActions {
            project_id,
            project_name,
            confirm_remove,
            anchor: (ax, ay),
        } => {
            let sidebar_h = (ctx.viewport_h - 40.0).max(200.0);
            let max_top = (sidebar_h - 180.0).max(8.0);
            let top_px = (ay - 40.0).clamp(8.0, max_top);
            let left_px = if ctx.narrow {
                48.0
            } else {
                ax.clamp(54.0, 240.0)
            };
            (
                render_project_menu(
                    project_id,
                    project_name,
                    *confirm_remove,
                    (*ax, *ay),
                    state,
                    sidebar,
                    palette,
                )
                .into_any_element(),
                div().absolute().top(px(top_px)).left(px(left_px)),
            )
        }
        SidebarPopover::InboxFilter => (
            render_inbox_filter_popover(
                &FilterPopoverProps {
                    enrichment: ctx.enrichment,
                    inbox_prefs: ctx.inbox_prefs,
                    show_timestamps: ctx.show_timestamps,
                    show_badges: ctx.show_badges,
                    viewport_h: ctx.viewport_h,
                },
                state,
                palette,
            )
            .into_any_element(),
            div().absolute().top(px(44.0)).left(px(52.0)),
        ),
    };

    deferred(
        anchor
            .id("sidebar-popover-anchor")
            .occlude()
            .on_mouse_down_out(move |_, _, cx| {
                close_sb.update(cx, |this, cx| {
                    match this.open_popover {
                        Some(SidebarPopover::ProviderUsage { brand }) => {
                            this.dismissed_usage_by_out = Some(brand);
                        }
                        Some(SidebarPopover::InboxFilter) => {
                            this.dismissed_filter_by_out = true;
                        }
                        _ => {}
                    }
                    this.close_popover(cx);
                });
            })
            .child(box_el),
    )
    .with_priority(3)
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
        .h(px(29.0))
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
            d.child(
                div()
                    .text_size(px(11.0))
                    .text_color(palette.text_dim)
                    .child(tail),
            )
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
        .h(px(28.0))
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

#[derive(Clone, Copy)]
pub(super) enum ChatOp {
    OpenSide,
    CloseSide,
    Pin,
    Done,
    Move,
    Rename,
    CopyTitle,
    Unread,
    Enrichment,
    Archive,
}

pub(super) fn run_chat_op(
    op: ChatOp,
    target: &ChatActionTarget,
    anchor: (f32, f32),
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut close = true;
    match op {
        ChatOp::OpenSide => {
            open_chat_to_side_in_project(state, &target.project_id, &target.chat_id, cx);
        }
        ChatOp::CloseSide => state.update(cx, |s, cx| s.close_split_slot(&target.chat_id, cx)),
        ChatOp::Pin => toggle_pin_chat(state, &target.project_id, &target.chat_id, cx),
        ChatOp::Done => state.update(cx, |s, cx| s.toggle_done_chat(&target.chat_id, cx)),
        ChatOp::CopyTitle => {
            cx.write_to_clipboard(ClipboardItem::new_string(target.title.clone()));
            state.update(cx, |s, cx| {
                s.push_toast("Copied chat title", false);
                cx.notify();
            });
        }
        ChatOp::Move | ChatOp::Enrichment => {
            close = false;
            let submenu = if matches!(op, ChatOp::Move) {
                ChatSubmenu::Move
            } else {
                ChatSubmenu::Enrichment
            };
            sidebar.update(cx, |sb, cx| {
                sb.set_popover(
                    Some(SidebarPopover::ChatActions {
                        target: target.clone(),
                        submenu,
                        anchor,
                    }),
                    window,
                    cx,
                );
            });
        }
        ChatOp::Rename => {
            close = false;
            sidebar.update(cx, |sb, cx| {
                sb.start_rename(
                    target.project_id.clone(),
                    target.chat_id.clone(),
                    target.title.clone(),
                    window,
                    cx,
                );
            });
        }
        ChatOp::Unread => {
            mark_chat_unread_action(state, &target.chat_id, cx);
            sidebar.update(cx, |sb, cx| sb.refresh_chat_statuses(cx));
        }
        ChatOp::Archive => {
            archive_chat_with_undo(
                state,
                &target.project_id,
                &target.chat_id,
                &target.title,
                cx,
            );
        }
    }
    if close {
        sidebar.update(cx, |sb, cx| sb.close_popover(cx));
    }
}
