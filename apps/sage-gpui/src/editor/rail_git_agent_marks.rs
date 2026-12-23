//! Which agent changed a file that is not committed yet, and which one works in the open folder.

use std::collections::{HashMap, HashSet};

use gpui::{AppContext as _, Context, Entity, SharedString, Task};
use sage_acp_store::ListedThread;
use sage_domain::resource::ResourceRef;
use sage_ui_model::HarnessMark;

use crate::agent::{agent_name, binding_brand};
use crate::state::WorkbenchState;
use crate::ui::Status;

use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::GitRailState;

#[derive(Default)]
pub(super) struct AgentMarks {
    files: HashMap<ResourceRef, (HarnessMark, String)>,
    read: Option<Task<()>>,
    is_outdated: bool,
}

impl AgentMarks {
    pub(super) fn of(&self, file: &ResourceRef) -> Option<&(HarnessMark, String)> {
        self.files.get(file)
    }
}

pub(super) fn agent_look(binding: &str, state: &WorkbenchState) -> (HarnessMark, SharedString) {
    let agent = agent_name(state, binding).unwrap_or_else(|| binding.to_owned().into());
    let brand = binding_brand(binding, &state.harnesses);
    let mark = HarnessMark::from_harness(brand, &agent, Some(binding));
    (mark, agent)
}

pub(super) fn thread_working_here(state: &WorkbenchState) -> Option<&ListedThread> {
    let open = &state.active_project.as_ref()?.id;
    let rows = state.thread_list().rows().iter();
    let mut here = rows.filter(|row| row.thread.project_id == *open);
    let working = here.find(|row| state.listed_thread_status(row) == Some(Status::Running))?;
    Some(&working.thread)
}

impl GitRailState {
    pub(super) fn load_agent_marks(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        if self.agent_marks.read.is_some() {
            self.agent_marks.is_outdated = true;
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
                edits
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |(path, edit)| {
                        let file = ResourceRef {
                            root_id: root_id.clone(),
                            relative_path: path,
                        };
                        (file, edit)
                    })
            });
            edits.collect::<Vec<_>>()
        });
        self.agent_marks.read = Some(cx.spawn(async move |rail, cx| {
            let edits = read.await;
            let _ = rail.update(cx, |rail, cx| {
                let state = rail.state.read(cx);
                let marks = edits.into_iter().map(|(file, edit)| {
                    let (mark, agent) = agent_look(&edit.binding_id, state);
                    let chat = state.shown_chat_title(&edit.chat_id);
                    (file, (mark, format!("Changed by {agent} in “{chat}”")))
                });
                let marks = marks.collect();
                let last = std::mem::take(&mut rail.git.agent_marks);
                rail.git.agent_marks.files = marks;
                if last.is_outdated {
                    rail.git.load_agent_marks(&rail.state, cx);
                }
                cx.notify();
            });
        }));
    }
}
