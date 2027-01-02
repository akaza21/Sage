//! Which agent changed an uncommitted file, whether you also edited it (`"You + <Agent>"`),
//! and which agent is currently working in the open folder.

use std::collections::{HashMap, HashSet};

use gpui::{AppContext as _, Context, Entity, SharedString, Task};
use sage_acp_store::ListedThread;
use sage_core::time::now_millis;
use sage_domain::resource::ResourceRef;
use sage_ui_model::HarnessMark;

use sage_gpui_core::agent_shared::chat_brand::binding_mark;
use sage_gpui_core::state::{EditorTabKind, WorkbenchState};
use sage_gpui_core::ui::Status;
use sage_gpui_core::workbench_shared::agent_name;

use super::rail::{EditorRail, project_and_runtime};

/// Grace window (ms) between an agent edit timestamp and a newer filesystem mtime before
/// classifying an external on-disk modification as a human follow-up edit.
pub const HUMAN_EDIT_MTIME_GRACE_MS: i64 = 2_000;

/// Attribution of an uncommitted file in Editor's Source Control rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileEditAttribution {
    HumanOnly,
    AgentOnly {
        agent_name: String,
        chat_title: String,
    },
    Mixed {
        agent_name: String,
        chat_title: String,
    },
}

impl FileEditAttribution {
    pub fn badge_label(&self) -> Option<String> {
        match self {
            Self::Mixed { agent_name, .. } => Some(format!("You + {agent_name}")),
            Self::HumanOnly | Self::AgentOnly { .. } => None,
        }
    }

    pub fn tooltip_label(&self) -> Option<String> {
        match self {
            Self::HumanOnly => None,
            Self::AgentOnly {
                agent_name,
                chat_title,
            } => Some(format!("Changed by {agent_name} in “{chat_title}”")),
            Self::Mixed {
                agent_name,
                chat_title,
            } => Some(format!("Edited by you and {agent_name} in “{chat_title}”")),
        }
    }
}

/// Pure classifier distinguishing human-only, agent-only, and mixed (`"You + <Agent>"`) edits
/// for an uncommitted file.
pub fn classify_file_edit_attribution(
    agent_edited_at_ms: Option<i64>,
    agent_name: Option<&str>,
    chat_title: Option<&str>,
    editor_dirty: bool,
    human_saved_at_ms: Option<i64>,
    disk_modified_ms: Option<i64>,
) -> FileEditAttribution {
    let Some(agent_ms) = agent_edited_at_ms else {
        return FileEditAttribution::HumanOnly;
    };
    let agent = agent_name.unwrap_or("Agent").to_owned();
    let chat = chat_title.unwrap_or("Chat").to_owned();
    let edited_by_human_after_agent = editor_dirty
        || human_saved_at_ms.is_some_and(|saved| saved > agent_ms)
        || disk_modified_ms
            .is_some_and(|mtime| mtime > agent_ms.saturating_add(HUMAN_EDIT_MTIME_GRACE_MS));
    if edited_by_human_after_agent {
        FileEditAttribution::Mixed {
            agent_name: agent,
            chat_title: chat,
        }
    } else {
        FileEditAttribution::AgentOnly {
            agent_name: agent,
            chat_title: chat,
        }
    }
}

#[derive(Clone)]
pub(super) struct FileEditMark {
    pub(super) mark: HarnessMark,
    pub(super) attribution: FileEditAttribution,
}

#[derive(Default)]
pub(super) struct AgentMarks {
    files: HashMap<ResourceRef, FileEditMark>,
    human_saved_at: HashMap<ResourceRef, i64>,
    last_save_rev: u64,
    last_dirty: HashSet<ResourceRef>,
    read: Option<Task<()>>,
    is_outdated: bool,
}

impl AgentMarks {
    pub(super) fn of(&self, file: &ResourceRef) -> Option<&FileEditMark> {
        self.files.get(file)
    }

