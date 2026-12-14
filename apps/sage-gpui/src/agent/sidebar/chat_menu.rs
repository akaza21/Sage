//! Codex-style right-click Chat context menu with side-by-side cascading `Move to project >`
//! and `Sidebar enrichment >` submenus on desktop (stacking back cleanly on narrow viewports).

use gpui::{
    Div, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_workbench_store::SidebarEnrichment;

use crate::popover::popover_surface;
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::menus::{ChatActionTarget, ChatOp, ChatSubmenu, SidebarPopover, menu_row, run_chat_op};
use super::project_menu::{sep, switch_row};

pub(super) struct ChatMenuCtx<'a> {
    pub(super) target: &'a ChatActionTarget,
    pub(super) submenu: ChatSubmenu,
    pub(super) anchor: crate::popover::PopoverAnchor,
    pub(super) narrow: bool,
    pub(super) side_action: Option<(&'static str, ChatOp)>,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) show_branches: bool,
    pub(super) projects: &'a [(String, String)],
}

pub(super) fn render_chat_menu(
    menu: &ChatMenuCtx<'_>,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    palette: SagePalette,
) -> Div {
    let target = menu.target;
    let submenu = menu.submenu;
    let anchor = menu.anchor;
    let sub_card = match submenu {
        ChatSubmenu::Move => Some(render_move_submenu(menu, state, sidebar, palette)),
        ChatSubmenu::Enrichment => Some(render_enrichment_submenu(menu, state, sidebar, palette)),
        ChatSubmenu::None => None,
    };
    if menu.narrow
        && let Some(sub) = sub_card
    {
        return sub;
    }

    let mut box_el = popover_surface(&palette).w(px(224.0)).gap(px(2.0)).child(
        div()
            .px(px(8.0))
            .py(px(3.0))
            .truncate()
            .text_size(px(11.0))
            .text_color(palette.text_muted)
            .child(target.title.clone()),
    );

    let (pin_icon, pin_label) = if target.pinned {
        (IconName::StarFill, "Unpin chat")
    } else {
        (IconName::Star, "Pin chat")
    };
    let done_label = if target.done {
        "Reopen"
    } else {
        "Mark as done"
    };

    if let Some((side_label, side_op)) = menu.side_action {
        let (st, sb, t) = (state.clone(), sidebar.clone(), target.clone());
        box_el = box_el.child(menu_row(
            "ca-side",
            IconName::PanelRightOpen,
            side_label,
            "",
            palette.text_body,
            palette,
            move |_, win, cx| run_chat_op(side_op, &t, anchor, &st, &sb, win, cx),
        ));
    }

    let rows = [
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
            "ca-copy",
            IconName::Copy,
            "Copy title",
            "",
            ChatOp::CopyTitle,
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
            "ca-enr",
            IconName::Settings,
            "Sidebar enrichment",
            "›",
            ChatOp::Enrichment,
            true,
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
        let (st, sb, t) = (state.clone(), sidebar.clone(), target.clone());
        box_el = box_el.child(menu_row(
            id,
            icon,
            label,
            tail,
            palette.text_body,
            palette,
            move |_, win, cx| run_chat_op(op, &t, anchor, &st, &sb, win, cx),
        ));
    }

    if let Some(sub) = sub_card {
        let top_pad = match submenu {
            ChatSubmenu::Move => 96.0,
            ChatSubmenu::Enrichment => 180.0,
            ChatSubmenu::None => 0.0,
        };
        h_flex()
            .items_start()
            .gap(px(5.0))
            .child(box_el)
            .child(div().pt(px(top_pad)).child(sub))
    } else {
        box_el
    }
}

fn submenu_card(
    width: f32,
    back_id: &'static str,
    title: &'static str,
    menu: &ChatMenuCtx<'_>,
    sidebar: &Entity<AgentSidebar>,
    palette: SagePalette,
) -> Div {
    let mut box_el = popover_surface(&palette).w(px(width)).gap(px(2.0));
    if menu.narrow {
        let back_sb = sidebar.clone();
        let back_target = menu.target.clone();
        let anchor = menu.anchor;
        box_el = box_el.child(menu_row(
            back_id,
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
                            submenu: ChatSubmenu::None,
                            anchor,
                        }),
                        window,
                        cx,
                    );
                });
            },
        ));
    }
    box_el.child(
        div()
            .px(px(8.0))
            .py(px(3.0))
            .text_size(px(11.0))
            .text_color(palette.text_muted)
            .child(title),
    )
}

