//! 0ms optimistic pending-send transcript turns, seamless `ProjectionChanged` reconciliation,
//! non-blocking draft-chat creation, and cold-start send cancellation.

use std::sync::Arc;
use std::time::Instant;

use gpui::{Context, Image};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::AcpChatPage;
use sage_domain::chat::WorkbenchWindowMode;

use super::{
    ChatComposerSelection, ComposerAttachment, DRAFT_CHAT_KEY, NEW_THREAD_KEY, PendingSendSnapshot,
    WorkbenchState,
};
use crate::runtime::Picture;

pub const MAX_PENDING_SENDS: usize = 16;

/// Preview metadata for an image attached to an optimistic in-flight user turn.
#[derive(Debug, Clone)]
pub struct PendingSendImagePreview {
    pub label: String,
    pub decoded: Option<Arc<Image>>,
}

/// Optimistic in-memory user turn populated synchronously at 0ms on Enter/Send so the
/// transcript renders the user bubble + live shimmering `Thinking…` immediately before
/// SQLite/ACP session activation completes.
#[derive(Debug, Clone)]
pub struct PendingSendTurn {
    pub prompt_text: String,
    pub display_text: String,
    pub images: Vec<PendingSendImagePreview>,
    pub started_at: Instant,
    pub created_at_ms: i64,
    pub client_intent_id: String,
    pub sending: bool,
    pub baseline_turn_count: usize,
    pub baseline_latest_turn_id: Option<String>,
}

/// Returns `true` once `page` contains a newly persisted turn beyond `pending`'s baseline,
/// ignoring earlier session-start `ProjectionChanged` updates that still have 0 new turns.
pub fn pending_turn_reconciled(pending: &PendingSendTurn, page: &AcpChatPage) -> bool {
    let turns = page.turns.as_slice();
    if turns.len() > pending.baseline_turn_count {
        return true;
    }
    let newest_id = turns.first().map(|t| t.id.as_str());
    newest_id.is_some() && newest_id != pending.baseline_latest_turn_id.as_deref()
}

fn turns_before_send(page: &AcpChatPage) -> (usize, Option<String>) {
    let turns = page.turns.as_slice();
    (turns.len(), turns.first().map(|t| t.id.as_str().to_owned()))
}

pub(super) fn image_previews_from_attachments(
    attachments: &[ComposerAttachment],
) -> Vec<PendingSendImagePreview> {
    attachments
        .iter()
        .filter(|att| att.image_bytes.is_some() || att.image_preview.is_some())
        .map(|att| PendingSendImagePreview {
            label: att.label.clone(),
            decoded: att.image_preview.clone(),
        })
        .collect()
}

pub(super) struct DraftSendRequest {
    pub prompt: String,
    pub images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
    pub binding_id: String,
    pub selection: ChatComposerSelection,
    pub access_mode: SessionAccessMode,
    pub plan_mode: bool,
    pub target_project_id: Option<String>,
    pub auto_pin: bool,
    pub client_intent_id: String,
    pub pending_key: String,
    pub arrival: DraftArrival,
}

pub(super) enum DraftArrival {
    ActiveDraft,
    StayInSurface,
    OpenInAgent { from_chat: Option<String> },
}

