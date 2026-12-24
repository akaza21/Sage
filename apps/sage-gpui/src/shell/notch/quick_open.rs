mod branches;
mod entries;
mod file_options;
mod files;
mod layout;
mod threads;
mod view;

use std::collections::VecDeque;
use std::time::Duration;

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, ScrollHandle, Subscription,
    Task, Window,
};
use gpui_component::input::{InputEvent, InputState};
use sage_domain::chat::WorkbenchWindowMode;
use sage_workspace::search::SearchControl;

use self::branches::BranchList;
use self::entries::{Entry, MAX_ROWS, Run};
use self::threads::Rails;
use crate::editor::symbols::document_symbols;
use crate::editor::{ActiveCode, EditorView};
use crate::runtime::next_file_search;
use crate::shell::chat_search::ChatSearchState;
use crate::shell::commands::CommandPlaces;
use crate::state::{ActiveOverlay, WorkbenchState, prompt_clone_folder};

const MAX_RECENT_COMMANDS: usize = 6;
const KINDS: [(&str, ActiveOverlay); 5] = [
    (">", ActiveOverlay::CommandPalette),
    (":", ActiveOverlay::GoToLine),
    ("@", ActiveOverlay::GoToSymbol),
    ("%", ActiveOverlay::QuickSearch),
    ("?", ActiveOverlay::QuickAccess),
];
const MORE_ROWS: &str = "There are more results. Type more to narrow the search.";
const SEARCH_HINT: &str = "Search files by name, or type ? for more";
const TYPING_PAUSE: Duration = Duration::from_millis(120);

pub(super) struct QuickOpen {
    state: Entity<WorkbenchState>,
    editor: Entity<EditorView>,
    input: Entity<InputState>,
    entries: Vec<Entry>,
    picked: usize,
    scroll: ScrollHandle,
    note: Option<&'static str>,
    is_listing: bool,
    session: u64,
    typed: String,
    overlay: ActiveOverlay,
    branches: BranchList,
    files: Vec<Entry>,
    text_search: SearchControl,
    chats: ChatSearchState,
    rails: Rails,
    task: Option<Task<()>>,
    enter_when_found: Option<bool>,
    return_focus: Option<FocusHandle>,
    recent_commands: VecDeque<&'static str>,
    pub(super) width: f32,
    _subscriptions: [Subscription; 2],
}