fn render_enrichment_submenu(
    menu: &ChatMenuCtx<'_>,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    palette: SagePalette,
) -> Div {
    let enrichment = menu.enrichment;
    let mut box_el = submenu_card(
        216.0,
        "ce-back",
        "Sidebar enrichment",
        menu,
        sidebar,
        palette,
    );

    type EnrichmentToggle = (&'static str, &'static str, bool, fn(&mut SidebarEnrichment));
    let toggles: [EnrichmentToggle; 6] = [
        ("ce-proj", "Project name", enrichment.show_project, |e| {
            e.show_project = !e.show_project
        }),
        ("ce-dev", "Device name", enrichment.show_device, |e| {
            e.show_device = !e.show_device
        }),
        ("ce-pr", "Linked PR badge", enrichment.show_pr, |e| {
            e.show_pr = !e.show_pr
        }),
        ("ce-har", "Harness logo", enrichment.show_harness, |e| {
            e.show_harness = !e.show_harness
        }),
        ("ce-diff", "Diff stats", enrichment.show_diff_stats, |e| {
            e.show_diff_stats = !e.show_diff_stats
        }),
        (
            "ce-hov",
            "Hover overview",
            enrichment.show_hover_overview,
            |e| e.show_hover_overview = !e.show_hover_overview,
        ),
    ];

    for (id, label, on, flip) in toggles {
        let st = state.clone();
        box_el = box_el.child(switch_row(id, label, on, palette, move |_, _, cx| {
            st.update(cx, |s, cx| {
                let mut next = s.sidebar_enrichment;
                flip(&mut next);
                s.set_sidebar_enrichment(next, cx);
            });
        }));
    }
    let (br_st, br_on) = (state.clone(), menu.show_branches);
    box_el = box_el.child(switch_row(
        "ce-br",
        "Branches / Worktrees",
        br_on,
        palette,
        move |_, _, cx| {
            br_st.update(cx, |s, cx| {
                s.set_inbox_display_option(None, None, None, Some(!br_on), cx)
            });
        },
    ));

    let settings_st = state.clone();
    let settings_sb = sidebar.clone();
    box_el.child(sep(palette)).child(menu_row(
        "ce-rename-dev",
        IconName::Settings,
        "Rename this device…",
        "",
        palette.text_secondary,
        palette,
        move |_, _, cx| {
            settings_sb.update(cx, |this, cx| this.close_popover(cx));
            settings_st.update(cx, |s, cx| {
                s.open_settings_section(SettingsSection::Appearance, cx);
            });
        },
    ))
}

fn render_move_submenu(
    menu: &ChatMenuCtx<'_>,
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    palette: SagePalette,
) -> Div {
    let target = menu.target;
    let projects = menu.projects;
    let mut box_el = submenu_card(212.0, "ca-back", "Move to project", menu, sidebar, palette);
    let mut scroll = v_flex()
        .id("mv-project-scroll")
        .max_h(px(260.0))
        .gap(px(2.0))
        .overflow_y_scrollbar();

    if projects.is_empty() {
        let open_sb = sidebar.clone();
        scroll = scroll
            .child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child("No projects configured yet."),
            )
            .child(menu_row(
                "mv-open-folder",
                IconName::FolderOpen,
                "Open project folder…",
                "",
                palette.text_body,
                palette,
                move |_, _, cx| {
                    open_sb.update(cx, |this, cx| {
                        this.close_popover(cx);
                        this.open_project_folder(cx);
                    });
                },
            ));
    }

    for (dst_id, dst_name) in projects.iter().take(64) {
        let is_cur = *dst_id == target.project_id;
        let st = state.clone();
        let sb = sidebar.clone();
        let src = target.project_id.clone();
        let dst = dst_id.clone();
        let cid = target.chat_id.clone();
        let name = dst_name.clone();
        scroll = scroll.child(
            h_flex()
                .id(SharedString::from(format!("mv-{dst_id}")))
                .h(px(29.0))
                .px(px(8.0))
                .gap(px(8.0))
                .rounded(px(6.0))
                .items_center()
                .when(!is_cur, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_click(move |_, _, cx| {
                            st.update(cx, |s, cx| {
                                let was_active = s.active_chat_id.as_deref() == Some(cid.as_str());
                                match s.runtime.move_chat(&src, &dst, &cid) {
                                    Ok(()) => {
                                        s.clear_project_split_if_contains(&src, &cid);
                                        s.reload_bootstrap();
                                        if was_active {
                                            s.select_chat_in_project(&dst, cid.clone(), cx);
                                        }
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
    box_el = box_el.child(scroll);
    box_el
}
