use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use gpui::{Action, App, SharedString, Window};
use gpui_component::RopeExt as _;
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::error::AppError;
use sage_core::time::now_millis;
use sage_domain::resource::ResourceRef;
use sage_git::clone::repository_name;
use sage_host_protocol::id::HostId;
use sage_ui_model::{ChatRailStatusViewModel, HarnessMark};
use sage_workspace::path_index::query::Ranked;

use super::branches::BranchStep;
use super::layout::{LayoutPart, PLACED, SHOWN};
use crate::shell::chat_search_text::{ChatSearchHitRow, find_case_insensitive_match_ranges};
use crate::shell::command_list::Command;
use crate::shell::commands::{CommandPlaces, commands_for};
use crate::shell::{OpenCommandPalette, OpenQuickOpen, SearchAllText};
use sage_gpui_chat::agent::{binding_mark, format_relative_age};
use sage_gpui_core::runtime::SearchHit;
use sage_gpui_core::state::{WorkbenchState, open_request_attention};
use sage_gpui_core::ui::Status;
use sage_gpui_editor::editor::rail_search_model::{SearchJumpTarget, SearchQueryOptions};
use sage_gpui_editor::editor::rail_search_results::group_search_hits;
use sage_gpui_editor::editor::symbols::DocumentSymbol;
use sage_gpui_editor::editor::{ActiveCode, BranchAction, FileChange, GoToLine, GoToSymbol};

pub(super) const MAX_ROWS: usize = 200;
const MATCHES_PER_FILE: usize = 4;

pub(super) type Rails = HashMap<String, Option<ChatRailStatusViewModel>>;

#[derive(Clone, Default)]
pub(super) struct Entry {
    pub(super) icon: Option<EntryIcon>,
    pub(super) label: String,
    pub(super) matches: Vec<Range<usize>>,
    pub(super) detail: String,
    pub(super) indent: usize,
    pub(super) group: Option<SharedString>,
    pub(super) mark: Option<HarnessMark>,
    pub(super) shortcut: String,
    pub(super) snippet: Option<(String, Vec<Range<usize>>)>,
    pub(super) age: String,
    pub(super) run: Option<Run>,
}

#[derive(Clone)]
pub(super) enum EntryIcon {
    File,
    Status(Option<Status>),
    Artifact(AssetIcon),
    Symbol { is_type: bool },
    Glyph(AssetIcon),
    Layout(LayoutPart),
}