impl QuickOpen {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        editor: Entity<EditorView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_HINT));
        let subscriptions =
            [
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { secondary, .. } => {
                            this.enter(*secondary, window, cx);
                        }
                        InputEvent::Change if *this.typed != *this.input.read(cx).value() => {
                            this.find(window, cx);
                        }
                        _ => {}
                    }
                }),
                cx.on_focus_out(&input.focus_handle(cx), window, |this, _, window, cx| {
                    let overlay = this.state.read(cx).overlay;
                    if overlay.is_some_and(ActiveOverlay::is_in_notch) {
                        this.input.update(cx, |input, cx| input.focus(window, cx));
                    }
                }),
            ];
        Self {
            state,
            editor,
            input,
            entries: Vec::new(),
            picked: 0,
            scroll: ScrollHandle::new(),
            note: None,
            is_listing: false,
            session: 0,
            typed: String::new(),
            overlay: ActiveOverlay::QuickOpen,
            branches: BranchList::default(),
            files: Vec::new(),
            text_search: SearchControl::default(),
            chats: ChatSearchState::new(),
            rails: Rails::new(),
            task: None,
            enter_when_found: None,
            return_focus: None,
            recent_commands: VecDeque::new(),
            width: 0.0,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn open(
        &mut self,
        overlay: ActiveOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typing = self.input.focus_handle(cx);
        self.return_focus = window.focused(cx).filter(|it| *it != typing);
        self.session = next_file_search();
        self.files.clear();
        self.entries.clear();
        self.rails.clear();
        self.branches = BranchList::default();
        self.retype(prefix_of(overlay), window, cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub(super) fn switch_to(
        &mut self,
        overlay: ActiveOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != overlay {
            self.branches = BranchList::default();
            self.retype(prefix_of(overlay), window, cx);
        } else if self.searches_threads() {
            self.list_found(cx);
        }
    }

    pub(super) fn close(&mut self) {
        self.task = None;
        self.text_search.cancel();
        self.enter_when_found = None;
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
        let overlay = match self.state.read(cx).overlay {
            Some(list) if list.keeps_its_list() => list,
            _ => overlay_of(&text),
        };
        self.state.update(cx, |state, _| {
            if state.overlay.is_some_and(ActiveOverlay::is_in_notch) {
                state.overlay = Some(overlay);
            }
        });
        self.close();
        (self.note, self.is_listing) = (None, false);
        self.typed.clone_from(&text);
        if std::mem::replace(&mut self.overlay, overlay) != overlay {
            self.files.clear();
            self.entries.clear();
        }
        self.branches.name_repository(self.state.read(cx));
        let hint = match overlay {
            ActiveOverlay::Branches => self.branches.hint(),
            ActiveOverlay::FileOption(option) => file_options::hint(option).into(),
            ActiveOverlay::CloneRepository => "Type the address of a Git repository".into(),
            ActiveOverlay::CustomizeLayout => "Type to find a part".into(),
            ActiveOverlay::ChatSearch => "Search threads, projects and messages".into(),
            _ => SEARCH_HINT.into(),
        };
        self.input
            .update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        let rest = text.get(1..).unwrap_or_default();
        let mut first = 0;
        match overlay {
            ActiveOverlay::CommandPalette => {
                self.entries = self.places(window, cx).map_or_else(Vec::new, |places| {
                    let state = self.state.read(cx);
                    Entry::commands(rest.trim(), &self.recent_commands, &places, state, window)
                });
            }
            ActiveOverlay::GoToLine => {
                self.entries = vec![Entry::line(rest.trim(), self.active_code(cx))]
            }
            ActiveOverlay::QuickAccess => {
                self.entries = self
                    .places(window, cx)
                    .map_or_else(Vec::new, |places| Entry::help(&places, window));
            }
            ActiveOverlay::Branches => self.find_branches(text.trim(), window, cx),
            ActiveOverlay::FileOption(option) => {
                first = self.find_file_options(option, text.trim(), cx);
            }
            ActiveOverlay::CustomizeLayout => {
                self.entries = Entry::layout(text.trim(), self.state.read(cx), cx);
            }
            ActiveOverlay::CloneRepository => self.entries = vec![Entry::clone(text.trim())],
            ActiveOverlay::ChatSearch => self.find_threads(text, cx),
            ActiveOverlay::GoToSymbol => self.find_symbols(rest.trim().to_owned(), window, cx),
            ActiveOverlay::QuickSearch => self.find_text(rest.to_owned(), window, cx),
            _ => self.find_files(&text, window, cx),
        }
        self.pick(first, cx);
    }

    fn places(&self, window: &Window, cx: &Context<Self>) -> Option<CommandPlaces> {
        let root = self.state.read(cx).root_focus_handle.clone()?;
        let shown = |place: &FocusHandle| root.contains(place, window);
        Some(CommandPlaces {
            field_in_use: self.return_focus.clone().filter(shown),
            open_file: self.active_code(cx).map(|code| code.focus).filter(shown),
            window: root,
        })
    }

    fn active_code(&self, cx: &Context<Self>) -> Option<ActiveCode> {
        let in_editor = self.state.read(cx).window_mode == WorkbenchWindowMode::Editor;
        in_editor.then(|| self.editor.read(cx).active_code(cx))?
    }

    fn find_symbols(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(code) = self.active_code(cx) else {
            self.note = Some("Open a file in the Editor first to see its symbols.");
            return;
        };
        self.is_listing = true;
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let symbols = document_symbols(&code.text.to_string(), &code.path);
                    Entry::symbols(symbols, &query)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.entries = found;
                this.pick(0, cx);
                this.finish_listing(window, cx);
            });
        }));
    }

    fn find_text(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let project = state.active_project.as_ref().map(|it| it.id.clone());
        let (Some(project), false) = (project, query.trim().is_empty()) else {
            self.entries.clear();
            self.note = Some("Type to search the text of every file in the open project.");
            return;
        };
        self.is_listing = true;
        let control = SearchControl::default();
        self.text_search = control.clone();
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let found = cx
                .background_spawn(async move {
                    let options = Default::default();
                    let found = runtime.search_workspace(&project, &query, &options, &control);
                    found.map(|(hits, cut)| (Entry::text_matches(hits, &query), cut))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                (this.entries, this.note) = match found {
                    Ok((entries, cut)) => {
                        let cut = cut || entries.len() >= MAX_ROWS;
                        (entries, cut.then_some(MORE_ROWS))
                    }
                    Err(_) => (
                        Vec::new(),
                        Some("The files of this project could not be searched."),
                    ),
                };
                this.pick(0, cx);
                this.finish_listing(window, cx);
            });
        }));
    }

    fn finish_listing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_listing = false;
        if let Some(beside) = self.enter_when_found.take() {
            self.enter(beside, window, cx);
        }
        cx.notify();
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.picked = index;
        self.scroll.scroll_to_item(index);
        cx.notify();
    }

    fn move_pick(&mut self, down: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let count = self.entries.len();
        if count > 0 {
            let step = if down { 1 } else { count - 1 };
            self.pick((self.picked + step) % count, cx);
        }
    }

    fn enter(&mut self, beside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let replaces_all = self.typed.starts_with(['@', '%']);
        if self.is_listing && (replaces_all || self.picked < self.files.len().max(1)) {
            self.enter_when_found = Some(beside);
        } else {
            self.run(self.picked, beside, window, cx);
        }
    }

    fn run(&mut self, index: usize, beside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.entries.get(index).and_then(|entry| entry.run.clone()) else {
            return;
        };
        if let Run::Type(prefix) = run {
            return self.retype(prefix, window, cx);
        }
        if let Run::BranchStep(step) = run {
            self.branches.step = step;
            return self.retype("", window, cx);
        }
        if let Run::ChangeLayout(part) = run {
            self.pick(index, cx);
            return self.state.update(cx, |state, cx| part.change(state, cx));
        }
        self.state.update(cx, |state, cx| {
            state.overlay = None;
            let open = |state: &mut WorkbenchState, cx: &mut Context<WorkbenchState>| match &run {
                Run::OpenMatch(file, _) => state.open_file_in_editor(file.clone(), cx),
                Run::OpenFile(file, line) => {
                    state.open_file_in_editor_at_line(file.clone(), *line, cx);
                    if state.active_editor_file().is_some_and(|(_, it)| it == file) {
                        state
                            .editor_pending_line
                            .get_or_insert((file.clone(), None));
                    }
                }
                Run::OpenThread { project, chat } => {
                    state.open_chat_in_agent(project, chat.clone(), cx);
                }
                _ => {}
            };
            if beside && matches!(run, Run::OpenFile(..) | Run::OpenMatch(..)) {
                state.open_on_other_side(cx, open);
            } else {
                open(state, cx);
            }
            cx.notify();
        });
        match run {
            Run::Command(command) => {
                self.recent_commands.retain(|it| *it != command.label);
                self.recent_commands.push_front(command.label);
                self.recent_commands.truncate(MAX_RECENT_COMMANDS);
                if let Some(places) = self.places(window, cx)
                    && let Some(place) = places.place_of(command.action, window).cloned()
                {
                    window.defer(cx, move |window, cx| {
                        place.dispatch_action(command.action, window, cx);
                    });
                }
            }
            Run::Branch(action) => {
                if let Some(root_id) = self.state.read(cx).branch_repository() {
                    self.editor.update(cx, |editor, cx| {
                        editor.run_branch_action(root_id, action, window, cx);
                    });
                }
            }
            Run::ChangeFile(change) => self
                .editor
                .update(cx, |editor, cx| editor.change_active_file(change, cx)),
            Run::Clone { address, name } => {
                prompt_clone_folder(self.state.clone(), address, name, cx);
            }
            Run::GoToLine(line) => self
                .editor
                .update(cx, |editor, cx| editor.jump_to_line(line, cx)),
            Run::OpenMatch(_, target) => self
                .editor
                .update(cx, |editor, cx| editor.jump_to_match(target, cx)),
            _ => {}
        }
    }
}

fn prefix_of(overlay: ActiveOverlay) -> &'static str {
    let kind = KINDS.iter().find(|(_, it)| *it == overlay);
    kind.map_or("", |(prefix, _)| prefix)
}

fn overlay_of(text: &str) -> ActiveOverlay {
    let kind = KINDS.iter().find(|(prefix, _)| text.starts_with(prefix));
    kind.map_or(ActiveOverlay::QuickOpen, |(_, overlay)| *overlay)
}
