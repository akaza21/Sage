//! Coalesced background refresh tasks for sidebar snapshots and streaming chat projections.

use std::time::{Duration, Instant};

use gpui::Context;
use sage_acp_protocol::intent::PageCursor;
use sage_domain::repository::FileChange;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_runtime::edited_files::EarlierWork;
use sage_ui_model::{SubagentUiState, TranscriptSubagent};
use sage_workbench_store::NotificationPreference;

use super::WorkbenchState;
use crate::runtime::listed_threads_from_bootstrap;

mod older_artifacts;
mod quitting;

use older_artifacts::MAX_OLDER_ARTIFACTS;

pub(super) const RAIL_REFRESH_MIN_INTERVAL: Duration = Duration::from_millis(250);

const MAX_INITIAL_OLDER_ARTIFACT_PAGES: usize = 32;
const MAX_EXTRA_OLDER_ARTIFACT_PAGES: usize = 16;
const MAX_GAP_OLDER_ARTIFACT_PAGES: usize = 4;

struct OlderArtifactScan {
    project_id: String,
    chat_id: String,
    start_cursor: PageCursor,
    stop_cursor: Option<PageCursor>,
    max_pages: usize,
    prepend_gap: bool,
}

#[derive(Default)]
pub(super) struct BgRailRefresh {
    pub last: Option<std::time::Instant>,
    pub in_flight: bool,
    pub changed_during_read: bool,
    pub task: Option<gpui::Task<()>>,
}

#[derive(Default)]
pub(super) struct AsyncRefreshState {
    pub(super) marked_done: super::marked_done::MarkedDone,
    pub last_rail_refresh: Option<std::time::Instant>,
    pub rail_refresh_task: Option<gpui::Task<()>>,
    pub rail_refresh_gen: u64,
    pub rail_refresh_in_flight: bool,
    pub rail_changed_during_read: bool,
    pub bg_rail_refresh: std::collections::HashMap<sage_host_protocol::id::HostId, BgRailRefresh>,
    /// The active project and generation of the Git snapshot held in `repositories`.
    pub repo_project: Option<String>,
    pub repo_generation: u64,
    pub mcp_servers_rev: u64,
    pub threads: super::threads::Threads,
    pub missing_folders: std::collections::HashSet<String>,
    pub last_chat_page_refresh: std::collections::HashMap<String, std::time::Instant>,
    pub earlier_edits: std::collections::HashMap<String, EarlierEdits>,
    pub chat_lines: std::collections::HashMap<String, super::changes::ChatLines>,
    pub chat_page_load_gen: std::collections::HashMap<String, u64>,
    pub pending_visible_chat_loads: Vec<(String, String)>,
    pub pending_chat_page_reloads: std::collections::HashMap<String, String>,
    pub chat_page_reload_task: Option<gpui::Task<()>>,
    pub remote_page_reads: std::collections::HashMap<String, usize>,
    pub resyncs: std::collections::HashMap<HostInstanceId, bool>,
    pub dirty_browser_tab_ids: std::collections::HashSet<u64>,
    pub pending_browser_tab_ops: std::collections::VecDeque<super::browser_tab_writer::PersistOp>,
    pub browser_tab_persist_first_dirty: Option<std::time::Instant>,
    pub browser_tab_persist_task: Option<gpui::Task<()>>,
    pub browser_tab_writer: Option<super::browser_tab_writer::BrowserTabWriter>,
    pub pending_browser_unloads: Vec<u64>,
    pub pending_browser_popups: std::collections::HashMap<u64, crate::browser::AdoptedPopupHandle>,
    pub quitting: quitting::Quitting,
    pub unsent: super::unsent_work::UnsentWork,
    pub failed_send_intents: std::collections::HashMap<String, (String, String)>,
    pub chat_of_draft: Option<String>,
    pub notified_chat: Option<(String, String)>,
    pub harness_toast_id: Option<u64>,
    pub is_rechecking_harnesses: bool,
    pub quota_toast_id: Option<u64>,
    pub(super) archive_restore_gen: u64,
    pub(in crate::state) local_project_switch_gen: u64,
    pub(in crate::state) remote_project_ops: std::collections::HashMap<
        sage_host_protocol::id::HostId,
        super::navigation::RemoteProjectOpQueue,
    >,
}

