use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{scroll::ScrollableElement as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::page_menu::{PageMenu, menu_item};
use super::super::thread_menu::{MENU_EDGE, MENU_ROW_H, MENU_W, THREAD_MENU_SIZE, thread_menu};
use super::ThreadsPage;
use super::board::Grouping;
use super::filter::{HostFilter, ProjectFilter};
use super::layout::{Layout, render_menu_button};
use super::order::ThreadOrder;
use crate::popover::bounds_tracker;
use crate::surface::host_popover::host_icon_for;

pub(super) fn render_host_filter_button(
    page: &ThreadsPage,
    layout: Layout,
    palette: SagePalette,
    cx: &Context<ThreadsPage>,
) -> impl gpui::IntoElement + use<> {
    let name = page.table.host_filter_name(&page.host);
    let label = format!("Host: {name}");
    let icon = match page.host {
        HostFilter::All => AssetIcon::Network,
        HostFilter::Host(ref h) => host_icon_for(h),
    };
    render_menu_button("threads-host", icon, name, layout, palette)
        .when(page.host != HostFilter::All, |button| {
            button.text_color(palette.text_primary)
        })
        .aria_label(label)
        .on_click(cx.listener(|this, _, window, cx| {
            this.toggle_menu(OpenMenu::Hosts, window, cx);
        }))
        .child(bounds_tracker(page.host_button.clone()))
}
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, anchor_from_button_bounds, popover_surface,
};
use crate::theme::SagePalette;
use crate::ui::{MenuRow, menu_separator};

const MAX_PROJECTS_H: f32 = 300.0;
pub(super) const MARK_ALL_DONE: &str = "Mark all as done";

#[derive(Clone, PartialEq)]
pub(super) enum OpenMenu {
    SavedViews,
    Grouping,
    Order,
    Projects,
    Hosts,
    Thread {
        thread_id: String,
        anchor: PopoverAnchor,
    },
}

impl OpenMenu {
    pub(super) fn popover_id(&self) -> String {
        match self {
            Self::SavedViews => "threads-pop-saved-views".to_owned(),
            Self::Grouping => "threads-pop-grouping".to_owned(),
            Self::Order => "threads-pop-order".to_owned(),
            Self::Projects => "threads-pop-projects".to_owned(),
            Self::Hosts => "threads-pop-hosts".to_owned(),
            Self::Thread { thread_id, .. } => format!("threads-pop-{thread_id}"),
        }
    }
}

impl ThreadsPage {
    pub(super) fn toggle_menu(
        &mut self,
        menu: OpenMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = menu.popover_id();
        let was_open = self
            .menu
            .as_ref()
            .is_some_and(|open| open.popover_id() == id);
        if PopoverDismissRegistry::should_open_on_toggle(&id, was_open, window, cx) {
            if let OpenMenu::Thread { thread_id, .. } = &menu {
                self.selected = Some(thread_id.clone());
            }
            self.menu = Some(menu);
            self.focus_list = false;
            window.prevent_default();
            window.focus(&self.menu_focus, cx);
            cx.notify();
        } else {
            self.close_menu(cx);
        }
    }

    pub(super) fn toggle_thread_menu(
        &mut self,
        thread_id: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = OpenMenu::Thread {
            thread_id: thread_id.to_owned(),
            anchor: anchor_from_button_bounds(&BoundsCell::default(), event.position()),
        };
        self.toggle_menu(menu, window, cx);
    }

