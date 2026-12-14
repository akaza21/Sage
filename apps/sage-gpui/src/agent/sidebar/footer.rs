//! Separate bottom-pinned `Done` tray (closed by default, enriched rows with right-click
//! menu, hover overview, PR badge, green check header, and drag-resizable scrollable list)
//! plus Undo Archive banner.

use gpui::{
    Context, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::{ChatPullRequest, SidebarEnrichment};

use crate::agent::brand_color;
use crate::shell::splitter::{SplitterKind, render_horizontal_splitter};
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, harness_brand_icon};

use super::AgentSidebar;
use super::hover_popover::pr_state_style;
use super::menus::{ChatActionTarget, ChatSubmenu, SidebarPopover};

const DONE_PREVIEW_LIMIT: usize = 3;

#[derive(Debug, Clone)]
pub(super) struct DoneRowInfo {
    pub project_id: String,
    pub chat_id: String,
    pub title: String,
    pub pinned: bool,
    pub project_name: Option<String>,
    pub harness_brand: Option<HarnessBrand>,
    pub linked_pr: Option<ChatPullRequest>,
    pub age: String,
}

pub(super) struct DoneTrayProps<'a> {
    pub rows: &'a [DoneRowInfo],
    pub expanded: bool,
    pub show_all: bool,
    pub tray_height: f32,
    pub dragging_handle: bool,
    pub device_name: &'a str,
    pub enrichment: SidebarEnrichment,
    pub active_cid: Option<&'a str>,
    pub split_ids: Option<(&'a str, &'a str)>,
    pub renaming_chat: Option<&'a (String, String)>,
}

