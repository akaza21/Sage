use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_core::sync::lock;
use sage_host_protocol::id::{HostId, HostScoped};
use sage_terminal::{TerminalError, TerminalScope};

pub const HOME_TERMINAL_PROJECT_ID: &str = "sage-home-terminal";

fn project_key(project_id: Option<&str>) -> String {
    project_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(HOME_TERMINAL_PROJECT_ID)
        .to_owned()
}

#[derive(Debug)]
struct AuthorityState {
    active: HostScoped<String>,
    live_projects: HashMap<HostScoped<String>, u64>,
    last_generation: u64,
}

impl AuthorityState {
    fn next_generation(&mut self) -> u64 {
        self.last_generation += 1;
        self.last_generation
    }

    fn generation(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Result<ProjectGeneration, TerminalError> {
        let key = HostScoped::new(host_id, project_id.to_owned());
        let live = self.live_projects.get(&key);
        live.and_then(|generation| ProjectGeneration::new(*generation).ok())
            .ok_or(TerminalError::InvalidScope)
    }

    fn active_scope(&self) -> Result<TerminalScope, TerminalError> {
        Ok(TerminalScope {
            project: SageProjectId::parse(self.active.value.clone())
                .map_err(|_| TerminalError::InvalidScope)?,
            generation: self.generation(self.active.host_id, &self.active.value)?,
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
        Self::new_for_host(HostId::Local, initial_project_id)
    }

    pub fn new_for_host(host_id: HostId, initial_project_id: Option<&str>) -> Self {
        let active = HostScoped::new(host_id, project_key(initial_project_id));
        let inner = AuthorityState {
            live_projects: HashMap::from([(active.clone(), 0)]),
            active,
            last_generation: 0,
        };
        Self {
            inner: Arc::new(Mutex::new(inner)),
        }
    }

    pub fn active_host_id(&self) -> HostId {
        lock(&self.inner).active.host_id
    }

    pub fn active_project_key(&self) -> String {
        lock(&self.inner).active.value.clone()
    }

    pub fn active_scope_key(&self) -> HostScoped<String> {
        lock(&self.inner).active.clone()
    }

    pub fn sync_project(&self, next_project_id: Option<&str>) -> Option<TerminalScope> {
        let host_id = self.active_host_id();
        self.sync_host_project(host_id, next_project_id)
    }

    pub fn sync_host_project(
        &self,
        host_id: HostId,
        next_project_id: Option<&str>,
    ) -> Option<TerminalScope> {
        let target = HostScoped::new(host_id, project_key(next_project_id));
        let mut state = lock(&self.inner);
        if state.active == target {
            return None;
        }
        if !state.live_projects.contains_key(&target) {
            let generation = state.next_generation();
            state.live_projects.insert(target.clone(), generation);
        }
        state.active = target;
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
        let host_id = self.active_host_id();
        self.authorize_host(host_id, project, generation)
    }

    pub fn authorize_host(
        &self,
        host_id: HostId,
        project: &SageProjectId,
        generation: ProjectGeneration,
    ) -> Result<(), TerminalError> {
        let live = lock(&self.inner).generation(host_id, project.as_str())?;
        (live == generation)
            .then_some(())
            .ok_or(TerminalError::InvalidScope)
    }

    pub fn reload_project(&self, project_id: &str) {
        let host_id = self.active_host_id();
        self.reload_host_project(host_id, project_id);
    }

    pub fn reload_host_project(&self, host_id: HostId, project_id: &str) {
        let mut state = lock(&self.inner);
        let generation = state.next_generation();
        state
            .live_projects
            .insert(HostScoped::new(host_id, project_id.to_owned()), generation);
    }

    pub fn reconcile_live_projects(&self, live_ids: &[String]) -> Vec<String> {
        let host_id = self.active_host_id();
        self.reconcile_live_host_projects(host_id, live_ids)
    }

    pub fn reconcile_live_host_projects(
        &self,
        host_id: HostId,
        live_ids: &[String],
    ) -> Vec<String> {
        let mut state = lock(&self.inner);
        let active = state.active.clone();
        let removed = state.live_projects.extract_if(|key, _| {
            key.host_id == host_id
                && key.value != HOME_TERMINAL_PROJECT_ID
                && *key != active
                && !live_ids.contains(&key.value)
        });
        removed.map(|(key, _)| key.value).collect()
    }
}
