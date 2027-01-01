use std::collections::HashMap;

use gpui::{
    AnyElement, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::HostId;

use super::host_filter::{HostChoice, HostFilter, HostFiltered};
use super::menu_item::menu_item;
use super::page::{page_column, page_error, page_frame, page_note, row_text, threads_error};
use super::page_keyboard::keep_keyboard;
use super::row_list::{ListPage, RowList};
use super::threads::Inputs;
use super::threads::filter::ThreadFilter;
use sage_gpui_chat::agent::{create_chat_in_project, remove_project_with_cleanup};
use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::state::{SurfacePage, WorkbenchState, prompt_open_project_folder};
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::{
    MenuRow, action_button, confirm_buttons, menu_caption, menu_separator, menu_width, project_mark,
};

const ROW_PX: f32 = 77.0;
const MENU_WIDTH: f32 = 232.0;
const COUNTED: [ThreadFilter; 3] = [
    ThreadFilter::All,
    ThreadFilter::Inbox,
    ThreadFilter::Running,
];

pub(super) struct ShowThreads(pub(super) String);

pub(super) struct ProjectsPage {
    state: Entity<WorkbenchState>,
    projects: Vec<Project>,
    drawn_from: Option<(Inputs, u64)>,
    host: HostChoice,
    list: RowList,
    _state_sub: Subscription,
}

struct Project {
    host_id: HostId,
    computer: Option<String>,
    id: String,
    name: SharedString,
    counts: [usize; COUNTED.len()],
}

impl EventEmitter<ShowThreads> for ProjectsPage {}

impl ProjectsPage {
    pub(super) fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        let _state_sub = cx.observe(&state, |this, _, cx| this.sync(cx));
        let mut page = Self {
            state,
            projects: Vec::new(),
            drawn_from: None,
            host: HostChoice::default(),
            list: RowList::new(cx),
            _state_sub,
        };
        page.sync(cx);
        page
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if !self.track_showing(cx).0 {
            return;
        }
        self.state
            .update(cx, |state, cx| state.ensure_thread_list(cx));
        let state = self.state.read(cx);
        let current = self.drawn_from.as_ref().is_some_and(|(inputs, revision)| {
            *revision == state.rail_revision && inputs.still_match(state)
        });
        if current {
            return;
        }
        self.drawn_from = Some((Inputs::capture(state), state.rail_revision));
        let mut counts: HashMap<&str, [usize; COUNTED.len()]> = HashMap::new();
        for row in state.thread_list().rows() {
            let status = state.listed_thread_status(row);
            let counts = counts.entry(&row.thread.project_id).or_default();
            for (count, filter) in counts.iter_mut().zip(COUNTED) {
                *count += usize::from(filter.shows(status));
            }
        }
        let has_computers = !state.hosts.records.is_empty();
        let hosts = state.all_known_hosts().into_iter();
        self.projects = hosts
            .filter(|host_id| self.host.shown.shows(*host_id))
            .flat_map(|host_id| {
                let each = state.listed_projects_on(host_id);
                each.map(move |project| (host_id, project))
            })
            .map(|(host_id, project)| Project {
                host_id,
                computer: has_computers.then(|| state.host_display_name(&host_id)),
                counts: counts.get(&*project.id).copied().unwrap_or_default(),
                id: project.id.clone(),
                name: project.name.clone().into(),
            })
            .collect();
        let keys: Vec<_> = self.projects.iter().map(|p| p.id.clone()).collect();
        self.set_rows(keys.into_iter().map(|key| (Some(key), ROW_PX)), cx);
    }

    fn render_project_menu(
        &self,
        id: &str,
        confirming: bool,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let project = self.projects.iter().find(|project| project.id == id)?;
        let palette = &self.state.read(cx).palette();
        let menu = popover_surface(palette)
            .w(px(menu_width(MENU_WIDTH)))
            .gap(px(2.0));
        let name = project.name.clone();
        if confirming {
            let question = format!("Delete {name} and its chats? Files stay.");
            let (cancel, remove, id) = (cx.weak_entity(), cx.weak_entity(), id.to_owned());
            let buttons = confirm_buttons(
                "proj-rm",
                "Remove project",
                *palette,
                None,
                move |_, cx| {
                    let _ = cancel.update(cx, Self::close_menu);
                },
                move |_, cx| {
                    let _ = remove.update(cx, |this, cx| {
                        remove_project_with_cleanup(&this.state, &id, &name, cx);
                        this.close_menu(cx);
                    });
                },
            );
            return Some(
                menu.child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .text_size(ui_px(12.0))
                        .text_color(palette.text_body)
                        .child(question),
                )
                .child(buttons.px(px(6.0)).pb(px(4.0))),
            );
        }
        let new_chat = MenuRow::new("pa-new", "New chat in project").icon(IconName::Plus);
        let open = MenuRow::new("pa-open", "Open project").icon(IconName::FolderOpen);
        let remove = MenuRow::new("pa-rm", "Remove project…")
            .icon(AssetIcon::Trash)
            .color(palette.danger);
        let [new_in, opened] = [(); 2].map(|()| id.to_owned());
        Some(
            menu.child(menu_caption(name, palette))
                .child(menu_item(
                    new_chat,
                    0,
                    palette,
                    cx,
                    move |this: &mut Self, cx| {
                        this.create_chat_in(&new_in, cx);
                    },
                ))
                .child(menu_item(
                    open,
                    1,
                    palette,
                    cx,
                    move |this: &mut Self, cx| {
                        this.open_project(&opened, cx);
                    },
                ))
                .child(menu_separator(palette))
                .child(
                    remove.build_focusable(2, palette).on_click(
                        cx.listener(|this, _, window, cx| this.confirm_in_menu(window, cx)),
                    ),
                ),
        )
    }

    fn create_chat_in(&self, id: &str, cx: &mut Context<Self>) {
        self.go_to_computer_of(id, cx);
        create_chat_in_project(&self.state, Some(id.to_owned()), cx);
    }

    fn go_to_computer_of(&self, id: &str, cx: &mut Context<Self>) {
        let project = self.projects.iter().find(|project| project.id == id);
        let Some(host_id) = project.map(|project| project.host_id) else {
            return;
        };
        self.state.update(cx, |state, cx| {
            if state.active_host_id() != host_id {
                state.switch_host(host_id, cx);
            }
        });
    }

    fn open_project(&self, id: &str, cx: &mut Context<Self>) {
        self.go_to_computer_of(id, cx);
        self.state.update(cx, |state, cx| {
            state.open_project_in_agent_async(id, cx);
        });
    }
}

