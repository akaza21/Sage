//! `272px` Sidebar Options popover (`S09–S10`).

use gpui::{
    Div, Entity, FontWeight, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};

use crate::state::{SidebarGroupBy, SidebarRailTab, WorkbenchState};
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::actions::mark_all_chats_read;
use super::menus::{OptionsSnapshot, SidebarPopover, bool_switch_row, card, sep, switch_row};

const OPTIONS_POPOVER_WIDTH_PX: f32 = 272.0;

pub(super) fn render_options(
    state: &Entity<WorkbenchState>,
    sidebar: &Entity<AgentSidebar>,
    opts: &OptionsSnapshot,
    adv_open: bool,
    palette: SagePalette,
) -> Div {
    let mut pills = h_flex().gap(px(3.0));
    for (mode, label) in [
        (SidebarGroupBy::Project, "Project"),
        (SidebarGroupBy::Status, "Status"),
        (SidebarGroupBy::None, "None"),
    ] {
        let on = opts.group_by == mode;
        let st = state.clone();
        pills = pills.child(
            div()
                .id(SharedString::from(format!("opt-g-{label}")))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .bg(if on {
                    palette.accent_surface
                } else {
                    palette.fill_soft
                })
                .text_color(if on {
                    palette.accent_text
                } else {
                    palette.text_secondary
                })
                .on_click(move |_, _, cx| {
                    st.update(cx, |s, cx| {
                        s.sidebar_group_by = mode;
                        s.sidebar_rail_tab = SidebarRailTab::Home;
                        cx.notify();
                    });
                })
                .child(label),
        );
    }

    let arch_st = state.clone();
    let adv_sb = sidebar.clone();
    let mut box_el = card(OPTIONS_POPOVER_WIDTH_PX, palette)
        .child(
            h_flex()
                .h(px(32.0))
                .px(px(8.0))
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child("Group By"),
                )
                .child(pills),
        )
        .child(switch_row(
            "opt-arch",
            "Archived Only",
            opts.archived_only,
            palette,
            move |_, _, cx| {
                arch_st.update(cx, |s, cx| {
                    s.sidebar_rail_tab = if s.sidebar_rail_tab == SidebarRailTab::Archived {
                        SidebarRailTab::Home
                    } else {
                        SidebarRailTab::Archived
                    };
                    cx.notify();
                });
            },
        ))
        .child(sep(palette))
        .child(
            h_flex()
                .id("opt-adv-toggle")
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .justify_between()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(palette.row_hover))
                .on_click(move |_, window, cx| {
                    adv_sb.update(cx, |this, cx| {
                        this.set_popover(
                            Some(SidebarPopover::Options {
                                advanced_open: !adv_open,
                            }),
                            window,
                            cx,
                        );
                    });
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child("Advanced"),
                )
                .child(
                    Icon::new(if adv_open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(px(12.0))
                    .text_color(palette.text_muted),
                ),
        );

    if adv_open {
        let rd_st = state.clone();
        let rd_sb = sidebar.clone();
        box_el = box_el
            .child(bool_switch_row(
                "opt-ts",
                "Timestamps",
                opts.show_timestamps,
                state,
                palette,
                |s| &mut s.sidebar_show_timestamps,
            ))
            .child(bool_switch_row(
                "opt-bdg",
                "Status Badges",
                opts.show_badges,
                state,
                palette,
                |s| &mut s.sidebar_show_badges,
            ))
            .child(bool_switch_row(
                "opt-autopin",
                "Auto Pin",
                opts.auto_pin,
                state,
                palette,
                |s| &mut s.sidebar_auto_pin,
            ))
            .child(
                div()
                    .px(px(8.0))
                    .pb(px(4.0))
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child("Automatically pin chats when you send a message"),
            )
            .child(
                div().px(px(6.0)).py(px(2.0)).child(
                    Button::new("opt-mark-read")
                        .ghost()
                        .xsmall()
                        .w_full()
                        .bg(palette.row_hover)
                        .label("Mark All as Read")
                        .on_click(move |_, _, cx| {
                            mark_all_chats_read(&rd_st, cx);
                            rd_sb.update(cx, |this, cx| {
                                this.refresh_chat_statuses(cx);
                                this.close_popover(cx);
                            });
                        }),
                ),
            );
    }

    box_el
}
