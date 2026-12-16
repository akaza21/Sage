//! Sidebar popover host (cursor-anchored Chat context menu with cascading `Move` &
//! `Sidebar enrichment` submenus, Project actions, and Headerless per-provider Usage popovers).

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Entity, Hsla, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName};
use sage_acp_service::ProviderUsageSummaryDto;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_workbench_store::SidebarEnrichment;

use crate::popover::{
    PopoverAnchor, PopoverPlacement, clamp_popover_rect, render_anchored_popover,
};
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
        anchor: PopoverAnchor,
    },
    ProjectActions {
        project_id: String,
        project_name: String,
        confirm_remove: bool,
        anchor: PopoverAnchor,
    },
    ProviderUsage {
        brand: HarnessBrand,
    },
    InboxFilter,
}

pub(super) struct PopoverRenderCtx<'a> {
    pub(super) narrow: bool,
    pub(super) viewport_w: f32,
    pub(super) viewport_h: f32,
    pub(super) container_origin: (f32, f32),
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

pub(super) fn sidebar_popover_id(popover: &SidebarPopover) -> String {
    match popover {
        SidebarPopover::ProviderUsage { brand } => format!("sidebar-pop-usage-{brand:?}"),
        SidebarPopover::InboxFilter => "sidebar-pop-inbox-filter".to_owned(),
        SidebarPopover::ChatActions { target, .. } => {
            format!("sidebar-pop-chat-{}", target.chat_id)
        }
        SidebarPopover::ProjectActions { project_id, .. } => {
            format!("sidebar-pop-project-{project_id}")
        }
    }
}

pub(super) fn render_popover(
    popover: &SidebarPopover,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    ctx: &PopoverRenderCtx<'_>,
    projects: &[(String, String)],
    palette: SagePalette,
    cx: &mut App,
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
            anchor,
        } => {
            // Sidebar origin sits below the 40px TitleBar; place below/aligned to the opening
            // button (or flip above/left to fit the viewport) without covering the button.
            let menu_w = if *submenu != ChatSubmenu::None && !ctx.narrow {
                472.0
            } else {
                232.0
            };
            let menu_h = match submenu {
                ChatSubmenu::Enrichment if !ctx.narrow => 448.0,
                ChatSubmenu::Move if !ctx.narrow => 404.0,
                _ => 348.0,
            };
            let min_left = if ctx.narrow { 48.0 } else { 54.0 };
            let placed = clamp_popover_rect(PopoverPlacement {
                anchor: *anchor,
                width: menu_w,
                height: menu_h,
                viewport_w: ctx.viewport_w,
                viewport_h: ctx.viewport_h,
                container_origin: ctx.container_origin,
                min_left,
                prefer_below: true,
                center_horizontally: false,
                gap_above: 4.0,
                gap_below: 4.0,
            });
            let (left_px, top_px) = (placed.left, placed.top);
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
                        anchor: *anchor,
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
            anchor,
        } => {
            let min_left = if ctx.narrow { 48.0 } else { 54.0 };
            let placed = clamp_popover_rect(PopoverPlacement {
                anchor: *anchor,
                width: 220.0,
                height: 180.0,
                viewport_w: ctx.viewport_w,
                viewport_h: ctx.viewport_h,
                container_origin: ctx.container_origin,
                min_left,
                prefer_below: true,
                center_horizontally: false,
                gap_above: 4.0,
                gap_below: 4.0,
            });
            let (left_px, top_px) = (placed.left, placed.top);
            (
                render_project_menu(
                    project_id,
                    project_name,
                    *confirm_remove,
                    *anchor,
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

    render_anchored_popover(
        sidebar_popover_id(popover),
        anchor,
        box_el,
        move |cx| close_sb.update(cx, |this, cx| this.close_popover_if_open(cx)),
        cx,
    )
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
    crate::popover::popover_menu_row_shell(id, &palette)
        .h(px(29.0))
        .gap(px(9.0))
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
    anchor: PopoverAnchor,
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

impl AgentSidebar {
    pub(super) fn render_open_sidebar_popover(
        &self,
        snap: &super::state_ops::SidebarSnapshot,
        this_entity: &Entity<AgentSidebar>,
        narrow: bool,
        window: &Window,
        now_ms: i64,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let popover = self.open_popover.as_ref()?;
        let proj_pairs: Vec<_> = snap
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let proj_chat_counts: std::collections::HashMap<_, _> = snap
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.rail_chats.len()))
            .collect();
        let container_origin = self.sidebar_origin.get().map_or((0.0, 40.0), |b| {
            (f32::from(b.origin.x), f32::from(b.origin.y))
        });
        let ctx = PopoverRenderCtx {
            narrow,
            viewport_w: f32::from(window.viewport_size().width),
            viewport_h: f32::from(window.viewport_size().height),
            container_origin,
            enrichment: snap.enrichment,
            inbox_prefs: snap.inbox_prefs,
            show_timestamps: snap.show_timestamps,
            show_badges: snap.show_badges,
            harnesses: &snap.harnesses,
            provider_usage: snap.provider_usage.as_ref(),
            proj_chat_counts: &proj_chat_counts,
            split_pair: snap.split_pair.as_ref(),
            now_ms,
        };
        Some(render_popover(
            popover,
            &self.state,
            this_entity,
            &ctx,
            &proj_pairs,
            snap.palette,
            cx,
        ))
    }
}
