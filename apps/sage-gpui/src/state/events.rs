//! Bootstrap synchronization, visible-chat reloading, and reactive `BackendEvent` handling.

use std::collections::HashSet;

use gpui::Context;
use sage_domain::project::BootstrapSnapshot;

use super::{RightPaneLens, WorkbenchState};
use crate::runtime::BackendEvent;

impl WorkbenchState {
    pub fn reload_bootstrap(&mut self) {
        self.reload_bootstrap_selecting(None);
    }

    pub(super) fn reload_bootstrap_selecting(&mut self, preferred_chat_id: Option<String>) {
        match self.runtime.bootstrap() {
            Ok(snap) => {
                self.bootstrap_error = None;
                self.apply_bootstrap_snapshot(snap, preferred_chat_id);
            }
            Err(err) => {
                self.bootstrap_error = Some(err.to_string());
                self.bootstrap_loaded = true;
            }
        }
    }

    pub(super) fn apply_bootstrap_snapshot(
        &mut self,
        snap: BootstrapSnapshot,
        preferred_chat_id: Option<String>,
    ) {
        self.async_refresh.snapshot_replaced();
        let prev_project = self.active_project.as_ref().map(|p| p.id.clone());
        let prev_chat_id = self.active_chat_id.clone();
        let had_selected_harness = self.selected_harness_id.is_some();
        self.projects = snap.projects;
        self.bootstrap_loaded = true;
        self.unscoped_chats = snap.unscoped_chats;
        self.active_project = snap.project;
        self.chat_load_errors.retain(|cid, _| {
            self.projects
                .iter()
                .chain(&self.unscoped_chats)
                .any(|p| p.rail_chats.iter().any(|c| c.id == *cid))
        });
        self.harnesses = self.runtime.harness_definitions();
        let defaults = self.runtime.settings().new_chat_defaults().ok();
        let preferred = if snap.session_id.is_some() {
            snap.selected_harness_id
                .clone()
                .map(|h| (h, snap.selected_model_id.clone(), None))
        } else {
            None
        }
        .or_else(|| defaults.and_then(|d| d.harness_id.map(|h| (h, d.model_id, d.effort))))
        .or_else(|| {
            snap.selected_harness_id
                .map(|h| (h, snap.selected_model_id, None))
        });
        self.sync_selected_harness_and_model(preferred);
        let next_project_id = self.active_project.as_ref().map(|p| p.id.clone());
        let same_project = prev_project.as_deref().is_some()
            && prev_project.as_deref() == next_project_id.as_deref();
        if !same_project {
            // N-001: save outgoing chat's scoped tabs BEFORE project browser-tab sync alters `right_pane_lens`.
            self.save_right_pane_tabs_for_chat(prev_chat_id.as_deref());
            self.runtime.sync_active_project_to_acp();
            self.subagent_stack.clear();
            self.return_thread = None;
            self.overview_terminals.clear();
            self.overview_terminals_chat_id = None;
            self.sync_right_pane_browser_tabs_for_active_project();
        }
        if !same_project {
            self.activate_repo_state();
        }
        self.rail_revision = self.rail_revision.wrapping_add(1);
        self.projection_revision = self.projection_revision.wrapping_add(1);

        if let Some(project) = self.active_project.clone() {
            if prev_project.as_deref() != Some(project.id.as_str()) {
                self.active_chat_id = None;
            }
            let rail_ids: HashSet<&str> = self
                .projects
                .iter()
                .chain(self.unscoped_chats.iter())
                .find(|p| p.id == project.id)
                .map(|p| p.rail_chats.iter().map(|c| c.id.as_str()).collect())
                .unwrap_or_default();
            let transient_child = same_project
                .then(|| {
                    self.return_thread
                        .as_ref()
                        .map(|r| r.target_chat_id.clone())
                })
                .flatten();
            let prev_transient_split = transient_child.as_deref().and_then(|cid| {
                self.split_chats
                    .clone()
                    .filter(|s| s.primary_chat_id == cid || s.secondary_chat_id == cid)
            });
            let loaded_split = self
                .runtime
                .settings()
                .agent_chat_split(&project.id)
                .ok()
                .flatten();
            self.split_chats = if let Some(pair) = prev_transient_split {
                Some(pair)
            } else {
                match loaded_split {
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
                }
            };
            let explicit_pref = preferred_chat_id.filter(|p| rail_ids.contains(p.as_str()));
            if let Some(pref) = explicit_pref.clone() {
                self.active_chat_id = Some(pref);
            }
            let keeping_transient_child = self
                .active_chat_id
                .as_deref()
                .is_some_and(|cid| transient_child.as_deref() == Some(cid));
            if !keeping_transient_child
                && (self.active_chat_id.is_none()
                    || self
                        .active_chat_id
                        .as_deref()
                        .is_some_and(|cid| !rail_ids.contains(cid)))
            {
                let persisted_active = snap
                    .active_tab_id
                    .as_deref()
                    .filter(|cid| rail_ids.contains(*cid))
                    .map(str::to_owned);
                self.active_chat_id = persisted_active.or_else(|| {
                    self.projects
                        .iter()
                        .chain(self.unscoped_chats.iter())
                        .find(|p| p.id == project.id)
                        .and_then(|p| p.rail_chats.first())
                        .map(|c| c.id.clone())
                });
            }
            // S-94 invariant: whenever a split pair is active, `active_chat_id` must belong
            // to that pair so panes, highlight, title bar, and sidebar logos always agree.
            if let Some(split) = &mut self.split_chats {
                let in_split = self.active_chat_id.as_deref().is_some_and(|cid| {
                    cid == split.primary_chat_id || cid == split.secondary_chat_id
                });
                if !in_split {
                    if let Some(pref) = explicit_pref {
                        split.primary_chat_id = pref;
                        let _ = self.runtime.settings().set_agent_chat_split(split.clone());
                    } else {
                        self.active_chat_id = Some(split.primary_chat_id.clone());
                    }
                }
            }
            self.ensure_nav_history_seeded();
        } else {
            self.active_chat_id = None;
            self.split_chats = None;
        }
        let next_chat_id = self.active_chat_id.clone();
        if !same_project {
            self.restore_right_pane_tabs_for_chat(next_chat_id.as_deref());
        } else {
            self.sync_right_pane_tabs_for_chat(prev_chat_id.as_deref(), next_chat_id.as_deref());
        }
        self.queue_visible_chat_loads();
        self.refresh_visible_delegated_subthreads();
        if !had_selected_harness || self.active_chat_id != prev_chat_id {
            self.sync_active_selection_fields();
        }
        self.refresh_new_thread_defaults();
        self.sync_pull_requests_from_service();
    }

