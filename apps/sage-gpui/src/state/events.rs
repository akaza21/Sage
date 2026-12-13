//! Bootstrap synchronization, visible-chat reloading, and reactive `BackendEvent` handling.

use std::collections::HashSet;
use std::time::Instant;

use gpui::Context;
use sage_acp_protocol::lifecycle::TurnState;
use sage_domain::project::BootstrapSnapshot;
use sage_ui_model::ChatViewModelCache;

use super::{LoadedChat, RightPaneLens, WorkbenchState};
use crate::runtime::BackendEvent;

impl WorkbenchState {
    pub fn reload_bootstrap(&mut self) {
        self.reload_bootstrap_selecting(None);
    }

    pub(super) fn reload_bootstrap_selecting(&mut self, preferred_chat_id: Option<String>) {
        if let Ok(snap) = self.runtime.bootstrap() {
            self.apply_bootstrap_snapshot(snap, preferred_chat_id);
        }
    }

    pub(super) fn apply_bootstrap_snapshot(
        &mut self,
        snap: BootstrapSnapshot,
        preferred_chat_id: Option<String>,
    ) {
        self.rail_refresh_gen = self.rail_refresh_gen.wrapping_add(1);
        self.rail_refresh_in_flight = false;
        let prev_project = self.active_project.as_ref().map(|p| p.id.clone());
        self.projects = snap.projects;
        self.unscoped_chats = snap.unscoped_chats;
        self.active_project = snap.project;
        self.harnesses = self.runtime.harness_definitions();
        let defaults = self.runtime.settings().new_chat_defaults().ok();
        let preferred = snap
            .selected_harness_id
            .map(|h| (h, snap.selected_model_id, None))
            .or_else(|| defaults.and_then(|d| d.harness_id.map(|h| (h, d.model_id, d.effort))));
        self.sync_selected_harness_and_model(preferred);
        let next_project_id = self.active_project.as_ref().map(|p| p.id.clone());
        let same_project = prev_project.as_deref().is_some()
            && prev_project.as_deref() == next_project_id.as_deref();
        if !same_project {
            self.runtime.sync_active_project_to_acp();
            self.right_pane_file = None;
            self.right_pane_tabs
                .retain(|lens| *lens != RightPaneLens::File);
            if self.right_pane_lens == RightPaneLens::File {
                self.right_pane_lens = self
                    .right_pane_tabs
                    .last()
                    .copied()
                    .unwrap_or(RightPaneLens::NewTab);
            }
            self.active_subagent = None;
            self.return_thread = None;
            self.overview_terminals.clear();
            self.overview_terminals_chat_id = None;
            self.overview_dismissed_turn_id = None;
            self.overview_auto_sig = None;
            self.overview_goal_sig = None;
        }
        if !same_project || !snap.repositories.roots.is_empty() {
            self.repositories = snap.repositories;
            self.git_revision = self.git_revision.wrapping_add(1);
        }
        self.last_rail_refresh = Some(Instant::now());
        self.rail_revision = self.rail_revision.wrapping_add(1);
        self.projection_revision = self.projection_revision.wrapping_add(1);

        if let Some(project) = self.active_project.clone() {
            if prev_project.as_deref() != Some(project.id.as_str()) {
                self.nav_history.clear();
                self.nav_cursor = 0;
                self.nav_project_id = Some(project.id.clone());
                self.active_chat_id = None;
            }
            let rail_ids: HashSet<&str> = self
                .projects
                .iter()
                .chain(self.unscoped_chats.iter())
                .find(|p| p.id == project.id)
                .map(|p| p.rail_chats.iter().map(|c| c.id.as_str()).collect())
                .unwrap_or_default();
            let loaded_split = self
                .runtime
                .settings()
                .agent_chat_split(&project.id)
                .ok()
                .flatten();
            self.split_chats = match loaded_split {
                Some(pair)
                    if rail_ids.contains(pair.primary_chat_id.as_str())
                        && rail_ids.contains(pair.secondary_chat_id.as_str()) =>
                {
                    Some(pair)
                }
                Some(_) => {
                    let _ = self.runtime.settings().clear_agent_chat_split(&project.id);
                    None
                }
                None => None,
            };
            if let Some(pref) = preferred_chat_id
                && rail_ids.contains(pref.as_str())
            {
                self.active_chat_id = Some(pref);
            }
            if self.active_chat_id.is_none()
                || self
                    .active_chat_id
                    .as_deref()
                    .is_some_and(|cid| !rail_ids.contains(cid))
            {
                self.active_chat_id = self
                    .projects
                    .iter()
                    .chain(self.unscoped_chats.iter())
                    .find(|p| p.id == project.id)
                    .and_then(|p| p.rail_chats.first())
                    .map(|c| c.id.clone());
            }
            if self.nav_history.is_empty()
                && let Some(cid) = self.active_chat_id.clone()
            {
                self.nav_history.push(cid);
                self.nav_cursor = 0;
            }
        } else {
            self.active_chat_id = None;
            self.split_chats = None;
            self.nav_history.clear();
            self.nav_cursor = 0;
            self.nav_project_id = None;
        }
        self.reload_visible_chats();
        self.sync_active_selection_fields();
        self.refresh_chat_pull_requests_cache();
    }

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

