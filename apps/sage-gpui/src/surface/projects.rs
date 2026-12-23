use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::page::{page_column, page_error, page_frame, page_note};
use super::row_list::{ListPage, RowList, row_text};
use super::threads::Inputs;
use super::threads::filter::ThreadFilter;
use crate::agent::{ProjectMenuHost, create_chat_in_project, render_project_menu};
use crate::state::{SurfacePage, WorkbenchState, prompt_open_project_folder};
use crate::ui::action_button;

const ROW_PX: f32 = 77.0;
const MENU_SIZE: (f32, f32) = (232.0, 150.0);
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
    list: RowList,
    removing: Option<String>,
    _state_sub: Subscription,
}

struct Project {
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
            list: RowList::new(cx),
            removing: None,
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
        self.projects = state
            .projects
            .iter()
            .map(|project| Project {
                counts: counts.get(&*project.id).copied().unwrap_or_default(),
                id: project.id.clone(),
                name: project.name.clone().into(),
            })
            .collect();
        let keys: Vec<_> = self.projects.iter().map(|p| p.id.clone()).collect();
        self.set_rows(keys.into_iter().map(|key| (Some(key), ROW_PX)), cx);
    }

    fn render_project_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.render_menu(
            MENU_SIZE,
            |id, cx| {
                let project = self.projects.iter().find(|project| project.id == id)?;
                let (page, ask, removing) = (cx.weak_entity(), cx.weak_entity(), id.to_owned());
                let host = ProjectMenuHost {
                    close: Rc::new(move |cx: &mut App| {
                        let _ = page.update(cx, |this, cx| {
                            this.removing = None;
                            this.close_menu(cx);
                        });
                    }),
                    confirm_remove: Rc::new(move |_, cx| {
                        let _ = ask.update(cx, |this, cx| {
                            this.removing = Some(removing.clone());
                            cx.notify();
                        });
                    }),
                };
                Some(render_project_menu(
                    id,
                    &project.name,
                    self.removing.as_deref() == Some(id),
                    &self.state,
                    &host,
                    self.state.read(cx).palette(),
                ))
            },
            window,
            cx,
        )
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
        let has_threads = self
            .projects
            .iter()
            .any(|project| project.id == id && project.counts[0] > 0);
        if has_threads {
            cx.emit(ShowThreads(id.to_owned()));
        } else {
            create_chat_in_project(&self.state, Some(id.to_owned()), cx);
        }
    }

    fn render_row(&self, index: usize, window: &Window, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let palette = state.palette();
        let Project { id, name, counts } = &self.projects[index];
        let [threads, inbox, running] = *counts;
        let detail = match threads {
            _ if !state.thread_list().loaded() => String::new(),
            0 => "No threads yet".to_owned(),
            1 => "1 thread".to_owned(),
            _ => format!("{threads} threads"),
        };
        let count = |count: usize, label: &str| {
            div()
                .flex_shrink_0()
                .text_size(px(12.5))
                .when(count > 0, |cell| cell.child(format!("{count} {label}")))
        };
        let project_id = id.clone();
        self.row_with_menu(id, ROW_PX, window, cx)
            .child(
                h_flex()
                    .size(px(36.0))
                    .flex_shrink_0()
                    .justify_center()
                    .rounded(px(10.0))
                    .bg(palette.fill_soft)
                    .child(
                        Icon::new(AssetIcon::Folder)
                            .size(px(17.0))
                            .text_color(palette.accent_text),
                    ),
            )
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
                            create_chat_in_project(&this.state, Some(project_id.clone()), cx);
                        },
                    ))
                    .child(self.more_button(id, cx)),
            )
            .into_any_element()
    }
}

impl Render for ProjectsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.take_focus(window, cx);
        if self.list.menu.is_none() {
            self.removing = None;
        }
        let state = self.state.read(cx);
        let (palette, loaded) = (state.palette(), state.bootstrap_loaded);
        let error = state.bootstrap_error.clone();
        let (new_state, retry_state) = (self.state.clone(), self.state.clone());
        let new_project = action_button(
            "surface-new-project",
            "New project",
            IconName::Plus,
            false,
            palette,
            move |_, _, cx| prompt_open_project_folder(new_state.clone(), cx),
        );
        let menu = self.render_project_menu(window, cx);
        page_frame("projects", "Projects", Some(new_project), palette).map(|page| {
            if let Some(error) = error {
                let message = format!("Couldn't load your projects: {error}");
                page.child(page_column(page_error(
                    "surface-projects-error",
                    message,
                    palette,
                    move |cx| {
                        retry_state.update(cx, |state, cx| {
                            state.reload_bootstrap();
                            cx.notify();
                        });
                    },
                )))
            } else if self.projects.is_empty() && loaded {
                page.child(page_column(
                    page_note(
                        "No projects yet. Open a folder and it shows up here.",
                        palette,
                    )
                    .track_focus(&self.list.focus),
                ))
            } else {
                page.child(div().h(px(26.0)).flex_shrink_0())
                    .child(self.render_list("surface-projects", menu, cx))
            }
        })
    }
}
