//! Archived chats view (`S14`) with inline permanent-delete confirmation.

use gpui::{
    App, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::project::ProjectListItem;

use crate::shell::display_chat_title;
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;

use super::actions::{delete_archived_chat_confirmed, restore_archived_chat};
use super::{AgentSidebar, MAX_RAIL_CHATS};

pub(super) fn render_archived_view(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    filter: &Entity<InputState>,
    confirm_delete: Option<&(String, String)>,
    containers: (&[ProjectListItem], &[ProjectListItem]),
    palette: SagePalette,
    cx: &App,
) -> Div {
    let (projects, unscoped_chats) = containers;
    let needle = filter.read(cx).value().trim().to_lowercase();
    let mut rows = Vec::new();
    for project in projects.iter().chain(unscoped_chats.iter()) {
        let project_label = if project.name.is_empty() {
            "No project".to_owned()
        } else {
            project.name.clone()
        };
        for chat in &project.rail_archived {
            if rows.len() >= MAX_RAIL_CHATS {
                break;
            }
            let title = display_chat_title(&chat.title);
            if needle.is_empty()
                || title.to_lowercase().contains(&needle)
                || project_label.to_lowercase().contains(&needle)
            {
                rows.push((
                    project.id.clone(),
                    project_label.clone(),
                    chat.id.clone(),
                    title,
                ));
            }
        }
    }

    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .gap(px(3.0))
        .py(px(4.0))
        .overflow_y_scrollbar()
        .id("sb-arch-scroll");

    if rows.is_empty() {
        list = list.child(
            div()
                .px(px(10.0))
                .py(px(10.0))
                .text_xs()
                .text_color(palette.text_muted)
                .child("No archived chats."),
        );
    } else {
        for (pid, pname, cid, title) in rows {
            let confirming = confirm_delete.is_some_and(|(p, c)| p == &pid && c == &cid);
            list = list.child(render_archived_row(
                state,
                sidebar,
                (pid, pname, cid, title),
                confirming,
                palette,
            ));
        }
    }

    let settings_st = state.clone();
    v_flex()
        .flex_1()
        .min_h_0()
        .gap(px(6.0))
        .pt(px(4.0))
        .child(
            div().px(px(6.0)).child(
                h_flex()
                    .id("sb-arch-search-box")
                    .h(px(34.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(palette.composer)
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(14.0))
                            .text_color(palette.text_muted),
                    )
                    .child(
                        div().flex_1().min_w_0().text_size(px(13.0)).child(
                            Input::new(filter)
                                .text_size(px(13.0))
                                .appearance(false)
                                .bordered(false)
                                .cleanable(true),
                        ),
                    ),
            ),
        )
        .child(list)
        .child(
            div()
                .id("sb-arch-settings")
                .px(px(8.0))
                .pb(px(8.0))
                .cursor_pointer()
                .text_xs()
                .text_color(palette.accent_text)
                .on_click(move |_, _, cx| {
                    settings_st.update(cx, |s, cx| {
                        s.open_settings_section(SettingsSection::Data, cx);
                    });
                })
                .child("Bulk cleanup in Settings…"),
        )
}

fn render_archived_row(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    item: (String, String, String, String),
    confirming: bool,
    palette: SagePalette,
) -> impl IntoElement {
    let (pid, pname, cid, title) = item;
    let rst_st = state.clone();
    let rst_sb = sidebar.clone();
    let rst_p = pid.clone();
    let rst_c = cid.clone();
    let ask_sb = sidebar.clone();
    let ask_p = pid.clone();
    let ask_c = cid.clone();

    let mut row = v_flex()
        .id(SharedString::from(format!("arch-{cid}")))
        .pl(px(10.0))
        .pr(px(4.0))
        .py(px(5.0))
        .gap(px(4.0))
        .rounded(px(7.0))
        .when(confirming, |d| d.bg(palette.row_hover))
        .hover(move |s| s.bg(palette.row_hover))
        .child(
            h_flex()
                .gap(px(4.0))
                .items_center()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(palette.text_body)
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(palette.text_muted)
                                .child(pname),
                        ),
                )
                .child(
                    Button::new(SharedString::from(format!("rst-{cid}")))
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Undo2)
                        .tooltip("Restore chat")
                        .on_click(move |_, window, cx| {
                            restore_archived_chat(&rst_st, &rst_p, &rst_c, cx);
                            rst_sb.update(cx, |this, cx| {
                                this.set_confirm_delete_chat(None, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("del-{cid}")))
                        .ghost()
                        .xsmall()
                        .compact()
                        .icon(IconName::Delete)
                        .text_color(palette.danger)
                        .tooltip("Delete permanently")
                        .on_click(move |_, window, cx| {
                            ask_sb.update(cx, |this, cx| {
                                this.set_confirm_delete_chat(
                                    Some((ask_p.clone(), ask_c.clone())),
                                    window,
                                    cx,
                                );
                            });
                        }),
                ),
        );

    if confirming {
        let cancel_sb = sidebar.clone();
        let confirm_st = state.clone();
        let confirm_sb = sidebar.clone();
        let confirm_p = pid;
        let confirm_c = cid.clone();
        row = row.child(
            h_flex()
                .justify_end()
                .items_center()
                .gap(px(6.0))
                .pt(px(2.0))
                .child(
                    Button::new(SharedString::from(format!("del-cancel-{cid}")))
                        .ghost()
                        .xsmall()
                        .bg(palette.fill_soft)
                        .label("Cancel")
                        .on_click(move |_, window, cx| {
                            cancel_sb.update(cx, |this, cx| {
                                this.set_confirm_delete_chat(None, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("del-ok-{cid}")))
                        .ghost()
                        .xsmall()
                        .bg(palette.danger_surface)
                        .border_1()
                        .border_color(palette.danger)
                        .text_color(palette.text_primary)
                        .label("Confirm delete")
                        .on_click(move |_, window, cx| {
                            delete_archived_chat_confirmed(&confirm_st, &confirm_p, &confirm_c, cx);
                            confirm_sb.update(cx, |this, cx| {
                                this.set_confirm_delete_chat(None, window, cx);
                            });
                        }),
                ),
        );
    }

    row
}
