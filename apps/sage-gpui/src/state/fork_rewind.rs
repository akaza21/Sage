//! Async GPUI state actions for native chat Fork (`H1`), Rewind (`H1`), and Retry-in-place (`O4`).

use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::{ItemContent, TextRole};
use sage_core::time::now_millis;

use super::pending_send::image_previews_from_attachments;
use super::{MAX_ATTACHMENTS, PendingSendSnapshot, WorkbenchState, compose_prompt};
use crate::runtime::Picture;

const IGNORE_RETRY_MS: i64 = 1000;

#[derive(Debug, Clone)]
pub struct SentPrompt {
    pub message_id: String,
    pub text: String,
}

impl SentPrompt {
    pub fn new(message_id: &str, text: &str) -> Self {
        Self {
            message_id: message_id.to_owned(),
            text: text.to_owned(),
        }
    }
}

fn prompt_of_turn(state: &WorkbenchState, chat_id: &str, turn_id: &str) -> Option<SentPrompt> {
    let loaded = state.chat_pages.get(chat_id)?;
    let turn = loaded
        .page
        .turns
        .as_slice()
        .iter()
        .find(|t| t.id.as_str() == turn_id)?;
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
        let Some(project_id) = self.strict_project_id_for_chat(&chat_id) else {
            self.fork_rewind_in_flight.remove(&chat_id);
            self.push_toast("Cannot fork: chat project not found.", true);
            cx.notify();
            return;
        };
        let host_id = self.host_id_for_chat(&chat_id);
        let parent_selection = self.selection_for_chat(&chat_id);
        let rt = self.runtime.clone();
        let source_chat = chat_id.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(
                    async move { rt.fork_chat_for_host(host_id, &project_id, &chat_id, &turn_id) },
                )
                .await;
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
        cx.notify();
        let Some(project_id) = self.strict_project_id_for_chat(&chat_id) else {
            self.fork_rewind_in_flight.remove(&chat_id);
            self.push_toast("Cannot rewind: chat project not found.", true);
            cx.notify();
            return;
        };
        let rewound_prompt = resend_prompt
            .is_none()
            .then(|| prompt_of_turn(self, &chat_id, &turn_id))
            .flatten();
        let resends = resend_prompt.is_some();
        let message = (resend_prompt.as_ref().or(rewound_prompt.as_ref()))
            .map(|prompt| prompt.message_id.clone());
        let host_id = self.host_id_for_chat(&chat_id);
        let rt = self.runtime.clone();
        let pid_bg = project_id.clone();
        let cid_bg = chat_id.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let ran_as = if host_id.is_local() {
                        rt.turn_access(&session_id, &turn_id)?
                    } else {
                        None
                    };
                    let pictures = if host_id.is_local() {
                        let pics = message.map_or(Ok(Vec::new()), |message| {
                            rt.pictures_sent_with_message(&session_id, &message)
                        });
                        if resends { Ok(pics?) } else { pics }
                    } else {
                        Ok(Vec::new())
                    };
                    rt.rewind_chat_for_host(
                        host_id,
                        &pid_bg,
                        &cid_bg,
                        &session_id,
                        &turn_id,
                        restore_files,
                    )
                    .map(|(summary, page)| (summary, page, ran_as, pictures))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.fork_rewind_in_flight.remove(&chat_id);
                match res {
                    Ok((summary, refreshed_page, ran_as, pictures)) => {
                        if let Some(page) = refreshed_page {
                            s.apply_loaded_chat_page(&chat_id, page);
                        }
                        s.reload_pinned_request(&chat_id, cx);
                        if let Some(SentPrompt { text: prompt, .. }) = resend_prompt {
                            s.repeat_with_access_of(&chat_id, ran_as, |s| {
                                if !s.resend_from_box(&chat_id, &prompt, cx) {
                                    s.send_after_rewind(
                                        chat_id.clone(),
                                        prompt,
                                        pictures.unwrap_or_default(),
                                        cx,
                                    );
                                }
                            });
                        } else {
                            let room =
                                MAX_ATTACHMENTS.saturating_sub(s.pending_image_count(&chat_id));
                            let pictures = pictures.ok().filter(|sent| sent.len() <= room);
                            let lost_pictures = pictures.is_none();
                            if let Some(prompt) = rewound_prompt {
                                let message = PendingSendSnapshot {
                                    raw_draft: prompt.text,
                                    attachments: s.as_attachments(&pictures.unwrap_or_default()),
                                    chips: Vec::new(),
                                };
                                s.put_in_message_box(&chat_id, message);
                                s.request_composer_focus();
                                s.save_unsent_work_soon(cx);
                            }
                            let mut msg = summary.unwrap_or_else(|| {
                                if restore_files {
                                    "Rewound conversation and restored files".to_owned()
                                } else {
                                    "Rewound conversation".to_owned()
                                }
                            });
                            if lost_pictures {
                                msg.push_str(". Attach the pictures of the message again.");
                            }
                            s.push_toast(msg, false);
                        }
                    }
                    Err(err) => s.push_toast(err.public_message().to_owned(), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resend_from_box(&mut self, chat_id: &str, prompt: &str, cx: &mut Context<Self>) -> bool {
        let draft = self.composer_drafts.get(chat_id);
        let boxed = compose_prompt(
            draft.map_or("", |draft| draft.trim()),
            self.attachments_for(chat_id),
            self.context_chips_for(chat_id),
        );
        let holds_prompt = self.holds_unsent_content(chat_id) && boxed.trim() == prompt.trim();
        if holds_prompt {
            let plan_mode = self.composer_plan_modes.get(chat_id) == Some(&true);
            let _ = self.dispatch_box_with_voice(chat_id, "", plan_mode, cx);
        }
        holds_prompt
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
        let is_latest = self
            .chat_pages
            .get(&chat_id)
            .and_then(|loaded| loaded.page.turns.as_slice().first())
            .is_some_and(|turn| turn.id.as_str() == turn_id);
        if !is_latest
            || self.is_chat_busy(&chat_id)
            || !self.queued_prompts_for(&chat_id).is_empty()
        {
            return;
        }
        let access_is_plan =
            self.effective_access_mode_for(&chat_id, false) == SessionAccessMode::Plan;
        if access_is_plan {
            let before = self.selection_for_chat(&chat_id).access_before_plan;
            let access = before.unwrap_or(SessionAccessMode::Ask);
            self.select_access_mode_for_chat(&chat_id, Some(access), cx);
        }
        let prompt = format!("Implement this plan:\n\n{plan}");
        if self.send_again(chat_id.clone(), prompt, false, Vec::new(), cx) {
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
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let sent = cx
                .background_executor()
                .spawn(async move {
                    let pictures = rt.pictures_sent_with_message(&session_id, &message_id)?;
                    rt.turn_access(&session_id, &turn_id)
                        .map(|ran_as| (ran_as, pictures))
                })
                .await;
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
        if self.just_ended(&chat_id) {
            return;
        }
        if self.resend_from_box(&chat_id, &prompt, cx) {
            return;
        }
        let plan_mode = self.composer_plan_modes.get(&chat_id) == Some(&true);
        self.send_again(chat_id, prompt, plan_mode, pictures, cx);
    }

    fn send_again(
        &mut self,
        chat_id: String,
        prompt: String,
        plan_mode: bool,
        pictures: Vec<Picture>,
        cx: &mut Context<Self>,
    ) -> bool {
        let previews = image_previews_from_attachments(&self.as_attachments(&pictures));
        let nothing_to_restore = PendingSendSnapshot {
            raw_draft: String::new(),
            attachments: Vec::new(),
            chips: Vec::new(),
        };
        let sent = self.dispatch_prompt_with_snapshot(
            Some(chat_id.clone()),
            prompt,
            plan_mode,
            pictures,
            Some(nothing_to_restore),
            cx,
        );
        if let (Ok(_), Some(turn)) = (&sent, self.pending_send_turns.get_mut(&chat_id)) {
            turn.images = previews;
        }
        sent.is_ok()
    }

    fn send_after_rewind(
        &mut self,
        chat_id: String,
        prompt: String,
        pictures: Vec<Picture>,
        cx: &mut Context<Self>,
    ) {
        let attachments = self.as_attachments(&pictures);
        let plan_mode = self.composer_plan_modes.get(&chat_id) == Some(&true);
        let chat = Some(chat_id.clone());
        let sent = self.dispatch_prompt_with_snapshot(chat, prompt, plan_mode, pictures, None, cx);
        if sent.is_err() {
            return;
        }
        if let Some(turn) = self.pending_send_turns.get_mut(&chat_id) {
            turn.images = image_previews_from_attachments(&attachments);
        }
        if let Some(unsent) = self.pending_sends.get_mut(&chat_id) {
            unsent.attachments = attachments;
        }
    }
}