impl AsyncRefreshState {
    pub(super) fn snapshot_replaced(&mut self, host_id: HostId) {
        self.rail_refresh_gen = self.rail_refresh_gen.wrapping_add(1);
        self.rail_refresh_in_flight = false;
        if let Some(replaced_read) = self.rail_refresh_task.take() {
            replaced_read.detach();
        }
        self.last_rail_refresh = Some(Instant::now());
        self.threads.host_changed(host_id);
    }
}

impl WorkbenchState {
    pub(super) fn schedule_rail_refresh(&mut self, cx: &mut Context<Self>) {
        if self.async_refresh.rail_refresh_in_flight {
            self.async_refresh.rail_changed_during_read = true;
            return;
        }
        let elapsed = self
            .async_refresh
            .last_rail_refresh
            .map(|t| t.elapsed())
            .unwrap_or(RAIL_REFRESH_MIN_INTERVAL);
        if elapsed >= RAIL_REFRESH_MIN_INTERVAL {
            self.async_refresh.rail_refresh_task = None;
            self.refresh_rail_snapshot_async(cx);
        } else if self.async_refresh.rail_refresh_task.is_none() {
            let wait = RAIL_REFRESH_MIN_INTERVAL.saturating_sub(elapsed);
            self.async_refresh.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |state, cx| {
                    state.refresh_rail_snapshot_async(cx);
                });
            }));
        }
    }

    pub(super) fn refresh_rail_snapshot_async(&mut self, cx: &mut Context<Self>) {
        if self.async_refresh.rail_refresh_in_flight {
            self.async_refresh.rail_changed_during_read = true;
            return;
        }
        self.async_refresh.rail_refresh_in_flight = true;
        self.async_refresh.rail_refresh_gen = self.async_refresh.rail_refresh_gen.wrapping_add(1);
        let refresh_gen = self.async_refresh.rail_refresh_gen;
        let host_id = self.active_host_id();
        let rt = self.runtime.clone();
        self.async_refresh.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
            let snap = if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move {
                        let notifies = rt.settings().notification_preference();
                        let notifies =
                            matches!(notifies, Ok(NotificationPreference::BackgroundTurns));
                        Some((rt.bootstrap().ok()?, notifies))
                    })
                    .await
            } else {
                let notifies = matches!(
                    rt.settings().notification_preference(),
                    Ok(NotificationPreference::BackgroundTurns)
                );
                rt.bootstrap_on_host(host_id)
                    .await
                    .ok()
                    .map(|snap| (snap, notifies))
            };
            let _ = this.update(cx, |state, cx| {
                let current = state.async_refresh.rail_refresh_gen == refresh_gen;
                if current {
                    state.async_refresh.rail_refresh_task = None;
                    state.async_refresh.rail_refresh_in_flight = false;
                }
                let changed = std::mem::take(&mut state.async_refresh.rail_changed_during_read);
                let usable = current && state.active_host_id() == host_id;
                if let Some((snap, notifies)) = snap.filter(|_| usable) {
                    if notifies {
                        state.notify_finished_turns(&snap, cx);
                    }
                    if let HostId::Remote(iid) = host_id {
                        let threads = listed_threads_from_bootstrap(&snap);
                        state.runtime.keep_remote_threads(iid, threads);
                    }
                    state.projects = snap.projects;
                    state.unscoped_chats = snap.unscoped_chats;
                    state.async_refresh.last_rail_refresh = Some(Instant::now());
                    state.rail_revision = state.rail_revision.wrapping_add(1);
                    cx.notify();
                }
                if changed {
                    state.schedule_rail_refresh(cx);
                }
            });
        }));
    }

    /// Single state-owned active-chat artifact loader (`R5`/`X5`/`X8`), backing both Overview
    /// and the right-pane Artifacts lens so Overview reflects DB & older-page artifacts even when
    /// the Artifacts pane has never been opened.
    pub fn sync_overview_db_artifacts_async(&mut self, cx: &mut Context<Self>) {
        let Some((project_id, chat_id)) = self
            .active_project
            .as_ref()
            .map(|p| p.id.clone())
            .zip(self.active_chat_id.clone())
        else {
            self.overview_artifacts.clear();
            return;
        };
        let key = (project_id.clone(), chat_id.clone(), self.artifacts_revision);
        let db_fresh = self
            .overview_artifacts
            .db
            .as_ref()
            .is_some_and(|(p, c, r, _, _)| p == &key.0 && c == &key.1 && *r == key.2);
        if !db_fresh && self.overview_artifacts.requested.as_ref() != Some(&key) {
            if self
                .overview_artifacts
                .db
                .as_ref()
                .is_some_and(|(p, c, _, _, _)| p != &key.0 || c != &key.1)
            {
                self.overview_artifacts.clear();
            }
            self.overview_artifacts.requested = Some(key.clone());
            let (runtime, pid_bg, cid_bg) =
                (self.runtime.clone(), project_id.clone(), chat_id.clone());
            self.overview_artifacts.task = Some(cx.spawn(async move |this, cx| {
                let loaded = cx
                    .background_executor()
                    .spawn(async move {
                        crate::agent::artifact_surface::load_db_artifacts_and_annotations(
                            &runtime, &pid_bg, &cid_bg,
                        )
                    })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    s.overview_artifacts.task = None;
                    if s.overview_artifacts.requested.as_ref() == Some(&key) {
                        s.overview_artifacts.requested = None;
                        s.overview_artifacts.unsaved.drop_ended();
                    }
                    let same = s.active_project.as_ref().is_some_and(|p| p.id == key.0)
                        && s.active_chat_id.as_deref() == Some(key.1.as_str());
                    if same && let Some((items, anns)) = loaded {
                        s.overview_artifacts.db =
                            Some((key.0.clone(), key.1.clone(), key.2, items, anns));
                        cx.notify();
                    }
                });
            }));
        }
        let Some(loaded) = self.chat_pages.get(&chat_id) else {
            return;
        };
        let next_cursor = loaded.page.next_cursor.clone();
        let chat_key = (project_id.clone(), chat_id.clone());
        if self.overview_artifacts.older_loaded_chat.as_ref() != Some(&chat_key) {
            let oa = &mut self.overview_artifacts;
            (oa.older, oa.older_head_cursor, oa.next_older_cursor) =
                (None, None, next_cursor.clone());
            (
                oa.older_loaded_chat,
                oa.older_requested_key,
                oa.older_task,
                oa.loading_older,
            ) = (Some(chat_key), None, None, false);
            if let Some(start_cursor) = next_cursor {
                self.spawn_older_artifacts_scan(
                    OlderArtifactScan {
                        project_id,
                        chat_id,
                        start_cursor,
                        stop_cursor: None,
                        max_pages: MAX_INITIAL_OLDER_ARTIFACT_PAGES,
                        prepend_gap: false,
                    },
                    cx,
                );
            }
        } else if let Some(start_cursor) =
            next_cursor.filter(|_| !self.overview_artifacts.loading_older)
        {
            let stop_cursor = self.overview_artifacts.older_head_cursor.clone();
            if stop_cursor.as_ref().map(PageCursor::as_str) != Some(start_cursor.as_str()) {
                self.spawn_older_artifacts_scan(
                    OlderArtifactScan {
                        project_id,
                        chat_id,
                        start_cursor,
                        stop_cursor,
                        max_pages: MAX_GAP_OLDER_ARTIFACT_PAGES,
                        prepend_gap: true,
                    },
                    cx,
                );
            }
        }
    }

    pub(crate) fn load_more_older_artifacts_async(&mut self, cx: &mut Context<Self>) {
        if self.overview_artifacts.loading_older {
            return;
        }
        let (Some(project_id), Some(chat_id), Some(start_cursor)) = (
            self.active_project.as_ref().map(|p| p.id.clone()),
            self.active_chat_id.clone(),
            self.overview_artifacts.next_older_cursor.clone(),
        ) else {
            return;
        };
        let req = OlderArtifactScan {
            project_id,
            chat_id,
            start_cursor,
            stop_cursor: None,
            max_pages: MAX_EXTRA_OLDER_ARTIFACT_PAGES,
            prepend_gap: false,
        };
        self.spawn_older_artifacts_scan(req, cx);
    }

    fn spawn_older_artifacts_scan(&mut self, req: OlderArtifactScan, cx: &mut Context<Self>) {
        let req_key = (
            req.project_id.clone(),
            req.chat_id.clone(),
            Some(req.start_cursor.clone()),
        );
        if self.overview_artifacts.older_requested_key.as_ref() == Some(&req_key) {
            return;
        }
        let runtime = self.runtime.clone();
        let repo_changes = self.flattened_repo_changes();
        let (pid_bg, cid_bg, cur_bg, stop_bg) = (
            req.project_id.clone(),
            req.chat_id.clone(),
            req.start_cursor.clone(),
            req.stop_cursor.clone(),
        );
        self.overview_artifacts.older_requested_key = Some(req_key.clone());
        self.overview_artifacts.loading_older = true;
        self.overview_artifacts.older_task = Some(cx.spawn(async move |this, cx| {
            let (extra, next_cur) = cx
                .background_executor()
                .spawn(async move {
                    crate::agent::artifact_surface::scan_older_page_artifacts(
                        &runtime,
                        (&pid_bg, &cid_bg),
                        Some(cur_bg),
                        stop_bg.as_ref(),
                        &repo_changes,
                        req.max_pages,
                        MAX_OLDER_ARTIFACTS,
                    )
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.overview_artifacts.older_task = None;
                s.overview_artifacts.loading_older = false;
                if s.overview_artifacts.older_requested_key.as_ref() == Some(&req_key) {
                    s.overview_artifacts.older_requested_key = None;
                }
                let same = s
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == req.project_id)
                    && s.active_chat_id.as_deref() == Some(req.chat_id.as_str());
                if !same {
                    return;
                }
                let oa = &mut s.overview_artifacts;
                if req.prepend_gap {
                    oa.older_head_cursor = Some(req.start_cursor);
                    if req.stop_cursor.is_none() {
                        oa.next_older_cursor = next_cur;
                    }
                } else {
                    oa.older_head_cursor.get_or_insert(req.start_cursor);
                    oa.next_older_cursor = next_cur;
                }
                oa.add_older((req.project_id, req.chat_id), extra, req.prepend_gap);
                cx.notify();
            });
        }));
    }

    /// Single source of truth for the active chat's artifact catalog (`R5`/`X8`), shared by
    /// Overview and the right-pane Artifacts lens.
    pub fn active_chat_artifact_catalog(
        &self,
    ) -> Vec<crate::agent::artifact_surface::ChatArtifact> {
        let Some(cid) = self.active_chat_id.as_deref() else {
            return Vec::new();
        };
        let pid = self.active_project.as_ref().map(|p| p.id.as_str());
        let loaded = self.chat_pages.get(cid);
        let db = self
            .overview_artifacts
            .db
            .as_ref()
            .filter(|(p, c, _, _, _)| pid == Some(p.as_str()) && c == cid)
            .map_or(&[][..], |(_, _, _, items, _)| items.as_slice());
        let older = self
            .overview_artifacts
            .older
            .as_ref()
            .filter(|(p, c, _)| pid == Some(p.as_str()) && c == cid)
            .map_or(&[][..], |(_, _, items)| items.as_slice());
        crate::agent::artifact_surface::merge_chat_artifacts(
            db,
            loaded,
            &self.flattened_repo_changes(),
            older,
        )
    }
}

