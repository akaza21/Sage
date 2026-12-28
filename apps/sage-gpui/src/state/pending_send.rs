//! 0ms optimistic pending-send transcript turns, seamless `ProjectionChanged` reconciliation,
//! non-blocking draft-chat creation, and cold-start send cancellation.

#[path = "pending_send_types.rs"]
mod types;

use std::time::Instant;

use gpui::Context;
use sage_acp_store::AcpChatPage;
use sage_domain::chat::WorkbenchWindowMode;

pub(super) use self::types::{DraftArrival, DraftSendRequest, image_previews_from_attachments};
pub use self::types::{
    MAX_PENDING_SENDS, PendingSendImagePreview, PendingSendTurn, pending_turn_reconciled,
};

use super::{
    ComposerAttachment, DRAFT_CHAT_KEY, NEW_THREAD_KEY, PendingSendSnapshot, WorkbenchState,
};
use crate::runtime::Picture;

fn turns_before_send(page: &AcpChatPage) -> (usize, Option<String>) {
    let turns = page.turns.as_slice();
    (turns.len(), turns.first().map(|t| t.id.as_str().to_owned()))
}

impl WorkbenchState {
    /// Marks `chat_id` pinned in-memory at 0ms when `sidebar_auto_pin` is enabled and persists
    /// the SQLite pin off the UI thread so pressing Enter never stalls.
    pub fn apply_auto_pin_async(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.sidebar_auto_pin {
            return;
        }
        if let Some(chat) = self
            .projects
            .iter_mut()
            .chain(self.unscoped_chats.iter_mut())
            .find(|p| p.id == project_id)
            .and_then(|p| p.rail_chats.iter_mut().find(|c| c.id == chat_id))
            && !chat.pinned
        {
            chat.pinned = true;
            self.rail_revision = self.rail_revision.wrapping_add(1);
        }
        let rt = self.runtime.clone();
        let host_id = self.host_id_for_chat(chat_id);
        let pid = project_id.to_owned();
        let cid = chat_id.to_owned();
        cx.background_executor()
            .spawn(async move {
                let _ = rt.ensure_chat_pinned_for_host(host_id, &pid, &cid);
            })
            .detach();
    }

    pub(super) fn as_attachments(&self, pictures: &[Picture]) -> Vec<ComposerAttachment> {
        let attachments = pictures.iter().map(|(media_type, bytes)| {
            let name = self.runtime.attached_image_name(bytes);
            ComposerAttachment::image(
                uuid::Uuid::new_v4().to_string(),
                name.unwrap_or_else(|| "image".to_owned()),
                *media_type,
                bytes.clone(),
            )
        });
        attachments.collect()
    }

    pub(super) fn build_pending_send_turn(
        &self,
        chat_key: &str,
        prompt: &str,
        snap: &PendingSendSnapshot,
    ) -> PendingSendTurn {
        let display_text = if snap.raw_draft.trim().is_empty() {
            prompt.to_owned()
        } else {
            snap.raw_draft.clone()
        };
        let (baseline_turn_count, baseline_latest_turn_id) = self
            .chat_pages
            .get(chat_key)
            .map_or((0, None), |loaded| turns_before_send(&loaded.page));
        let client_intent_id = self
            .async_refresh
            .failed_send_intents
            .get(chat_key)
            .filter(|(saved_prompt, _)| saved_prompt == prompt)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        PendingSendTurn {
            prompt_text: prompt.to_owned(),
            display_text,
            images: image_previews_from_attachments(&snap.attachments),
            started_at: Instant::now(),
            created_at_ms: sage_core::time::now_millis(),
            client_intent_id,
            sending: true,
            baseline_turn_count,
            baseline_latest_turn_id,
        }
    }

