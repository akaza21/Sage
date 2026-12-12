//! Sidebar top actions (`+ New chat`, `Search`), uppercase section headings
//! (`PROJECTS` with `SlidersHorizontal` + `Plus`, `CHATS`), and clean project rows.

use gpui::{
    App, ClickEvent, Context, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::project::ProjectListItem;

use crate::state::{ActiveOverlay, SidebarRailTab};
use crate::theme::SagePalette;

use super::AgentSidebar;
use super::menus::SidebarPopover;

pub(super) fn section_label(title: &'static str, palette: SagePalette) -> Div {
    div()
        .h(px(26.0))
        .pl(px(10.0))
        .pr(px(4.0))
        .mt(px(10.0))
        .flex()
        .items_center()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_muted)
        .child(title.to_ascii_uppercase())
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
        .pr(px(2.0))
        .mt(px(10.0))
        .items_center()
        .gap(px(2.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_muted)
                .child(title.to_ascii_uppercase()),
        )
        .child(
            Button::new(plus_id)
                .ghost()
                .xsmall()
                .compact()
                .size(px(24.0))
                .rounded(px(6.0))
                .icon(Icon::new(IconName::Plus).size(px(14.0)))
                .text_color(palette.text_muted)
                .tooltip(tooltip)
                .on_click(on_plus),
        )
}

impl AgentSidebar {
    fn render_options_trigger(
        &self,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let opts_open = matches!(self.open_popover, Some(SidebarPopover::Options { .. }));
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
                Button::new("sb-opt-btn")
                    .ghost()
                    .xsmall()
                    .compact()
                    .size(px(24.0))
                    .rounded(px(6.0))
                    .icon(Icon::new(AssetIcon::SlidersHorizontal).size(px(14.0)))
                    .text_color(if opts_open {
                        palette.text_primary
                    } else {
                        palette.text_muted
                    })
                    .selected(opts_open)
                    .tooltip("Sidebar options")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.suppress_options_click {
                            this.suppress_options_click = false;
                            return;
                        }
                        let next = (!opts_open).then_some(SidebarPopover::Options {
                            advanced_open: false,
                        });
                        this.set_popover(next, window, cx);
                    })),
            )
    }

    /// Renders top actions (`+ New chat` card button + `Search` row) matching `ref_01_agent_home.png`.
    pub(super) fn render_header(
        &self,
        tab: SidebarRailTab,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if tab == SidebarRailTab::Archived {
            return v_flex()
                .flex_shrink_0()
                .pt(px(4.0))
                .pb(px(6.0))
                .px(px(6.0))
                .child(
                    h_flex()
                        .h(px(28.0))
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_primary)
                                .child("Archived chats"),
                        )
                        .child(self.render_options_trigger(palette, cx)),
                );
        }

        let search_st = self.state.clone();
        v_flex()
            .flex_shrink_0()
            .gap(px(2.0))
            .pt(px(2.0))
            .pb(px(4.0))
            .child(
                h_flex()
                    .id("sb-new-chat-btn")
                    .h(px(32.0))
                    .px(px(8.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(8.0))
                    .bg(palette.row_hover)
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.fill_soft))
                    .on_click(cx.listener(|this, _, _, cx| this.new_chat_in_project(None, cx)))
                    .child(
                        div()
                            .size(px(20.0))
                            .rounded(px(6.0))
                            .bg(palette.fill_soft)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Plus)
                                    .size(px(13.0))
                                    .text_color(palette.text_primary),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child("New chat"),
                    ),
            )
            .child(
                h_flex()
                    .id("sb-search-btn")
                    .h(px(32.0))
                    .px(px(8.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(palette.row_hover))
                    .on_click(move |_, _, cx| {
                        search_st.update(cx, |s, cx| {
                            s.overlay = Some(ActiveOverlay::ChatSearch);
                            cx.notify();
                        });
                    })
                    .child(
                        div()
                            .w(px(20.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::Search)
                                    .size(px(15.0))
                                    .text_color(palette.text_muted),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(palette.text_secondary)
                            .child("Search"),
                    ),
            )
    }

    /// Renders an uppercase section heading with `SlidersHorizontal` (Sidebar options) + `Plus`.
    pub(super) fn render_section_with_options(
        &self,
        title: &'static str,
        plus_id: &'static str,
        plus_tip: &'static str,
        palette: SagePalette,
        on_plus: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .h(px(26.0))
            .pl(px(10.0))
            .pr(px(2.0))
            .mt(px(10.0))
            .items_center()
            .gap(px(2.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .child(title.to_ascii_uppercase()),
            )
            .child(self.render_options_trigger(palette, cx))
            .child(
                Button::new(plus_id)
                    .ghost()
                    .xsmall()
                    .compact()
                    .size(px(24.0))
                    .rounded(px(6.0))
                    .icon(Icon::new(IconName::Plus).size(px(14.0)))
                    .text_color(palette.text_muted)
                    .tooltip(plus_tip)
                    .on_click(on_plus),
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
                    .invisible()
                    .group_hover(grp, |s| s.visible())
                    .child(
                        Button::new(SharedString::from(format!("sb-pmenu-{}", project.id)))
                            .ghost()
                            .xsmall()
                            .compact()
                            .size(px(22.0))
                            .icon(Icon::new(IconName::Ellipsis).size(px(13.0)))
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
