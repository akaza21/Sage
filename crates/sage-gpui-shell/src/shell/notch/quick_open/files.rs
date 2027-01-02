use std::time::Duration;

use gpui::{AppContext as _, Context, Window};
use sage_core::error::AppResult;
use sage_workspace::path_index::query::Outcome;
use sage_workspace::search::SearchControl;

use super::entries::{Entry, MAX_ROWS};
use super::{MORE_ROWS, QuickOpen, TYPING_PAUSE};
use crate::shell::chat_search_text::find_case_insensitive_match_ranges;
use sage_gpui_core::runtime::{FileQuery, next_file_search};
use sage_gpui_editor::editor::symbols::document_symbols;

const MAX_FILES: usize = 12;
const FILES_AFTER_RECENT: usize = 4;
const COLD_INDEX_DEBOUNCE: Duration = Duration::from_millis(40);
const MAX_SYMBOL_SCAN_BYTES: usize = 2 * 1024 * 1024;

impl QuickOpen {
    pub(super) fn find_files(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (name, line) = split_line(text);
        let name = name.trim().to_owned();
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        self.chats.begin(state, name.clone());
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
        let is_warm = project
            .as_deref()
            .is_some_and(|pid| self.warm_project.as_deref() == Some(pid));
        let debounce = (!is_warm && !name.is_empty()).then_some(COLD_INDEX_DEBOUNCE);
        let session = self.session;
        let search = move || FileQuery {
            text: name.clone(),
            limit,
            generation: Some(next_file_search()),
            session,
            recent: recent.clone(),
        };
        if project.is_none() {
            self.files.clear();
            self.note = Some("Open a project folder first to search files.");
        }
        self.is_listing = project.is_some();
        self.list_found(cx);
        let chats = self.threads_without_status(cx);
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let statuses = cx.background_spawn({
                let runtime = runtime.clone();
                async move { runtime.load_rail_statuses(chats) }
            });
            if let Some(project) = project {
                if let Some(delay) = debounce {
                    cx.background_executor().timer(delay).await;
                }
                let found = loop {
                    let found = cx.background_spawn({
                        let (runtime, project) = (runtime.clone(), project.clone());
                        let query = search();
                        async move { runtime.find_files(&project, &query) }
                    });
                    match found.await {
                        Ok(Outcome::Superseded) => {
                            cx.background_executor().timer(COLD_INDEX_DEBOUNCE).await;
                        }
                        found => break found,
                    }
                };
                let _ = this.update_in(cx, |this, window, cx| {
                    this.show_files(project, found, line, group, cx);
                    this.finish_listing(window, cx);
                });
            }
            let rails = statuses.await;
            let _ = this.update(cx, |this, cx| this.add_statuses(rails, cx));
        }));
    }

    fn show_files(
        &mut self,
        project: String,
        found: AppResult<Outcome>,
        line: Option<usize>,
        group: &'static str,
        cx: &mut Context<Self>,
    ) {
        match found {
            Ok(Outcome::Ready {
                results, truncated, ..
            }) => {
                self.warm_project = Some(project);
                let state = self.state.read(cx);
                let files = results.into_iter().enumerate();
                self.files = files
                    .map(|(at, file)| Entry {
                        group: (at == 0).then(|| group.into()),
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
        self.list_found(cx);
    }

    pub(super) fn find_cached_symbols(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(code) = self.active_code(cx) else {
            self.note = Some("Open a file in the Editor first to see its symbols.");
            return;
        };
        let symbols = if let Some(cached) = code.symbols {
            self.cached_symbols = Some((code.path, std::sync::Arc::clone(&cached)));
            cached
        } else if let Some((path, cached)) = &self.cached_symbols
            && *path == code.path
        {
            std::sync::Arc::clone(cached)
        } else {
            return self.find_symbols(query.to_owned(), window, cx);
        };
        let group = format!("symbols ({})", symbols.len());
        let wanted = query.to_lowercase();
        let mut entries: Vec<Entry> = symbols
            .iter()
            .filter(|symbol| symbol.name.to_lowercase().contains(&wanted))
            .take(MAX_ROWS)
            .map(|symbol| Entry {
                icon: Some(super::entries::EntryIcon::Symbol {
                    is_type: symbol.is_type(),
                }),
                matches: find_case_insensitive_match_ranges(&symbol.name, query),
                detail: symbol.kind.to_owned(),
                indent: if query.is_empty() { symbol.depth } else { 0 },
                run: Some(super::entries::Run::GoToLine(symbol.line)),
                label: symbol.name.clone(),
                ..Default::default()
            })
            .collect();
        if let Some(first) = entries.first_mut() {
            first.group = Some(group.into());
        }
        self.entries = entries;
        self.is_listing = false;
    }

    pub(super) fn find_symbols(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(code) = self.active_code(cx) else {
            self.note = Some("Open a file in the Editor first to see its symbols.");
            return;
        };
        self.is_listing = true;
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn(async move {
                    let text = if code.text.len() > MAX_SYMBOL_SCAN_BYTES {
                        let end = code.text.floor_char_boundary(MAX_SYMBOL_SCAN_BYTES);
                        code.text.slice(..end).to_string()
                    } else {
                        code.text.to_string()
                    };
                    let symbols = document_symbols(&text, &code.path);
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

    pub(super) fn find_text(&mut self, query: String, window: &mut Window, cx: &mut Context<Self>) {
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
}

fn split_line(text: &str) -> (&str, Option<usize>) {
    let Some((name, place)) = text.split_once(':') else {
        return (text, None);
    };
    match place.split(':').next().map(str::trim) {
        Some("") => (name, None),
        line => match line.and_then(|line| line.parse().ok()) {
            Some(line) => (name, Some(line)),
            None => (text, None),
        },
    }
}