#[derive(Clone)]
pub(super) enum Run {
    OpenFile(ResourceRef, Option<usize>),
    OpenMatch(ResourceRef, SearchJumpTarget),
    OpenThread {
        project: String,
        chat: String,
    },
    OpenArtifact {
        host_id: HostId,
        project_id: String,
        chat_id: String,
        artifact_id: String,
    },
    OpenProject {
        host_id: HostId,
        project_id: String,
        chat_id: Option<String>,
    },
    Command(&'static Command),
    GoToLine(usize),
    Type(&'static str),
    BranchStep(BranchStep),
    Branch(BranchAction),
    ChangeFile(FileChange),
    ChangeLayout(LayoutPart),
    Clone {
        address: String,
        name: String,
    },
}

impl Entry {
    pub(super) fn file(file: Ranked, line: Option<usize>, state: &WorkbenchState) -> Self {
        let start = file.relative_path.rfind('/').map_or(0, |slash| slash + 1);
        let mut matches: Vec<Range<usize>> = Vec::new();
        if !file.positions.is_empty() {
            if file.relative_path.is_ascii() {
                for &pos in &file.positions {
                    let byte = pos as usize;
                    if byte >= start {
                        let rel = byte - start;
                        match matches.last_mut() {
                            Some(last) if last.end == rel => last.end = rel + 1,
                            _ => matches.push(rel..rel + 1),
                        }
                    }
                }
            } else {
                let prefix_utf16: u32 = file.relative_path[..start]
                    .chars()
                    .map(|ch| ch.len_utf16() as u32)
                    .sum();
                let mut at = prefix_utf16;
                let mut cursor = file.positions.partition_point(|&p| p < prefix_utf16);
                for (byte, letter) in file.relative_path[start..].char_indices() {
                    if cursor >= file.positions.len() {
                        break;
                    }
                    if file.positions[cursor] == at {
                        cursor += 1;
                        let found = byte..byte + letter.len_utf8();
                        match matches.last_mut() {
                            Some(last) if last.end == found.start => last.end = found.end,
                            _ => matches.push(found),
                        }
                    }
                    at += letter.len_utf16() as u32;
                }
            }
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

    pub(super) fn threads(
        hits: &[ChatSearchHitRow],
        query: &str,
        rails: &Rails,
        state: &WorkbenchState,
    ) -> Vec<Self> {
        let bindings: HashMap<_, _> = state
            .all_chat_containers()
            .flat_map(|project| &project.rail_chats)
            .filter_map(|chat| Some((chat.id.as_str(), chat.last_binding_id.as_deref()?)))
            .collect();
        let requests = state.open_requests.list();
        let done = state.settled_chat_ids();
        let now = now_millis();
        let rail_of = |chat_id: &str| {
            rails
                .get(chat_id)
                .copied()
                .flatten()
                .or_else(|| state.listed_rail(chat_id))
        };
        let entry = |hit: &ChatSearchHitRow| Self {
            icon: Some(EntryIcon::Status(rail_of(&hit.chat_id).map(|rail| {
                let rail = rail.with_open_request(open_request_attention(requests, &hit.chat_id));
                Status::of_chat(Some(rail), done.contains(&hit.chat_id))
            }))),
            label: hit.title.clone(),
            matches: find_case_insensitive_match_ranges(&hit.title, query),
            detail: hit.project_name.clone(),
            mark: bindings.get(hit.chat_id.as_str()).map(|binding| {
                let host_id = state.host_id_for_chat(&hit.chat_id);
                binding_mark(binding, state.harnesses_on(host_id))
            }),
            run: Some(Run::OpenThread {
                project: hit.project_id.clone(),
                chat: hit.chat_id.clone(),
            }),
            snippet: hit.snippet.clone().map(|snippet| {
                let matches = find_case_insensitive_match_ranges(&snippet, query);
                (snippet, matches)
            }),
            age: format_relative_age(Some(hit.updated_at).filter(|at| *at > 0), now),
            ..Default::default()
        };
        hits.iter().map(entry).collect()
    }

    pub(super) fn thread(&self) -> Option<(&str, &str)> {
        match &self.run {
            Some(Run::OpenThread { project, chat }) => Some((project, chat)),
            _ => None,
        }
    }

    pub(super) fn layout(query: &str, state: &WorkbenchState, cx: &App) -> Vec<Self> {
        let wanted = query.to_lowercase();
        let has_chat = state.editor_chat().is_some();
        let groups: [(&str, &[_]); 2] = [("visibility", &SHOWN), ("side bar position", &PLACED)];
        let entries = groups.into_iter().flat_map(|(group, parts)| {
            parts
                .iter()
                .filter(|(label, part)| {
                    (has_chat || *part != LayoutPart::Chat)
                        && label.to_lowercase().contains(&wanted)
                })
                .enumerate()
                .map(move |(index, (label, part))| Self {
                    icon: Some(EntryIcon::Layout(*part)),
                    label: (*label).to_owned(),
                    matches: find_case_insensitive_match_ranges(label, query),
                    group: (index == 0).then(|| group.into()),
                    shortcut: part.keys(cx),
                    run: Some(Run::ChangeLayout(*part)),
                    ..Default::default()
                })
        });
        entries.collect()
    }

    pub(super) fn commands(
        query: &str,
        recent: &VecDeque<&'static str>,
        places: &CommandPlaces,
        state: &WorkbenchState,
        window: &Window,
    ) -> Vec<Self> {
        let words = query.to_lowercase();
        let place = |label| recent.iter().position(|it| *it == label);
        let mut found: Vec<_> = commands_for(state)
            .filter_map(|command| {
                places.place_of(command.action, window)?;
                let keys = places.shortcut_of(command.action, window);
                let label = command.label.to_lowercase();
                let joined = label.replace(' ', "");
                let fits = |word| label.contains(word) || joined.contains(word);
                (words.split_whitespace().all(fits) || keys.to_lowercase().contains(&words))
                    .then_some((command, keys))
            })
            .collect();
        found.sort_by_key(|(command, _)| {
            let place = place(command.label).unwrap_or(usize::MAX);
            let has_phrase = command.label.to_lowercase().contains(&words);
            (place, !has_phrase, command.label)
        });
        let known = found.iter().filter(|(it, _)| place(it.label).is_some());
        let known = known.count();
        let mut entries: Vec<_> = found
            .into_iter()
            .map(|(command, shortcut)| Self {
                label: command.label.to_owned(),
                matches: find_case_insensitive_match_ranges(command.label, query),
                shortcut,
                run: Some(Run::Command(command)),
                ..Default::default()
            })
            .collect();
        if query.is_empty() && known > 0 {
            entries[0].group = Some("recently used".into());
            if let Some(other) = entries.get_mut(known) {
                other.group = Some("other commands".into());
            }
        }
        entries
    }

    pub(super) fn clone(address: &str) -> Self {
        match repository_name(address) {
            Ok(name) => Self {
                icon: Some(EntryIcon::Glyph(AssetIcon::GitBranch)),
                label: "Clone from URL".to_owned(),
                detail: address.to_owned(),
                run: Some(Run::Clone {
                    address: address.to_owned(),
                    name: name.to_owned(),
                }),
                ..Default::default()
            },
            Err(AppError::InvalidRequest(why)) if !address.is_empty() => Self {
                label: why,
                ..Default::default()
            },
            Err(_) => Self {
                label: "For example https://github.com/owner/project.git".to_owned(),
                ..Default::default()
            },
        }
    }

    pub(super) fn line(typed: &str, code: Option<ActiveCode>) -> Self {
        let Some(code) = code else {
            return Self {
                label: "Open a file in the Editor first to go to a line.".to_owned(),
                ..Default::default()
            };
        };
        let last = code.text.lines_len();
        let line = typed.parse().ok().filter(|line| *line > 0);
        let line = line.map(|line: usize| line.min(last));
        let (at, column) = code.cursor;
        Self {
            label: line.map_or_else(
                || {
                    format!(
                        "Current Line: {at}, Character: {column}. Type a line number between 1 and {last} to navigate to."
                    )
                },
                |line| format!("Go to line {line}."),
            ),
            run: line.map(Run::GoToLine),
            ..Default::default()
        }
    }

    pub(super) fn symbols(symbols: Vec<DocumentSymbol>, query: &str) -> Vec<Self> {
        let group = format!("symbols ({})", symbols.len());
        let wanted = query.to_lowercase();
        let mut entries: Vec<_> = symbols
            .into_iter()
            .filter(|symbol| symbol.name.to_lowercase().contains(&wanted))
            .take(MAX_ROWS)
            .map(|symbol| Self {
                icon: Some(EntryIcon::Symbol {
                    is_type: symbol.is_type(),
                }),
                matches: find_case_insensitive_match_ranges(&symbol.name, query),
                detail: symbol.kind.to_owned(),
                indent: if query.is_empty() { symbol.depth } else { 0 },
                run: Some(Run::GoToLine(symbol.line)),
                label: symbol.name,
                ..Default::default()
            })
            .collect();
        if let Some(first) = entries.first_mut() {
            first.group = Some(group.into());
        }
        entries
    }

    pub(super) fn text_matches(hits: Vec<SearchHit>, query: &str) -> Vec<Self> {
        let query = SearchQueryOptions {
            query: query.to_owned(),
            case_sensitive: false,
            whole_word: false,
            use_regex: false,
        };
        let row = |hit: SearchHit| {
            let lead = hit.preview.len() - hit.preview.trim_start().len();
            let label = hit.preview.trim();
            let start = hit
                .preview_match
                .start
                .saturating_sub(lead)
                .min(label.len());
            let end = hit.preview_match.end.saturating_sub(lead).min(label.len());
            let matches =
                (start < end && label.is_char_boundary(start) && label.is_char_boundary(end))
                    .then_some(start..end)
                    .into_iter()
                    .collect();
            Self {
                matches,
                label: label.to_owned(),
                run: Some(Run::OpenMatch(
                    hit.resource,
                    SearchJumpTarget {
                        line: hit.line_number as usize,
                        found: Some((query.clone(), hit.column_number)),
                        ..Default::default()
                    },
                )),
                ..Default::default()
            }
        };
        let mut entries = Vec::new();
        for mut file in group_search_hits(hits) {
            let first = entries.len();
            file.matches.dedup_by_key(|found| found.hit.line_number);
            entries.extend(
                file.matches
                    .into_iter()
                    .take(MATCHES_PER_FILE)
                    .map(|found| row(found.hit)),
            );
            entries[first].group = Some(file.resource.relative_path.into());
            if entries.len() >= MAX_ROWS {
                break;
            }
        }
        entries
    }

    pub(super) fn help(places: &CommandPlaces, window: &Window) -> Vec<Self> {
        let rows: [(_, _, _, &dyn Action); 5] = [
            ("…", "Go to file", "", &OpenQuickOpen),
            (">", "Show and run commands", ">", &OpenCommandPalette),
            (":", "Go to line", ":", &GoToLine),
            ("@", "Go to symbol", "@", &GoToSymbol),
            ("%", "Search the text of all files", "%", &SearchAllText),
        ];
        rows.map(|(typed, detail, prefix, action)| Self {
            label: typed.to_owned(),
            detail: detail.to_owned(),
            shortcut: places.shortcut_of(action, window),
            run: Some(Run::Type(prefix)),
            ..Default::default()
        })
        .into()
    }
}
