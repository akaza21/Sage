#[path = "recents_archive.rs"]
mod archive_link;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::time::now_millis;

use super::host_filter::{HostChoice, HostFilter, HostFiltered};
use super::page::{page_column, page_error, page_frame, page_note, row_text, threads_error};
use super::page_keyboard::keep_keyboard;
use super::row_details::RowDetails;
use super::row_list::{ListPage, RowList};
use super::thread_menu::{MENU_W, open_in_agent, thread_menu, toggle_pin};
use super::threads::Inputs;
use super::threads::details::{ThreadDetails, refresh_details};
use super::threads::table::{TableThread, thread_title};
use sage_gpui_core::loading::{DelayedLoadTracker, render_delayed_loading_box};
use sage_gpui_core::state::{SurfacePage, ThreadRow, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, harness_mark};
use sage_gpui_core::ui::{menu_width, section_heading, status_mark, words};

const ROW_PX: f32 = 67.0;
const HEADING_PX: f32 = 56.0;
const ARCHIVE_PX: f32 = 60.0;
const ARCHIVE_KEY: &str = "archive";
const MAX_RECENT: usize = 30;

pub(super) struct RecentsPage {
    state: Entity<WorkbenchState>,
    items: Vec<Item>,
    opened: Option<Vec<String>>,
    opened_error: Option<String>,
    loading_opened: bool,
    archived_count: Option<usize>,
    load_task: Option<Task<()>>,
    details: HashMap<String, Rc<ThreadDetails>>,
    drawn_from: Option<(Inputs, u64)>,
    host: HostChoice,
    list: RowList,
    loading: DelayedLoadTracker,
    _state_sub: Subscription,
}

enum Item {
    Heading(&'static str),
    Thread(TableThread),
    Archive(usize),
}

impl Item {
    fn row(&self) -> (Option<String>, f32) {
        match self {
            Self::Heading(_) => (None, HEADING_PX),
            Self::Thread(thread) => (Some(thread.row.thread.thread_id.clone()), ROW_PX),
            Self::Archive(_) => (Some(ARCHIVE_KEY.to_owned()), ARCHIVE_PX),
        }
    }
}

impl RecentsPage {
    pub(super) fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        let _state_sub = cx.observe(&state, |this, _, cx| this.sync(cx));
        let mut page = Self {
            state,
            items: Vec::new(),
            opened: None,
            opened_error: None,
            loading_opened: false,
            archived_count: None,
            load_task: None,
            details: HashMap::new(),
            drawn_from: None,
            host: HostChoice::default(),
            list: RowList::new(cx),
            loading: DelayedLoadTracker::default(),
            _state_sub,
        };
        page.sync(cx);
        page
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let (showing, opened) = self.track_showing(cx);
        if !showing {
            return;
        }
        if opened {
            self.load_background(true, cx);
        }
        let threads: Vec<Arc<ThreadRow>> =
            self.threads().map(|thread| thread.row.clone()).collect();
        self.state.update(cx, |state, cx| {
            state.ensure_thread_list(cx);
        });
        let state = self.state.read(cx);
        let changed = refresh_details(&mut self.details, &threads, |_| false, state);
        let list = state.thread_list();
        let loading = (!list.loaded() && list.error().is_none()) || self.loading_opened;
        let current = self.drawn_from.as_ref().is_some_and(|(inputs, revision)| {
            *revision == state.rail_revision && inputs.still_match(state)
        });
        self.loading
            .sync(loading, None, cx, |this| &mut this.loading);
        if !current {
            if !opened {
                self.load_background(false, cx);
            }
            self.rebuild(cx);
        } else if changed {
            cx.notify();
        }
    }

