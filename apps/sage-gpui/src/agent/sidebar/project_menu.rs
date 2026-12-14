//! Project actions popover and inline Remove project confirmation (`S07–S08`).

use gpui::{Div, Entity, ParentElement as _, Styled as _, div, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex};

use crate::popover::popover_surface;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::actions::remove_project_with_cleanup;
use super::menus::{SidebarPopover, menu_row, sep};

pub(super) fn render_project_menu(
    pid: &str,
    name: &str,
    confirm: bool,
    anchor: crate::popover::PopoverAnchor,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    palette: SagePalette,
) -> Div {
    let box_el = popover_surface(&palette).w(px(232.0)).gap(px(2.0));
    if confirm {
        let cancel_sb = sidebar.clone();
        let rm_st = state.clone();
        let rm_sb = sidebar.clone();
        let rm_pid = pid.to_owned();
        let rm_name = name.to_owned();
        return box_el
            .child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(palette.text_body)
                    .child(format!("Delete {name} and its chats? Files stay.")),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(6.0))
                    .px(px(6.0))
                    .pb(px(4.0))
                    .child(
                        Button::new("proj-rm-cancel")
                            .ghost()
                            .xsmall()
                            .bg(palette.fill_soft)
                            .label("Cancel")
                            .on_click(move |_, _, cx| {
                                cancel_sb.update(cx, |this, cx| this.close_popover(cx));
                            }),
                    )
                    .child(
                        Button::new("proj-rm-ok")
                            .ghost()
                            .xsmall()
                            .bg(palette.danger_surface)
                            .border_1()
                            .border_color(palette.danger)
                            .text_color(palette.text_primary)
                            .label("Remove project")
                            .on_click(move |_, _, cx| {
                                remove_project_with_cleanup(&rm_st, &rm_pid, &rm_name, cx);
                                rm_sb.update(cx, |this, cx| this.close_popover(cx));
                            }),
                    ),
            );
    }

    let new_sb = sidebar.clone();
    let new_pid = pid.to_owned();
    let open_st = state.clone();
    let open_sb = sidebar.clone();
    let open_pid = pid.to_owned();
    let rm_sb = sidebar.clone();
    let rm_pop = SidebarPopover::ProjectActions {
        project_id: pid.to_owned(),
        project_name: name.to_owned(),
        confirm_remove: true,
        anchor,
    };

    box_el
        .child(
            div()
                .px(px(8.0))
                .py(px(3.0))
                .truncate()
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child(name.to_owned()),
        )
        .child(menu_row(
            "pa-new",
            IconName::Plus,
            "New chat in project",
            "",
            palette.text_body,
            palette,
            move |_, _, cx| {
                new_sb.update(cx, |this, cx| {
                    this.close_popover(cx);
                    this.new_chat_in_project(Some(new_pid.clone()), cx);
                });
            },
        ))
        .child(menu_row(
            "pa-open",
            IconName::FolderOpen,
            "Open project",
            "",
            palette.text_body,
            palette,
            move |_, _, cx| {
                open_st.update(cx, |s, cx| {
                    match s.runtime.switch_project(&open_pid) {
                        Ok(_) => {
                            s.active_chat_id = None;
                            s.reload_bootstrap();
                        }
                        Err(err) => s.push_toast(format!("Switch failed: {err}"), true),
                    }
                    cx.notify();
                });
                open_sb.update(cx, |this, cx| this.close_popover(cx));
            },
        ))
        .child(sep(palette))
        .child(menu_row(
            "pa-rm",
            IconName::Delete,
            "Remove project…",
            "",
            palette.danger,
            palette,
            move |_, window, cx| {
                rm_sb.update(cx, |this, cx| {
                    this.set_popover(Some(rm_pop.clone()), window, cx);
                });
            },
        ))
}
