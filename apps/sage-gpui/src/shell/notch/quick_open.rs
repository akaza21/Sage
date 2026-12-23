use std::collections::BTreeMap;

use gpui::{
    AppContext as _, Context, Entity, Focusable as _, ScrollHandle, Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, InputState};
use sage_acp_protocol::contract::SageChatId;
use sage_core::error::AppResult;
use sage_workspace::path_index::query::Outcome;

use super::quick_open_entries::{Entry, Run, split_line};
use super::search::{Rails, Row};
use crate::runtime::{FileQuery, next_file_search};
use crate::shell::chat_search::ChatSearchState;
use crate::shell::commands::execute_command;
use crate::state::{ActiveOverlay, WorkbenchState};

const MAX_FILES: usize = 12;
const FILES_AFTER_RECENT: usize = 4;
const MAX_THREADS: usize = 5;
const MAX_RECENT_THREADS: usize = 3;

pub(super) struct QuickOpen {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) input: Entity<InputState>,
    pub(super) entries: Vec<Entry>,
    pub(super) picked: usize,
    pub(super) scroll: ScrollHandle,
    pub(super) note: Option<&'static str>,
    pub(super) is_listing: bool,
    session: u64,
    files: Vec<Entry>,
    chats: ChatSearchState,
    rails: Rails,
    task: Option<Task<()>>,
    enter_when_found: bool,
    _subscriptions: [Subscription; 2],
}

