//! Clean `44px` sidebar header (`Inbox` + `Filter/Display` + `Search` + `New chat`)
//! plus crisp section labels and project rows for Inbox project groups and `Projects` tab.

use gpui::{
    App, ClickEvent, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::project::ProjectListItem;
use sage_workbench_store::SidebarEnrichment;

use crate::state::{ActiveOverlay, SidebarRailTab};
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::menus::SidebarPopover;

pub(super) fn section_label(
    id: &'static str,
    title: &'static str,
    count: usize,
    amber: bool,
    collapsed: bool,
    palette: SagePalette,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h(px(24.0))
        .pl(px(8.0))
        .pr(px(8.0))
        .mt(px(8.0))
        .rounded(px(6.0))
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_click(on_toggle)
        .child(
            Icon::new(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .size(px(10.0))
            .text_color(if amber {
                palette.warning
            } else {
                palette.text_dim
            }),
        )
        .when(amber, |row| {
            row.child(div().size(px(6.0)).rounded_full().bg(palette.warning))
        })
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if amber {
                    palette.warning
                } else {
                    palette.text_muted
                })
                .child(title),
        )
        .when(count > 0, |row| {
            row.child(
                div()
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(count.to_string()),
            )
        })
}

fn hdr_icon_btn(
    id: &'static str,
    icon: Icon,
    color: Hsla,
    tip: &'static str,
    _palette: SagePalette,
) -> Button {
    Button::new(id)
        .ghost()
        .compact()
        .p_0()
        .size(px(28.0))
        .rounded(px(7.0))
        .accessibility_label(tip)
        .tooltip(tip)
        .child(icon.text_color(color))
}