    pub(super) fn insert_pending_send(
        &mut self,
        key: String,
        snap: PendingSendSnapshot,
        turn: PendingSendTurn,
    ) {
        if self.pending_sends.len() >= MAX_PENDING_SENDS
            && !self.pending_sends.contains_key(&key)
            && let Some(evict) = self.pending_sends.keys().next().cloned()
        {
            self.pending_sends.remove(&evict);
            self.pending_send_turns.remove(&evict);
        }
        if self.pending_send_turns.len() >= MAX_PENDING_SENDS
            && !self.pending_send_turns.contains_key(&key)
            && let Some(evict) = self.pending_send_turns.keys().next().cloned()
        {
            self.pending_send_turns.remove(&evict);
        }
        self.pending_sends.insert(key.clone(), snap);
        self.pending_send_turns.insert(key.clone(), turn);
        self.async_refresh.failed_send_intents.remove(&key);
    }

    pub fn failed_send_intent_for(&self, chat_id: &str) -> Option<&(String, String)> {
        self.async_refresh.failed_send_intents.get(chat_id)
    }

    pub(super) fn remember_failed_send_intent(
        &mut self,
        chat_id: &str,
        prompt: &str,
        intent_id: String,
    ) {
        let map = &mut self.async_refresh.failed_send_intents;
        if map.len() >= MAX_PENDING_SENDS
            && !map.contains_key(chat_id)
            && let Some(evict) = map.keys().next().cloned()
        {
            map.remove(&evict);
        }
        map.insert(chat_id.to_owned(), (prompt.to_owned(), intent_id));
    }

    /// Reconciles `PendingSendTurn` against the freshly loaded `chat_pages` entry for `chat_id`.
    /// Returns `true` if a pending send was reconciled and removed.
    pub fn reconcile_pending_send_for_chat(&mut self, chat_id: &str) -> bool {
        let Some(loaded) = self.chat_pages.get(chat_id) else {
            return false;
        };
        let send_ended = !self.runtime.is_send_in_flight(chat_id);
        if let Some(pending) = self.pending_send_turns.get_mut(chat_id) {
            if self.runtime.holds_sends(chat_id) {
                (pending.baseline_turn_count, pending.baseline_latest_turn_id) =
                    turns_before_send(&loaded.page);
                return false;
            }
            if pending_turn_reconciled(pending, &loaded.page) {
                self.pending_send_turns.remove(chat_id);
                self.async_refresh.failed_send_intents.remove(chat_id);
                if send_ended {
                    self.pending_sends.remove(chat_id);
                }
                return true;
            }
            return false;
        }
        send_ended && self.pending_sends.remove(chat_id).is_some()
    }

    pub(super) fn discard_pending_send(&mut self, chat_id: &str) {
        let host_id = self.host_id_for_chat(chat_id);
        let project_id = self.strict_project_id_for_chat(chat_id);
        if host_id.is_remote() || self.runtime.is_send_in_flight(chat_id) {
            self.runtime
                .cancel_pending_send_for_host(host_id, project_id, chat_id);
        }
        self.pending_sends.remove(chat_id);
        self.pending_send_turns.remove(chat_id);
    }

    /// Cancels either an in-flight cold-start send (`PendingSendTurn`) or a running ACP turn.
    pub fn cancel_active_send_or_turn(&mut self, chat_key: &str, cx: &mut Context<Self>) {
        let has_pending = self.pending_send_turns.contains_key(chat_key)
            || self.pending_sends.contains_key(chat_key);
        if has_pending && !self.has_live_turn(chat_key) {
            let host_id = self.host_id_for_chat(chat_key);
            let project_id = self.strict_project_id_for_chat(chat_key);
            self.runtime
                .cancel_pending_send_for_host(host_id, project_id, chat_key);
            let pending = self.pending_send_turns.remove(chat_key);
            let fallback_prompt = pending
                .as_ref()
                .map(|p| p.display_text.clone())
                .unwrap_or_default();
            if self.pending_sends.contains_key(chat_key) || !fallback_prompt.is_empty() {
                self.return_unsent_prompt(chat_key, fallback_prompt);
                self.last_send_errors.remove(chat_key);
                let cancelled = "Cancelled starting session.";
                self.push_toast(self.named_unless_shown(chat_key, cancelled), false);
            }
            cx.notify();
            return;
        }
        self.cancel_turn_for_chat(chat_key, cx);
    }