impl QuickOpen {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search files by name, or type ? for more")
        });
        let subscriptions = [
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.enter(window, cx),
                    InputEvent::Change => this.find(window, cx),
                    _ => {}
                },
            ),
            cx.on_focus_out(&input.focus_handle(cx), window, |this, _, window, cx| {
                let overlay = this.state.read(cx).overlay;
                if overlay.is_some_and(|it| it.is_in_notch() && it != ActiveOverlay::ChatSearch) {
                    this.input.update(cx, |input, cx| input.focus(window, cx));
                }
            }),
        ];
        Self {
            state,
            input,
            entries: Vec::new(),
            picked: 0,
            scroll: ScrollHandle::new(),
            note: None,
            is_listing: false,
            session: 0,
            files: Vec::new(),
            chats: ChatSearchState::new(),
            rails: Rails::new(),
            task: None,
            enter_when_found: false,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn open(
        &mut self,
        overlay: ActiveOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session = next_file_search();
        self.files.clear();
        self.rails.clear();
        self.retype(prefix_of(overlay), window, cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn switch_to(
        &mut self,
        overlay: ActiveOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if overlay_of(&self.input.read(cx).value()) != overlay {
            self.retype(prefix_of(overlay), window, cx);
        }
    }

    pub(super) fn close(&mut self) {
        self.task = None;
        self.enter_when_found = false;
    }

    fn retype(&mut self, text: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.set_selected_range(text.len()..text.len(), cx);
        });
        self.find(window, cx);
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        self.state.update(cx, |state, _| {
            if state.overlay.is_some_and(ActiveOverlay::is_in_notch) {
                state.overlay = Some(overlay_of(&text));
            }
        });
        self.close();
        (self.note, self.is_listing) = (None, false);
        let rest = text.get(1..).unwrap_or_default();
        match text.chars().next() {
            Some('>') => self.entries = Entry::commands(rest.trim(), self.state.read(cx)),
            Some(':') => self.entries = vec![Entry::line(rest.trim(), self.state.read(cx))],
            Some('?') => self.entries = Entry::help(),
            _ => self.find_files(&text, window, cx),
        }
        self.pick(0, cx);
    }

    fn find_files(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (name, line) = split_line(text);
        let name = name.trim().to_owned();
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let containers = state.all_chat_containers().cloned().collect();
        self.chats
            .begin_refresh(runtime.clone(), containers, name.clone());
        let project = state.active_project.as_ref().map(|it| it.id.clone());
        let recent = state.recent_editor_files();
        let limit = if name.is_empty() {
            MAX_FILES.min(recent.len() + FILES_AFTER_RECENT)
        } else {
            MAX_FILES
        };
        let group = match (name.is_empty(), recent.is_empty()) {
            (false, _) => "file results",
            (true, false) => "recently opened",
            (true, true) => "files",
        };
        let query = FileQuery {
            text: name,
            limit,
            generation: next_file_search(),
            session: self.session,
            recent,
        };
        if project.is_none() {
            self.files.clear();
            self.note = Some("Open a project folder first to search files.");
        }
        self.is_listing = project.is_some();
        let chats = self.list_files_and_threads(cx);
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let statuses = cx.background_spawn({
                let runtime = runtime.clone();
                async move { runtime.load_rail_statuses(chats) }
            });
            if let Some(project) = project {
                let found = cx
                    .background_spawn(async move { runtime.find_files(&project, &query) })
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.is_listing = false;
                    this.show_files(found, line, group, cx);
                    if std::mem::take(&mut this.enter_when_found) {
                        this.enter(window, cx);
                    }
                });
            }
            let rails = statuses.await;
            let _ = this.update(cx, |this, cx| {
                this.rails.extend(rails);
                this.list_files_and_threads(cx);
            });
        }));
    }

    fn show_files(
        &mut self,
        found: AppResult<Outcome>,
        line: Option<usize>,
        group: &'static str,
        cx: &mut Context<Self>,
    ) {
        match found {
            Ok(Outcome::Ready {
                results, truncated, ..
            }) => {
                let state = self.state.read(cx);
                let files = results.into_iter().enumerate();
                self.files = files
                    .map(|(at, file)| Entry {
                        group: (at == 0).then_some(group),
                        ..Entry::file(file, line, state)
                    })
                    .collect();
                self.note =
                    truncated.then_some("This project has more files than Sage can list here.");
            }
            Ok(Outcome::Superseded) => return,
            Err(_) => {
                self.files.clear();
                self.note = Some("The files of this project could not be read.");
            }
        }
        self.list_files_and_threads(cx);
    }

    fn list_files_and_threads(
        &mut self,
        cx: &mut Context<Self>,
    ) -> BTreeMap<String, Vec<SageChatId>> {
        let query = self.chats.query();
        let limit = if query.is_empty() {
            MAX_RECENT_THREADS
        } else {
            MAX_THREADS
        };
        let hits = self.chats.results();
        let hits = &hits[..hits.len().min(limit)];
        let threads = Row::all(hits, query, &self.rails, self.state.read(cx));
        let chats = Row::without_status(&threads, &self.rails);
        let threads = threads.into_iter().enumerate().map(|(at, thread)| Entry {
            group: (at == 0).then_some("threads"),
            ..Entry::thread(thread)
        });
        self.entries = self.files.iter().cloned().chain(threads).collect();
        self.picked = self.picked.min(self.entries.len().saturating_sub(1));
        cx.notify();
        chats
    }

    pub(super) fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.picked = index;
        self.scroll.scroll_to_item(index);
        cx.notify();
    }

    pub(super) fn move_pick(&mut self, down: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let count = self.entries.len();
        if count > 0 {
            let step = if down { 1 } else { count - 1 };
            self.pick((self.picked + step) % count, cx);
        }
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_listing && self.picked < self.files.len().max(1) {
            self.enter_when_found = true;
        } else {
            self.run(self.picked, window, cx);
        }
    }

    pub(super) fn run(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.entries.get(index).and_then(|entry| entry.run.clone()) else {
            return;
        };
        if let Run::Type(prefix) = run {
            return self.retype(prefix, window, cx);
        }
        self.state.update(cx, |state, cx| {
            state.overlay = None;
            match &run {
                Run::OpenFile(file, line) => {
                    state.open_file_in_editor_at_line(file.clone(), *line, cx);
                    state
                        .editor_pending_line
                        .get_or_insert((file.clone(), None));
                }
                Run::OpenThread { project, chat } => {
                    state.open_chat_in_agent(project, chat.clone(), cx);
                }
                Run::GoToLine(line) => state.go_to_line_in_active_file(*line, cx),
                Run::Command(_) | Run::Type(_) => {}
            }
            cx.notify();
        });
        if let Run::Command(command) = run {
            execute_command(command, &self.state, window, cx);
        }
    }
}

fn prefix_of(overlay: ActiveOverlay) -> &'static str {
    match overlay {
        ActiveOverlay::CommandPalette => ">",
        ActiveOverlay::GoToLine => ":",
        _ => "",
    }
}

fn overlay_of(text: &str) -> ActiveOverlay {
    match text.chars().next() {
        Some('>') => ActiveOverlay::CommandPalette,
        Some(':') => ActiveOverlay::GoToLine,
        _ => ActiveOverlay::QuickOpen,
    }
}
