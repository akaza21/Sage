//! Bootstrap synchronization, visible-chat reloading, and reactive `BackendEvent` handling.

use gpui::Context;
use sage_domain::project::BootstrapSnapshot;
use sage_host_protocol::id::HostId;

use super::WorkbenchState;
use crate::runtime::BackendEvent;

mod artifact_notices;

impl WorkbenchState {
    pub fn reload_bootstrap(&mut self) {
        self.reload_bootstrap_selecting(None);
    }

    /// Runs startup work deferred until after the first painted GPUI frame (`#1435`, `#1436`).
    /// Idempotent when called from both `main.rs` and `WorkbenchView::new`.
    pub fn finish_deferred_startup(&mut self, cx: &mut Context<Self>) {
        if self.active_host_id().is_local() {
            self.runtime
                .engine()
                .set_preferred_harness_id(self.selected_harness_id.clone());
            if self.editor_folders.park_unsaved_gen == 0 {
                self.park_folders_with_unsaved_text_async(cx);
            }
        }
        if self.active_repo_project().is_some()
            && self.async_refresh.repo_project != self.active_repo_project()
        {
            self.activate_repo_state();
        }
    }

    pub(super) fn reload_bootstrap_selecting(&mut self, preferred_chat_id: Option<String>) {
        self.async_refresh.threads.host_changed(HostId::Local);
        let host_id = self.active_host_id();
        if host_id.is_remote() {
            return;
        }
        match self.runtime.bootstrap_for_host(host_id) {
            Ok(snap) => self.apply_bootstrap_snapshot(snap, preferred_chat_id),
            Err(err) => self.apply_bootstrap_error(err),
        }
    }

    pub(super) fn apply_bootstrap_snapshot(
        &mut self,
        snap: BootstrapSnapshot,
        preferred_chat_id: Option<String>,
    ) {
        self.apply_bootstrap_snapshot_inner(snap, preferred_chat_id, None);
    }

    pub(super) fn apply_bootstrap_snapshot_with_cx(
        &mut self,
        snap: BootstrapSnapshot,
        preferred_chat_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.apply_bootstrap_snapshot_inner(snap, preferred_chat_id, Some(cx));
    }