    /// Spawns off-UI-thread chat creation and bootstrap when sending from an unsent draft,
    /// preserving 0ms optimistic rendering and migrating the pending turn seamlessly once created.
    pub(super) fn spawn_draft_chat_send(&mut self, req: DraftSendRequest, cx: &mut Context<Self>) {
        let rt = self.runtime.clone();
        let host_id = self.active_host_id();
        let target_project_id = req.target_project_id.clone();
        let stays_active = !matches!(req.arrival, DraftArrival::ActiveDraft);
        let auto_pin = req.auto_pin;
        let mut draft_tabs = if stays_active {
            Vec::new()
        } else {
            self.browser_tabs_of_draft()
        };
        let left_project = self
            .active_project
            .as_ref()
            .map(|project| project.id.clone());
        cx.spawn(async move |this, cx| {
            let created = if host_id.is_local() {
                cx.background_executor()
                    .spawn(async move {
                        let chat_id = match target_project_id.as_deref() {
                            Some(pid) => rt.create_chat(pid)?,
                            None if stays_active => rt.create_private_chat_in_background()?,
                            None => rt.create_private_chat()?,
                        };
                        let snap = rt.bootstrap()?;
                        let resolved_pid = WorkbenchState::resolve_draft_project(&snap, &chat_id)?;
                        if auto_pin {
                            let _ = rt.ensure_chat_pinned(&resolved_pid, &chat_id);
                        }
                        let page = rt.load_chat_page(&resolved_pid, &chat_id).ok();
                        Ok::<_, sage_core::error::AppError>((resolved_pid, chat_id, snap, page))
                    })
                    .await
            } else {
                async {
                    let chat_id = rt
                        .create_chat_on_host(host_id, target_project_id.as_deref(), None)
                        .await?;
                    let snap = rt.bootstrap_on_host(host_id).await?;
                    let resolved_pid = WorkbenchState::resolve_draft_project(&snap, &chat_id)?;
                    if auto_pin {
                        let (rt, pid, cid) = (rt.clone(), resolved_pid.clone(), chat_id.clone());
                        rt.tokio_handle().spawn_blocking(move || {
                            let _ = rt.ensure_chat_pinned_for_host(host_id, &pid, &cid);
                        });
                    }
                    let page = rt
                        .load_chat_page_with_cursor_on_host(host_id, &resolved_pid, &chat_id, None)
                        .await
                        .ok();
                    Ok::<_, sage_core::error::AppError>((resolved_pid, chat_id, snap, page))
                }
                .await
            };

            let _ = this.update(cx, |state, cx| {
                let still_matches = state
                    .pending_send_turns
                    .get(&req.pending_key)
                    .is_some_and(|p| p.client_intent_id == req.client_intent_id);
                if !still_matches {
                    // User cancelled while chat creation was in flight.
                    return;
                }
                match created {
                    Ok((project_id, chat_id, snap, page)) => {
                        let pending_turn = state.pending_send_turns.remove(&req.pending_key);
                        let pending_snap = state.pending_sends.remove(&req.pending_key);
                        let intent_id = sage_acp_protocol::contract::ClientIntentId::parse(
                            &req.client_intent_id,
                        )
                        .ok();
                        if state.active_host_id() != host_id {
                            state.finish_background_host_draft(
                                host_id,
                                project_id,
                                chat_id,
                                snap,
                                page,
                                pending_snap,
                                pending_turn,
                                crate::runtime::SendPromptRequest {
                                    project_id: String::new(),
                                    chat_id: String::new(),
                                    binding_id: req.binding_id,
                                    model_id: req.agent.selection.model_id,
                                    effort: req.agent.selection.effort,
                                    access_mode: req.access_mode,
                                    prompt_text: req.prompt,
                                    images: req.images,
                                },
                                intent_id,
                            );
                            cx.notify();
                            return;
                        }
                        state.projects = snap.projects;
                        state.unscoped_chats = snap.unscoped_chats;
                        let shows_draft = state.active_chat_id.is_none()
                            && state.active_project.as_ref().map(|project| &project.id)
                                == left_project.as_ref();
                        if matches!(req.arrival, DraftArrival::ActiveDraft) {
                            if state.composer_plan_modes.get(DRAFT_CHAT_KEY) == Some(&true) {
                                state.set_plan_mode(DRAFT_CHAT_KEY, false);
                                state.set_plan_mode(&chat_id, true);
                            }
                            if let Some(sel) = state.chat_selections.remove(DRAFT_CHAT_KEY) {
                                state.insert_chat_selection(chat_id.clone(), sel);
                                state.carry_access_step_down(DRAFT_CHAT_KEY, &chat_id);
                            }
                            if shows_draft {
                                draft_tabs.extend(state.browser_tabs_of_draft());
                                state.active_project = snap.project;
                                state.show_active_folder_tabs();
                                state.active_chat_id = Some(chat_id.clone());
                                state.record_current_nav_entry();
                            }
                            state.give_browser_tabs(draft_tabs, &chat_id, &project_id);
                            state
                                .async_refresh
                                .chat_of_draft
                                .get_or_insert_with(|| chat_id.clone());
                        } else {
                            state.restore_unsent_agent(&chat_id, req.agent.clone());
                            if req.plan_mode {
                                state.set_plan_mode(&chat_id, true);
                            }
                        }
                        state.async_refresh.last_rail_refresh = Some(Instant::now());
                        state.rail_revision = state.rail_revision.wrapping_add(1);
                        state.projection_revision = state.projection_revision.wrapping_add(1);
                        let opens = match &req.arrival {
                            DraftArrival::ActiveDraft => shows_draft,
                            DraftArrival::StayInSurface => false,
                            DraftArrival::OpenInAgent { from_chat } => {
                                state.window_mode == WorkbenchWindowMode::Surface
                                    && state.active_chat_id == *from_chat
                            }
                        };
                        if opens && let Some(page) = page {
                            let mut cache = sage_ui_model::ChatViewModelCache::new();
                            let view = cache.apply_page(&page).clone();
                            state
                                .chat_pages
                                .insert(chat_id.clone(), super::LoadedChat { page, cache, view });
                        }
                        state.sync_shown_chats();
                        let chosen = state.effective_access_mode_for(&chat_id, false);
                        let before = state.selection_for_chat(&chat_id).access_mode;
                        state.push_live_chat_access_mode(&chat_id, None, chosen, before, cx);
                        if let (Some(snap), Some(turn)) = (pending_snap, pending_turn) {
                            state.insert_pending_send(chat_id.clone(), snap, turn);
                            state.mark_sending(&chat_id, None);
                        }
                        if opens && !matches!(req.arrival, DraftArrival::ActiveDraft) {
                            state.open_chat_in_agent(&project_id, chat_id.clone(), cx);
                        }
                        state.send_when_marked_on_host(
                            host_id,
                            crate::runtime::SendPromptRequest {
                                project_id,
                                chat_id,
                                binding_id: req.binding_id,
                                model_id: req.agent.selection.model_id,
                                effort: req.agent.selection.effort,
                                access_mode: req.access_mode,
                                prompt_text: req.prompt,
                                images: req.images,
                            },
                            intent_id,
                        );
                        cx.notify();
                    }
                    Err(err) => {
                        state.pending_send_turns.remove(&req.pending_key);
                        let draft_key = req.arrival.draft_key();
                        if let Some(snap) = state.pending_sends.remove(&req.pending_key) {
                            if state.active_host_id() == host_id
                                && snap.chips.iter().any(|chip| chip.is_carried())
                            {
                                state.continue_again(&req.agent.selection, req.target_project_id);
                            }
                            state.pending_sends.insert(draft_key.to_owned(), snap);
                        }
                        state.return_agent_choice(host_id, draft_key, req.agent);
                        let error = format!("Could not create chat. {}", err.public_message());
                        let box_is_shown = state.shows_composer()
                            && !state.message_box_is_covered()
                            && match state.window_mode {
                                WorkbenchWindowMode::Surface => draft_key == NEW_THREAD_KEY,
                                _ => draft_key == DRAFT_CHAT_KEY && state.active_chat_id.is_none(),
                            };
                        let draft_key = draft_key.to_owned();
                        if box_is_shown {
                            state.return_failed_send(draft_key, req.prompt, error);
                        } else {
                            state.record_failed_send_draft(draft_key, req.prompt, error);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}