pub(crate) struct EarlierEdits {
    pub(super) oldest_turn: sage_acp_protocol::contract::SageTurnId,
    pub(super) in_oldest_turn: EarlierWork,
    pub(super) before_page: EarlierWork,
    pub(super) count: Option<gpui::Task<()>>,
}

impl EarlierEdits {
    pub(super) fn files(&self) -> impl Iterator<Item = &FileChange> {
        let before = &self.before_page.files;
        self.in_oldest_turn.files.iter().chain(before)
    }

    /// The subagents of these turns. Whether one from before the page still works is not known.
    pub(super) fn subagents(&self) -> impl Iterator<Item = TranscriptSubagent> {
        let before = self.before_page.subagents.iter().cloned();
        let before = before.map(|mut subagent| {
            if subagent.state.is_active() {
                subagent.state = SubagentUiState::Unknown;
            }
            subagent
        });
        (self.in_oldest_turn.subagents.iter().cloned()).chain(before)
    }

    pub(super) fn fits(&self, turns: &[sage_acp_store::TurnProjection]) -> bool {
        turns.last().is_some_and(|turn| turn.id == self.oldest_turn)
    }
}

impl super::WorkbenchState {
    pub(crate) fn mcp_servers_rev(&self) -> u64 {
        self.async_refresh.mcp_servers_rev
    }
}
