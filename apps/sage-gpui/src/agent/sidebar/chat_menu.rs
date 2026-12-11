//! Chat actions popover (`S03–S04`) and Move-to-project submenu.

use gpui::{
    App, Div, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::actions::{
    archive_chat_with_undo, mark_chat_unread_action, open_chat_to_side_in_project, toggle_pin_chat,
};
use super::menus::{ChatActionTarget, SidebarPopover, card, menu_row, sep};

#[derive(Clone, Copy)]
enum ChatOp {
    OpenSide,
    Pin,
    Done,
    Move,
    Rename,
    Unread,
    Archive,
}

pub(super) fn render_chat_menu(
    target: &ChatActionTarget,
    move_sub: bool,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    projects: &[(String, String)],
    palette: SagePalette,
) -> Div {
    let mut box_el = card(224.0, palette);
    if move_sub {
        return render_move_submenu(box_el, target, state, sidebar, projects, palette);
    }

    box_el = box_el.child(
        div()
            .px(px(8.0))
            .py(px(3.0))
            .truncate()
            .text_size(px(11.0))
            .text_color(palette.text_muted)
            .child(target.title.clone()),
    );

    let pin_icon = if target.pinned {
        IconName::StarFill
    } else {
        IconName::Star
    };
    let pin_label = if target.pinned {
        "Unpin chat"
    } else {
        "Pin chat"
    };
    let done_label = if target.done {
        "Reopen"
    } else {
        "Mark as done"
    };

    let rows = [
        (
            "ca-side",
            IconName::PanelRightOpen,
            "Open to the side",
            "",
            ChatOp::OpenSide,
            false,
        ),
        ("ca-pin", pin_icon, pin_label, "", ChatOp::Pin, false),
        (
            "ca-done",
            IconName::CircleCheck,
            done_label,
            "",
            ChatOp::Done,
            false,
        ),
        (
            "ca-move",
            IconName::Folder,
            "Move to project",
            "›",
            ChatOp::Move,
            false,
        ),
        (
            "ca-ren",
            IconName::FileText,
            "Rename chat",
            "",
            ChatOp::Rename,
            false,
        ),
        (
            "ca-unr",
            IconName::Bell,
            "Mark unread",
            "",
            ChatOp::Unread,
            false,
        ),
        (
            "ca-arc",
            IconName::Inbox,
            "Archive chat",
            "",
            ChatOp::Archive,
            true,
        ),
    ];

    for (id, icon, label, tail, op, has_sep) in rows {
        if has_sep {
            box_el = box_el.child(sep(palette));
        }
        let st = state.clone();
        let sb = sidebar.clone();
        let t = target.clone();
        box_el = box_el.child(menu_row(
            id,
            icon,
            label,
            tail,
            palette.text_body,
            palette,
            move |_, win, cx| {
                run_chat_op(op, &t, &st, &sb, win, cx);
            },
        ));
    }
    box_el
}

fn render_move_submenu(
    mut box_el: Div,
    target: &ChatActionTarget,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    projects: &[(String, String)],
    palette: SagePalette,
) -> Div {
    let back_sb = sidebar.clone();
    let back_target = target.clone();
    box_el = box_el
        .child(menu_row(
            "ca-back",
            IconName::ChevronLeft,
            "Back",
            "",
            palette.text_secondary,
            palette,
            move |_, window, cx| {
                back_sb.update(cx, |this, cx| {
                    this.set_popover(
                        Some(SidebarPopover::ChatActions {
                            target: back_target.clone(),
                            move_sub: false,
                        }),
                        window,
                        cx,
                    );
                });
            },
        ))
        .child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child("Move to project"),
        );

    for (dst_id, dst_name) in projects {
        let is_cur = *dst_id == target.project_id;
        let st = state.clone();
        let sb = sidebar.clone();
        let src = target.project_id.clone();
        let dst = dst_id.clone();
        let cid = target.chat_id.clone();
        let name = dst_name.clone();
        box_el = box_el.child(
            h_flex()
                .id(SharedString::from(format!("mv-{dst_id}")))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .rounded(px(6.0))
                .items_center()
                .when(!is_cur, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_click(move |_, _, cx| {
                            st.update(cx, |s, cx| {
                                match s.runtime.move_chat(&src, &dst, &cid) {
                                    Ok(()) => {
                                        s.reload_bootstrap();
                                        s.push_toast(format!("Moved chat to {name}"), false);
                                    }
                                    Err(err) => {
                                        s.push_toast(format!("Move failed: {err}"), true);
                                    }
                                }
                                cx.notify();
                            });
                            sb.update(cx, |this, cx| this.close_popover(cx));
                        })
                })
                .child(
                    Icon::new(IconName::Folder)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(if is_cur {
                            palette.text_muted
                        } else {
                            palette.text_body
                        })
                        .child(dst_name.clone()),
                )
                .when(is_cur, |d| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child("Current"),
                    )
                }),
        );
    }
    box_el
}

fn run_chat_op(
    op: ChatOp,
    target: &ChatActionTarget,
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
        ChatOp::Pin => toggle_pin_chat(state, &target.project_id, &target.chat_id, cx),
        ChatOp::Done => state.update(cx, |s, cx| s.toggle_done_chat(&target.chat_id, cx)),
        ChatOp::Move => {
            close = false;
            sidebar.update(cx, |sb, cx| {
                sb.set_popover(
                    Some(SidebarPopover::ChatActions {
                        target: target.clone(),
                        move_sub: true,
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
