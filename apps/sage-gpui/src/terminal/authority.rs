//! Per-`(HostId, project_id)` terminal authority validating each terminal against its owning
//! host and project generation.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_host_protocol::id::{HostId, HostScoped};
use sage_terminal::{TerminalError, TerminalScope};

pub const HOME_TERMINAL_PROJECT_ID: &str = "sage-home-terminal";

fn normalize_project_key(project_id: Option<&str>) -> &str {
    project_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(HOME_TERMINAL_PROJECT_ID)
}

#[derive(Debug)]
struct AuthorityState {
    active: HostScoped<String>,
    /// Per-`(HostId, project_id)` live generation map. Switching the active UI host or project
    /// never invalidates other live scopes; only explicit removal or reload does.
    live_projects: HashMap<HostScoped<String>, u64>,
    next_generation: u64,
}

/// Shared host-scoped per-project authority enforced before terminal spawn and stream attach.
#[derive(Clone, Debug)]
pub struct TerminalProjectAuthority {
    inner: Arc<Mutex<AuthorityState>>,
}

impl TerminalProjectAuthority {
    pub fn new(initial_project_id: Option<&str>) -> Self {
        Self::new_for_host(HostId::Local, initial_project_id)
    }

    pub fn new_for_host(host_id: HostId, initial_project_id: Option<&str>) -> Self {
        let active = HostScoped::new(
            host_id,
            normalize_project_key(initial_project_id).to_owned(),
        );
        let mut live_projects = HashMap::new();
        live_projects.insert(active.clone(), 0);
        Self {
            inner: Arc::new(Mutex::new(AuthorityState {
                active,
                live_projects,
                next_generation: 1,
            })),
        }
    }

    pub fn active_host_id(&self) -> HostId {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .host_id
    }

    pub fn active_project_key(&self) -> String {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .value
            .clone()
    }

    pub fn active_scope_key(&self) -> HostScoped<String> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .clone()
    }

    pub fn sync_project(
        &self,
        next_project_id: Option<&str>,
    ) -> Option<(SageProjectId, ProjectGeneration)> {
        let host = self.active_host_id();
        self.sync_host_project(host, next_project_id)
    }

    /// Switches the active `(HostId, project_id)` without revoking other live projects.
    pub fn sync_host_project(
        &self,
        host_id: HostId,
        next_project_id: Option<&str>,
    ) -> Option<(SageProjectId, ProjectGeneration)> {
        let target = HostScoped::new(host_id, normalize_project_key(next_project_id).to_owned());
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.active == target {
            return None;
        }
        guard.active = target.clone();
        let gen_num = if let Some(&existing) = guard.live_projects.get(&target) {
            existing
        } else {
            let next = guard.next_generation;
            guard.next_generation = guard.next_generation.saturating_add(1);
            guard.live_projects.insert(target.clone(), next);
            next
        };
        let pid = SageProjectId::parse(target.value).ok()?;
        let generation = ProjectGeneration::new(gen_num).ok()?;
        Some((pid, generation))
    }

    pub fn current_scope(&self) -> Result<TerminalScope, TerminalError> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let gen_num = *guard
            .live_projects
            .get(&guard.active)
            .ok_or(TerminalError::InvalidScope)?;
        let project = SageProjectId::parse(guard.active.value.clone())
            .map_err(|_| TerminalError::InvalidScope)?;
        let generation =
            ProjectGeneration::new(gen_num).map_err(|_| TerminalError::InvalidScope)?;
        Ok(TerminalScope {
            project,
            generation,
            chat: None,
        })
    }

    pub fn authorize(
        &self,
        project: &SageProjectId,
        generation: ProjectGeneration,
    ) -> Result<(), TerminalError> {
        let host = self.active_host_id();
        self.authorize_host(host, project, generation)
    }

    pub fn authorize_host(
        &self,
        host_id: HostId,
        project: &SageProjectId,
        generation: ProjectGeneration,
    ) -> Result<(), TerminalError> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = HostScoped::new(host_id, project.as_str().to_owned());
        let &live_gen = guard
            .live_projects
            .get(&key)
            .ok_or(TerminalError::InvalidScope)?;
        let expected_gen =
            ProjectGeneration::new(live_gen).map_err(|_| TerminalError::InvalidScope)?;
        if expected_gen == generation {
            Ok(())
        } else {
            Err(TerminalError::InvalidScope)
        }
    }

    pub fn remove_project(&self, project_id: &str) -> Option<SageProjectId> {
        let host = self.active_host_id();
        self.remove_host_project(host, project_id)
    }

    pub fn remove_host_project(&self, host_id: HostId, project_id: &str) -> Option<SageProjectId> {
        if project_id == HOME_TERMINAL_PROJECT_ID {
            return None;
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = HostScoped::new(host_id, project_id.to_owned());
        guard.live_projects.remove(&key)?;
        if guard.active == key {
            let home_key = HostScoped::new(host_id, HOME_TERMINAL_PROJECT_ID.to_owned());
            guard.active = home_key.clone();
            if !guard.live_projects.contains_key(&home_key) {
                let next = guard.next_generation;
                guard.next_generation = guard.next_generation.saturating_add(1);
                guard.live_projects.insert(home_key, next);
            }
        }
        SageProjectId::parse(project_id.to_owned()).ok()
    }

    pub fn reload_project(&self, project_id: &str) -> Option<(SageProjectId, ProjectGeneration)> {
        let host = self.active_host_id();
        self.reload_host_project(host, project_id)
    }

    pub fn reload_host_project(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> Option<(SageProjectId, ProjectGeneration)> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = guard.next_generation;
        guard.next_generation = guard.next_generation.saturating_add(1);
        guard
            .live_projects
            .insert(HostScoped::new(host_id, project_id.to_owned()), next);
        let pid = SageProjectId::parse(project_id.to_owned()).ok()?;
        let generation = ProjectGeneration::new(next).ok()?;
        Some((pid, generation))
    }

    pub fn reconcile_live_projects(&self, live_ids: &[String]) -> Vec<SageProjectId> {
        let host = self.active_host_id();
        self.reconcile_live_host_projects(host, live_ids)
    }

    pub fn reconcile_live_host_projects(
        &self,
        host_id: HostId,
        live_ids: &[String],
    ) -> Vec<SageProjectId> {
        let live_set: HashSet<&str> = live_ids.iter().map(String::as_str).collect();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stale_keys: Vec<HostScoped<String>> = guard
            .live_projects
            .keys()
            .filter(|k| {
                k.host_id == host_id
                    && k.value != HOME_TERMINAL_PROJECT_ID
                    && *k != &guard.active
                    && !live_set.contains(k.value.as_str())
            })
            .cloned()
            .collect();
        let mut removed = Vec::with_capacity(stale_keys.len());
        for key in stale_keys {
            guard.live_projects.remove(&key);
            if let Ok(pid) = SageProjectId::parse(key.value) {
                removed.push(pid);
            }
        }
        removed
    }
}