pub(super) fn render_done_footer(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    props: &DoneTrayProps<'_>,
    palette: SagePalette,
    sb_ref: &AgentSidebar,
    cx: &mut Context<AgentSidebar>,
) -> impl IntoElement {
    let toggle_sb = sidebar.clone();
    let more_sb = sidebar.clone();
    let count = props.rows.len();
    let extra = count.saturating_sub(DONE_PREVIEW_LIMIT);
    let scrollable_tray = props.expanded && props.show_all && extra > 0;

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
        let visible_rows: &[DoneRowInfo] = if props.show_all {
            props.rows
        } else {
            &props.rows[..count.min(DONE_PREVIEW_LIMIT)]
        };

        let mut list = v_flex().id("sidebar-done-list").gap(px(2.0)).pt(px(2.0));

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
            for row in visible_rows {
                if props
                    .renaming_chat
                    .is_some_and(|(p, c)| p == &row.project_id && c == &row.chat_id)
                {
                    list = list.child(sb_ref.render_rename_row(px(10.0), palette, cx));
                    continue;
                }
                let is_active = props.active_cid == Some(row.chat_id.as_str());
                let paired = props
                    .split_ids
                    .is_some_and(|(a, b)| a == row.chat_id || b == row.chat_id);
                let open_sb = sidebar.clone();
                let ctx_sb = sidebar.clone();
                let hov_sb = sidebar.clone();
                let open_pid = row.project_id.clone();
                let open_cid = row.chat_id.clone();
                let hov_cid = row.chat_id.clone();
                let reopen_st = state.clone();
                let reopen_cid = row.chat_id.clone();
                let reopen_sb = sidebar.clone();
                let brand_col = brand_color(row.harness_brand, &palette);
                let is_hovered = sb_ref.hovered_chat_id.as_deref() == Some(row.chat_id.as_str());
                let ctx_target = ChatActionTarget {
                    project_id: row.project_id.clone(),
                    chat_id: row.chat_id.clone(),
                    title: row.title.clone(),
                    pinned: row.pinned,
                    done: true,
                };

                let mut meta_parts: Vec<String> = Vec::new();
                if props.enrichment.show_project
                    && let Some(pname) = row.project_name.as_deref().filter(|s| !s.is_empty())
                {
                    meta_parts.push(pname.to_owned());
                }
                if props.enrichment.show_device && !props.device_name.is_empty() {
                    meta_parts.push(props.device_name.to_owned());
                }
                let meta_line = meta_parts.join(" · ");
                let pr_badge = props
                    .enrichment
                    .show_pr
                    .then_some(row.linked_pr.as_ref())
                    .flatten();

                list = list.child(
                    h_flex()
                        .id(SharedString::from(format!("done-row-{}", row.chat_id)))
                        .min_h(px(36.0))
                        .pl(px(10.0))
                        .pr(px(4.0))
                        .py(px(4.0))
                        .gap(px(7.0))
                        .rounded(px(8.0))
                        .items_center()
                        .cursor_pointer()
                        .relative()
                        .when(is_active, |d| d.bg(palette.row_selected))
                        .when(!is_active && paired, |d| d.bg(palette.row_hover))
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_hover(move |hovered: &bool, _, cx| {
                            hov_sb.update(cx, |this, cx| {
                                if *hovered {
                                    this.hovered_chat_id = Some(hov_cid.clone());
                                } else if this.hovered_chat_id.as_deref() == Some(hov_cid.as_str())
                                {
                                    this.hovered_chat_id = None;
                                }
                                cx.notify();
                            });
                        })
                        .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                            let pos = (f32::from(ev.position.x), f32::from(ev.position.y));
                            ctx_sb.update(cx, |this, cx| {
                                this.set_popover(
                                    Some(SidebarPopover::ChatActions {
                                        target: ctx_target.clone(),
                                        submenu: ChatSubmenu::None,
                                        anchor: pos,
                                    }),
                                    window,
                                    cx,
                                );
                            });
                        })
                        .on_click(move |_, _, cx| {
                            open_sb.update(cx, |this, cx| {
                                this.open_chat(open_pid.clone(), open_cid.clone(), cx);
                            });
                        })
                        .child(
                            h_flex()
                                .w(px(16.0))
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::CircleCheck)
                                        .size(px(13.0))
                                        .text_color(palette.text_dim),
                                ),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.0))
                                .child(
                                    h_flex()
                                        .w_full()
                                        .gap(px(5.0))
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(12.5))
                                                .text_color(palette.text_secondary)
                                                .child(row.title.clone()),
                                        )
                                        .child(
                                            h_flex()
                                                .flex_shrink_0()
                                                .min_w(px(22.0))
                                                .justify_end()
                                                .text_size(px(10.5))
                                                .text_color(palette.text_dim)
                                                .when(is_hovered, |a| a.opacity(0.0))
                                                .child(row.age.clone()),
                                        ),
                                )
                                .when(
                                    !meta_line.is_empty()
                                        || pr_badge.is_some()
                                        || (props.enrichment.show_harness
                                            && row.harness_brand.is_some()),
                                    |col| {
                                        col.child(
                                            h_flex()
                                                .w_full()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .gap(px(5.0))
                                                .items_center()
                                                .when(!meta_line.is_empty(), |r| {
                                                    r.child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(px(10.5))
                                                            .text_color(palette.text_dim)
                                                            .child(meta_line),
                                                    )
                                                })
                                                .child(div().flex_1().min_w_0())
                                                .when_some(pr_badge, |r, pr| {
                                                    let (_, pr_col) =
                                                        pr_state_style(pr.state, palette);
                                                    let badge = h_flex()
                                                        .flex_shrink_0()
                                                        .px(px(4.0))
                                                        .gap(px(3.0))
                                                        .rounded(px(4.0))
                                                        .bg(palette.fill_soft)
                                                        .items_center()
                                                        .child(
                                                            div()
                                                                .size(px(4.5))
                                                                .rounded_full()
                                                                .bg(pr_col),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(9.5))
                                                                .text_color(palette.text_secondary)
                                                                .child(format!("#{}", pr.number)),
                                                        );
                                                    r.child(badge)
                                                })
                                                .when(
                                                    props.enrichment.show_harness
                                                        && row.harness_brand.is_some(),
                                                    |r| {
                                                        r.child(div().flex_shrink_0().child(
                                                            harness_brand_icon(
                                                                row.harness_brand,
                                                                12.0,
                                                                brand_col,
                                                            ),
                                                        ))
                                                    },
                                                ),
                                        )
                                    },
                                ),
                        )
                        .when(is_hovered, |r| {
                            r.child(
                                h_flex()
                                    .absolute()
                                    .top(px(3.0))
                                    .right(px(6.0))
                                    .size(px(20.0))
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(5.0))
                                    .bg(if is_active {
                                        palette.row_selected
                                    } else {
                                        palette.row_hover
                                    })
                                    .child(
                                        Button::new(SharedString::from(format!(
                                            "reopen-{}",
                                            row.chat_id
                                        )))
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .icon(IconName::Undo2)
                                        .tooltip("Reopen chat")
                                        .on_click(
                                            move |_, _, cx| {
                                                cx.stop_propagation();
                                                reopen_sb.update(cx, |this, _| {
                                                    this.hovered_chat_id = None;
                                                });
                                                reopen_st.update(cx, |s, cx| {
                                                    s.toggle_done_chat(&reopen_cid, cx);
                                                });
                                            },
                                        ),
                                    ),
                            )
                        }),
                );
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
