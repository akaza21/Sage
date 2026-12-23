use gpui::{
    AnyElement, App, ClickEvent, Context, Div, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, transparent_black,
};
use gpui_component::{scroll::ScrollableElement as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ThreadsPage;
use super::board::Grouping;
use super::filter::ProjectFilter;
use crate::agent::{archive_chat_with_undo, mark_chat_unread_action};
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, PopoverPlacement, anchor_from_button_bounds,
    clamp_popover_rect, popover_surface, render_anchored_popover,
};
use crate::theme::SagePalette;
use crate::ui::{MenuRow, copy_and_toast};

const MENU_W: f32 = 212.0;
const ROW_H: f32 = 30.0;
const MENU_EDGE: f32 = 12.0;
const MAX_PROJECTS_H: f32 = 300.0;

#[derive(Clone, PartialEq)]
pub(super) enum OpenMenu {
    SavedViews,
    Grouping,
    Projects,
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
            Self::Projects => "threads-pop-projects".to_owned(),
            Self::Thread { thread_id, .. } => format!("threads-pop-{thread_id}"),
        }
    }
}

type MenuCommand = Box<dyn Fn(&mut ThreadsPage, &mut Context<ThreadsPage>)>;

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
            self.menu = Some(menu);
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
        let page = self.bounds.get()?;
        let (content, height, anchor) = match menu {
            OpenMenu::SavedViews => {
                return Some(self.render_saved_views(page.size, palette, window, cx));
            }
            OpenMenu::Grouping => {
                let bounds = self.grouping_button.get()?;
                (
                    self.render_grouping_rows(palette, cx),
                    Grouping::EACH.len() as f32 * ROW_H + MENU_EDGE,
                    anchor_from_button_bounds(&self.grouping_button, bounds.center()),
                )
            }
            OpenMenu::Projects => {
                let rows = self.table.projects.len() + 1;
                let height = (rows as f32 * ROW_H).min(MAX_PROJECTS_H) + MENU_EDGE;
                let bounds = self.project_button.get()?;
                (
                    self.render_project_rows(palette, cx),
                    height,
                    anchor_from_button_bounds(&self.project_button, bounds.center()),
                )
            }
            OpenMenu::Thread { thread_id, anchor } => (
                self.render_thread_rows(thread_id, palette, cx)?,
                5.0 * ROW_H + MENU_EDGE,
                *anchor,
            ),
        };
        let viewport = window.viewport_size();
        let placed = clamp_popover_rect(PopoverPlacement {
            anchor,
            width: MENU_W,
            height,
            viewport_w: f32::from(viewport.width),
            viewport_h: f32::from(viewport.height),
            container_origin: (f32::from(page.origin.x), f32::from(page.origin.y)),
            min_left: 8.0,
            prefer_below: true,
            center_horizontally: false,
            gap_above: 4.0,
            gap_below: 4.0,
        });
        let view = cx.weak_entity();
        Some(render_anchored_popover(
            menu.popover_id(),
            div().absolute().left(px(placed.left)).top(px(placed.top)),
            popover_surface(palette)
                .track_focus(&self.menu_focus)
                .w(px(MENU_W))
                .child(content)
                .into_any_element(),
            move |cx: &mut App| {
                view.update(cx, |this, cx| this.close_menu(cx))
                    .unwrap_or(false)
            },
            cx,
        ))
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
                menu_item(row, index, palette, cx, move |this, cx| {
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

    fn render_thread_rows(
        &self,
        thread_id: &str,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let index = self.table.index_of(thread_id)?;
        let thread = &self.table.threads[self.table.items[index].thread()];
        let listed = &thread.row.thread;
        let (project_id, id, title) = (&listed.project_id, &listed.thread_id, &thread.title);
        let row = |name: &str, icon: AssetIcon, label: &'static str| {
            MenuRow::new(format!("threads-menu-{name}"), label).icon(icon)
        };
        let done = if thread.done {
            row("reopen", AssetIcon::Undo2, "Reopen")
        } else {
            row("done", AssetIcon::CircleCheck, "Mark as done")
        };
        let items: [(_, MenuCommand); 5] = [
            (row("open", AssetIcon::ArrowUpRight, "Open in Agent"), {
                let id = id.clone();
                Box::new(move |this, cx| {
                    this.open_item(&id, cx);
                })
            }),
            (done, {
                let id = id.clone();
                Box::new(move |this, cx| this.toggle_done(&id, cx))
            }),
            (row("unread", AssetIcon::MessageSquare, "Mark as unread"), {
                let id = id.clone();
                Box::new(move |this, cx| mark_chat_unread_action(&this.state, &id, cx))
            }),
            (row("copy", AssetIcon::Copy, "Copy title"), {
                let title = title.clone();
                Box::new(move |this, cx| {
                    copy_and_toast(&this.state, title.to_string(), "Title copied.", cx);
                })
            }),
            (row("archive", AssetIcon::Archive, "Archive"), {
                let (project_id, id, title) = (project_id.clone(), id.clone(), title.clone());
                Box::new(move |this, cx| {
                    archive_chat_with_undo(&this.state, &project_id, &id, &title, cx);
                })
            }),
        ];
        let rows = items.into_iter().enumerate();
        let rows = rows.map(|(order, (row, run))| menu_item(row, order, palette, cx, run));
        Some(v_flex().children(rows).into_any_element())
    }
}

fn menu_item(
    row: MenuRow,
    order: usize,
    palette: &SagePalette,
    cx: &Context<ThreadsPage>,
    run: impl Fn(&mut ThreadsPage, &mut Context<ThreadsPage>) + 'static,
) -> Stateful<Div> {
    let accent = palette.accent;
    row.build(palette)
        .tab_index(order as isize)
        .border_1()
        .border_color(transparent_black())
        .focus_visible(move |style| style.border_color(accent))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.close_menu(cx);
            run(this, cx);
        }))
}
