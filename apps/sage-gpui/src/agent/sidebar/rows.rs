//! Enriched sidebar chat rows (official harness brand mark, project name, clickable
//! device name, linked PR badge, urgency indicators, hover quick actions, inline rename,
//! and Codex-style right-click context menu).

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessBrand;
use sage_domain::project::AgentRailChat;
use sage_ui_model::RailSessionStatus;
use sage_workbench_store::{ChatPullRequest, SidebarEnrichment};

use crate::agent::brand_color;
use crate::shell::display_chat_title;
use crate::theme::{SagePalette, harness_brand_icon};

use super::AgentSidebar;
use super::actions::format_relative_age;
use super::hover_popover::pr_state_style;
use super::menus::{ChatActionTarget, ChatSubmenu, SidebarPopover};
use super::row_actions::{render_branch_pill, render_equalizer, render_row_more_button};

pub(super) struct RowCtx<'a> {
    pub(super) scope: &'static str,
    pub(super) project_id: &'a str,
    pub(super) project_name: Option<&'a str>,
    pub(super) branch_name: Option<&'a str>,
    pub(super) device_name: &'a str,
    pub(super) harness_brand: Option<HarnessBrand>,
    pub(super) linked_pr: Option<&'a ChatPullRequest>,
    pub(super) diff_stats: Option<(u64, u64)>,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) show_branches: bool,
    pub(super) indent: bool,
    pub(super) active_cid: Option<&'a str>,
    pub(super) split_ids: Option<(&'a str, &'a str)>,
    pub(super) show_badges: bool,
    pub(super) show_timestamps: bool,
    pub(super) now_ms: i64,
}