    fn load_background(&mut self, fetch_opened: bool, cx: &mut Context<Self>) {
        let (runtime, targets) = {
            let s = self.state.read(cx);
            (s.runtime.clone(), s.archived_count_targets())
        };
        if fetch_opened {
            self.loading_opened = true;
        }
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let (marks, total) = cx
                .background_executor()
                .spawn(async move {
                    let marks = fetch_opened.then(|| runtime.settings().chat_read_marks());
                    let total = runtime.count_archived_threads_across_hosts(targets);
                    (marks, total)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.load_task = None;
                let mut changed = this.archived_count.replace(total) != Some(total);
                if let Some(marks) = marks {
                    this.loading_opened = false;
                    this.opened_error = marks.as_ref().err().map(ToString::to_string);
                    if let Ok(marks) = marks {
                        this.opened = Some(marks.marks.into_iter().map(|m| m.chat_id).collect());
                    } else {
                        this.opened.get_or_insert_default();
                    }
                    changed = true;
                }
                if changed {
                    this.rebuild(cx);
                    this.sync(cx);
                }
            });
        }));
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        self.drawn_from = Some((Inputs::capture(state), state.rail_revision));
        let rows = self
            .opened
            .as_ref()
            .map_or(&[][..], |_| state.thread_list().rows());
        let rows = || rows.iter().filter(|row| self.host.shown.shows_row(row));
        let by_chat: HashMap<&str, &Arc<ThreadRow>> = rows()
            .flat_map(|row| row.chat_ids.iter().map(move |id| (id.as_str(), row)))
            .collect();
        let mut listed = HashSet::new();
        let recent: Vec<_> = self
            .opened
            .iter()
            .flatten()
            .filter_map(|id| by_chat.get(id.as_str()).copied())
            .chain(rows())
            .filter(|row| !row.thread.pinned && listed.insert(&row.thread.thread_id))
            .take(MAX_RECENT)
            .map(|row| Item::Thread(TableThread::new(state, row)))
            .collect();
        let pinned: Vec<_> = rows()
            .filter(|row| row.thread.pinned)
            .map(|row| Item::Thread(TableThread::new(state, row)))
            .collect();
        let archived = self.archived_count.unwrap_or_else(|| {
            state
                .archived_count_targets()
                .into_iter()
                .map(|t| t.2)
                .sum()
        });
        self.items.clear();
        for (heading, threads) in [("Pinned", pinned), ("Recently opened", recent)] {
            if !threads.is_empty() {
                self.items.push(Item::Heading(heading));
                self.items.extend(threads);
            }
        }
        self.items.push(Item::Archive(archived));
        let rows: Vec<_> = self.items.iter().map(Item::row).collect();
        self.set_rows(rows.into_iter(), cx);
    }

    fn threads(&self) -> impl Iterator<Item = &TableThread> {
        self.items.iter().filter_map(|item| match item {
            Item::Thread(thread) => Some(thread),
            _ => None,
        })
    }

    fn thread(&self, thread_id: &str) -> Option<&TableThread> {
        self.threads()
            .find(|thread| thread.row.thread.thread_id == thread_id)
    }

    fn render_thread(
        &self,
        thread: &TableThread,
        palette: SagePalette,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let state = self.state.read(cx);
        let listed = &thread.row.thread;
        let id = &listed.thread_id;
        let update = thread.latest_update(state, self.details.get(id));
        let details = RowDetails::new(state);
        let host_name = state.host_display_name(&thread.row.host_id);
        let place = details.place(&thread.project, &host_name);
        let mark = details.mark(thread.mark);
        let age = details.age(listed.updated_at, now_millis());
        let detail = h_flex()
            .min_w_0()
            .gap(px(6.0))
            .child(div().min_w_0().truncate().child(place.clone()))
            .children(mark.map(|mark| harness_mark(&mark, 12.0, &palette)))
            .when(!update.is_empty(), |line| {
                let dot = if place.is_empty() && mark.is_none() {
                    ""
                } else {
                    "· "
                };
                line.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{dot}{update}")),
                )
            });
        let status = thread
            .status
            .filter(|status| details.shows(*status))
            .map(|status| status_mark(status, &palette));
        let (pin_label, pin_color) = if listed.pinned {
            ("Unpin", palette.accent_text)
        } else {
            ("Pin", palette.text_secondary)
        };
        let pin = listed.clone();
        div().child(
            self.row_with_menu(id, thread.spoken_title.clone(), ROW_PX, window, cx)
                .child(div().size(px(14.0)).flex_shrink_0().children(status))
                .child(row_text(
                    thread_title(thread, details, &palette),
                    detail,
                    &palette,
                ))
                .children(age.map(|age| words(12.0, palette.text_muted, age).flex_shrink_0()))
                .child(
                    self.row_button(id, "pin", AssetIcon::Pin, pin_label, cx, move |this, cx| {
                        toggle_pin(&this.state, &pin, cx);
                    })
                    .text_color(pin_color),
                )
                .child(self.more_button(id, cx)),
        )
    }
}

