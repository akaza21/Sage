//! Per-project terminal authority validating each terminal against its owning project generation.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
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
    active_project: String,
    /// Per-project live generation map. Switching the active UI project never
    /// invalidates other live projects; only explicit removal or reload does.
    live_projects: HashMap<String, u64>,
    next_generation: u64,
}

/// Shared per-project authority enforced by `GpuiTerminalAuthority::lock_project`.
///
/// Authorizes every terminal against its own owning `(project_id, generation)`
/// even while another project is temporarily active in the UI, and invalidates
/// a project only when it is removed or reloaded.
#[derive(Clone, Debug)]
pub struct TerminalProjectAuthority {
    inner: Arc<Mutex<AuthorityState>>,
}

impl TerminalProjectAuthority {
    pub fn new(initial_project_id: Option<&str>) -> Self {
        let project = normalize_project_key(initial_project_id).to_owned();
        let mut live_projects = HashMap::new();
        live_projects.insert(project.clone(), 0);
        Self {
            inner: Arc::new(Mutex::new(AuthorityState {
                active_project: project,
                live_projects,
                next_generation: 1,
            })),
        }
    }

    pub fn active_project_key(&self) -> String {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.active_project.clone()
    }

    /// Switches the active UI project without revoking other live projects.
    /// Returns `Some((project, generation))` when the active project changed.
    pub fn sync_project(
        &self,
        next_project_id: Option<&str>,
    ) -> Option<(SageProjectId, ProjectGeneration)> {
        let target = normalize_project_key(next_project_id);
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.active_project == target {
            return None;
        }
        guard.active_project = target.to_owned();
        let gen_num = if let Some(&existing) = guard.live_projects.get(target) {
            existing
        } else {
            let next = guard.next_generation;
            guard.next_generation = guard.next_generation.saturating_add(1);
            guard.live_projects.insert(target.to_owned(), next);
            next
        };
        let pid = SageProjectId::parse(target.to_owned()).ok()?;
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
            .get(&guard.active_project)
            .ok_or(TerminalError::InvalidScope)?;
        let project = SageProjectId::parse(guard.active_project.clone())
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
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let &live_gen = guard
            .live_projects
            .get(project.as_str())
            .ok_or(TerminalError::InvalidScope)?;
        let expected_gen =
            ProjectGeneration::new(live_gen).map_err(|_| TerminalError::InvalidScope)?;
        if expected_gen == generation {
            Ok(())
        } else {
            Err(TerminalError::InvalidScope)
        }
    }

    /// Revokes a removed project's authority without affecting other projects.
    pub fn remove_project(&self, project_id: &str) -> Option<SageProjectId> {
        if project_id == HOME_TERMINAL_PROJECT_ID {
            return None;
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.live_projects.remove(project_id)?;
        if guard.active_project == project_id {
            guard.active_project = HOME_TERMINAL_PROJECT_ID.to_owned();
            if !guard.live_projects.contains_key(HOME_TERMINAL_PROJECT_ID) {
                let next = guard.next_generation;
                guard.next_generation = guard.next_generation.saturating_add(1);
                guard
                    .live_projects
                    .insert(HOME_TERMINAL_PROJECT_ID.to_owned(), next);
            }
        }
        SageProjectId::parse(project_id.to_owned()).ok()
    }

    /// Bumps a reloaded project's generation so its prior terminals fail authorization.
    pub fn reload_project(&self, project_id: &str) -> Option<(SageProjectId, ProjectGeneration)> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let next = guard.next_generation;
        guard.next_generation = guard.next_generation.saturating_add(1);
        guard.live_projects.insert(project_id.to_owned(), next);
        let pid = SageProjectId::parse(project_id.to_owned()).ok()?;
        let generation = ProjectGeneration::new(next).ok()?;
        Some((pid, generation))
    }

    /// Revokes any previously registered project no longer present in `live_ids`
    /// (always keeping `HOME_TERMINAL_PROJECT_ID` and the current active project).
    pub fn reconcile_live_projects(&self, live_ids: &[String]) -> Vec<SageProjectId> {
        let live_set: HashSet<&str> = live_ids.iter().map(String::as_str).collect();
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stale_keys: Vec<String> = guard
            .live_projects
            .keys()
            .filter(|k| {
                k.as_str() != HOME_TERMINAL_PROJECT_ID
                    && k.as_str() != guard.active_project.as_str()
                    && !live_set.contains(k.as_str())
            })
            .cloned()
            .collect();
        let mut removed = Vec::with_capacity(stale_keys.len());
        for key in stale_keys {
            guard.live_projects.remove(&key);
            if let Ok(pid) = SageProjectId::parse(key) {
                removed.push(pid);
            }
        }
        removed
    }
}