    pub fn reload_visible_chats(&mut self) {
        let Some(project_id) = self.active_project.as_ref().map(|p| p.id.clone()) else {
            self.chat_pages.clear();
            self.runtime.set_shown_chats(std::iter::empty());
            return;
        };
        let visible = self.visible_chat_ids();
        self.runtime.set_shown_chats(visible.clone());
        self.chat_pages.retain(|id, _| visible.contains(id));
        for chat_id in visible {
            self.reload_chat_page(&project_id, &chat_id);
        }
    }

    pub fn reload_chat_page(&mut self, project_id: &str, chat_id: &str) {
        let Ok(page) = self.runtime.load_chat_page(project_id, chat_id) else {
            return;
        };
        self.scan_chat_pull_requests(chat_id, &page);
        if let Some(entry) = self.chat_pages.get_mut(chat_id) {
            entry.view = entry.cache.apply_page(&page).clone();
            entry.page = page;
        } else {
            let mut cache = ChatViewModelCache::new();
            let view = cache.apply_page(&page).clone();
            self.chat_pages
                .insert(chat_id.to_owned(), LoadedChat { page, cache, view });
        }
        self.seed_chat_selection_from_page(chat_id);
    }

    pub fn handle_backend_events(&mut self, events: Vec<BackendEvent>, cx: &mut Context<Self>) {
        if events.is_empty() {
            return;
        }
        for event in events {
            self.apply_backend_event(event, cx);
        }
        cx.notify();
    }

