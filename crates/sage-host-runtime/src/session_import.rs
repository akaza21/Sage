//! Background multi-harness session discovery and import job manager.

mod worker;

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use sage_acp_service::import_parsers::{
    DiscoveredExternalSession, claude, codex, pi,
    worktree::{ResolvedImportProject, resolve_import_project},
};
use sage_acp_store::ImportHeadroomState;
use sage_core::{
    error::{AppError, AppResult},
    sync::lock,
};
use sage_host_protocol::{
    event::HostEvent,
    rpc::{
        WireImportHarnessScan, WireImportScanSummary, WireSessionImportState,
        WireSessionImportStatus,
    },
};
use sage_workbench_store::ImportChatStore as _;
use uuid::Uuid;

use crate::local_engine::LocalHostEngine;

const HARNESSES: [(&str, &str); 4] = [
    ("claude-code", "Claude Code"),
    ("codex", "Codex"),
    ("antigravity", "Antigravity"),
    ("pi", "Pi"),
];

impl LocalHostEngine {
    pub fn scan_importable_sessions(
        &self,
        harnesses: Option<Vec<String>>,
        project_ids: Option<Vec<String>>,
    ) -> AppResult<WireImportScanSummary> {
        let selected = resolve_selected_harnesses(harnesses.as_deref(), true);
        let all_roots = self.database().import_project_roots()?;
        let filter_set = project_filter_set(project_ids);
        let cancel = AtomicBool::new(false);
        let mut reports = Vec::with_capacity(selected.len());
        let mut total_new = 0_u32;

        for (harness_id, display_name) in selected {
            let (sessions, _skipped_zst, err) =
                self.discover_for_harness(harness_id, &all_roots, filter_set.as_ref(), &cancel);
            let mut report = WireImportHarnessScan {
                harness_id: harness_id.to_owned(),
                display_name: display_name.to_owned(),
                total_found: sessions.len() as u32,
                new_count: 0,
                already_imported: 0,
                purged_count: 0,
                error: err,
            };
            for s in &sessions {
                match self
                    .database()
                    .lookup_import_source(&s.binding_id, &s.external_session_id)?
                {
                    Some(rec) if rec.purged => report.purged_count += 1,
                    Some(_) => report.already_imported += 1,
                    None => {
                        if self.database().is_import_session_held(
                            &s.binding_id,
                            &s.external_session_id,
                            true,
                        )? {
                            report.already_imported += 1;
                        } else {
                            report.new_count += 1;
                        }
                    }
                }
            }
            total_new = total_new.saturating_add(report.new_count);
            reports.push(report);
        }

        let headroom_reached =
            self.database().check_import_headroom(None)? == ImportHeadroomState::GlobalLimitReached;
        Ok(WireImportScanSummary {
            harnesses: reports,
            total_new,
            headroom_reached,
        })
    }

    pub fn start_session_import(
        &self,
        harnesses: Vec<String>,
        project_ids: Option<Vec<String>>,
        create_missing_projects: bool,
        include_deleted: bool,
    ) -> AppResult<WireSessionImportStatus> {
        let selected = resolve_selected_harnesses(Some(&harnesses), false);
        if selected.is_empty() {
            return Err(AppError::InvalidRequest(
                "Select at least one supported harness to import.".into(),
            ));
        }
        let (initial, cancel) = {
            let mut guard = lock(&self.inner.import_jobs.active);
            if guard.status.state == WireSessionImportState::Running {
                return Ok(guard.status.clone());
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let status = WireSessionImportStatus {
                job_id: Uuid::new_v4().to_string(),
                state: WireSessionImportState::Running,
                ..WireSessionImportStatus::default()
            };
            guard.status = status.clone();
            guard.cancel = Some(Arc::clone(&cancel));
            (status, cancel)
        };
        self.emit(HostEvent::SessionImportProgress(initial.clone()));
        let engine = self.clone();
        let harness_ids: Vec<&'static str> = selected.into_iter().map(|(id, _)| id).collect();
        self.tokio_handle().spawn(async move {
            worker::run_import_job(
                engine,
                initial,
                cancel,
                harness_ids,
                project_ids,
                create_missing_projects,
                include_deleted,
            )
            .await;
        });
        Ok(self.session_import_status())
    }

    pub fn session_import_status(&self) -> WireSessionImportStatus {
        self.inner.import_jobs.current_status()
    }

    pub fn cancel_session_import(&self, job_id: &str) -> WireSessionImportStatus {
        let guard = lock(&self.inner.import_jobs.active);
        if guard.status.state == WireSessionImportState::Running
            && (job_id.is_empty() || guard.status.job_id == job_id)
            && let Some(flag) = guard.cancel.as_ref()
        {
            flag.store(true, Ordering::Release);
        }
        guard.status.clone()
    }

    pub(super) fn discover_for_harness(
        &self,
        harness_id: &str,
        all_roots: &[(String, PathBuf)],
        project_filter: Option<&HashSet<String>>,
        cancel: &AtomicBool,
    ) -> (Vec<DiscoveredExternalSession>, u32, Option<String>) {
        let cfg = self.acp().import_config_dir(harness_id);
        let (mut sessions, skipped_zst, err) = match harness_id {
            "claude-code" => {
                let list = claude::resolve_claude_root(cfg.as_deref())
                    .map(|r| claude::discover_claude_sessions(&r, cancel))
                    .unwrap_or_default();
                (list, 0, None)
            }
            "codex" => {
                let res = codex::resolve_codex_root(cfg.as_deref())
                    .map(|r| codex::discover_codex_sessions(&r, cancel))
                    .unwrap_or_default();
                (res.sessions, res.skipped_unsupported, None)
            }
            "pi" => {
                let list = pi::resolve_pi_root(cfg.as_deref())
                    .map(|r| pi::discover_pi_sessions(&r, cancel))
                    .unwrap_or_default();
                (list, 0, None)
            }
            "antigravity" => {
                let scan_roots: Vec<PathBuf> = all_roots
                    .iter()
                    .filter(|(pid, _)| project_filter.is_none_or(|f| f.contains(pid)))
                    .map(|(_, path)| path.clone())
                    .collect();
                match self
                    .acp()
                    .scan_antigravity_import_sessions(&scan_roots, cancel)
                {
                    Ok(list) => (list, 0, None),
                    Err(e) => (Vec::new(), 0, Some(e.to_string())),
                }
            }
            _ => (Vec::new(), 0, None),
        };
        if let Some(filter) = project_filter {
            sessions.retain(|s| {
                matches!(
                    resolve_import_project(s.source_cwd.as_deref(), all_roots, false),
                    ResolvedImportProject::Existing(pid) if filter.contains(&pid)
                )
            });
        }
        (sessions, skipped_zst, err)
    }
}

fn resolve_selected_harnesses(
    requested: Option<&[String]>,
    default_all: bool,
) -> Vec<(&'static str, &'static str)> {
    let Some(list) = requested.filter(|l| !l.is_empty()) else {
        return if default_all {
            HARNESSES.to_vec()
        } else {
            Vec::new()
        };
    };
    let mut seen = HashSet::new();
    list.iter()
        .filter_map(|id| {
            HARNESSES
                .iter()
                .copied()
                .find(|(hid, _)| hid == id && seen.insert(*hid))
        })
        .collect()
}

pub(super) fn project_filter_set(project_ids: Option<Vec<String>>) -> Option<HashSet<String>> {
    let set: HashSet<String> = project_ids?
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    (!set.is_empty()).then_some(set)
}
