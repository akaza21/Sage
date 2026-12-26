use std::collections::BTreeMap;

use gpui::{AppContext as _, Context, Window};
use sage_acp_protocol::contract::SageChatId;
use sage_core::error::AppResult;
use sage_workspace::path_index::query::Outcome;

use super::QuickOpen;
use super::entries::{Entry, split_line};
use crate::runtime::{FileQuery, next_file_search};
use crate::shell::notch::search::Row;

const MAX_FILES: usize = 12;
const FILES_AFTER_RECENT: usize = 4;
const MAX_THREADS: usize = 5;
const MAX_RECENT_THREADS: usize = 3;

impl QuickOpen {
    pub(super) fn find_files(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (name, line) = split_line(text);
        let name = name.trim().to_owned();
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let host_id = state.active_host_id();
        let containers = state.all_chat_containers().cloned().collect();
        self.chats
            .begin_refresh(runtime.clone(), host_id, containers, name.clone());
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
            generation: Some(next_file_search()),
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
                    this.show_files(found, line, group, cx);
                    this.finish_listing(window, cx);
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
        let before = self.files.len();
        match found {
            Ok(Outcome::Ready {
                results, truncated, ..
            }) => {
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
            Ok(Outcome::Superseded) => {
                self.enter_when_found = None;
                return;
            }
            Err(_) => {
                self.files.clear();
                self.note = Some("The files of this project could not be read.");
            }
        }
        if self.picked > 0 && self.picked >= before {
            self.picked = self.picked - before + self.files.len();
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
            group: (at == 0).then(|| "threads".into()),
            ..Entry::thread(thread)
        });
        self.entries = self.files.iter().cloned().chain(threads).collect();
        self.picked = self.picked.min(self.entries.len().saturating_sub(1));
        cx.notify();
        chats
    }
}