    fn apply_bootstrap_snapshot_inner(
        &mut self,
        snap: BootstrapSnapshot,
        preferred_chat_id: Option<String>,
        cx: Option<&mut Context<Self>>,
    ) {
        self.async_refresh
            .snapshot_replaced(self.hosts.active_host_id);
        self.bootstrap_error = None;
        let prev_project = self.active_project.as_ref().map(|p| p.id.clone());
        let prev_chat_id = self.active_chat_id.clone();
        let had_selected_harness = self.selected_harness_id.is_some();
        let initial_pre_paint = !self.bootstrap_loaded && cx.is_none();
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
        let is_local = self.active_host_id().is_local();
        if is_local {
            self.set_harnesses(self.runtime.harness_definitions());
        }
        let defaults = self.runtime.settings().new_chat_defaults().ok();
        let preferred = snap
            .session_id
            .is_some()
            .then(|| {
                snap.selected_harness_id
                    .clone()
                    .map(|h| (h, snap.selected_model_id.clone(), None))
            })
            .flatten()
            .or_else(|| defaults.and_then(|d| d.harness_id.map(|h| (h, d.model_id, d.effort))))
            .or_else(|| {
                snap.selected_harness_id
                    .map(|h| (h, snap.selected_model_id, None))
            });
        self.sync_selected_harness_and_model(preferred);
        if is_local {
            self.runtime
                .engine()
                .set_preferred_harness_id(self.selected_harness_id.clone());
        }
        let next_project_id = self.active_project.as_ref().map(|p| p.id.clone());
        let same_project = prev_project.is_some() && prev_project == next_project_id;
        if !same_project || !self.shows_folder_of(next_project_id.as_deref()) {
            if is_local {
                self.runtime.sync_active_project_to_acp();
            }
            self.subagent_stack.clear();
            self.return_thread = None;
            self.overview_terminals.clear();
            self.overview_terminals_chat_id = None;
            self.prune_removed_project_tabs();
            self.show_active_folder_tabs();
            if initial_pre_paint {
                self.load_editor_settings();
            } else {
                if let Some(cx) = cx {
                    self.park_folders_with_unsaved_text_async(cx);
                } else {
                    self.park_folders_with_unsaved_text();
                }
                self.activate_repo_state();
            }
            if prev_project.is_some() {
                self.drop_wider_unsent_access();
            }
        }
        self.rail_revision = self.rail_revision.wrapping_add(1);
        self.projection_revision = self.projection_revision.wrapping_add(1);

        if let Some(project) = self.active_project.clone() {
            if prev_project.as_deref() != Some(project.id.as_str()) {
                self.active_chat_id = None;
            }
            let rail = self
                .projects
                .iter()
                .chain(self.unscoped_chats.iter())
                .find(|p| p.id == project.id)
                .map_or(&[][..], |p| &p.rail_chats);
            let host_id = self.active_host_id();
            let runtime = &self.runtime;
            let is_open = |chat_id: &str| {
                rail.iter().any(|chat| chat.id == chat_id)
                    || runtime
                        .chat_tab_exists(host_id, &project.id, chat_id)
                        .unwrap_or(true)
            };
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
            self.split_chats = match prev_transient_split.or(loaded_split) {
                Some(pair)
                    if is_open(&pair.primary_chat_id) && is_open(&pair.secondary_chat_id) =>
                {
                    Some(pair)
                }
                Some(_) => {
                    let _ = self.runtime.settings().clear_agent_chat_split(&project.id);
                    None
                }
                None => None,
            };
            let explicit_pref = preferred_chat_id.filter(|p| is_open(p));
            if let Some(pref) = explicit_pref.clone() {
                self.active_chat_id = Some(pref);
            }
            let keeping_transient_child = self
                .active_chat_id
                .as_deref()
                .is_some_and(|cid| transient_child.as_deref() == Some(cid));
            if !keeping_transient_child
                && self
                    .active_chat_id
                    .as_deref()
                    .is_none_or(|cid| !is_open(cid))
            {
                let persisted_active = snap
                    .active_tab_id
                    .as_deref()
                    .filter(|cid| is_open(cid))
                    .map(str::to_owned);
                self.active_chat_id =
                    persisted_active.or_else(|| rail.first().map(|c| c.id.clone()));
            }
            if let Some(split) = &mut self.split_chats
                && !self.active_chat_id.as_deref().is_some_and(|cid| {
                    cid == split.primary_chat_id || cid == split.secondary_chat_id
                })
            {
                if let Some(pref) = explicit_pref {
                    split.primary_chat_id = pref;
                    let _ = self.runtime.settings().set_agent_chat_split(split.clone());
                } else {
                    self.active_chat_id = Some(split.primary_chat_id.clone());
                }
            }
            self.seed_nav_history();
        } else {
            self.active_chat_id = None;
            self.split_chats = None;
        }
        let next_chat_id = self.active_chat_id.clone();
        self.sync_right_pane_tabs();
        self.queue_visible_chat_loads();
        if self.active_host_id().is_local() {
            self.refresh_visible_delegated_subthreads();
        }
        if !had_selected_harness || next_chat_id.is_none() || next_chat_id != prev_chat_id {
            self.sync_active_selection_fields();
        }
        self.refresh_new_thread_defaults();
        self.sync_pull_requests_from_service();
    }

    pub fn handle_backend_events(&mut self, events: Vec<BackendEvent>, cx: &mut Context<Self>) {
        let runtime_events = events
            .into_iter()
            .map(crate::runtime::RuntimeEvent::Local)
            .collect();
        self.handle_runtime_events(runtime_events, cx);
    }

