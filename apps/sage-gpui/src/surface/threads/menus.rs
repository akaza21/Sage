use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window, px,
};
use gpui_component::{scroll::ScrollableElement as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::super::menu_item::menu_item;
use super::super::page_menu::{PageMenu, menu_id};
use super::super::row_list::ListPage as _;
use super::super::thread_menu::{MENU_W, thread_menu};
use super::ThreadsPage;
use super::board::Grouping;
use super::filter::{HostFilter, ProjectFilter};
use super::order::{EACH_ORDER, order_label};
use crate::popover::{anchor_from_button_bounds, popover_surface};
use crate::theme::SagePalette;
use crate::ui::{ComputerStatus, MenuRow, host_icon_for, menu_separator, menu_width};

const MAX_PROJECTS_H: f32 = 300.0;
pub(super) const MARK_ALL_DONE: &str = "Mark all as done";

pub(super) const SAVED_VIEWS: &str = "saved-views";
pub(super) const GROUPING: &str = "grouping";
pub(super) const ORDER: &str = "order";
pub(super) const PROJECTS: &str = "projects";
pub(super) const HOSTS: &str = "hosts";

impl ThreadsPage {
    pub(super) fn render_open_menu(
        &self,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.list.menu.as_ref()?;
        let (rows, button) = match menu.key.as_str() {
            SAVED_VIEWS => {
                return Some(self.render_saved_views(self.bounds.get()?.size, palette, window, cx));
            }
            GROUPING => (
                self.render_grouping_rows(palette, cx),
                &self.grouping_button,
            ),
            ORDER => (self.render_order_rows(palette, cx), &self.order_button),
            PROJECTS => (self.render_project_rows(palette, cx), &self.project_button),
            HOSTS => (self.render_host_rows(palette, cx), &self.host_button),
            _ => return self.render_thread_menu(palette, window, cx),
        };
        let menu = PageMenu {
            id: menu_id(&menu.key),
            anchor: anchor_from_button_bounds(button, button.get()?.center()),
            width: menu_width(MENU_W),
            focus: &self.list.menu_focus,
            close: Self::close_menu,
        };
        let content = popover_surface(palette)
            .w(px(menu_width(MENU_W)))
            .child(rows);
        Some(menu.render(content, window, cx))
    }

    fn render_thread_menu(
        &self,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.render_menu(
            menu_width(MENU_W),
            |thread_id, _, cx| {
                let index = self.list.index_of(thread_id)?;
                let thread = &self.table.threads[self.table.items[index].thread()];
                let mark_all = self.finished_threads(self.state.read(cx)).next().map(|_| {
                    let row = MenuRow::new("threads-menu-all-done", MARK_ALL_DONE)
                        .icon(AssetIcon::CircleCheck);
                    menu_item(row, 9, palette, cx, Self::mark_all_done)
                });
                Some(thread_menu(
                    &thread.row.thread,
                    &self.state,
                    &self.list.menu_focus,
                    Self::close_menu,
                    mark_all,
                    palette,
                    cx,
                ))
            },
            window,
            cx,
        )
    }

    fn render_grouping_rows(&self, palette: &SagePalette, cx: &Context<Self>) -> AnyElement {
        let rows = [Grouping::Status, Grouping::Project, Grouping::Host]
            .into_iter()
            .enumerate();
        let rows = rows.map(|(index, grouping)| {
            let label = grouping.as_str();
            let row = MenuRow::new(format!("threads-grouping-{label}"), label)
                .checked(grouping == self.board.grouping);
            menu_item(row, index, palette, cx, move |this: &mut Self, cx| {
                this.set_grouping(grouping, cx);
            })
        });
        v_flex().children(rows).into_any_element()
    }

    fn render_order_rows(&self, palette: &SagePalette, cx: &Context<Self>) -> AnyElement {
        let orders = EACH_ORDER.into_iter().enumerate();
        let orders = orders.map(|(index, order)| {
            let row = MenuRow::new(format!("threads-order-{order:?}"), order_label(order))
                .checked(order == self.order);
            menu_item(row, index, palette, cx, move |this: &mut Self, cx| {
                this.set_order(order, cx);
            })
        });
        let only_linked = self.has_pull_request;
        let group_host = self.list_group_by_host;
        let by_host =
            MenuRow::new("threads-group-by-host", "Group by computer").checked(group_host);
        let linked =
            MenuRow::new("threads-has-pull-request", "Has pull request").checked(only_linked);
        v_flex()
            .children(orders)
            .child(menu_separator(palette))
            .child(menu_item(
                by_host,
                EACH_ORDER.len(),
                palette,
                cx,
                move |this: &mut Self, cx| {
                    this.set_list_group_by_host(!group_host, cx);
                },
            ))
            .child(menu_item(
                linked,
                EACH_ORDER.len() + 1,
                palette,
                cx,
                move |this: &mut Self, cx| {
                    this.set_has_pull_request(!only_linked, cx);
                },
            ))
            .into_any_element()
    }

    fn render_project_rows(&self, palette: &SagePalette, cx: &Context<Self>) -> AnyElement {
        let all = (ProjectFilter::All, SharedString::from("All projects"));
        let rows = std::iter::once(&all)
            .chain(&self.table.projects)
            .enumerate();
        let rows = rows.map(|(index, (project, name))| {
            let id = match project {
                ProjectFilter::Project(id) => format!("threads-project-{id}"),
                ProjectFilter::All => "threads-project-all".to_owned(),
                ProjectFilter::NoProject => "threads-project-none".to_owned(),
            };
            let checked = *project == self.project;
            let project = project.clone();
            let row = MenuRow::new(id, name.clone()).checked(checked);
            menu_item(row, index, palette, cx, move |this: &mut Self, cx| {
                this.set_project(project.clone(), cx);
            })
        });
        v_flex()
            .id("threads-project-rows")
            .max_h(px(MAX_PROJECTS_H))
            .overflow_y_scrollbar()
            .children(rows)
            .into_any_element()
    }

    fn render_host_rows(&self, palette: &SagePalette, cx: &Context<Self>) -> AnyElement {
        let all_row =
            MenuRow::new("threads-host-all", "All computers").checked(self.host == HostFilter::All);
        let mut items = vec![menu_item(all_row, 0, palette, cx, |this: &mut Self, cx| {
            this.set_host(HostFilter::All, cx);
        })];
        for (idx, (host_id, name, connected)) in self.table.hosts.iter().enumerate() {
            let filter = HostFilter::Host(*host_id);
            let label = if *connected {
                name.to_string()
            } else {
                let status = ComputerStatus::of_host(self.state.read(cx), host_id, palette);
                format!("{name} ({} · cached)", status.words)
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
