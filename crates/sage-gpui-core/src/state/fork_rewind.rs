//! Async GPUI state actions for native chat Fork (`H1`), Rewind (`H1`), and Retry-in-place (`O4`).

use std::sync::{LazyLock, Mutex};

use gpui::{Context, EntityId};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::{ItemContent, TextRole};
use sage_core::time::now_millis;

use super::pending_send::image_previews_from_attachments;
use super::{MAX_ATTACHMENTS, PendingSendSnapshot, WorkbenchState, compose_prompt};
use crate::runtime::Picture;

pub const PLAN_MESSAGE_START: &str = "Implement this plan:\n\n";
const IGNORE_RETRY_MS: i64 = 1000;
const MAX_REWIND_CONFLICTS: usize = 16;

type RewindConflict = (EntityId, String, String, String);
static REWIND_CONFLICTS: LazyLock<Mutex<Vec<RewindConflict>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));

#[derive(Debug, Clone)]
pub struct SentPrompt {
    pub message_id: String,
    pub text: String,
}

impl SentPrompt {
    pub fn new(message_id: &str, text: &str) -> Self {
        let (message_id, text) = (message_id.to_owned(), text.to_owned());
        Self { message_id, text }
    }
}

fn prompt_of_turn(state: &WorkbenchState, chat_id: &str, turn_id: &str) -> Option<SentPrompt> {
    let turns = state.chat_pages.get(chat_id)?.page.turns.as_slice();
    let turn = turns.iter().find(|t| t.id.as_str() == turn_id)?;
    turn.items
        .as_slice()
        .iter()
        .find_map(|item| match &item.content {
            ItemContent::UserPrompt { text }
            | ItemContent::Text {
                role: TextRole::User,
                text,
                ..
            } => Some(SentPrompt::new(item.id.as_str(), text.as_str())),
            _ => None,
        })
}

impl WorkbenchState {
    /// Returns whether a rewind error reports a user-edit conflict, verification refusal,
    /// or shared-workspace active-turn guard where conversation-only rewind remains safe.
    pub fn is_rewind_file_conflict_message(msg: &str) -> bool {
        let m = msg.to_ascii_lowercase();
        const NEEDLES: [&str; 5] = [
            "changed since",
            "can't verify",
            "cannot verify",
            "currently modifying files",
            "rewind the conversation only",
        ];
        NEEDLES.iter().any(|n| m.contains(n))
    }

    pub fn rewind_file_conflict_for(id: EntityId, chat: &str, turn: &str) -> Option<String> {
        let guard = REWIND_CONFLICTS.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .find_map(|(e, c, t, m)| (*e == id && c == chat && t == turn).then(|| m.clone()))
    }

    /// Records (`Some((turn, msg))`) or clears (`None`) a chat's rewind file-restore conflict.
    pub fn set_rewind_file_conflict(
        id: EntityId,
        chat: &str,
        conflict: Option<(&str, String)>,
    ) -> bool {
        let mut guard = REWIND_CONFLICTS.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.len();
        guard.retain(|(eid, cid, _, _)| *eid != id || cid != chat);
        let changed = guard.len() != before;
        if let Some((turn, msg)) = conflict {
            if guard.len() >= MAX_REWIND_CONFLICTS {
                guard.remove(0);
            }
            guard.push((id, chat.to_owned(), turn.to_owned(), msg));
            return true;
        }
        changed
    }

    fn require_chat_project(
        &mut self,
        chat_id: &str,
        err: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let pid = self.strict_project_id_for_chat(chat_id);
        if pid.is_none() {
            self.fork_rewind_in_flight.remove(chat_id);
            self.push_toast(err, true);
            cx.notify();
        }
        pid
    }