    /// Tracks Editor dirty buffers and saves so subsequent human edits immediately upgrade an
    /// agent-edited file to `"You + <Agent>"`, returning `true` when marks should reload.
    pub(super) fn observe_editor_edits(&mut self, state: &WorkbenchState) -> bool {
        let active_pid = state.active_project.as_ref().map(|p| p.id.as_str());
        let dirty: HashSet<ResourceRef> = state
            .every_editor_tab()
            .filter_map(|tab| match &tab.kind {
                EditorTabKind::File {
                    project_id,
                    resource,
                    dirty: true,
                } if Some(project_id.as_str()) == active_pid => Some(resource.clone()),
                _ => None,
            })
            .collect();
        let save_changed = state.editor_save_revision != self.last_save_rev;
        if save_changed {
            let saved_at = now_millis();
            for resource in &self.last_dirty {
                if !dirty.contains(resource) {
                    self.human_saved_at.insert(resource.clone(), saved_at);
                }
            }
            if let Some((pid, active)) = state.active_editor_file()
                && Some(pid) == active_pid
                && !active.is_untitled()
            {
                self.human_saved_at.insert(active.clone(), saved_at);
            }
            self.last_save_rev = state.editor_save_revision;
        }
        let dirty_changed = dirty != self.last_dirty;
        self.last_dirty = dirty;
        let current_changed: HashSet<&ResourceRef> = state
            .repositories
            .roots
            .iter()
            .flat_map(|r| &r.changes)
            .map(|c| &c.resource)
            .collect();
        self.human_saved_at
            .retain(|res, _| current_changed.contains(res));
        save_changed || dirty_changed
    }

    pub(super) fn load(&mut self, state: &Entity<WorkbenchState>, cx: &mut Context<EditorRail>) {
        if self.read.is_some() {
            self.is_outdated = true;
            return;
        }
        let Some((project_id, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let roots = state.read(cx).repositories.roots.iter();
        let changed: Vec<(String, HashSet<String>)> = roots
            .filter(|root| !root.changes.is_empty())
            .map(|root| {
                let files = root.changes.iter();
                let paths = files.map(|file| file.resource.relative_path.clone());
                (root.root_id.clone(), paths.collect())
            })
            .collect();
        let read = cx.background_spawn(async move {
            let edits = changed.into_iter().flat_map(|(root_id, paths)| {
                let edits = runtime.uncommitted_agent_edits(&project_id, &root_id, &paths);
                let runtime = &runtime;
                let project_id = &project_id;
                edits
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |(path, edit)| {
                        let file = ResourceRef {
                            root_id: root_id.clone(),
                            relative_path: path,
                        };
                        let disk_modified_ms = runtime
                            .stat_editor_file_on_disk(project_id, &file)
                            .ok()
                            .flatten()
                            .and_then(|stat| stat.modified_nanos)
                            .and_then(|ns| i64::try_from(ns / 1_000_000).ok());
                        (file, edit, disk_modified_ms)
                    })
                    .collect::<Vec<_>>()
            });
            edits.collect::<Vec<_>>()
        });
        self.read = Some(cx.spawn(async move |rail, cx| {
            let edits = read.await;
            let _ = rail.update(cx, |rail, cx| {
                let state = rail.state.read(cx);
                let marks: HashMap<ResourceRef, FileEditMark> = edits
                    .into_iter()
                    .map(|(file, edit, disk_modified_ms)| {
                        let (mark, agent) = agent_look(&edit.binding_id, state);
                        let chat = state.shown_chat_title(&edit.chat_id);
                        let is_dirty = rail.git.agent_marks.last_dirty.contains(&file);
                        let saved_at = rail.git.agent_marks.human_saved_at.get(&file).copied();
                        let attribution = classify_file_edit_attribution(
                            Some(edit.edited_at),
                            Some(agent.as_ref()),
                            Some(&chat),
                            is_dirty,
                            saved_at,
                            disk_modified_ms,
                        );
                        (file, FileEditMark { mark, attribution })
                    })
                    .collect();
                let outdated = std::mem::take(&mut rail.git.agent_marks.is_outdated);
                rail.git.agent_marks.read = None;
                rail.git.agent_marks.files = marks;
                if outdated {
                    rail.git.agent_marks.load(&rail.state, cx);
                }
                cx.notify();
            });
        }));
    }
}

pub(super) fn agent_look(binding: &str, state: &WorkbenchState) -> (HarnessMark, SharedString) {
    let agent = agent_name(state, binding).unwrap_or_else(|| binding.to_owned().into());
    (binding_mark(binding, &state.harnesses), agent)
}

pub(super) fn thread_working_here(state: &WorkbenchState) -> Option<&ListedThread> {
    let open = &state.active_project.as_ref()?.id;
    let rows = state.thread_list().rows().iter();
    let mut here = rows.filter(|row| row.thread.project_id == *open);
    let working = here.find(|row| state.listed_thread_status(row) == Some(Status::Running))?;
    Some(&working.thread)
}