    pub(super) fn close_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(menu) = self.menu.take() else {
            return false;
        };
        PopoverDismissRegistry::unregister(&menu.popover_id(), cx);
        self.focus_list = true;
        cx.notify();
        true
    }

    pub(super) fn render_menu(
        &self,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let (content, height, anchor) = match menu {
            OpenMenu::SavedViews => {
                return Some(self.render_saved_views(self.bounds.get()?.size, palette, window, cx));
            }
            OpenMenu::Grouping => {
                let bounds = self.grouping_button.get()?;
                (
                    popover_surface(palette)
                        .w(px(MENU_W))
                        .child(self.render_grouping_rows(palette, cx)),
                    Grouping::EACH.len() as f32 * MENU_ROW_H + MENU_EDGE,
                    anchor_from_button_bounds(&self.grouping_button, bounds.center()),
                )
            }
            OpenMenu::Order => {
                let bounds = self.order_button.get()?;
                (
                    popover_surface(palette)
                        .w(px(MENU_W))
                        .child(self.render_order_rows(palette, cx)),
                    (ThreadOrder::EACH.len() + 2) as f32 * MENU_ROW_H + MENU_EDGE + 6.0,
                    anchor_from_button_bounds(&self.order_button, bounds.center()),
                )
            }
            OpenMenu::Projects => {
                let rows = self.table.projects.len() + 1;
                let bounds = self.project_button.get()?;
                (
                    popover_surface(palette)
                        .w(px(MENU_W))
                        .child(self.render_project_rows(palette, cx)),
                    (rows as f32 * MENU_ROW_H).min(MAX_PROJECTS_H) + MENU_EDGE,
                    anchor_from_button_bounds(&self.project_button, bounds.center()),
                )
            }
            OpenMenu::Hosts => {
                let rows = self.table.hosts.len() + 1;
                let bounds = self.host_button.get()?;
                (
                    popover_surface(palette)
                        .w(px(MENU_W))
                        .child(self.render_host_rows(palette, cx)),
                    (rows as f32 * MENU_ROW_H).min(MAX_PROJECTS_H) + MENU_EDGE,
                    anchor_from_button_bounds(&self.host_button, bounds.center()),
                )
            }
            OpenMenu::Thread { thread_id, anchor } => {
                let index = self.table.index_of(thread_id)?;
                let thread = &self.table.threads[self.table.items[index].thread()];
                let thread = &thread.row.thread;
                let mark_all = self.finished_threads(self.state.read(cx)).next().map(|_| {
                    let row = MenuRow::new("threads-menu-all-done", MARK_ALL_DONE)
                        .icon(AssetIcon::CircleCheck);
                    menu_item(row, 9, palette, cx, |this: &mut Self, cx| {
                        this.close_menu(cx);
                        this.mark_all_done(cx);
                    })
                });
                let height = THREAD_MENU_SIZE.1 + mark_all.iter().len() as f32 * MENU_ROW_H;
                (
                    thread_menu(
                        thread,
                        &self.state,
                        &self.menu_focus,
                        Self::close_menu,
                        mark_all,
                        palette,
                        cx,
                    ),
                    height,
                    *anchor,
                )
            }
        };
        PageMenu {
            id: menu.popover_id(),
            anchor,
            width: MENU_W,
            height,
            page: &self.bounds,
            focus: &self.menu_focus,
            close: Self::close_menu,
        }
        .render(content, window, cx)
    }

    fn render_grouping_rows(&self, palette: &SagePalette, cx: &Context<Self>) -> AnyElement {
        let rows = Grouping::EACH.into_iter().enumerate();
        let rows = rows.map(|(index, grouping)| {
            let label = grouping.label();
            let row = MenuRow::new(format!("threads-grouping-{label}"), label)
                .checked(grouping == self.board.grouping);
            menu_item(row, index, palette, cx, move |this, cx| {
                this.set_grouping(grouping, cx);
            })
        });
        v_flex().children(rows).into_any_element()
    }

    fn render_order_rows(&self, palette: &SagePalette, cx: &Context<Self>) -> AnyElement {
        let orders = ThreadOrder::EACH.into_iter().enumerate();
        let orders = orders.map(|(index, order)| {
            let row = MenuRow::new(format!("threads-order-{}", order.key()), order.label())
                .checked(order == self.order);
            menu_item(row, index, palette, cx, move |this: &mut Self, cx| {
                this.close_menu(cx);
                this.set_order(order, cx);
            })
        });
        let only_linked = self.has_pull_request;
        let group_host = self.list_group_by_host;
        let linked =
            MenuRow::new("threads-has-pull-request", "Has pull request").checked(only_linked);
        let by_host = MenuRow::new("threads-group-by-host", "Group by host").checked(group_host);
        v_flex()
            .children(orders)
            .child(menu_separator(palette))
            .child(menu_item(
                by_host,
                ThreadOrder::EACH.len(),
                palette,
                cx,
                move |this: &mut Self, cx| {
                    this.close_menu(cx);
                    this.set_list_group_by_host(!group_host, cx);
                },
            ))
            .child(menu_item(
                linked,
                ThreadOrder::EACH.len() + 1,
                palette,
                cx,
                move |this: &mut Self, cx| {
                    this.close_menu(cx);
                    this.set_has_pull_request(!only_linked, cx);
                },
            ))
            .into_any_element()
    }

    fn render_project_rows(&self, palette: &SagePalette, cx: &Context<Self>) -> AnyElement {
        let all = (ProjectFilter::All, SharedString::from("All projects"));
        let rows = std::iter::once(&all)
            .chain(&self.table.projects)
            .enumerate()
            .map(|(index, (project, name))| {
                let id = match project {
                    ProjectFilter::Project(id) => format!("threads-project-{id}"),
                    ProjectFilter::All => "threads-project-all".to_owned(),
                    ProjectFilter::NoProject => "threads-project-none".to_owned(),
                };
                let checked = *project == self.project;
                let project = project.clone();
                let row = MenuRow::new(id, name.clone()).checked(checked);
                menu_item(row, index, palette, cx, move |this: &mut Self, cx| {
                    this.close_menu(cx);
                    this.set_project(project.clone(), cx);
                })
            })
            .collect::<Vec<_>>();
        v_flex()
            .id("threads-project-rows")
            .max_h(px(MAX_PROJECTS_H))
            .overflow_y_scrollbar()
            .children(rows)
            .into_any_element()
    }

    fn render_host_rows(&self, palette: &SagePalette, cx: &Context<Self>) -> AnyElement {
        let all_row =
            MenuRow::new("threads-host-all", "All hosts").checked(self.host == HostFilter::All);
        let mut items = vec![menu_item(all_row, 0, palette, cx, |this: &mut Self, cx| {
            this.close_menu(cx);
            this.set_host(HostFilter::All, cx);
        })];
        for (idx, (host_id, name, connected)) in self.table.hosts.iter().enumerate() {
            let filter = HostFilter::Host(*host_id);
            let label = if *connected {
                name.to_string()
            } else {
                format!("{name} (offline · cached)")
            };
            let row = MenuRow::new(format!("threads-host-{host_id}"), label)
                .icon(host_icon_for(host_id))
                .checked(self.host == filter);
            items.push(menu_item(
                row,
                idx + 1,
                palette,
                cx,
                move |this: &mut Self, cx| {
                    this.close_menu(cx);
                    this.set_host(filter, cx);
                },
            ));
        }
        v_flex()
            .id("threads-host-rows")
            .max_h(px(MAX_PROJECTS_H))
            .overflow_y_scrollbar()
            .children(items)
            .into_any_element()
    }
}
