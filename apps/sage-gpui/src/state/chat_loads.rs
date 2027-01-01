//! Single asynchronous chat-page loader and visible-chat coalescing (`P2-4`).

use std::sync::Arc;
use std::time::Instant;

use gpui::Context;
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{MeasuredChatPage, PageSizeCache};
use sage_domain::chat::WorkbenchWindowMode;
use sage_repo_state::RefreshReason;

use super::WorkbenchState;
use sage_host_runtime::edited_files::EarlierWork;

use super::earlier_edits::fetch_measured_page_with_oldest_edits;

#[path = "chat_loads_schedule.rs"]
mod schedule;

impl WorkbenchState {
    pub(crate) fn visible_chat_ids(&self) -> Vec<String> {
        let mut ids = Vec::with_capacity(2);
        if let Some(split) = &self.split_chats {
            ids.push(split.primary_chat_id.clone());
            ids.push(split.secondary_chat_id.clone());
        } else if let Some(active) = &self.active_chat_id {
            ids.push(active.clone());
        }
        ids
    }

    pub(super) fn shown_chat_ids(&self) -> Vec<String> {
        if self.window_mode == WorkbenchWindowMode::Surface {
            Vec::new()
        } else {
            self.visible_chat_ids()
        }
    }

    pub(crate) fn chats_on_screen(&self) -> Vec<String> {
        match (self.window_mode, self.editor_chat()) {
            (WorkbenchWindowMode::Surface, _) => Vec::new(),
            (WorkbenchWindowMode::Agent, _) => self.visible_chat_ids(),
            (WorkbenchWindowMode::Editor, chat) => chat
                .filter(|_| self.shows_editor_chat())
                .map(|(chat_id, _)| chat_id.to_owned())
                .into_iter()
                .collect(),
        }
    }

    pub(super) fn sync_shown_chats(&self) {
        self.runtime
            .set_shown_chats_for_host(self.active_host_id(), self.shown_chat_ids());
    }

