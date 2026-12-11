//! Sidebar header toolbar, section headings, and collapsible project rows.

use gpui::{
    App, ClickEvent, Context, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Selectable as _, Sizable as _, h_flex};
use sage_domain::project::ProjectListItem;

use crate::state::{ActiveOverlay, SidebarRailTab};
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::menus::SidebarPopover;

fn hdr_btn(
    id: &'static str,
    icon: IconName,
    tip: &'static str,
    active: bool,
    palette: SagePalette,
) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .compact()
        .w(px(28.0))
        .h(px(28.0))
        .rounded(px(7.0))
        .icon(icon)
        .selected(active)
        .tooltip(tip)
        .when(active, |b| {
            b.bg(palette.fill_soft).text_color(palette.text_primary)
        })
}

pub(super) fn section_label(title: &'static str, palette: SagePalette) -> Div {
    div()
        .h(px(26.0))
        .pl(px(10.0))
        .pr(px(4.0))
        .mt(px(8.0))
        .flex()
        .items_center()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.text_muted)
        .child(title)
}

pub(super) fn section_hdr(
    title: &'static str,
    plus_id: &'static str,
    tooltip: &'static str,
    palette: SagePalette,
    on_plus: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    h_flex()
        .h(px(26.0))
        .pl(px(10.0))
        .pr(px(4.0))
        .mt(px(8.0))
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_muted)
                .child(title),
        )
        .child(
            Button::new(plus_id)
                .ghost()
                .xsmall()
                .compact()
                .icon(IconName::Plus)
                .tooltip(tooltip)
                .on_click(on_plus),
        )
}

impl AgentSidebar {
    pub(super) fn render_header(
        &self,
        tab: SidebarRailTab,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let title = match tab {
            SidebarRailTab::Home => "Home",
            SidebarRailTab::Recent => "Recent",
            SidebarRailTab::Projects => "Projects",
            SidebarRailTab::Archived => "Archived chats",
        };
        let opts_open = matches!(self.open_popover, Some(SidebarPopover::Options { .. }));
        let search_st = self.state.clone();

        h_flex()
            .h(px(36.0))
            .flex_shrink_0()
            .items_center()
            .gap(px(2.0))
            .pl(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_primary)
                    .child(title),
            )
            .child(
                div()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| {
                            if this.suppress_options_press {
                                this.suppress_options_press = false;
                                this.suppress_options_click = true;
                            } else {
                                this.suppress_options_click = false;
                            }
                        }),
                    )
                    .child(
                        hdr_btn(
                            "sb-opt-btn",
                            IconName::Settings2,
                            "Sidebar options",
                            opts_open,
                            palette,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                if this.suppress_options_click {
                                    this.suppress_options_click = false;
                                    return;
                                }
                                let next = if opts_open {
                                    None
                                } else {
                                    Some(SidebarPopover::Options {
                                        advanced_open: false,
                                    })
                                };
                                this.set_popover(next, window, cx);
                            },
                        )),
                    ),
            )
            .child(
                hdr_btn(
                    "sb-search-btn",
                    IconName::Search,
                    "Search chats (Ctrl+K)",
                    false,
                    palette,
                )
                .on_click(move |_, _, cx| {
                    search_st.update(cx, |s, cx| {
                        s.overlay = Some(ActiveOverlay::ChatSearch);
                        cx.notify();
                    });
                }),
            )
            .child(
                hdr_btn(
                    "sb-new-chat-btn",
                    IconName::Plus,
                    "New chat (Ctrl+N)",
                    false,
                    palette,
                )
                .on_click(cx.listener(|this, _, _, cx| this.new_chat_in_project(None, cx))),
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

        h_flex()
            .id(SharedString::from(format!("sb-proj-{}", project.id)))
            .h(px(30.0))
            .pl(px(10.0))
            .pr(px(4.0))
            .gap(px(4.0))
            .rounded(px(7.0))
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
                            IconName::FolderOpen
                        } else {
                            IconName::Folder
                        })
                        .size(px(14.0))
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
                Button::new(SharedString::from(format!("sb-pmenu-{}", project.id)))
                    .ghost()
                    .xsmall()
                    .compact()
                    .icon(IconName::Ellipsis)
                    .tooltip("Project actions")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_popover(
                            Some(SidebarPopover::ProjectActions {
                                project_id: pid_menu.clone(),
                                project_name: pname_menu.clone(),
                                confirm_remove: false,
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
                    .icon(IconName::Plus)
                    .tooltip("New chat in project")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.new_chat_in_project(Some(pid_new.clone()), cx);
                    })),
            )
    }
}
