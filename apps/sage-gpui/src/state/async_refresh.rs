//! Coalesced background refresh tasks for sidebar snapshots and streaming chat projections.

use std::collections::HashSet;
use std::time::Instant;

use gpui::Context;
use sage_acp_protocol::intent::PageCursor;
use sage_acp_protocol::lifecycle::TurnState;

use super::{CHAT_PAGE_REFRESH_MIN_INTERVAL, RAIL_REFRESH_MIN_INTERVAL, WorkbenchState};

const MAX_INITIAL_OLDER_ARTIFACT_PAGES: usize = 32;
const MAX_EXTRA_OLDER_ARTIFACT_PAGES: usize = 16;
const MAX_GAP_OLDER_ARTIFACT_PAGES: usize = 4;
const MAX_OLDER_ARTIFACTS: usize = 256;

struct OlderArtifactScan {
    project_id: String,
    chat_id: String,
    start_cursor: PageCursor,
    stop_cursor: Option<PageCursor>,
    max_pages: usize,
    prepend_gap: bool,
}

impl WorkbenchState {
    pub(super) fn reload_visible_chat_from_projection(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let was_running = self
            .chat_pages
            .get(chat_id)
            .is_some_and(|l| l.view.cancellable_turn_id.is_some());
        self.reload_chat_page(project_id, chat_id);
        self.async_refresh
            .last_chat_page_refresh
            .insert(chat_id.to_owned(), Instant::now());
        let now_running = self
            .chat_pages
            .get(chat_id)
            .is_some_and(|l| l.view.cancellable_turn_id.is_some());
        self.reconcile_pending_send_for_chat(chat_id);
        if was_running && !now_running {
            self.mark_chat_read(project_id, chat_id);
            if !self.is_active_project_private() {
                self.refresh_active_repositories_async(project_id.to_owned(), cx);
            }
            let ended_ok = self.chat_pages.get(chat_id).is_some_and(|l| {
                l.page
                    .turns
                    .as_slice()
                    .first()
                    .is_none_or(|t| t.state == TurnState::Completed)
            });
            if ended_ok {
                self.drain_queued_prompt_if_idle(chat_id, cx);
            }
        }
    }

    pub(super) fn schedule_visible_chat_reload(
        &mut self,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        let elapsed = self
            .async_refresh
            .last_chat_page_refresh
            .get(&chat_id)
            .map(Instant::elapsed)
            .unwrap_or(CHAT_PAGE_REFRESH_MIN_INTERVAL);
        let immediate = elapsed >= CHAT_PAGE_REFRESH_MIN_INTERVAL
            || self.pending_send_turns.contains_key(&chat_id);
        if immediate {
            self.async_refresh
                .pending_chat_page_reloads
                .remove(&chat_id);
            self.reload_visible_chat_from_projection(&project_id, &chat_id, cx);
            return;
        }
        self.async_refresh
            .pending_chat_page_reloads
            .insert(chat_id, project_id);
        if self.async_refresh.chat_page_reload_task.is_none() {
            let wait = CHAT_PAGE_REFRESH_MIN_INTERVAL.saturating_sub(elapsed);
            self.async_refresh.chat_page_reload_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |s, cx| {
                    s.async_refresh.chat_page_reload_task = None;
                    let pending: Vec<(String, String)> =
                        s.async_refresh.pending_chat_page_reloads.drain().collect();
                    let active_pid = s.active_project.as_ref().map(|p| p.id.clone());
                    let visible = s.visible_chat_ids();
                    let mut reloaded = false;
                    for (cid, pid) in pending {
                        if active_pid.as_deref() == Some(pid.as_str())
                            && visible.iter().any(|v| v == &cid)
                        {
                            s.reload_visible_chat_from_projection(&pid, &cid, cx);
                            reloaded = true;
                        }
                    }
                    if reloaded {
                        s.projection_revision = s.projection_revision.wrapping_add(1);
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn schedule_rail_refresh(&mut self, cx: &mut Context<Self>) {
        if self.async_refresh.rail_refresh_in_flight {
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
                    state.async_refresh.rail_refresh_task = None;
                    state.refresh_rail_snapshot_async(cx);
                });
            }));
        }
    }

    pub(super) fn refresh_rail_snapshot_async(&mut self, cx: &mut Context<Self>) {
        if self.async_refresh.rail_refresh_in_flight {
            return;
        }
        self.async_refresh.rail_refresh_in_flight = true;
        self.async_refresh.rail_refresh_gen = self.async_refresh.rail_refresh_gen.wrapping_add(1);
        let refresh_gen = self.async_refresh.rail_refresh_gen;
        let rt = self.runtime.clone();
        self.async_refresh.rail_refresh_task = Some(cx.spawn(async move |this, cx| {
            let snap = cx
                .background_executor()
                .spawn(async move { rt.bootstrap().ok() })
                .await;
            let _ = this.update(cx, |state, cx| {
                state.async_refresh.rail_refresh_task = None;
                state.async_refresh.rail_refresh_in_flight = false;
                if state.async_refresh.rail_refresh_gen != refresh_gen {
                    return;
                }
                if let Some(snap) = snap {
                    state.projects = snap.projects;
                    state.unscoped_chats = snap.unscoped_chats;
                    state.async_refresh.last_rail_refresh = Some(Instant::now());
                    state.rail_revision = state.rail_revision.wrapping_add(1);
                    cx.notify();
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
        let key = (
            project_id.clone(),
            chat_id.clone(),
            self.projection_revision,
        );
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
        let next_cursor = self
            .chat_pages
            .get(&chat_id)
            .and_then(|l| l.page.next_cursor.clone());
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
        } else if let Some(start_cursor) = next_cursor {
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
                let (_, _, existing) = oa
                    .older
                    .get_or_insert_with(|| (req.project_id, req.chat_id, Vec::new()));
                let mut incoming = extra;
                if req.prepend_gap {
                    std::mem::swap(existing, &mut incoming);
                }
                let mut seen: HashSet<String> = existing.iter().map(|a| a.id.clone()).collect();
                for art in incoming {
                    if existing.len() >= MAX_OLDER_ARTIFACTS {
                        break;
                    }
                    if seen.insert(art.id.clone()) {
                        existing.push(art);
                    }
                }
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
