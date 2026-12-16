//! Separate bottom-pinned `Done` tray (closed by default, drag-resizable scrollable list).
//! Reuses `AgentSidebar::render_chat_row` directly so Done rows keep `⋯`, Reopen (`RotateCcw`),
//! keyboard focus, press/double-click guards, and zero-reflow layout (`JJ3`, `JJ6`, `P2-9`).

use gpui::{
    Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::project::{AgentRailChat, ProjectListItem};

use crate::shell::splitter::{SplitterKind, render_horizontal_splitter};
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::inbox_projection::{resolve_chat_branch, resolve_chat_brand};
use super::rows::RowCtx;
use super::snapshot::ListViewParams;

const DONE_PREVIEW_LIMIT: usize = 3;

pub(super) struct DoneTrayProps<'a> {
    pub rows: &'a [(&'a ProjectListItem, &'a AgentRailChat)],
    pub expanded: bool,
    pub show_all: bool,
    pub tray_height: f32,
    pub dragging_handle: bool,
    pub list_params: &'a ListViewParams<'a>,
}

pub(super) fn render_done_footer(
    sidebar: &Entity<AgentSidebar>,
    props: &DoneTrayProps<'_>,
    palette: SagePalette,
    sb_ref: &AgentSidebar,
    window: &Window,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    let toggle_sb = sidebar.clone();
    let more_sb = sidebar.clone();
    let count = props.rows.len();
    let extra = count.saturating_sub(DONE_PREVIEW_LIMIT);
    let scrollable_tray = props.expanded && props.show_all && extra > 0;
    let params = props.list_params;

    let mut wrap = v_flex()
        .flex_shrink_0()
        .when(scrollable_tray, |d| {
            d.child(render_horizontal_splitter(
                "splitter-done-tray",
                SplitterKind::DoneTray,
                props.dragging_handle,
                palette,
            ))
        })
        .when(!scrollable_tray, |d| {
            d.border_t_1().border_color(palette.hairline)
        })
        .pt(px(4.0))
        .pb(px(6.0))
        .child(
            h_flex()
                .id("sidebar-done-toggle")
                .debug_selector(|| "sidebar-done-toggle".into())
                .h(px(28.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .on_click(move |_, _, cx| {
                    toggle_sb.update(cx, |this, cx| this.toggle_done_footer(cx));
                })
                .child(
                    Icon::new(if props.expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(px(11.0))
                    .text_color(palette.text_muted),
                )
                .child(
                    Icon::new(IconName::CircleCheck)
                        .size(px(12.5))
                        .text_color(palette.success),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .child("Done"),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_dim)
                        .child(count.to_string()),
                ),
        );

    if props.expanded {
        let visible_rows = if props.show_all {
            props.rows
        } else {
            &props.rows[..count.min(DONE_PREVIEW_LIMIT)]
        };

        let scroll_sb = sidebar.clone();
        let mut list = v_flex()
            .id("sidebar-done-list")
            .gap(px(2.0))
            .pt(px(2.0))
            .pr(px(12.0))
            .on_scroll(move |_, _, cx| {
                scroll_sb.update(cx, |this, cx| {
                    if this.clear_hover_state() {
                        cx.notify();
                    }
                });
            });

        if visible_rows.is_empty() {
            list = list.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("No completed chats yet."),
            );
        } else {
            for (project, chat) in visible_rows {
                let linked_pr = params.pull_requests.get(&chat.id).and_then(|v| v.first());
                let row_ctx = RowCtx {
                    scope: "done",
                    project_id: &project.id,
                    project_name: (!project.name.trim().is_empty())
                        .then_some(project.name.as_str()),
                    branch_name: resolve_chat_branch(
                        &project.id,
                        params.project_branches,
                        linked_pr,
                    ),
                    device_name: params.device_name,
                    harness_brand: resolve_chat_brand(chat, params.chat_brands, params.harnesses),
                    linked_pr,
                    diff_stats: params.chat_diff_stats.get(&chat.id).copied(),
                    enrichment: params.enrichment,
                    show_branches: params.inbox_prefs.3,
                    indent: false,
                    active_cid: params.active_cid,
                    split_ids: params.split_ids,
                    show_badges: params.show_badges,
                    show_timestamps: params.show_timestamps,
                    now_ms: params.now_ms,
                };
                list =
                    list.child(sb_ref.render_chat_row(chat, true, &row_ctx, palette, window, cx));
            }
        }

        if scrollable_tray {
            wrap = wrap.child(list.h(px(props.tray_height)).overflow_y_scrollbar());
        } else {
            wrap = wrap.child(list);
        }

        if extra > 0 {
            let toggle_lbl = if props.show_all {
                "Show fewer".to_owned()
            } else {
                format!("Show {extra} more in Done")
            };
            wrap = wrap.child(
                div()
                    .id("sidebar-done-show-more")
                    .mt(px(2.0))
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.row_hover))
                    .text_size(px(11.5))
                    .text_color(palette.text_muted)
                    .on_click(move |_, _, cx| {
                        more_sb.update(cx, |this, cx| {
                            this.done_show_all = !this.done_show_all;
                            cx.notify();
                        });
                    })
                    .child(toggle_lbl),
            );
        }
    }

    wrap
}