    pub fn handle_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        self.apply_backend_event(event, cx);
        cx.notify();
    }

    pub(super) fn apply_backend_event(&mut self, event: BackendEvent, cx: &mut Context<Self>) {
        match event {
            BackendEvent::ProjectionChanged {
                project_id,
                chat_id,
            } => {
                self.async_refresh.threads.chat_changed(&chat_id);
                let active_matches = self
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id);
                if active_matches && self.visible_chat_ids().iter().any(|id| id == &chat_id) {
                    self.schedule_visible_chat_reload(project_id.clone(), chat_id.clone(), cx);
                    self.ensure_delegated_subthreads_loaded(&project_id, &chat_id, cx);
                } else {
                    self.settle_background_send(&project_id, &chat_id, cx);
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
                artifact_id,
            } => {
                if self
                    .active_project
                    .as_ref()
                    .is_some_and(|p| p.id == project_id)
                    && self.visible_chat_ids().iter().any(|id| id == &chat_id)
                {
                    self.artifacts_revision = self.artifacts_revision.wrapping_add(1);
                    self.projection_revision = self.projection_revision.wrapping_add(1);
                    self.last_changed_artifact =
                        Some((project_id.clone(), chat_id.clone(), artifact_id.clone()));
                    self.overview_artifacts.note_dirty_artifact(
                        self.active_host_id(),
                        project_id,
                        chat_id.clone(),
                        artifact_id,
                    );
                    if self.active_chat_id.as_deref() == Some(chat_id.as_str()) {
                        self.sync_overview_artifact_summary_async(cx);
                        self.sync_overview_db_artifacts_async(cx);
                        self.auto_open_artifacts(cx);
                    }
                }
            }
            BackendEvent::ArtifactsNotice(notice) => self.apply_artifacts_notice(notice, cx),
            BackendEvent::OpenRequestsChanged => self.refresh_open_requests(cx),
            BackendEvent::HarnessesUpdated => self.on_harnesses_updated(cx),
            BackendEvent::HarnessRefreshFinished { error } => {
                match self.active_host_id() {
                    HostId::Local => self.set_harnesses(self.runtime.harness_definitions()),
                    HostId::Remote(iid) => self.spawn_remote_resync(iid, cx),
                }
                self.finish_harness_refresh(error, cx);
            }
            BackendEvent::HarnessModelsReady { harness_id, models } => {
                self.apply_probed_models_for_harness(harness_id, models);
            }
            BackendEvent::CommandsChanged => {
                self.draft_commands_rev = self.draft_commands_rev.wrapping_add(1);
            }
            BackendEvent::McpServersChanged => self.async_refresh.mcp_servers_rev += 1,
            BackendEvent::PinnedAppsChanged => {
                self.pinned_apps_rev = self.pinned_apps_rev.wrapping_add(1);
            }
            BackendEvent::RepoStateChanged { project_id } => match project_id {
                Some(project_id) => {
                    self.runtime
                        .shared_diff_cache()
                        .invalidate_project(self.active_host_id(), &project_id);
                    let _ = self.apply_repo_snapshot(&project_id);
                }
                None => self.sync_pull_requests_from_service(),
            },
            BackendEvent::QuotaUpdated(summary) => self.provider_usage = Some(summary),
            BackendEvent::QuotaProbeFinished { summary, error } => {
                if let Some(s) = summary {
                    self.provider_usage = Some(s);
                }
                let id = self.async_refresh.quota_toast_id.take();
                self.finish_tracked_refresh_toast(id, "Provider usage updated.", error, cx);
            }
            BackendEvent::SessionImportProgress(p) => self.apply_session_import_progress(p, cx),
            BackendEvent::HarnessInstallProgress(p) => self.apply_harness_install_progress(p, cx),
            BackendEvent::VoiceProgress(progress) => {
                self.voice_state.progress = Some(progress);
                self.voice_state.error = None;
            }
            BackendEvent::VoiceDownloadFinished(result) => {
                let model = self.voice_state.downloading.take();
                self.voice_state.progress = None;
                self.voice_state.status_rev = self.voice_state.status_rev.wrapping_add(1);
                match result {
                    Ok(()) => {
                        self.voice_state.error = None;
                        let name = model.map_or("The voice model", |model| model.name);
                        self.push_toast(format!("{name} is ready for dictation."), false);
                    }
                    Err(err) => {
                        let cancelled = err.to_ascii_lowercase().contains("cancel");
                        self.voice_state.error = (!cancelled).then(|| err.clone());
                        self.push_toast(err, !cancelled);
                    }
                }
            }
            spoken @ BackendEvent::VoiceDictationEvent { .. } => {
                self.record_voice_dictation_event(spoken);
            }
            BackendEvent::VoiceModelMissing { session_id } => {
                self.end_dictation_without_model(&session_id, cx);
            }
            BackendEvent::VoiceDictationEnded { session_id, error } => {
                self.finish_voice_dictation_session(&session_id, error, cx);
            }
            BackendEvent::SteerAccepted { chat_id, queue_id } => {
                self.remove_queued_prompt(&chat_id, queue_id, cx);
                if let Some(next_id) = self
                    .next_queued(&chat_id)
                    .filter(|q| !q.text.trim_start().starts_with('/'))
                    .map(|q| q.id)
                {
                    self.try_steer_queued_entry(&chat_id, next_id);
                }
                self.send_next_queued(&chat_id, cx);
            }
            BackendEvent::SteerFallback { chat_id, queue_id } => {
                if let Some(item) = self
                    .queued_prompts
                    .get_mut(&chat_id)
                    .and_then(|l| l.iter_mut().find(|q| q.id == queue_id))
                {
                    item.steering = false;
                }
                self.send_next_queued(&chat_id, cx);
            }
            BackendEvent::SendFailed {
                chat_id,
                prompt,
                error,
            } => {
                if let Some(pending) = self.pending_send_turns.remove(&chat_id) {
                    self.remember_failed_send_intent(&chat_id, &prompt, pending.client_intent_id);
                }
                self.record_failed_send_draft(chat_id, prompt, error);
            }
            BackendEvent::Toast { message, is_error } => self.push_toast(message, is_error),
            BackendEvent::Resync => self.resync_all_connected_hosts(cx),
        }
    }
}
