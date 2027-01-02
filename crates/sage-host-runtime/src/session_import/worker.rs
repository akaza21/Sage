//! Background Tokio worker loop for cooperative multi-harness session import.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use sage_acp_service::import_parsers::{
    DiscoveredExternalSession, ImportParserError, ParsedImportedSession, claude, codex, pi,
    worktree::{ResolvedImportProject, path_comparison_key, resolve_import_project},
};
use sage_acp_store::ImportHeadroomState;
use sage_core::error::AppError;
use sage_host_protocol::{
    event::HostEvent,
    rpc::{WireSessionImportState, WireSessionImportStatus},
};
use sage_workbench_store::ImportChatStore as _;

use super::project_filter_set;
use crate::local_engine::LocalHostEngine;

const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
const BREATHER_DELAY: Duration = Duration::from_millis(5);
const RESYNC_BATCH: u32 = 10;
const AGY_LOAD_BATCH: usize = 16;

struct ImportStepCtx<'a> {
    roots: &'a [(String, PathBuf)],
    created_projects: &'a HashMap<String, String>,
    create_missing_projects: bool,
    include_deleted: bool,
    cancel: &'a AtomicBool,
}

enum StepOutcome {
    Imported {
        project_id: String,
        new_root: Option<(String, PathBuf)>,
    },
    SkippedExisting,
    SkippedUnsupported,
    SkippedProjectHeadroom,
    GlobalHeadroom,
    Cancelled,
    Failed,
}

fn is_stopped(cancel: &AtomicBool, engine: &LocalHostEngine) -> bool {
    cancel.load(Ordering::Acquire) || engine.inner.is_quitting.load(Ordering::Acquire)
}

pub(super) async fn run_import_job(
    engine: LocalHostEngine,
    mut status: WireSessionImportStatus,
    cancel: Arc<AtomicBool>,
    harnesses: Vec<&'static str>,
    project_ids: Option<Vec<String>>,
    create_missing_projects: bool,
    include_deleted: bool,
) {
    let (mut roots, candidates, skipped_zst) =
        match discover_all(engine.clone(), Arc::clone(&cancel), harnesses, project_ids).await {
            Some(found) => found,
            None => {
                status.state = WireSessionImportState::Failed;
                status.error = Some("Background import worker failed during scan.".into());
                finish_and_emit(&engine, status, HashSet::new());
                return;
            }
        };

    status.total_discovered = candidates.len() as u32;
    status.skipped_unsupported = skipped_zst;
    engine.inner.import_jobs.update_status(&status);
    engine.emit(HostEvent::SessionImportProgress(status.clone()));

    let mut pending = Vec::new();
    for cand in candidates {
        if is_stopped(&cancel, &engine) {
            status.state = WireSessionImportState::Cancelled;
            finish_and_emit(&engine, status, HashSet::new());
            return;
        }
        let held = engine
            .database()
            .is_import_session_held(&cand.binding_id, &cand.external_session_id, include_deleted)
            .unwrap_or(false);
        if held {
            status.skipped_existing += 1;
        } else {
            pending.push(cand);
        }
    }

    let mut agy_loaded: HashMap<String, ParsedImportedSession> = HashMap::new();
    let mut created_projects: HashMap<String, String> = HashMap::new();
    let mut affected_projects: HashSet<String> = HashSet::new();
    let mut since_resync = 0_u32;
    let mut last_emit = Instant::now();

    for idx in 0..pending.len() {
        if is_stopped(&cancel, &engine) {
            status.state = WireSessionImportState::Cancelled;
            break;
        }
        if pending[idx].harness_id == "antigravity"
            && !agy_loaded.contains_key(&pending[idx].external_session_id)
        {
            match preload_antigravity_batch(&engine, &pending[idx..], &cancel).await {
                BatchLoad::Loaded(loaded) => {
                    for session in loaded {
                        agy_loaded.insert(session.external_session_id.clone(), session);
                    }
                }
                BatchLoad::Cancelled => {
                    status.state = WireSessionImportState::Cancelled;
                    break;
                }
                BatchLoad::Failed => {}
            }
        }
        let cand = pending[idx].clone();
        status.current_harness = Some(cand.harness_id.clone());
        let preloaded = (cand.harness_id == "antigravity")
            .then(|| agy_loaded.remove(&cand.external_session_id))
            .flatten();
        let eng = engine.clone();
        let c = Arc::clone(&cancel);
        let roots_snap = roots.clone();
        let cache_snap = created_projects.clone();
        let step = tokio::task::spawn_blocking(move || {
            let ctx = ImportStepCtx {
                roots: &roots_snap,
                created_projects: &cache_snap,
                create_missing_projects,
                include_deleted,
                cancel: &c,
            };
            import_one_session(&eng, &cand, preloaded, &ctx)
        })
        .await;
        match step {
            Ok(StepOutcome::Imported {
                project_id,
                new_root,
            }) => {
                status.imported += 1;
                affected_projects.insert(project_id.clone());
                if let Some((key, path)) = new_root {
                    created_projects.insert(key, project_id.clone());
                    roots.push((project_id, path));
                }
                since_resync += 1;
                if since_resync >= RESYNC_BATCH {
                    engine.emit(HostEvent::Resync);
                    since_resync = 0;
                }
            }
            Ok(StepOutcome::SkippedExisting) => status.skipped_existing += 1,
            Ok(StepOutcome::SkippedUnsupported) => status.skipped_unsupported += 1,
            Ok(StepOutcome::SkippedProjectHeadroom) => status.skipped_headroom += 1,
            Ok(StepOutcome::GlobalHeadroom) => {
                status.skipped_headroom += (pending.len() - idx) as u32;
                status.state = WireSessionImportState::StoppedAtHeadroom;
                break;
            }
            Ok(StepOutcome::Cancelled) => {
                status.state = WireSessionImportState::Cancelled;
                break;
            }
            Ok(StepOutcome::Failed) | Err(_) => status.failed += 1,
        }
        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            engine.inner.import_jobs.update_status(&status);
            engine.emit(HostEvent::SessionImportProgress(status.clone()));
            last_emit = Instant::now();
        }
        tokio::time::sleep(BREATHER_DELAY).await;
    }

    if status.state == WireSessionImportState::Running {
        status.state = if is_stopped(&cancel, &engine) {
            WireSessionImportState::Cancelled
        } else {
            WireSessionImportState::Completed
        };
    }
    status.current_harness = None;
    finish_and_emit(&engine, status, affected_projects);
}

