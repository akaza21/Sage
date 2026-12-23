mod entries;
mod files;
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

use self::entries::{Entry, MAX_ROWS, Run};
use super::search::Rails;
use crate::editor::symbols::document_symbols;
use crate::editor::{ActiveCode, EditorView};
use crate::runtime::next_file_search;
use crate::shell::chat_search::ChatSearchState;
use crate::state::{ActiveOverlay, WorkbenchState};

const MAX_RECENT_COMMANDS: usize = 6;
const KINDS: [(&str, ActiveOverlay); 5] = [
    (">", ActiveOverlay::CommandPalette),
    (":", ActiveOverlay::GoToLine),
    ("@", ActiveOverlay::GoToSymbol),
    ("%", ActiveOverlay::QuickSearch),
    ("?", ActiveOverlay::QuickAccess),
];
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
    files: Vec<Entry>,
    text_search: SearchControl,
    chats: ChatSearchState,
    rails: Rails,
    task: Option<Task<()>>,
    enter_when_found: bool,
    return_focus: Option<FocusHandle>,
    recent_commands: VecDeque<&'static str>,
    _subscriptions: [Subscription; 2],
}

impl QuickOpen {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        editor: Entity<EditorView>,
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
                    InputEvent::Change if *this.typed != *this.input.read(cx).value() => {
                        this.find(window, cx);
                    }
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
            editor,
            input,
            entries: Vec::new(),
            picked: 0,
            scroll: ScrollHandle::new(),
            note: None,
            is_listing: false,
            session: 0,
            typed: String::new(),
            files: Vec::new(),
            text_search: SearchControl::default(),
            chats: ChatSearchState::new(),
            rails: Rails::new(),
            task: None,
            enter_when_found: false,
            return_focus: None,
            recent_commands: VecDeque::new(),
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn open(
        &mut self,
        overlay: ActiveOverlay,
        return_focus: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.return_focus = return_focus;
        self.session = next_file_search();
        self.files.clear();
        self.entries.clear();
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
        self.text_search.cancel();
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
        let overlay = overlay_of(&text);
        if overlay_of(&std::mem::replace(&mut self.typed, text.clone())) != overlay {
            self.files.clear();
            self.entries.clear();
        }
        let rest = text.get(1..).unwrap_or_default();
        match overlay {
            ActiveOverlay::CommandPalette => {
                let level = self.state.read(cx).window_mode;
                self.entries = self
                    .command_target(window, cx)
                    .map_or_else(Vec::new, |target| {
                        Entry::commands(
                            rest.trim(),
                            &self.recent_commands,
                            level,
                            &target,
                            window,
                            cx,
                        )
                    });
            }
            ActiveOverlay::GoToLine => {
                self.entries = vec![Entry::line(rest.trim(), self.active_code(cx))]
            }
            ActiveOverlay::QuickAccess => {
                self.entries = self
                    .command_target(window, cx)
                    .map_or_else(Vec::new, |target| Entry::help(&target, window, cx));
            }
            ActiveOverlay::GoToSymbol => self.find_symbols(rest.trim().to_owned(), window, cx),
            ActiveOverlay::QuickSearch => self.find_text(rest.to_owned(), window, cx),
            _ => self.find_files(&text, window, cx),
        }
        self.pick(0, cx);
    }

    fn command_target(&self, window: &Window, cx: &Context<Self>) -> Option<FocusHandle> {
        let root = self.state.read(cx).root_focus_handle.clone()?;
        let code = self.active_code(cx).map(|code| code.focus);
        let mut places = code.into_iter().chain(self.return_focus.clone());
        places
            .find(|place| root.contains(place, window))
            .or(Some(root))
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
                    found.map(|(hits, cut)| (Entry::text_matches(&hits, &query), cut))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                (this.entries, this.note) = match found {
                    Ok((entries, cut)) => {
                        let cut = cut || entries.len() >= MAX_ROWS;
                        let note = "There are more results. Type more to narrow the search.";
                        (entries, cut.then_some(note))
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
        if std::mem::take(&mut self.enter_when_found) {
            self.enter(window, cx);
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

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replaces_all = self.typed.starts_with(['@', '%']);
        if self.is_listing && (replaces_all || self.picked < self.files.len().max(1)) {
            self.enter_when_found = true;
        } else {
            self.run(self.picked, window, cx);
        }
    }

    fn run(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.entries.get(index).and_then(|entry| entry.run.clone()) else {
            return;
        };
        if let Run::Type(prefix) = run {
            return self.retype(prefix, window, cx);
        }
        self.state.update(cx, |state, cx| {
            state.overlay = None;
            match &run {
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
                Run::GoToLine(_) | Run::Command(_) | Run::Type(_) => {}
            }
            cx.notify();
        });
        match run {
            Run::Command(command) => {
                self.recent_commands.retain(|it| *it != command.label);
                self.recent_commands.push_front(command.label);
                self.recent_commands.truncate(MAX_RECENT_COMMANDS);
                if let Some(target) = self.command_target(window, cx) {
                    window.defer(cx, move |window, cx| {
                        target.dispatch_action(command.action, window, cx);
                    });
                }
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
