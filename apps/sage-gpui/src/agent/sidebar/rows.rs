//! Chat list rows including inline rename editor, status badges, and context trigger.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::project::AgentRailChat;
use sage_ui_model::{RailAttention, RailSessionStatus};

use crate::theme::SagePalette;

use super::AgentSidebar;
use super::actions::format_relative_age;
use super::menus::{ChatActionTarget, SidebarPopover};

pub(super) struct RowCtx<'a> {
    pub(super) scope: &'static str,
    pub(super) project_id: &'a str,
    pub(super) subtitle: Option<&'a str>,
    pub(super) indent: bool,
    pub(super) active_cid: Option<&'a str>,
    pub(super) split_ids: Option<(&'a str, &'a str)>,
    pub(super) show_badges: bool,
    pub(super) show_timestamps: bool,
    pub(super) now_ms: i64,
}

impl AgentSidebar {
    fn render_rename_row(
        &self,
        pad_l: Pixels,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .min_h(px(30.0))
            .pl(pad_l)
            .pr(px(4.0))
            .gap(px(4.0))
            .items_center()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.rename_input).xsmall()),
            )
            .child(
                Button::new("sb-ren-ok")
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Check)
                    .text_color(palette.success)
                    .tooltip("Save")
                    .on_click(cx.listener(|this, _, _, cx| this.commit_rename(cx))),
            )
            .child(
                Button::new("sb-ren-no")
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Close)
                    .tooltip("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.renaming_chat = None;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    pub(super) fn render_chat_row(
        &self,
        chat: &AgentRailChat,
        is_done: bool,
        row: &RowCtx<'_>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = if chat.title.trim().is_empty() {
            "Untitled chat".to_owned()
        } else {
            chat.title.clone()
        };
        let pad_l = if row.indent { px(28.0) } else { px(10.0) };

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
        let approval =
            row.show_badges && vm.and_then(|v| v.attention) == Some(RailAttention::Approval);
        let working = row.show_badges
            && !approval
            && vm.is_some_and(|v| v.status == RailSessionStatus::Working);
        let unread =
            row.show_badges && !working && !approval && self.is_unread(chat, row.active_cid);
        let age = if row.show_timestamps && !working && !approval {
            format_relative_age(chat.updated_at, row.now_ms)
        } else {
            String::new()
        };
        let strong = !is_done && (is_active || unread);
        let sel_p = row.project_id.to_owned();
        let sel_c = chat.id.clone();
        let target = ChatActionTarget {
            project_id: row.project_id.to_owned(),
            chat_id: chat.id.clone(),
            title: title.clone(),
            pinned: chat.pinned,
            done: is_done,
        };
        let ctx_target = target.clone();

        h_flex()
            .id(SharedString::from(format!("row-{}-{}", row.scope, chat.id)))
            .min_h(px(30.0))
            .pl(pad_l)
            .pr(px(4.0))
            .py(if row.subtitle.is_some() {
                px(3.0)
            } else {
                px(0.0)
            })
            .gap(px(4.0))
            .rounded(px(7.0))
            .items_center()
            .when(is_active, |d| d.bg(palette.row_selected))
            .when(!is_active && paired, |d| d.bg(palette.row_hover))
            .hover(move |s| s.bg(palette.row_hover))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    this.set_popover(
                        Some(SidebarPopover::ChatActions {
                            target: ctx_target.clone(),
                            move_sub: false,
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
                    .gap(px(6.0))
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_chat(sel_p.clone(), sel_c.clone(), cx);
                    }))
                    .when(is_done, |d| {
                        d.child(
                            Icon::new(IconName::CircleCheck)
                                .size(px(13.0))
                                .text_color(palette.success),
                        )
                    })
                    .when(chat.pinned && !is_done, |d| {
                        d.child(
                            Icon::new(IconName::StarFill)
                                .size(px(11.0))
                                .text_color(palette.text_muted),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(13.0))
                                    .font_weight(if unread {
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
                            .when_some(row.subtitle, |d, sub| {
                                d.child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.0))
                                        .text_color(palette.text_muted)
                                        .child(sub.to_owned()),
                                )
                            }),
                    )
                    .when(paired, |d| {
                        d.child(
                            Icon::new(IconName::PanelRightOpen)
                                .size(px(12.0))
                                .text_color(palette.text_muted),
                        )
                    }),
            )
            .when(approval, |d| {
                d.child(
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(palette.accent_surface)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.accent_text)
                        .child("Approval"),
                )
            })
            .when(working, |d| {
                d.child(
                    Icon::new(IconName::LoaderCircle)
                        .size(px(12.0))
                        .text_color(palette.accent),
                )
            })
            .when(unread, |d| {
                d.child(div().size(px(7.0)).rounded_full().bg(palette.accent))
            })
            .when(!age.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child(age),
                )
            })
            .child(
                Button::new(SharedString::from(format!("act-{}-{}", row.scope, chat.id)))
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Ellipsis)
                    .tooltip("Chat actions")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_popover(
                            Some(SidebarPopover::ChatActions {
                                target: target.clone(),
                                move_sub: false,
                            }),
                            window,
                            cx,
                        );
                    })),
            )
            .into_any_element()
    }
}