impl DraftArrival {
    pub(super) fn draft_key(&self) -> &'static str {
        match self {
            Self::ActiveDraft => DRAFT_CHAT_KEY,
            Self::StayInSurface | Self::OpenInAgent { .. } => NEW_THREAD_KEY,
        }
    }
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
        let mut changed_local = false;
        if let Some(chat) = self
            .projects
            .iter_mut()
            .chain(self.unscoped_chats.iter_mut())
            .find(|p| p.id == project_id)
            .and_then(|p| p.rail_chats.iter_mut().find(|c| c.id == chat_id))
            && !chat.pinned
        {
            chat.pinned = true;
            changed_local = true;
        }
        if changed_local {
            self.rail_revision = self.rail_revision.wrapping_add(1);
        }
        let rt = self.runtime.clone();
        let pid = project_id.to_owned();
        let cid = chat_id.to_owned();
        cx.background_executor()
            .spawn(async move {
                let _ = rt.ensure_chat_pinned(&pid, &cid);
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
        PendingSendTurn {
            prompt_text: prompt.to_owned(),
            display_text,
            images: image_previews_from_attachments(&snap.attachments),
            started_at: Instant::now(),
            created_at_ms: sage_core::time::now_millis(),
            client_intent_id: uuid::Uuid::new_v4().to_string(),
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
        self.pending_send_turns.insert(key, turn);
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
        if self.runtime.is_send_in_flight(chat_id) {
            self.runtime.cancel_pending_send(chat_id);
        }
        self.pending_sends.remove(chat_id);
        self.pending_send_turns.remove(chat_id);
    }

    /// Cancels either an in-flight cold-start send (`PendingSendTurn`) or a running ACP turn.
    pub fn cancel_active_send_or_turn(&mut self, chat_key: &str, cx: &mut Context<Self>) {
        let has_pending = self.pending_send_turns.contains_key(chat_key)
            || self.pending_sends.contains_key(chat_key);
        if has_pending && !self.has_live_turn(chat_key) {
            self.runtime.cancel_pending_send(chat_key);
            let pending = self.pending_send_turns.remove(chat_key);
            let fallback_prompt = pending
                .as_ref()
                .map(|p| p.display_text.clone())
                .unwrap_or_default();
            if self.pending_sends.contains_key(chat_key) || !fallback_prompt.is_empty() {
                self.record_failed_send_draft(
                    chat_key.to_owned(),
                    fallback_prompt,
                    "Cancelled starting session.".to_owned(),
                );
                self.last_send_errors.remove(chat_key);
                // Replace the error flag on the cancellation toast so it reads calmly.
                let listed = &mut self.message_list.messages;
                for last in [self.toasts.last_mut(), listed.last_mut()]
                    .into_iter()
                    .flatten()
                    .filter(|last| last.message.ends_with("Cancelled starting session."))
                {
                    last.is_error = false;
                }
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
        let target_project_id = req.target_project_id.clone();
        let stays_active = !matches!(req.arrival, DraftArrival::ActiveDraft);
        let auto_pin = req.auto_pin;
        let left_project = self
            .active_project
            .as_ref()
            .map(|project| project.id.clone());
        cx.spawn(async move |this, cx| {
            let created = cx
                .background_executor()
                .spawn(async move {
                    let chat_id = match target_project_id.as_deref() {
                        Some(pid) => rt.create_chat(pid)?,
                        None if stays_active => rt.create_private_chat_in_background()?,
                        None => rt.create_private_chat()?,
                    };
                    let snap = rt.bootstrap()?;
                    let resolved_pid = snap
                        .projects
                        .iter()
                        .chain(snap.unscoped_chats.iter())
                        .find(|p| p.rail_chats.iter().any(|c| c.id == chat_id))
                        .or(snap.project.as_ref().and_then(|ap| {
                            snap.projects
                                .iter()
                                .chain(snap.unscoped_chats.iter())
                                .find(|p| p.id == ap.id)
                        }))
                        .map(|p| p.id.clone())
                        .or_else(|| snap.project.as_ref().map(|p| p.id.clone()))
                        .ok_or_else(|| {
                            sage_core::error::AppError::InvalidRequest(
                                "Open a project folder before sending a prompt.".into(),
                            )
                        })?;
                    if auto_pin {
                        let _ = rt.ensure_chat_pinned(&resolved_pid, &chat_id);
                    }
                    let page = rt.load_chat_page(&resolved_pid, &chat_id).ok();
                    Ok::<_, sage_core::error::AppError>((resolved_pid, chat_id, snap, page))
                })
                .await;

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
                                state.active_project = snap.project;
                                state.show_active_folder_tabs();
                                state.active_chat_id = Some(chat_id.clone());
                                state.sync_right_pane_tabs();
                            }
                            state
                                .async_refresh
                                .chat_of_draft
                                .get_or_insert_with(|| chat_id.clone());
                        } else {
                            state.insert_chat_selection(chat_id.clone(), req.selection.clone());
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
                        state.push_live_chat_access_mode(&chat_id, None, chosen, cx);
                        if let (Some(snap), Some(turn)) = (pending_snap, pending_turn) {
                            state.insert_pending_send(chat_id.clone(), snap, turn);
                            state.mark_sending(&chat_id, None);
                        }
                        if opens && !matches!(req.arrival, DraftArrival::ActiveDraft) {
                            state.open_chat_in_agent(&project_id, chat_id.clone(), cx);
                        }
                        state.send_when_marked(crate::runtime::SendPromptRequest {
                            project_id,
                            chat_id,
                            binding_id: req.binding_id,
                            model_id: req.selection.model_id,
                            effort: req.selection.effort,
                            access_mode: req.access_mode,
                            prompt_text: req.prompt,
                            images: req.images,
                        });
                        cx.notify();
                    }
                    Err(err) => {
                        state.pending_send_turns.remove(&req.pending_key);
                        let draft_key = req.arrival.draft_key();
                        if let Some(snap) = state.pending_sends.remove(&req.pending_key) {
                            if snap.chips.iter().any(|chip| chip.is_carried()) {
                                state.continue_again(&req.selection, req.target_project_id);
                            }
                            state.pending_sends.insert(draft_key.to_owned(), snap);
                        }
                        state
                            .chat_selections
                            .entry(draft_key.to_owned())
                            .or_insert(req.selection);
                        let error = format!("Could not create chat. {}", err.public_message());
                        let box_is_shown = state.shows_composer()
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
