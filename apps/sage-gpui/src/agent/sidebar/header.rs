//! Clean `44px` sidebar header (`Inbox` + `Filter/Display` + `Search` + `New chat`)
//! plus crisp section labels and project rows for Inbox project groups and `Projects` tab.

use gpui::{
    App, ClickEvent, Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tooltip::Tooltip;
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
    palette: SagePalette,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .size(px(28.0))
        .rounded(px(7.0))
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .hover(move |s| s.bg(palette.row_hover))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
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
                    .relative()
                    .when(filter_open, |b| b.bg(palette.row_selected))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        let just_closed = std::mem::take(&mut this.dismissed_filter_by_out);
                        if just_closed
                            || matches!(this.open_popover, Some(SidebarPopover::InboxFilter))
                        {
                            this.set_popover(None, window, cx);
                        } else {
                            this.set_popover(Some(SidebarPopover::InboxFilter), window, cx);
                        }
                    }))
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
        let grp: SharedString = format!("sb-proj-grp-{}", project.id).into();

        h_flex()
            .id(SharedString::from(format!("sb-proj-{}", project.id)))
            .group(grp.clone())
            .h(px(32.0))
            .pl(px(10.0))
            .pr(px(4.0))
            .gap(px(4.0))
            .rounded(px(8.0))
            .items_center()
            .hover(move |s| s.bg(palette.row_hover))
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
            .child(
                h_flex()
                    .items_center()
                    .gap(px(1.0))
                    .hidden()
                    .group_hover(grp, |s| s.flex())
                    .child(
                        Button::new(SharedString::from(format!("sb-pmenu-{}", project.id)))
                            .ghost()
                            .xsmall()
                            .compact()
                            .size(px(22.0))
                            .icon(Icon::new(IconName::Ellipsis).size(px(13.0)))
                            .tooltip("Project actions")
                            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                                let pos = (f32::from(ev.position().x), f32::from(ev.position().y));
                                this.set_popover(
                                    Some(SidebarPopover::ProjectActions {
                                        project_id: pid_menu.clone(),
                                        project_name: pname_menu.clone(),
                                        confirm_remove: false,
                                        anchor: pos,
                                    }),
                                    window,
                                    cx,
                                );
                            })),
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
    }
}

pub(super) fn render_undo_archive_banner(
    state: &gpui::Entity<crate::state::WorkbenchState>,
    undo: &crate::state::ArchivedUndo,
    palette: SagePalette,
) -> impl IntoElement {
    let (restore_st, dismiss_st) = (state.clone(), state.clone());
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .mx(px(2.0))
        .mb(px(8.0))
        .mt(px(4.0))
        .pl(px(12.0))
        .pr(px(6.0))
        .py(px(6.0))
        .rounded(px(10.0))
        .bg(palette.row_selected)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_md()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(palette.text_body)
                .child(format!("Archived {}", undo.title)),
        )
        .child(
            Button::new("sidebar-undo-archive")
                .ghost()
                .xsmall()
                .label("Undo")
                .bg(palette.fill_soft)
                .on_click(move |_, _, cx| {
                    restore_st.update(cx, |s, cx| s.restore_last_archived(cx));
                }),
        )
        .child(
            Button::new("sidebar-dismiss-undo")
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Close)
                .tooltip("Dismiss")
                .on_click(move |_, _, cx| {
                    dismiss_st.update(cx, |s, cx| {
                        s.undo_archive = None;
                        cx.notify();
                    });
                }),
        )
}