    pub fn handle_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        self.apply_backend_event(event, cx);
        cx.notify();
    }

    fn apply_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::ProjectionChanged {
                project_id,
                chat_id,
            } => {
                self.projection_revision = self.projection_revision.wrapping_add(1);
                let active_matches = self
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id);
                if active_matches && self.visible_chat_ids().iter().any(|id| id == &chat_id) {
                    let was_running = self
                        .chat_pages
                        .get(&chat_id)
                        .is_some_and(|l| l.view.cancellable_turn_id.is_some());
                    self.reload_chat_page(&project_id, &chat_id);
                    let now_running = self
                        .chat_pages
                        .get(&chat_id)
                        .is_some_and(|l| l.view.cancellable_turn_id.is_some());
                    self.reconcile_pending_send_for_chat(&chat_id);
                    if self.active_chat_id.as_deref() == Some(chat_id.as_str()) {
                        self.maybe_auto_open_overview(&chat_id);
                    }
                    if was_running && !now_running {
                        self.mark_chat_read(&project_id, &chat_id);
                        if !self.is_active_project_private() {
                            self.refresh_active_repositories_async(project_id.clone(), cx);
                        }
                        let ended_ok = self.chat_pages.get(&chat_id).is_some_and(|l| {
                            l.page
                                .turns
                                .as_slice()
                                .first()
                                .is_none_or(|t| t.state == TurnState::Completed)
                        });
                        if ended_ok {
                            self.drain_queued_prompt_if_idle(&chat_id, cx);
                        }
                    }
                } else {
                    self.pending_send_turns.remove(&chat_id);
                    self.pending_sends.remove(&chat_id);
                    self.drain_background_queued_chat(&project_id, &chat_id, cx);
                }
                self.schedule_rail_refresh(cx);
            }
            BackendEvent::ArtifactsChanged {
                project_id,
                chat_id,
            } => {
                if self
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id)
                    && self.visible_chat_ids().iter().any(|id| id == &chat_id)
                {
                    self.artifacts_revision = self.artifacts_revision.wrapping_add(1);
                    self.projection_revision = self.projection_revision.wrapping_add(1);
                    let is_active = self.active_chat_id.as_deref() == Some(chat_id.as_str());
                    let auto_open = self
                        .runtime
                        .settings()
                        .artifact_preferences()
                        .ok()
                        .is_none_or(|p| p.auto_open_artifacts);
                    if is_active && auto_open {
                        self.open_right_pane_lens(RightPaneLens::Artifacts, cx);
                    }
                }
            }
            BackendEvent::HarnessesUpdated => {
                self.harnesses = self.runtime.harness_definitions();
                let preferred = self
                    .runtime
                    .settings()
                    .new_chat_defaults()
                    .ok()
                    .and_then(|d| d.harness_id.map(|h| (h, d.model_id, d.effort)));
                self.sync_selected_harness_and_model(preferred);
                if let Some(hid) = self.selected_harness_id.clone()
                    && self.cached_models_for_harness(&hid).is_empty()
                {
                    self.request_harness_models_async(hid, cx);
                }
            }
            BackendEvent::HarnessModelsReady { harness_id, models } => {
                self.apply_probed_models_for_harness(harness_id, models);
            }
            BackendEvent::CommandsChanged => {
                self.draft_commands_rev = self.draft_commands_rev.wrapping_add(1);
            }
            BackendEvent::PinnedAppsChanged => {
                self.pinned_apps_rev = self.pinned_apps_rev.wrapping_add(1);
            }
            BackendEvent::ChatPullRequestsUpdated {
                chat_id,
                prs,
                synced_urls,
            } => {
                for url in synced_urls {
                    self.in_flight_pr_urls.remove(&url);
                }
                if prs.is_empty() {
                    self.chat_pull_requests.remove(&chat_id);
                } else {
                    self.chat_pull_requests.insert(chat_id, prs);
                }
            }
            BackendEvent::QuotaUpdated(summary) => {
                self.provider_usage = Some(summary);
            }
            BackendEvent::VoiceProgress(progress) => {
                self.voice_state.downloading = progress.stage != "ready";
                self.voice_state.progress = Some(progress);
                self.voice_state.error = None;
            }
            BackendEvent::VoiceDownloadFinished(result) => {
                self.voice_state.downloading = false;
                self.voice_state.status_rev = self.voice_state.status_rev.wrapping_add(1);
                match result {
                    Ok(()) => {
                        self.voice_state.error = None;
                        self.push_toast("Offline voice models ready.", false);
                    }
                    Err(err) => {
                        let cancelled = err.to_ascii_lowercase().contains("cancel");
                        self.voice_state.error = (!cancelled).then(|| err.clone());
                        self.push_toast(err, !cancelled);
                    }
                }
            }
            BackendEvent::VoiceDictationEvent {
                target_chat_id,
                text,
                stable_text,
                unstable_tail,
                is_final,
            } => {
                self.record_voice_dictation_event(
                    target_chat_id,
                    text,
                    stable_text,
                    unstable_tail,
                    is_final,
                );
            }
            BackendEvent::VoiceDictationEnded { error } => {
                self.finish_voice_dictation_session(error, cx);
            }
            BackendEvent::SteerAccepted { chat_id, queue_id } => {
                self.remove_queued_prompt(&chat_id, queue_id, cx);
                if let Some(next_id) = self
                    .queued_prompts
                    .get(&chat_id)
                    .and_then(|list| list.first())
                    .filter(|q| !q.steering && !q.text.trim_start().starts_with('/'))
                    .map(|q| q.id)
                {
                    self.try_steer_queued_entry(&chat_id, next_id);
                }
            }
            BackendEvent::SteerFallback { chat_id, queue_id } => {
                if let Some(list) = self.queued_prompts.get_mut(&chat_id)
                    && let Some(item) = list.iter_mut().find(|q| q.id == queue_id)
                {
                    item.steering = false;
                }
                self.drain_queued_prompt_if_idle(&chat_id, cx);
            }
            BackendEvent::SendFailed {
                chat_id,
                prompt,
                error,
            } => {
                self.pending_send_turns.remove(&chat_id);
                self.record_failed_send_draft(chat_id, prompt, error);
            }
            BackendEvent::Toast { message, is_error } => {
                self.push_toast(message, is_error);
            }
            BackendEvent::Resync => {
                self.runtime.acp().acknowledge_projection_bootstrap();
                self.reload_bootstrap();
                let visible = self.visible_chat_ids();
                for cid in visible {
                    self.drain_queued_prompt_if_idle(&cid, cx);
                }
            }
        }
    }
}