impl AgentSidebar {
    pub(super) fn render_chat_row(
        &self,
        chat: &AgentRailChat,
        is_done: bool,
        row: &RowCtx<'_>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = display_chat_title(&chat.title);
        let pad_l = if row.indent { px(24.0) } else { px(9.0) };

        if self
            .renaming_chat
            .as_ref()
            .is_some_and(|(p, c)| p == row.project_id && c == &chat.id)
        {
            return self.render_rename_row(pad_l, palette, cx);
        }

        let is_active = row.active_cid == Some(chat.id.as_str());
        let paired = row
            .split_ids
            .is_some_and(|(a, b)| a == chat.id || b == chat.id);
        let vm = self.rail_statuses.get(&chat.id).copied();
        let failed = vm.is_some_and(|v| v.status == RailSessionStatus::Failed);
        let attention = row.show_badges && vm.and_then(|v| v.attention).is_some();
        let working = row.show_badges
            && !attention
            && !failed
            && vm.is_some_and(|v| v.status == RailSessionStatus::Working);
        let unread = row.show_badges
            && !working
            && !attention
            && !failed
            && self.is_unread(chat, row.active_cid);
        let age = if row.show_timestamps && !working && !attention {
            format_relative_age(chat.updated_at, row.now_ms)
        } else {
            String::new()
        };
        let strong = !is_done && (is_active || unread || attention || failed);
        let sel_p = row.project_id.to_owned();
        let sel_c = chat.id.clone();
        let is_hovered = self.hovered_chat_id.as_deref() == Some(chat.id.as_str());
        let hover_cid = chat.id.clone();
        let pr_hover_cid = chat.id.clone();
        let ctx_target = ChatActionTarget {
            project_id: row.project_id.to_owned(),
            chat_id: chat.id.clone(),
            title: title.clone(),
            pinned: chat.pinned,
            done: is_done,
        };
        let menu_target = ctx_target.clone();
        let brand_tint = brand_color(row.harness_brand, &palette);

        let diff_stats = row
            .enrichment
            .show_diff_stats
            .then_some(row.diff_stats)
            .flatten();
        let branch_name = row.show_branches.then_some(row.branch_name).flatten();
        let show_meta = (row.enrichment.show_project && row.project_name.is_some())
            || (row.enrichment.show_device && !row.device_name.is_empty())
            || branch_name.is_some()
            || (row.enrichment.show_pr && row.linked_pr.is_some())
            || diff_stats.is_some()
            || (row.enrichment.show_harness && row.harness_brand.is_some());

        let status_mark: AnyElement = if failed {
            Icon::new(IconName::CircleAlert)
                .size(px(14.0))
                .text_color(palette.danger)
                .into_any_element()
        } else if attention {
            Icon::new(AssetIcon::ShieldAlert)
                .size(px(14.0))
                .text_color(palette.warning)
                .into_any_element()
        } else if working {
            render_equalizer(&chat.id, palette).into_any_element()
        } else if is_done {
            Icon::new(IconName::CircleCheck)
                .size(px(13.5))
                .text_color(if is_active {
                    palette.success
                } else {
                    palette.text_dim
                })
                .into_any_element()
        } else if unread || row.show_badges {
            div()
                .size(px(6.0))
                .rounded_full()
                .bg(if unread || is_active {
                    palette.accent
                } else {
                    palette.text_dim
                })
                .into_any_element()
        } else {
            div().size(px(6.0)).into_any_element()
        };

        let meta_row = show_meta.then(|| {
            let dev_label = row.device_name.to_owned();
            let pr_url = row.linked_pr.map(|p| p.url.clone());
            let pr_st = self.state.clone();
            let meta_fg = if is_active || is_hovered || paired {
                palette.text_muted
            } else {
                palette.text_dim
            };
            h_flex()
                .w_full()
                .gap(px(5.0))
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .text_size(px(11.0))
                .text_color(meta_fg)
                .when(row.enrichment.show_project, |m| {
                    m.when_some(row.project_name, |m, pname| {
                        m.child(div().truncate().max_w(px(90.0)).child(pname.to_owned()))
                    })
                })
                .when(row.enrichment.show_device && !dev_label.is_empty(), |m| {
                    m.when(
                        row.enrichment.show_project && row.project_name.is_some(),
                        |m| m.child("·"),
                    )
                    .child(
                        h_flex()
                            .gap(px(3.0))
                            .items_center()
                            .min_w_0()
                            .child(
                                Icon::new(AssetIcon::Laptop)
                                    .size(px(10.5))
                                    .text_color(meta_fg),
                            )
                            .child(div().truncate().max_w(px(68.0)).child(dev_label)),
                    )
                })
                .when_some(branch_name, |m, br| {
                    m.child(render_branch_pill(br, meta_fg, palette))
                })
                .when_some(diff_stats, |m, (add, del)| {
                    m.child(
                        h_flex()
                            .gap(px(3.0))
                            .items_center()
                            .text_size(px(10.0))
                            .child(div().text_color(palette.diff_add).child(format!("+{add}")))
                            .child(
                                div()
                                    .text_color(palette.diff_delete)
                                    .child(format!("−{del}")),
                            ),
                    )
                })
                .child(div().flex_1().min_w_0())
                .when(row.enrichment.show_pr, |m| {
                    m.when_some(row.linked_pr, |m, pr| {
                        let (_, pr_col) = pr_state_style(pr.state, palette);
                        let cid_hover = pr_hover_cid.clone();
                        let open_url = pr_url.clone();
                        m.child(
                            h_flex()
                                .id(SharedString::from(format!("pr-{}-{}", row.scope, chat.id)))
                                .px(px(4.5))
                                .py(px(0.5))
                                .gap(px(3.0))
                                .rounded(px(4.0))
                                .bg(palette.fill_soft)
                                .items_center()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .on_hover(cx.listener(move |this, hov: &bool, _, cx| {
                                    if *hov {
                                        if this.hovered_pr_chat_id.as_deref()
                                            != Some(cid_hover.as_str())
                                        {
                                            this.hovered_pr_chat_id = Some(cid_hover.clone());
                                            cx.notify();
                                        }
                                    } else if this.hovered_pr_chat_id.as_deref()
                                        == Some(cid_hover.as_str())
                                    {
                                        this.hovered_pr_chat_id = None;
                                        cx.notify();
                                    }
                                }))
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(url) = open_url.clone() {
                                        pr_st.update(cx, |s, cx| s.open_preview_url(url, cx));
                                    }
                                })
                                .child(div().size(px(5.0)).rounded_full().bg(pr_col))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(palette.text_secondary)
                                        .child(format!("#{}", pr.number)),
                                ),
                        )
                    })
                })
                .when(
                    row.enrichment.show_harness && row.harness_brand.is_some(),
                    |m| {
                        m.child(div().flex_shrink_0().child(harness_brand_icon(
                            row.harness_brand,
                            12.0,
                            brand_tint,
                        )))
                    },
                )
        });

        h_flex()
            .id(SharedString::from(format!("row-{}-{}", row.scope, chat.id)))
            .min_h(if show_meta { px(42.0) } else { px(32.0) })
            .pl(pad_l)
            .pr(px(4.0))
            .py(if show_meta { px(5.0) } else { px(2.0) })
            .gap(px(6.0))
            .rounded(px(8.0))
            .items_center()
            .when(is_active, |d| d.bg(palette.row_selected))
            .when(!is_active && paired, |d| d.bg(palette.row_hover))
            .hover(move |s| s.bg(palette.row_hover))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let changed = if *hovered {
                    if this.hovered_chat_id.as_deref() != Some(hover_cid.as_str()) {
                        this.hovered_chat_id = Some(hover_cid.clone());
                        true
                    } else {
                        false
                    }
                } else if this.hovered_chat_id.as_deref() == Some(hover_cid.as_str()) {
                    this.hovered_chat_id = None;
                    this.hovered_pr_chat_id = None;
                    true
                } else {
                    false
                };
                if changed {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    let pos = (f32::from(ev.position.x), f32::from(ev.position.y));
                    this.set_popover(
                        Some(SidebarPopover::ChatActions {
                            target: ctx_target.clone(),
                            submenu: ChatSubmenu::None,
                            anchor: pos,
                        }),
                        window,
                        cx,
                    );
                }),
            )
            .child(
                h_flex()
                    .id(SharedString::from(format!(
                        "open-{}-{}",
                        row.scope, chat.id
                    )))
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.0))
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.clear_hover_state() {
                                cx.notify();
                            }
                        }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_chat(sel_p.clone(), sel_c.clone(), cx);
                    }))
                    .child(
                        h_flex()
                            .w(px(16.0))
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .child(status_mark),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.5))
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(5.0))
                                    .items_center()
                                    .when(chat.pinned && !is_done, |d| {
                                        d.child(
                                            Icon::new(AssetIcon::Pin)
                                                .size(px(10.5))
                                                .text_color(palette.text_dim),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.8))
                                            .font_weight(if unread || is_active {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(if strong {
                                                palette.text_primary
                                            } else {
                                                palette.text_secondary
                                            })
                                            .child(title),
                                    )
                                    .when(paired, |d| {
                                        d.child(
                                            Icon::new(AssetIcon::Columns2)
                                                .size(px(11.5))
                                                .text_color(palette.text_muted),
                                        )
                                    })
                                    .when(!is_hovered && !age.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(10.5))
                                                .text_color(if is_active || paired {
                                                    palette.text_muted
                                                } else {
                                                    palette.text_dim
                                                })
                                                .child(age),
                                        )
                                    }),
                            )
                            .when_some(meta_row, |col, m| col.child(m)),
                    ),
            )
            .when(is_hovered, |d| {
                d.child(render_row_more_button(
                    row.scope,
                    &chat.id,
                    menu_target.clone(),
                    palette,
                    cx,
                ))
            })
            .into_any_element()
    }
}
