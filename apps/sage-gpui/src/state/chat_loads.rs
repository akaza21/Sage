//! Single asynchronous chat-page loader and visible-chat coalescing (`P2-4`).

use std::time::{Duration, Instant};

use gpui::Context;
use sage_acp_protocol::lifecycle::TurnState;
use sage_core::error::AppError;
use sage_domain::chat::WorkbenchWindowMode;
use sage_repo_state::RefreshReason;

use super::WorkbenchState;
use sage_host_runtime::edited_files::EarlierWork;

use super::earlier_edits::edits_in_oldest_turn;
use crate::runtime::read_error;

const CHAT_PAGE_REFRESH_MIN_INTERVAL: Duration = Duration::from_millis(50);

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
        self.async_refresh
            .earlier_edits
            .retain(|id, _| visible.contains(id));
        self.async_refresh
            .chat_lines
            .retain(|id, _| visible.contains(id));
        self.async_refresh
            .last_chat_page_refresh
            .retain(|id, _| visible.contains(id));
        self.async_refresh
            .chat_page_load_gen
            .retain(|id, _| visible.contains(id));
        self.async_refresh
            .pending_chat_page_reloads
            .retain(|id, _| visible.contains(id));
        self.async_refresh.pending_visible_chat_loads = visible
            .into_iter()
            .map(|cid| (project_id.clone(), cid))
            .collect();
    }

    pub fn reload_visible_chats(&mut self, cx: &mut Context<Self>) {
        self.queue_visible_chat_loads();
        self.flush_pending_chat_loads(cx);
    }

    pub fn flush_pending_chat_loads(&mut self, cx: &mut Context<Self>) {
        let queued = std::mem::take(&mut self.async_refresh.pending_visible_chat_loads);
        for (pid, cid) in queued {
            if !self.chat_pages.contains_key(&cid) {
                self.reload_chat_page(&pid, &cid, cx);
            }
        }
    }

    pub(super) fn refresh_kept_chat_pages(&mut self, cx: &mut Context<Self>) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        for chat_id in self.visible_chat_ids() {
            if self.chat_pages.contains_key(&chat_id) {
                self.reload_chat_page(&project_id, &chat_id, cx);
            }
        }
    }

    pub(super) fn reload_failed_chats(&mut self, cx: &mut Context<Self>) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            return;
        };
        let mut failed = self.visible_chat_ids();
        failed.retain(|id| self.chat_load_errors.contains_key(id));
        for chat_id in failed {
            self.reload_chat_page(&project_id, &chat_id, cx);
        }
    }

    pub(crate) fn retry_chat_page(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.is_host_connected(&self.active_host_id()) {
            self.reload_chat_page(project_id, chat_id, cx);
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
        let is_live = |l: &super::LoadedChat| {
            l.view.cancellable_turn_id.is_some()
                || l.page
                    .turns
                    .as_slice()
                    .iter()
                    .any(|t| !t.state.is_terminal())
        };
        let ended_at = |s: &Self| {
            let latest = s.chat_pages.get(chat_id)?.page.turns.as_slice().first();
            latest?.terminal_at
        };
        let seen_ended_at = ended_at(self);
        let was_running = self.chat_pages.get(chat_id).is_some_and(is_live);
        self.chat_load_errors.remove(chat_id);
        self.apply_loaded_chat_page(chat_id, page);
        if !self.chat_pages.get(chat_id).is_some_and(is_live) {
            self.overview_artifacts.unsaved.turn_ended(chat_id);
        }
        self.fill_empty_pinned_request(chat_id, cx);
        cx.notify();
        self.async_refresh
            .last_chat_page_refresh
            .insert(chat_id.to_owned(), Instant::now());
        if from_projection || self.has_turn_since_send(chat_id) {
            self.reconcile_pending_send_for_chat(chat_id);
        }
        let now_running = self.chat_pages.get(chat_id).is_some_and(is_live);
        if ended_at(self) > seen_ended_at
            && self.chats_on_screen().iter().any(|shown| shown == chat_id)
        {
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

    fn has_turn_since_send(&self, chat_id: &str) -> bool {
        let latest = self
            .chat_pages
            .get(chat_id)
            .and_then(|loaded| loaded.page.turns.as_slice().first());
        latest
            .zip(self.pending_send_turns.get(chat_id))
            .is_some_and(|(turn, pending)| turn.created_at >= pending.created_at_ms)
    }

    fn reload_chat_page_inner(
        &mut self,
        project_id: &str,
        chat_id: &str,
        from_projection: bool,
        cx: &mut Context<Self>,
    ) {
        let load_gen = {
            let slot = self
                .async_refresh
                .chat_page_load_gen
                .entry(chat_id.to_owned())
                .or_default();
            *slot = slot.wrapping_add(1);
            *slot
        };
        self.chat_load_errors.remove(chat_id);
        let shows_send =
            self.pending_sends.contains_key(chat_id) && !self.runtime.is_send_in_flight(chat_id);
        let rt = self.runtime.clone();
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            let reading = &mut self.async_refresh.remote_page_reads;
            *reading.entry(chat_id.to_owned()).or_default() += 1;
        }
        let (pid, cid) = (project_id.to_owned(), chat_id.to_owned());
        let delay = rt.chat_page_load_delay();
        cx.spawn(async move |this, cx| {
            if let Some(wait) = delay {
                cx.background_executor().timer(wait).await;
            }
            let (bg_pid, bg_cid) = (pid.clone(), cid.clone());
            let res = if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move {
                        let page = rt
                            .load_chat_page_with_cursor_for_host(host_id, &bg_pid, &bg_cid, None)?;
                        let in_oldest_turn = edits_in_oldest_turn(&rt, &page);
                        Ok::<_, AppError>((page, in_oldest_turn))
                    })
                    .await
            } else {
                rt.load_chat_page_with_cursor_on_host(host_id, &bg_pid, &bg_cid, None)
                    .await
                    .map(|page| (page, Ok(EarlierWork::default())))
            };
            let _ = this.update(cx, |s, cx| {
                if host_id.is_remote() {
                    s.finish_remote_page_read(&cid, cx);
                }
                if s.active_host_id() != host_id {
                    return;
                }
                let newest = s.async_refresh.chat_page_load_gen.get(&cid).copied();
                let shows_something = s.chat_pages.contains_key(&cid) || res.is_err();
                if newest != Some(load_gen) && shows_something {
                    return;
                }
                if !s.visible_chat_ids().iter().any(|id| id == &cid) {
                    return;
                }
                match res {
                    Ok((page, in_oldest_turn)) => {
                        match in_oldest_turn {
                            Ok(work) => s.keep_earlier_edits(&cid, &page, work, cx),
                            Err(error) => {
                                tracing::warn!(%error, "edits of the oldest turn were not read");
                                s.async_refresh.earlier_edits.remove(&cid);
                            }
                        }
                        let shows_send = shows_send && s.pending_sends.contains_key(&cid);
                        s.apply_chat_page_update(&pid, &cid, page, from_projection, cx);
                        s.keep_edited_lines(&cid, cx);
                        if shows_send {
                            s.drain_queued_prompt_if_idle(&cid, cx);
                        }
                    }
                    Err(err) => {
                        s.chat_load_errors.insert(cid, read_error(err));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_remote_page_read(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let refresh = &mut self.async_refresh;
        if let Some(reads) = refresh.remote_page_reads.get_mut(chat_id) {
            *reads -= 1;
            if *reads > 0 {
                return;
            }
            refresh.remote_page_reads.remove(chat_id);
        }
        refresh
            .last_chat_page_refresh
            .insert(chat_id.to_owned(), Instant::now());
        if let Some(project_id) = refresh.pending_chat_page_reloads.remove(chat_id) {
            self.schedule_visible_chat_reload(project_id, chat_id.to_owned(), cx);
        }
    }

    pub(super) fn reload_visible_chat_from_projection(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.reload_chat_page_inner(project_id, chat_id, true, cx);
    }

    pub(super) fn schedule_visible_chat_reload(
        &mut self,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        if self.async_refresh.remote_page_reads.contains_key(&chat_id) {
            let pending = &mut self.async_refresh.pending_chat_page_reloads;
            pending.insert(chat_id, project_id);
            return;
        }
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
}