enum BatchLoad {
    Loaded(Vec<ParsedImportedSession>),
    Cancelled,
    Failed,
}

async fn discover_all(
    engine: LocalHostEngine,
    cancel: Arc<AtomicBool>,
    harnesses: Vec<&'static str>,
    project_ids: Option<Vec<String>>,
) -> Option<(Vec<(String, PathBuf)>, Vec<DiscoveredExternalSession>, u32)> {
    let filter = project_filter_set(project_ids);
    tokio::task::spawn_blocking(move || {
        let roots = engine.database().import_project_roots().unwrap_or_default();
        let mut all = Vec::new();
        let mut zst = 0_u32;
        for h in harnesses {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let (found, sk, _) = engine.discover_for_harness(h, &roots, filter.as_ref(), &cancel);
            zst = zst.saturating_add(sk);
            all.extend(found);
        }
        all.sort_by_key(|b| std::cmp::Reverse(b.mtime_ms));
        (roots, all, zst)
    })
    .await
    .ok()
}

async fn preload_antigravity_batch(
    engine: &LocalHostEngine,
    remaining: &[DiscoveredExternalSession],
    cancel: &Arc<AtomicBool>,
) -> BatchLoad {
    let batch: Vec<DiscoveredExternalSession> = remaining
        .iter()
        .filter(|c| c.harness_id == "antigravity")
        .take(AGY_LOAD_BATCH)
        .cloned()
        .collect();
    let eng = engine.clone();
    let c = Arc::clone(cancel);
    match tokio::task::spawn_blocking(move || {
        eng.acp().load_antigravity_import_sessions(&batch, &c)
    })
    .await
    {
        Ok(Ok(loaded)) => BatchLoad::Loaded(loaded),
        Ok(Err(ImportParserError::Io(e))) if e.kind() == std::io::ErrorKind::Interrupted => {
            BatchLoad::Cancelled
        }
        _ => BatchLoad::Failed,
    }
}

