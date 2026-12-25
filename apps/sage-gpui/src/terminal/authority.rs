use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_core::sync::lock;
use sage_terminal::{TerminalError, TerminalScope};

pub const HOME_TERMINAL_PROJECT_ID: &str = "sage-home-terminal";

fn project_key(project_id: Option<&str>) -> String {
    project_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(HOME_TERMINAL_PROJECT_ID)
        .to_owned()
}

#[derive(Debug, Default)]
struct AuthorityState {
    active_project: String,
    live_projects: HashMap<String, u64>,
    last_generation: u64,
}

impl AuthorityState {
    fn next_generation(&mut self) -> u64 {
        self.last_generation += 1;
        self.last_generation
    }

    fn generation(&self, project_id: &str) -> Result<ProjectGeneration, TerminalError> {
        let live = self.live_projects.get(project_id);
        live.and_then(|generation| ProjectGeneration::new(*generation).ok())
            .ok_or(TerminalError::InvalidScope)
    }

    fn active_scope(&self) -> Result<TerminalScope, TerminalError> {
        Ok(TerminalScope {
            project: SageProjectId::parse(self.active_project.clone())
                .map_err(|_| TerminalError::InvalidScope)?,
            generation: self.generation(&self.active_project)?,
            chat: None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct TerminalProjectAuthority {
    inner: Arc<Mutex<AuthorityState>>,
}

impl TerminalProjectAuthority {
    pub fn new(initial_project_id: Option<&str>) -> Self {
        let active_project = project_key(initial_project_id);
        let inner = AuthorityState {
            live_projects: HashMap::from([(active_project.clone(), 0)]),
            active_project,
            last_generation: 0,
        };
        Self {
            inner: Arc::new(Mutex::new(inner)),
        }
    }

    pub fn active_project_key(&self) -> String {
        lock(&self.inner).active_project.clone()
    }

    pub fn sync_project(&self, next_project_id: Option<&str>) -> Option<TerminalScope> {
        let target = project_key(next_project_id);
        let mut state = lock(&self.inner);
        if state.active_project == target {
            return None;
        }
        if !state.live_projects.contains_key(&target) {
            let generation = state.next_generation();
            state.live_projects.insert(target.clone(), generation);
        }
        state.active_project = target;
        state.active_scope().ok()
    }

    pub fn current_scope(&self) -> Result<TerminalScope, TerminalError> {
        lock(&self.inner).active_scope()
    }

    pub fn authorize(
        &self,
        project: &SageProjectId,
        generation: ProjectGeneration,
    ) -> Result<(), TerminalError> {
        let live = lock(&self.inner).generation(project.as_str())?;
        (live == generation)
            .then_some(())
            .ok_or(TerminalError::InvalidScope)
    }

    pub fn reload_project(&self, project_id: &str) {
        let mut state = lock(&self.inner);
        let generation = state.next_generation();
        state
            .live_projects
            .insert(project_id.to_owned(), generation);
    }

    pub fn reconcile_live_projects(&self, live_ids: &[String]) -> Vec<String> {
        let mut state = lock(&self.inner);
        let active = state.active_project.clone();
        let removed = state.live_projects.extract_if(|id, _| {
            id != HOME_TERMINAL_PROJECT_ID && *id != active && !live_ids.contains(id)
        });
        removed.map(|(id, _)| id).collect()
    }
}