impl AgentSidebar {
    /// Clean `44px` aligned sidebar header (`Inbox` + `Filter / Display` + `Search` + `New chat`).
    pub(super) fn render_header(
        &self,
        tab: SidebarRailTab,
        inbox_prefs: (&'static str, &'static str, &'static str, bool),
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let heading = match tab {
            SidebarRailTab::Home => "Inbox",
            SidebarRailTab::Recent => "Recent",
            SidebarRailTab::Projects => "Projects",
            SidebarRailTab::Archived => "Archived",
        };
        let search_st = self.state.clone();
        let new_st = self.state.clone();
        let filter_open = matches!(self.open_popover, Some(SidebarPopover::InboxFilter));
        let filter_active = SidebarEnrichment::is_non_default_inbox_view(
            inbox_prefs.0,
            inbox_prefs.1,
            inbox_prefs.2,
        );

        h_flex()
            .h(px(44.0))
            .flex_shrink_0()
            .pl(px(10.0))
            .pr(px(4.0))
            .items_center()
            .gap(px(2.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_primary)
                    .child(heading),
            )
            .when(tab == SidebarRailTab::Home, |row| {
                row.child(
                    div()
                        .relative()
                        .flex_shrink_0()
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .child(
                            hdr_icon_btn(
                                "sb-inbox-filter-btn",
                                Icon::new(IconName::Settings2).size(px(16.0)),
                                if filter_open || filter_active {
                                    palette.text_primary
                                } else {
                                    palette.text_muted
                                },
                                "Filter & display options",
                                palette,
                            )
                            .when(filter_open, |b| b.bg(palette.row_selected))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let open =
                                    matches!(this.open_popover, Some(SidebarPopover::InboxFilter));
                                let id =
                                    super::menus::sidebar_popover_id(&SidebarPopover::InboxFilter);
                                if crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                                    &id, open, window, cx,
                                ) {
                                    this.set_popover(Some(SidebarPopover::InboxFilter), window, cx);
                                } else {
                                    this.set_popover(None, window, cx);
                                }
                            })),
                        )
                        .when(filter_active, |b| {
                            b.child(
                                div()
                                    .absolute()
                                    .top(px(4.0))
                                    .right(px(4.0))
                                    .size(px(5.5))
                                    .rounded_full()
                                    .bg(palette.accent),
                            )
                        }),
                )
            })
            .child(
                hdr_icon_btn(
                    "sb-search-btn",
                    Icon::new(IconName::Search).size(px(16.0)),
                    palette.text_muted,
                    "Search chats (Ctrl+K)",
                    palette,
                )
                .on_click(move |_, _, cx| {
                    search_st.update(cx, |s, cx| {
                        s.overlay = Some(ActiveOverlay::ChatSearch);
                        cx.notify();
                    });
                }),
            )
            .when(tab == SidebarRailTab::Projects, |row| {
                row.child(
                    hdr_icon_btn(
                        "sb-hdr-add-proj",
                        Icon::new(AssetIcon::FolderPlus).size(px(16.0)),
                        palette.text_muted,
                        "Open project folder",
                        palette,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.open_project_folder(cx))),
                )
            })
            .child(
                hdr_icon_btn(
                    "sb-new-chat-btn",
                    Icon::new(AssetIcon::SquarePen).size(px(16.0)),
                    palette.text_secondary,
                    "New chat (Ctrl+N)",
                    palette,
                )
                .on_click(move |_, _, cx| {
                    new_st.update(cx, |s, cx| s.create_projectless_new_chat(cx));
                }),
            )
    }

    pub(super) fn render_project_row(
        &self,
        project: &ProjectListItem,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let open = self.expanded_projects.contains(&project.id);
        let badge = !open
            && project.rail_chats.iter().any(|c| {
                self.rail_statuses.get(&c.id).is_some_and(|v| v.live) || self.is_unread(c, None)
            });
        let pid_toggle = project.id.clone();
        let pid_menu = project.id.clone();
        let pname_menu = project.name.clone();
        let pid_new = project.id.clone();
        let pid_hover = project.id.clone();
        let is_hovered = self.hovered_project_id.as_deref() == Some(project.id.as_str());
        let menu_open = matches!(
            &self.open_popover,
            Some(SidebarPopover::ProjectActions { project_id, .. }) if project_id == &project.id
        );
        let more_pressed = self.more_press_project_id.as_deref() == Some(project.id.as_str());
        let show_actions = is_hovered || menu_open || more_pressed;
        let proj_bounds = crate::popover::BoundsCell::default();
        let press_pid = project.id.clone();

        h_flex()
            .id(SharedString::from(format!("sb-proj-{}", project.id)))
            .h(px(32.0))
            .pl(px(10.0))
            .pr(px(4.0))
            .gap(px(4.0))
            .rounded(px(8.0))
            .items_center()
            .hover(move |s| s.bg(palette.row_hover))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let changed = if *hovered {
                    if this.hovered_project_id.as_deref() != Some(pid_hover.as_str()) {
                        this.hovered_project_id = Some(pid_hover.clone());
                        true
                    } else {
                        false
                    }
                } else if this.hovered_project_id.as_deref() == Some(pid_hover.as_str()) {
                    this.hovered_project_id = None;
                    true
                } else {
                    false
                };
                if changed {
                    cx.notify();
                }
            }))
            .child(
                h_flex()
                    .id(SharedString::from(format!("sb-ptog-{}", project.id)))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(px(8.0))
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded_projects.remove(&pid_toggle) {
                            this.expanded_projects.insert(pid_toggle.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        Icon::new(if open {
                            AssetIcon::FolderOpen
                        } else {
                            AssetIcon::Folder
                        })
                        .size(px(15.0))
                        .text_color(palette.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .text_color(if open {
                                palette.text_primary
                            } else {
                                palette.text_secondary
                            })
                            .child(project.name.clone()),
                    ),
            )
            .when(badge, |d| {
                d.child(
                    div()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(palette.accent)
                        .mr(px(2.0)),
                )
            })
            .when(show_actions, |d| {
                d.child(
                    h_flex()
                        .items_center()
                        .gap(px(1.0))
                        .flex_shrink_0()
                        .child(
                            div()
                                .relative()
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.more_press_project_id = Some(press_pid.clone());
                                        this.hovered_project_id = Some(press_pid.clone());
                                    }),
                                )
                                .child(crate::popover::bounds_tracker(proj_bounds.clone()))
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "sb-pmenu-{}",
                                        project.id
                                    )))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .size(px(22.0))
                                    .icon(Icon::new(IconName::Ellipsis).size(px(13.0)))
                                    .tooltip("Project actions")
                                    .on_click(cx.listener(
                                        move |this, ev: &ClickEvent, window, cx| {
                                            cx.stop_propagation();
                                            this.toggle_project_actions_menu(
                                                pid_menu.clone(),
                                                pname_menu.clone(),
                                                &proj_bounds,
                                                ev.position(),
                                                window,
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("sb-pnew-{}", project.id)))
                                .ghost()
                                .xsmall()
                                .compact()
                                .size(px(22.0))
                                .icon(Icon::new(IconName::Plus).size(px(13.0)))
                                .tooltip("New chat in project")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.new_chat_in_project(Some(pid_new.clone()), cx);
                                })),
                        ),
                )
            })
    }
}