impl ListPage for RecentsPage {
    const PAGE: SurfacePage = SurfacePage::Recents;

    fn state(&self) -> &Entity<WorkbenchState> {
        &self.state
    }

    fn list(&self) -> &RowList {
        &self.list
    }

    fn list_mut(&mut self) -> &mut RowList {
        &mut self.list
    }

    fn open(&mut self, key: &str, cx: &mut Context<Self>) {
        if key == ARCHIVE_KEY {
            self.state.update(cx, |state, cx| {
                state.open_surface_page(SurfacePage::Archive, cx);
            });
        } else if let Some(thread) = self.thread(key) {
            open_in_agent(&self.state, &thread.row.thread, cx);
        }
    }

    fn has_menu(&self, key: &str) -> bool {
        self.thread(key).is_some()
    }

    fn render_row(&self, index: usize, window: &Window, cx: &Context<Self>) -> AnyElement {
        let palette = self.state.read(cx).palette();
        match &self.items[index] {
            Item::Heading(title) => div()
                .h(px(HEADING_PX))
                .pt(px(28.0))
                .child(section_heading(*title, &palette)),
            Item::Thread(thread) => self.render_thread(thread, palette, window, cx),
            Item::Archive(count) => self.render_archive_link(*count, palette, window, cx),
        }
        .into_any_element()
    }
}

impl HostFiltered for RecentsPage {
    const HOST_BUTTON: &str = "recents-host";

    fn host_choice(&self) -> &HostChoice {
        &self.host
    }

    fn show_host(&mut self, shown: HostFilter, cx: &mut Context<Self>) {
        self.host.shown = shown;
        self.rebuild(cx);
        self.sync(cx);
    }
}

impl Render for RecentsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.take_focus(window, cx);
        let state = self.state.read(cx);
        let palette = state.palette();
        let threads = state.thread_list();
        let empty = self.items.len() <= 1;
        let threads_error = threads_error("surface-recents-error", &self.state, palette, cx);
        let notice = if threads_error.is_some() {
            threads_error
        } else if let Some(error) = &self.opened_error {
            let page = cx.weak_entity();
            let message = format!("Could not read which threads you opened last: {error}");
            Some(page_error(
                "surface-recents-opened",
                message,
                palette,
                move |cx| {
                    let _ = page.update(cx, |this, cx| this.load_background(true, cx));
                },
            ))
        } else if empty && !self.loading_opened && threads.loaded() {
            let line = match self.host.shown {
                HostFilter::All => "No threads yet. Start a chat and it shows up here.",
                HostFilter::Host(_) => "No threads on this host.",
            };
            Some(page_note(line, palette))
        } else if empty {
            Some(div().pt(px(26.0)).child(render_delayed_loading_box(
                "surface-recents-loading",
                6,
                self.loading.phase(),
                palette,
                None,
            )))
        } else {
            None
        };
        let menu = self.render_menu(
            menu_width(MENU_W),
            |id, _, cx| {
                let thread = &self.thread(id)?.row.thread;
                Some(thread_menu(
                    thread,
                    &self.state,
                    &self.list.menu_focus,
                    Self::close_menu,
                    None,
                    &palette,
                    cx,
                ))
            },
            window,
            cx,
        );
        let menu = menu.or_else(|| self.render_host_menu(window, cx));
        let filter = self.render_host_button(false, cx);
        page_frame("recents", "Recents", filter, palette)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(keep_keyboard))
            .children(notice.map(|notice| page_column(notice).flex_shrink_0()))
            .child(self.render_list("surface-recents", "Recents", menu, cx))
    }
}