    /// Forks `chat_id` from `turn_id` on a background thread, inheriting parent composer
    /// settings (`CC2`), then refreshes and selects the linked child chat.
    pub fn fork_chat_from_turn(
        &mut self,
        chat_id: String,
        turn_id: String,
        cx: &mut Context<Self>,
    ) {
        if !self.fork_rewind_in_flight.insert(chat_id.clone()) {
            return;
        }
        cx.notify();
        let Some(project_id) =
            self.require_chat_project(&chat_id, "Cannot fork: chat project not found.", cx)
        else {
            return;
        };
        let host_id = self.host_id_for_chat(&chat_id);
        let parent_selection = self.selection_for_chat(&chat_id);
        let (rt, source_chat) = (self.runtime.clone(), chat_id.clone());
        cx.spawn(async move |this, cx| {
            let task =
                async move { rt.fork_chat_for_host(host_id, &project_id, &chat_id, &turn_id) };
            let res = cx.background_executor().spawn(task).await;
            let _ = this.update(cx, |s, cx| {
                s.fork_rewind_in_flight.remove(&source_chat);
                match res {
                    Ok(child_id) => {
                        s.insert_chat_selection(child_id.clone(), parent_selection);
                        if host_id.is_local()
                            && let Some(pid) = s.active_project.as_ref().map(|p| p.id.clone())
                        {
                            s.runtime.persist_active_chat_id(&pid, &child_id);
                        }
                        let list = &mut s.async_refresh.threads.list;
                        list.add_side_chat(&source_chat, &child_id);
                        if host_id.is_local() {
                            s.reload_bootstrap_selecting(Some(child_id));
                        } else {
                            s.retry_bootstrap_for_active_host(cx);
                        }
                        s.push_toast("Forked chat", false);
                    }
                    Err(err) => s.push_toast(err.public_message().to_owned(), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Rewinds `chat_id` before `turn_id` (optionally restoring files and/or resending
    /// `resend_prompt` in place for `O4` Retry). Restores the rewound turn's prompt text into
    /// the composer when not resending (`CC5`/`P2-6`), and preloads the updated page off the UI
    /// thread (`P3-19`).
    pub fn rewind_chat_to_turn(
        &mut self,
        chat_id: String,
        session_id: String,
        turn_id: String,
        restore_files: bool,
        resend_prompt: Option<SentPrompt>,
        cx: &mut Context<Self>,
    ) {
        if (resend_prompt.is_some() && self.just_ended(&chat_id))
            || !self.fork_rewind_in_flight.insert(chat_id.clone())
        {
            return;
        }
        let state_id = cx.entity_id();
        Self::set_rewind_file_conflict(state_id, &chat_id, None);
        cx.notify();
        let Some(project_id) =
            self.require_chat_project(&chat_id, "Cannot rewind: chat project not found.", cx)
        else {
            return;
        };
        let head_sid = (self.chat_pages.get(&chat_id))
            .and_then(|c| c.page.current_session_id.as_ref())
            .map_or_else(|| session_id.clone(), |id| id.as_str().to_owned());
        let rewound_prompt = resend_prompt
            .is_none()
            .then(|| prompt_of_turn(self, &chat_id, &turn_id))
            .flatten();
        let resends = resend_prompt.is_some();
        let message =
            (resend_prompt.as_ref().or(rewound_prompt.as_ref())).map(|p| p.message_id.clone());
        let (host_id, rt) = (self.host_id_for_chat(&chat_id), self.runtime.clone());
        let (pid_bg, cid_bg, tid_ui) = (project_id.clone(), chat_id.clone(), turn_id.clone());
        cx.spawn(async move |this, cx| {
            let task = async move {
                let (turn_access, turn_pics) = if host_id.is_local() && head_sid != session_id {
                    let acc = rt.turn_access(&session_id, &turn_id).ok().flatten();
                    let pics = message
                        .as_deref()
                        .map(|m| rt.pictures_sent_with_message(&session_id, m));
                    (acc, pics)
                } else {
                    (None, None)
                };
                let out = rt.rewind_chat_for_host(crate::runtime::RewindChatArgs {
                    host_id,
                    project_id: &pid_bg,
                    chat_id: &cid_bg,
                    session_id: &head_sid,
                    turn_id: &turn_id,
                    restore_files,
                    message_id: message.as_deref(),
                })?;
                let pictures = turn_pics.unwrap_or(out.pictures);
                let pictures = if resends { Ok(pictures?) } else { pictures };
                let access = out.access_mode.or(turn_access);
                Ok::<_, sage_core::error::AppError>((out.summary, out.page, access, pictures))
            };
            let res = cx.background_executor().spawn(task).await;
            let _ = this.update(cx, |s, cx| {
                s.fork_rewind_in_flight.remove(&chat_id);
                match res {
                    Ok((summary, refreshed_page, ran_as, pictures)) => {
                        Self::set_rewind_file_conflict(state_id, &chat_id, None);
                        if let Some(page) = refreshed_page {
                            s.apply_loaded_chat_page(&chat_id, page);
                        }
                        s.reload_pinned_request(&chat_id, cx);
                        if let Some(SentPrompt { text: prompt, .. }) = resend_prompt {
                            s.repeat_with_access_of(&chat_id, ran_as, |s| {
                                if !s.resend_from_box(&chat_id, &prompt, cx) {
                                    let plan = s.composer_plan_modes.get(&chat_id) == Some(&true);
                                    let pics = pictures.unwrap_or_default();
                                    s.dispatch_retry(chat_id.clone(), prompt, plan, pics, true, cx);
                                }
                            });
                        } else {
                            let room =
                                MAX_ATTACHMENTS.saturating_sub(s.pending_image_count(&chat_id));
                            let pictures = pictures.ok().filter(|sent| sent.len() <= room);
                            let lost_pictures = pictures.is_none();
                            if let Some(prompt) = rewound_prompt {
                                let attachments = s.as_attachments(&pictures.unwrap_or_default());
                                let raw_draft = prompt.text;
                                let message = PendingSendSnapshot {
                                    raw_draft,
                                    attachments,
                                    chips: Vec::new(),
                                };
                                s.put_in_message_box(&chat_id, message);
                                s.request_composer_focus();
                                s.save_unsent_work_soon(cx);
                            }
                            let fallback = if restore_files {
                                "Rewound conversation and restored files"
                            } else {
                                "Rewound conversation"
                            };
                            let mut msg = summary.unwrap_or_else(|| fallback.to_owned());
                            if lost_pictures {
                                msg.push_str(". Attach the pictures of the message again.");
                            }
                            s.push_toast(msg, false);
                        }
                    }
                    Err(err) => {
                        let msg = err.public_message().to_owned();
                        if restore_files && Self::is_rewind_file_conflict_message(&msg) {
                            let entry = Some((tid_ui.as_str(), msg.clone()));
                            Self::set_rewind_file_conflict(state_id, &chat_id, entry);
                        }
                        s.push_toast(msg, true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resend_from_box(&mut self, chat_id: &str, prompt: &str, cx: &mut Context<Self>) -> bool {
        let draft = self.composer_drafts.get(chat_id).map_or("", |d| d.trim());
        let (atts, chips) = (
            self.attachments_for(chat_id),
            self.context_chips_for(chat_id),
        );
        let holds = self.holds_unsent_content(chat_id)
            && compose_prompt(draft, atts, chips).trim() == prompt.trim();
        if holds {
            let plan = self.composer_plan_modes.get(chat_id) == Some(&true);
            let _ = self.dispatch_box_with_voice(chat_id, "", plan, cx);
        }
        holds
    }

    fn just_ended(&self, chat_id: &str) -> bool {
        (self.chat_pages.get(chat_id))
            .and_then(|chat| chat.page.turns.as_slice().first()?.terminal_at)
            .is_some_and(|at| (0..IGNORE_RETRY_MS).contains(&(now_millis() - at)))
    }

    pub fn implement_plan(
        &mut self,
        chat_id: String,
        turn_id: &str,
        plan: &str,
        cx: &mut Context<Self>,
    ) {
        let first = (self.chat_pages.get(&chat_id)).and_then(|c| c.page.turns.as_slice().first());
        let is_latest = first.is_some_and(|turn| turn.id.as_str() == turn_id);
        if !is_latest
            || self.is_chat_busy(&chat_id)
            || !self.queued_prompts_for(&chat_id).is_empty()
        {
            return;
        }
        let access_is_plan =
            self.effective_access_mode_for(&chat_id, false) == SessionAccessMode::Plan;
        if access_is_plan {
            let access = self
                .selection_for_chat(&chat_id)
                .access_before_plan
                .unwrap_or(SessionAccessMode::Ask);
            self.select_access_mode_for_chat(&chat_id, Some(access), cx);
        }
        let prompt = format!("{PLAN_MESSAGE_START}{plan}");
        if self.dispatch_retry(chat_id.clone(), prompt, false, Vec::new(), false, cx) {
            self.set_plan_mode(&chat_id, false);
        } else if access_is_plan {
            self.select_access_mode_for_chat(&chat_id, Some(SessionAccessMode::Plan), cx);
        }
    }

    pub fn retry_turn(
        &mut self,
        chat_id: String,
        session_id: String,
        turn_id: String,
        prompt: SentPrompt,
        cx: &mut Context<Self>,
    ) {
        if self.just_ended(&chat_id) || !self.fork_rewind_in_flight.insert(chat_id.clone()) {
            return;
        }
        let SentPrompt { message_id, text } = prompt;
        let (host_id, rt) = (self.host_id_for_chat(&chat_id), self.runtime.clone());
        cx.spawn(async move |this, cx| {
            let task = async move { rt.sent_turn(host_id, &session_id, &turn_id, &message_id) };
            let sent = cx.background_executor().spawn(task).await;
            let _ = this.update(cx, |s, cx| {
                s.fork_rewind_in_flight.remove(&chat_id);
                match sent {
                    Ok((ran_as, pictures)) => s.repeat_with_access_of(&chat_id, ran_as, |s| {
                        s.retry_sent_prompt(chat_id.clone(), text, pictures, cx);
                    }),
                    Err(err) => s.push_toast(err.public_message().to_owned(), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn retry_sent_prompt(
        &mut self,
        chat_id: String,
        prompt: String,
        pictures: Vec<Picture>,
        cx: &mut Context<Self>,
    ) {
        if self.just_ended(&chat_id) || self.resend_from_box(&chat_id, &prompt, cx) {
            return;
        }
        let plan_mode = self.composer_plan_modes.get(&chat_id) == Some(&true);
        self.dispatch_retry(chat_id, prompt, plan_mode, pictures, false, cx);
    }

    fn dispatch_retry(
        &mut self,
        chat_id: String,
        prompt: String,
        plan_mode: bool,
        pictures: Vec<Picture>,
        keep_box: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let attachments = self.as_attachments(&pictures);
        let previews = image_previews_from_attachments(&attachments);
        let snapshot = (!keep_box).then(|| PendingSendSnapshot {
            raw_draft: String::new(),
            attachments: Vec::new(),
            chips: Vec::new(),
        });
        let chat = Some(chat_id.clone());
        let sent =
            self.dispatch_prompt_with_snapshot(chat, prompt, plan_mode, pictures, snapshot, cx);
        if sent.is_err() {
            return false;
        }
        if let Some(turn) = self.pending_send_turns.get_mut(&chat_id) {
            turn.images = previews;
        }
        if keep_box && let Some(unsent) = self.pending_sends.get_mut(&chat_id) {
            unsent.attachments = attachments;
        }
        true
    }
}
