use std::ops::Range;

use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_ui_model::HarnessMark;
use sage_workspace::path_index::query::Ranked;

use super::search::Row;
use crate::platform::label;
use crate::shell::chat_search_text::find_case_insensitive_match_ranges;
use crate::shell::commands::{CommandId, filter_commands_for_mode};
use crate::state::WorkbenchState;
use crate::ui::Status;

#[derive(Clone, Default)]
pub(super) struct Entry {
    pub(super) icon: Option<EntryIcon>,
    pub(super) label: String,
    pub(super) matches: Vec<Range<usize>>,
    pub(super) detail: String,
    pub(super) group: Option<&'static str>,
    pub(super) mark: Option<HarnessMark>,
    pub(super) shortcut: &'static str,
    pub(super) run: Option<Run>,
}

#[derive(Clone)]
pub(super) enum EntryIcon {
    File,
    Status(Option<Status>),
}

#[derive(Clone)]
pub(super) enum Run {
    OpenFile(ResourceRef, Option<usize>),
    OpenThread { project: String, chat: String },
    Command(CommandId),
    GoToLine(usize),
    Type(&'static str),
}

impl Entry {
    pub(super) fn file(file: Ranked, line: Option<usize>, state: &WorkbenchState) -> Self {
        let start = file.relative_path.rfind('/').map_or(0, |slash| slash + 1);
        let mut at = 0;
        let mut matches: Vec<Range<usize>> = Vec::new();
        for (byte, letter) in file.relative_path.char_indices() {
            if byte >= start && file.positions.binary_search(&at).is_ok() {
                let found = byte - start..byte - start + letter.len_utf8();
                match matches.last_mut() {
                    Some(last) if last.end == found.start => last.end = found.end,
                    _ => matches.push(found),
                }
            }
            at += letter.len_utf16() as u32;
        }
        let resource = ResourceRef {
            root_id: file.root_id,
            relative_path: file.relative_path,
        };
        let shown = state.disambiguated_resource_path(&resource);
        let folder = shown.rsplit_once('/').map_or("", |(folder, _)| folder);
        Self {
            icon: Some(EntryIcon::File),
            label: resource.relative_path[start..].to_owned(),
            matches,
            detail: folder.to_owned(),
            run: Some(Run::OpenFile(resource, line)),
            ..Default::default()
        }
    }

    pub(super) fn thread(thread: Row) -> Self {
        Self {
            icon: Some(EntryIcon::Status(thread.status)),
            matches: thread.title_matches,
            detail: thread.hit.project_name,
            mark: thread.mark,
            run: Some(Run::OpenThread {
                project: thread.hit.project_id,
                chat: thread.hit.chat_id,
            }),
            label: thread.hit.title,
            ..Default::default()
        }
    }

    pub(super) fn commands(query: &str, state: &WorkbenchState) -> Vec<Self> {
        filter_commands_for_mode(query, Some(state.window_mode))
            .into_iter()
            .map(|command| Self {
                label: command.label.to_owned(),
                matches: find_case_insensitive_match_ranges(command.label, query),
                shortcut: command.shortcut,
                run: Some(Run::Command(command.id)),
                ..Default::default()
            })
            .collect()
    }

    pub(super) fn line(line: &str, state: &WorkbenchState) -> Self {
        let in_file = state.window_mode == WorkbenchWindowMode::Editor
            && state.active_editor_file().is_some();
        let line = line.parse().ok().filter(|line| *line > 0);
        Self {
            label: match line {
                _ if !in_file => "Open a file in the Editor first to go to a line.".to_owned(),
                Some(line) => format!("Go to line {line}."),
                None => "Type a line number to go to.".to_owned(),
            },
            run: line.filter(|_| in_file).map(Run::GoToLine),
            ..Default::default()
        }
    }

    pub(super) fn help() -> Vec<Self> {
        [
            ("…", "Go to file", "", label("Cmd+P", "Ctrl+P")),
            (
                ">",
                "Show and run commands",
                ">",
                label("Cmd+Shift+P", "Ctrl+Shift+P"),
            ),
            (":", "Go to line", ":", label("Cmd+G", "Ctrl+G")),
        ]
        .map(|(typed, detail, prefix, shortcut)| Self {
            label: typed.to_owned(),
            detail: detail.to_owned(),
            shortcut,
            run: Some(Run::Type(prefix)),
            ..Default::default()
        })
        .into()
    }
}

pub(super) fn split_line(text: &str) -> (&str, Option<usize>) {
    match text.rsplit_once(':') {
        Some((name, line)) if line.is_empty() => (name, None),
        Some((name, line)) => match line.trim().parse() {
            Ok(line) => (name, Some(line)),
            Err(_) => (text, None),
        },
        None => (text, None),
    }
}