impl ListPage for ProjectsPage {
    const PAGE: SurfacePage = SurfacePage::Projects;

    fn state(&self) -> &Entity<WorkbenchState> {
        &self.state
    }

    fn list(&self) -> &RowList {
        &self.list
    }

    fn list_mut(&mut self) -> &mut RowList {
        &mut self.list
    }

    fn open(&mut self, id: &str, cx: &mut Context<Self>) {
        let threads = self.state.read(cx).thread_list();
        let empty = threads.loaded()
            && threads.error().is_none()
            && self
                .projects
                .iter()
                .any(|project| project.id == id && project.counts[0] == 0);
        if empty {
            self.create_chat_in(id, cx);
        } else {
            cx.emit(ShowThreads(id.to_owned()));
        }
    }

    fn render_row(&self, index: usize, window: &Window, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let palette = state.palette();
        let Project {
            computer,
            id,
            name,
            counts,
            ..
        } = &self.projects[index];
        let [threads, inbox, running] = *counts;
        let detail = match threads {
            _ if !state.thread_list().loaded() => String::new(),
            0 => "No threads yet".to_owned(),
            1 => "1 thread".to_owned(),
            _ => format!("{threads} threads"),
        };
        let detail = match computer {
            Some(computer) if detail.is_empty() => computer.clone(),
            Some(computer) => format!("{detail} · {computer}"),
            None => detail,
        };
        let count = |count: usize, label: &str| {
            div()
                .flex_shrink_0()
                .text_size(ui_px(12.5))
                .when(count > 0, |cell| cell.child(format!("{count} {label}")))
        };
        let project_id = id.clone();
        self.row_with_menu(id, name.clone(), ROW_PX, window, cx)
            .child(project_mark(name, px(36.0), &palette))
            .child(row_text(name.clone(), detail, &palette))
            .child(count(inbox, "in inbox").text_color(palette.warning))
            .child(
                count(running, "running")
                    .min_w(px(64.0))
                    .text_right()
                    .text_color(palette.text_secondary),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .child(self.row_button(
                        id,
                        "new",
                        AssetIcon::SquarePen,
                        "New chat in project",
                        cx,
                        move |this, cx| {
                            this.create_chat_in(&project_id, cx);
                        },
                    ))
                    .child(self.more_button(id, cx)),
            )
            .into_any_element()
    }
}