    pub fn handle_backend_events(&mut self, events: Vec<BackendEvent>, cx: &mut Context<Self>) {
        self.flush_pending_chat_loads(cx);
        if events.is_empty() {
            return;
        }
        let redraw = !matches!(events[..], [BackendEvent::OpenRequestsChanged]);
        let mut seen_proj: HashSet<(String, String)> = HashSet::new();
        for event in events {
            if let BackendEvent::ProjectionChanged {
                ref project_id,
                ref chat_id,
            } = event
                && !seen_proj.insert((project_id.clone(), chat_id.clone()))
            {
                continue;
            }
            self.apply_backend_event(event, cx);
        }
        if redraw {
            cx.notify();
        }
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
                self.async_refresh.threads.chat_changed(&chat_id);
                let active_matches = self
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id);
                if active_matches && self.visible_chat_ids().iter().any(|id| id == &chat_id) {
                    self.schedule_visible_chat_reload(project_id.clone(), chat_id.clone(), cx);
                    self.ensure_delegated_subthreads_loaded(&project_id, &chat_id, cx);
                } else {
                    if self.awaits_first_turn(&chat_id) {
                        self.ensure_threads([(project_id.as_str(), chat_id.as_str())], cx);
                    } else {
                        self.pending_send_turns.remove(&chat_id);
                        self.pending_sends.remove(&chat_id);
                    }
                    self.drain_background_queued_chat(&project_id, &chat_id, cx);
                }
                self.refresh_open_subagent_frames_for_projection(&project_id, &chat_id, cx);
                self.schedule_rail_refresh(cx);
            }
            BackendEvent::SubthreadsChanged {
                project_id,
                parent_chat_id,
            } => {
                self.async_refresh.threads.chat_changed(&parent_chat_id);
                self.refresh_delegated_subthreads_async(project_id, parent_chat_id, cx);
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
                    if is_active {
                        self.sync_overview_db_artifacts_async(cx);
                    }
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
            BackendEvent::OpenRequestsChanged => self.refresh_open_requests(cx),
            BackendEvent::HarnessesUpdated => {
                self.harnesses = self.runtime.harness_definitions();
                self.refresh_new_thread_defaults();
                if !self.apply_default_agent_to_active_untouched_draft() {
                    let preferred = self
                        .runtime
                        .settings()
                        .new_chat_defaults()
                        .ok()
                        .and_then(|d| d.harness_id.map(|h| (h, d.model_id, d.effort)));
                    self.sync_selected_harness_and_model(preferred);
                }
                if let Some(hid) = self.selected_harness_id.clone()
                    && self.cached_models_for_harness(&hid).is_empty()
                {
                    let known = self.runtime.known_models_for_harness(&hid);
                    if !known.is_empty() {
                        self.apply_probed_models_for_harness(hid, known);
                    } else if !sage_acp_core::known_harness_spec(&hid)
                        .is_some_and(|spec| spec.usage_probe_on_demand_only)
                        && self.models_auto_attempted.insert(hid.clone())
                    {
                        self.request_harness_models_async(hid, cx);
                    }
                }
            }
            BackendEvent::HarnessRefreshFinished { error } => {
                self.harnesses = self.runtime.harness_definitions();
                let id = self.harness_refresh_toast_id.take();
                self.finish_tracked_refresh_toast(id, "Harnesses updated.", error, cx);
            }
            BackendEvent::HarnessModelsReady { harness_id, models } => {
                self.apply_probed_models_for_harness(harness_id, models);
                self.refresh_new_thread_defaults();
            }
            BackendEvent::CommandsChanged => {
                self.draft_commands_rev = self.draft_commands_rev.wrapping_add(1);
            }
            BackendEvent::PinnedAppsChanged => {
                self.pinned_apps_rev = self.pinned_apps_rev.wrapping_add(1);
            }
            BackendEvent::RepoStateChanged { project_id } => match project_id {
                Some(project_id) => {
                    self.apply_repo_snapshot(&project_id);
                }
                None => self.sync_pull_requests_from_service(),
            },
            BackendEvent::QuotaUpdated(summary) => {
                self.provider_usage = Some(summary);
            }
            BackendEvent::QuotaProbeFinished { summary, error } => {
                if let Some(s) = summary {
                    self.provider_usage = Some(s);
                }
                let id = self.quota_refresh_toast_id.take();
                self.finish_tracked_refresh_toast(id, "Provider usage updated.", error, cx);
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
                self.refresh_open_requests(cx);
                let visible = self.visible_chat_ids();
                for cid in visible {
                    self.drain_queued_prompt_if_idle(&cid, cx);
                }
            }
        }
    }
}