    pub(super) fn sync_chats_with_level(&mut self) {
        self.sync_shown_chats();
        if let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) {
            for chat_id in self.chats_on_screen() {
                self.mark_chat_read(&project_id, &chat_id);
            }
        }
    }

    pub(super) fn queue_visible_chat_loads(&mut self) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            self.chat_pages.clear();
            self.async_refresh.earlier_edits.clear();
            self.async_refresh.chat_lines.clear();
            self.async_refresh.pending_visible_chat_loads.clear();
            self.runtime
                .set_shown_chats_for_host(self.active_host_id(), Vec::new());
            return;
        };
        let visible = self.visible_chat_ids();
        self.sync_shown_chats();
        self.chat_pages.retain(|id, _| visible.contains(id));
        let ar = &mut self.async_refresh;
        ar.earlier_edits.retain(|id, _| visible.contains(id));
        ar.chat_lines.retain(|id, _| visible.contains(id));
        ar.last_chat_page_refresh
            .retain(|id, _| visible.contains(id));
        ar.chat_page_load_gen.retain(|id, _| visible.contains(id));
        ar.pending_chat_page_reloads
            .retain(|id, _| visible.contains(id));
        ar.pending_visible_chat_loads = visible
            .into_iter()
            .map(|cid| (project_id.clone(), cid))
            .collect();
    }

    pub fn reload_visible_chats(&mut self, cx: &mut Context<Self>) {
        self.queue_visible_chat_loads();
        self.flush_pending_chat_loads(cx);
    }

    pub fn flush_pending_chat_loads(&mut self, cx: &mut Context<Self>) {
        for (pid, cid) in std::mem::take(&mut self.async_refresh.pending_visible_chat_loads) {
            if !self.chat_pages.contains_key(&cid) {
                self.reload_chat_page(&pid, &cid, cx);
            }
        }
    }

    pub(super) fn refresh_kept_chat_pages(&mut self, cx: &mut Context<Self>) {
        let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        for cid in self.visible_chat_ids() {
            if self.chat_pages.contains_key(&cid) {
                self.reload_chat_page(&pid, &cid, cx);
            }
        }
    }

    pub(super) fn reload_failed_chats(&mut self, cx: &mut Context<Self>) {
        let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        for cid in self.visible_chat_ids() {
            if self.chat_load_errors.contains_key(&cid) {
                self.reload_chat_page(&pid, &cid, cx);
            }
        }
    }

    pub(crate) fn retry_chat_page(&mut self, pid: &str, cid: &str, cx: &mut Context<Self>) {
        if self.is_host_connected(&self.active_host_id()) {
            self.reload_chat_page(pid, cid, cx);
        } else {
            self.retry_bootstrap_for_active_host(cx);
        }
    }

    pub(crate) fn has_pending_visible_chat_loads(&self) -> bool {
        !self.async_refresh.pending_visible_chat_loads.is_empty()
    }

    /// Single asynchronous chat-page loader (`P2-4`). Keeps any already-loaded page mounted while
    /// refreshing and ignores stale completions after a newer load or chat switch.
    pub fn reload_chat_page(&mut self, project_id: &str, chat_id: &str, cx: &mut Context<Self>) {
        self.reload_chat_page_inner(project_id, chat_id, false, cx);
    }

    /// Applies a loaded `AcpChatPage`, reconciling running -> settled transitions (`TurnSettled`),
    /// active review session live sync, repo refresh, and queued prompt draining.
    pub fn apply_chat_page_update(
        &mut self,
        project_id: &str,
        chat_id: &str,
        page: sage_acp_store::AcpChatPage,
        from_projection: bool,
        cx: &mut Context<Self>,
    ) {
        let measured = MeasuredChatPage {
            page,
            sizes: PageSizeCache::default(),
        };
        self.apply_chat_page_update_measured(project_id, chat_id, measured, from_projection, cx);
    }

    pub(super) fn apply_chat_page_update_measured(
        &mut self,
        project_id: &str,
        chat_id: &str,
        measured: MeasuredChatPage,
        from_projection: bool,
        cx: &mut Context<Self>,
    ) {
        let MeasuredChatPage { page, sizes } = measured;
        let had_error = self.chat_load_errors.remove(chat_id).is_some();
        let unchanged = self
            .chat_pages
            .get(chat_id)
            .is_some_and(|existing| existing.page.as_ref() == &page);
        self.async_refresh
            .last_chat_page_refresh
            .insert(chat_id.to_owned(), Instant::now());
        if unchanged && !had_error {
            if (from_projection || self.has_turn_since_send(chat_id))
                && self.reconcile_pending_send_for_chat(chat_id)
            {
                cx.notify();
            }
            return;
        }
        let is_live = |l: &super::LoadedChat| {
            l.view.cancellable_turn_id.is_some()
                || l.page
                    .turns
                    .as_slice()
                    .iter()
                    .any(|t| !t.state.is_terminal())
        };
        let ended_at = |s: &Self| {
            s.chat_pages
                .get(chat_id)?
                .page
                .turns
                .as_slice()
                .first()?
                .terminal_at
        };
        let (seen_ended_at, was_running) = (
            ended_at(self),
            self.chat_pages.get(chat_id).is_some_and(is_live),
        );
        self.apply_loaded_chat_page_measured(chat_id, page, sizes);
        if !self.chat_pages.get(chat_id).is_some_and(is_live) {
            self.overview_artifacts.unsaved.turn_ended(chat_id);
        }
        self.fill_empty_pinned_request(chat_id, cx);
        cx.notify();
        if from_projection || self.has_turn_since_send(chat_id) {
            self.reconcile_pending_send_for_chat(chat_id);
        }
        let now_running = self.chat_pages.get(chat_id).is_some_and(is_live);
        if ended_at(self) > seen_ended_at && self.chats_on_screen().iter().any(|s| s == chat_id) {
            self.mark_chat_read(project_id, chat_id);
        }
        if was_running && !now_running {
            if let Some(harness_id) = self.selection_for_chat(chat_id).harness_id {
                self.refresh_usage_of(&harness_id);
            }
            self.sync_editor_review_for_chat(chat_id, true);
            self.refresh_repo_state(project_id, RefreshReason::TurnSettled);
            self.runtime
                .refresh_chat_pull_requests(self.active_host_id(), chat_id);
            if self.chat_pages.get(chat_id).is_some_and(|l| {
                l.page
                    .turns
                    .as_slice()
                    .first()
                    .is_none_or(|t| t.state == TurnState::Completed)
            }) {
                self.drain_queued_prompt_if_idle(chat_id, cx);
            }
        }
    }

    fn has_turn_since_send(&self, chat_id: &str) -> bool {
        self.chat_pages
            .get(chat_id)
            .and_then(|l| l.page.turns.as_slice().first())
            .zip(self.pending_send_turns.get(chat_id))
            .is_some_and(|(turn, pending)| turn.created_at >= pending.created_at_ms)
    }

    pub(super) fn reload_chat_page_inner(
        &mut self,
        project_id: &str,
        chat_id: &str,
        from_projection: bool,
        cx: &mut Context<Self>,
    ) {
        let host_id = self.active_host_id();
        if host_id.is_remote() && !self.is_host_connected(&host_id) {
            return;
        }
        let trace_guard =
            super::async_refresh::overview_artifacts::PendingPerfAction::begin_chat_switch(host_id);
        let trace_action_id = trace_guard.action_id();

        let slot = self
            .async_refresh
            .chat_page_load_gen
            .entry(chat_id.to_owned())
            .or_default();
        *slot = slot.wrapping_add(1);
        let load_gen = *slot;
        if self.chat_load_errors.remove(chat_id).is_some() {
            cx.notify();
        }
        let shows_send =
            self.pending_sends.contains_key(chat_id) && !self.runtime.is_send_in_flight(chat_id);
        let rt = self.runtime.clone();
        let prev = host_id.is_local().then(|| {
            self.chat_pages
                .get(chat_id)
                .map(|l| (Arc::clone(&l.page), Arc::clone(&l.sizes)))
        });
        let cached_oldest = host_id
            .is_local()
            .then(|| self.cached_oldest_turn_edits(chat_id))
            .flatten();
        if host_id.is_remote() {
            *self
                .async_refresh
                .remote_page_reads
                .entry(chat_id.to_owned())
                .or_default() += 1;
        }
        let (pid, cid, delay) = (
            project_id.to_owned(),
            chat_id.to_owned(),
            rt.chat_page_load_delay(),
        );
        cx.spawn(async move |this, cx| {
            let mut trace_guard = trace_guard;
            if let Some(wait) = delay {
                cx.background_executor().timer(wait).await;
            }
            let (bg_pid, bg_cid) = (pid.clone(), cid.clone());
            let res = if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move {
                        let sql_span = sage_core::perf_trace::enter_stage(
                            trace_action_id,
                            sage_core::perf_trace::TraceStage::SqliteRead,
                        );
                        let loaded = fetch_measured_page_with_oldest_edits(
                            &rt,
                            host_id,
                            &bg_pid,
                            &bg_cid,
                            prev.flatten(),
                            cached_oldest,
                        );
                        let logical_bytes = trace_action_id
                            .and_then(|_| loaded.as_ref().ok())
                            .map_or(0, |(m, _)| measured_page_logical_bytes(m));
                        sql_span.finish(logical_bytes, 0);
                        loaded
                    })
                    .await
            } else {
                rt.load_chat_page_with_cursor_on_host_traced(
                    host_id,
                    &bg_pid,
                    &bg_cid,
                    None,
                    trace_action_id,
                )
                .await
                .map(|page| {
                    let sizes = PageSizeCache::default();
                    (
                        MeasuredChatPage { page, sizes },
                        Ok((EarlierWork::default(), Vec::new())),
                    )
                })
            };
            let _ = this.update(cx, |s, cx| {
                if host_id.is_remote() {
                    s.finish_remote_page_read(&cid, cx);
                }
                if s.active_host_id() != host_id
                    || (s.async_refresh.chat_page_load_gen.get(&cid).copied() != Some(load_gen)
                        && (s.chat_pages.contains_key(&cid) || res.is_err()))
                    || !s.visible_chat_ids().iter().any(|id| id == &cid)
                {
                    trace_guard.finish(sage_core::perf_trace::ActionOutcome::Superseded);
                    return;
                }
                match res {
                    Ok((measured, in_oldest_turn)) => {
                        let apply_span = sage_core::perf_trace::enter_stage(
                            trace_action_id,
                            sage_core::perf_trace::TraceStage::UiApply,
                        );
                        let apply_bytes =
                            trace_action_id.map_or(0, |_| measured_page_logical_bytes(&measured));
                        match in_oldest_turn {
                            Ok(work) => {
                                if s.keep_earlier_edits(&cid, &measured.page, work, cx) {
                                    cx.notify();
                                }
                            }
                            Err(error) => {
                                tracing::warn!(%error, "edits of the oldest turn were not read");
                                if s.async_refresh.earlier_edits.remove(&cid).is_some() {
                                    cx.notify();
                                }
                            }
                        }
                        let shows_send = shows_send && s.pending_sends.contains_key(&cid);
                        s.apply_chat_page_update_measured(
                            &pid,
                            &cid,
                            measured,
                            from_projection,
                            cx,
                        );
                        s.keep_edited_lines(&cid, cx);
                        if shows_send {
                            s.drain_queued_prompt_if_idle(&cid, cx);
                        }
                        apply_span.finish(apply_bytes, 0);
                        if let Some(aid) = trace_guard.take() {
                            if s.async_refresh.pending_perf_frame_actions.len() < 128 {
                                s.async_refresh.pending_perf_frame_actions.push(aid);
                                cx.notify();
                            } else {
                                sage_core::perf_trace::complete_action(
                                    Some(aid),
                                    sage_core::perf_trace::ActionOutcome::MissingFrame,
                                );
                            }
                        }
                    }
                    Err(err) => {
                        trace_guard.finish(sage_core::perf_trace::ActionOutcome::Error);
                        s.chat_load_errors
                            .insert(cid, crate::runtime::read_error(err));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

fn measured_page_logical_bytes(measured: &MeasuredChatPage) -> u64 {
    let cached: u64 = measured.sizes.turn_bytes.iter().map(|&b| b as u64).sum();
    if cached > 0 {
        cached
    } else {
        sage_core::encoded_len::encoded_len(&measured.page).unwrap_or(0) as u64
    }
}