impl HostFiltered for ProjectsPage {
    const HOST_BUTTON: &str = "projects-host";

    fn host_choice(&self) -> &HostChoice {
        &self.host
    }

    fn show_host(&mut self, shown: HostFilter, cx: &mut Context<Self>) {
        self.host.shown = shown;
        self.drawn_from = None;
        self.sync(cx);
    }
}

impl Render for ProjectsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.take_focus(window, cx);
        let state = self.state.read(cx);
        let (palette, loaded) = (state.palette(), state.bootstrap_loaded);
        let computer = match self.host.shown {
            HostFilter::All if !state.hosts.records.is_empty() => "any host".to_owned(),
            HostFilter::All => state.host_display_name(&state.active_host_id()),
            HostFilter::Host(host_id) => state.host_display_name(&host_id),
        };
        let (new_state, retry_state) = (self.state.clone(), self.state.clone());
        let error = state.bootstrap_error.as_ref().map(|error| {
            let message = format!("Could not load workspace: {error}");
            page_error("surface-projects-error", message, palette, move |cx| {
                retry_state.update(cx, |state, cx| {
                    state.retry_bootstrap_for_active_host(cx);
                    cx.notify();
                });
            })
        });
        let new_project = action_button(
            "surface-new-project",
            "New project",
            IconName::Plus,
            false,
            palette,
            move |_, _, cx| prompt_open_project_folder(new_state.clone(), cx),
        );
        let menu = self.render_menu(
            menu_width(MENU_WIDTH),
            |id, confirming, cx| self.render_project_menu(id, confirming, cx),
            window,
            cx,
        );
        let menu = menu.or_else(|| self.render_host_menu(window, cx));
        let actions = h_flex()
            .gap(px(8.0))
            .children(self.render_host_button(false, cx))
            .child(new_project);
        let threads_error = threads_error("surface-projects-threads", &self.state, palette, cx);
        page_frame("projects", "Projects", Some(actions), palette)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(keep_keyboard))
            .map(|page| {
                if self.projects.is_empty() && loaded && error.is_none() {
                    page.child(page_column(
                        page_note(
                            format!(
                                "No projects on {computer} yet. Open a folder and it shows up here."
                            ),
                            palette,
                        )
                        .track_focus(&self.list.focus),
                    ))
                    .children(menu)
                } else {
                    page.children(
                        error
                            .or(threads_error)
                            .map(|error| page_column(error).flex_shrink_0()),
                    )
                    .child(div().h(px(26.0)).flex_shrink_0())
                    .child(self.render_list(
                        "surface-projects",
                        "Projects",
                        menu,
                        cx,
                    ))
                }
            })
    }
}