fn import_one_session(
    engine: &LocalHostEngine,
    cand: &DiscoveredExternalSession,
    preloaded: Option<ParsedImportedSession>,
    ctx: &ImportStepCtx<'_>,
) -> StepOutcome {
    if ctx.cancel.load(Ordering::Acquire) {
        return StepOutcome::Cancelled;
    }
    let Ok(global) = engine.database().check_import_headroom(None) else {
        return StepOutcome::Failed;
    };
    if global == ImportHeadroomState::GlobalLimitReached {
        return StepOutcome::GlobalHeadroom;
    }
    let parsed = match parse_candidate(cand, preloaded) {
        Ok(session) => session,
        Err(ImportParserError::Unsupported(_)) => return StepOutcome::SkippedUnsupported,
        Err(ImportParserError::Io(e)) if e.kind() == std::io::ErrorKind::Interrupted => {
            return StepOutcome::Cancelled;
        }
        Err(_) => return StepOutcome::Failed,
    };
    if parsed.turns.is_empty() {
        return StepOutcome::SkippedUnsupported;
    }
    let cwd = parsed.source_cwd.as_deref().or(cand.source_cwd.as_deref());
    let mut new_root = None;
    let target_pid = match resolve_import_project(cwd, ctx.roots, ctx.create_missing_projects) {
        ResolvedImportProject::Existing(pid) => Some(pid),
        ResolvedImportProject::CreateMissing(path) => {
            let key = path_comparison_key(&path);
            if let Some(pid) = ctx.created_projects.get(&key) {
                Some(pid.clone())
            } else {
                match engine.database().create_background_import_project(&path) {
                    Ok(pid) => {
                        new_root = Some((key, path));
                        Some(pid)
                    }
                    Err(_) => None,
                }
            }
        }
        ResolvedImportProject::Unscoped => None,
    };
    if let Some(pid) = target_pid.as_deref() {
        match engine.database().check_import_headroom(Some(pid)) {
            Ok(ImportHeadroomState::GlobalLimitReached) => return StepOutcome::GlobalHeadroom,
            Ok(ImportHeadroomState::ProjectLimitReached) => {
                return StepOutcome::SkippedProjectHeadroom;
            }
            Ok(ImportHeadroomState::Available) => {}
            Err(_) => return StepOutcome::Failed,
        }
    }
    if ctx.cancel.load(Ordering::Acquire) {
        return StepOutcome::Cancelled;
    }
    match engine.acp().materialize_imported_session(
        engine.settings(),
        target_pid.as_deref(),
        cand,
        parsed,
        ctx.include_deleted,
    ) {
        Ok((project_id, _, _)) => StepOutcome::Imported {
            project_id,
            new_root,
        },
        Err(AppError::ResourceLimit(_)) => {
            match engine
                .database()
                .check_import_headroom(target_pid.as_deref())
            {
                Ok(ImportHeadroomState::ProjectLimitReached) => StepOutcome::SkippedProjectHeadroom,
                _ => StepOutcome::GlobalHeadroom,
            }
        }
        Err(AppError::InvalidRequest(msg)) if msg.contains("already open") => {
            StepOutcome::SkippedExisting
        }
        Err(_) => StepOutcome::Failed,
    }
}

fn parse_candidate(
    cand: &DiscoveredExternalSession,
    preloaded: Option<ParsedImportedSession>,
) -> Result<ParsedImportedSession, ImportParserError> {
    if let Some(session) = preloaded {
        return Ok(session);
    }
    let path = cand
        .source_path
        .as_deref()
        .ok_or_else(|| ImportParserError::Malformed("missing source path".into()))?;
    match cand.harness_id.as_str() {
        "claude-code" => claude::parse_claude_session(path, &cand.external_session_id),
        "codex" => {
            codex::parse_codex_session(path, cand.title_hint.as_deref(), cand.source_cwd.as_deref())
        }
        "pi" => pi::parse_pi_session(path, &cand.external_session_id),
        other => Err(ImportParserError::Unsupported(other.to_owned())),
    }
}

fn finish_and_emit(
    engine: &LocalHostEngine,
    status: WireSessionImportStatus,
    affected_projects: HashSet<String>,
) {
    let imported = status.imported;
    engine.inner.import_jobs.finish_job(status.clone());
    engine.emit(HostEvent::SessionImportProgress(status));
    if imported > 0 {
        engine.emit(HostEvent::Resync);
        for project_id in affected_projects {
            engine.spawn_chat_search_catchup(project_id);
        }
    }
}
