//! Thread reply dispatch and unsent-text restoration helpers for Surface Inbox cards.

use gpui::Context;
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::AcpChatPage;

use super::PermissionTarget;
use crate::state::WorkbenchState;

impl WorkbenchState {
    pub fn reply_to_thread(
        &mut self,
        project_id: &str,
        chat_id: &str,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        if self.lost_agent_of_loaded_chat(chat_id) {
            self.push_toast(
                self.agent_missing_message(self.host_id_for_chat(chat_id)),
                true,
            );
            self.keep_unsent_text(chat_id.to_owned(), prompt, cx);
            return;
        }
        let plan_mode = self.composer_plan_modes.get(chat_id) == Some(&true);
        let idle = self
            .chat_pages
            .get(chat_id)
            .map(|loaded| loaded.view.cancellable_turn_id.is_none());
        let sent = match idle {
            Some(true) => self
                .dispatch_prompt_to_chat(Some(chat_id.to_owned()), prompt.clone(), plan_mode, cx)
                .is_ok(),
            Some(false) => self
                .enqueue_prompt(chat_id, prompt.clone(), plan_mode, Vec::new(), None, cx)
                .map(|id| self.steer_when_declined(chat_id.to_owned(), id, Vec::new(), cx))
                .is_some(),
            None => {
                self.with_unloaded_page(
                    project_id,
                    chat_id,
                    cx,
                    move |state, project, chat, page, cx| {
                        let sent = page.is_some_and(|page| {
                            state.send_to_unloaded_chat(
                                project,
                                &chat,
                                &page,
                                prompt.clone(),
                                plan_mode,
                                cx,
                            )
                        });
                        if !sent {
                            state.keep_unsent_text(chat, prompt, cx);
                        }
                    },
                );
                return;
            }
        };
        if !sent {
            self.keep_unsent_text(chat_id.to_owned(), prompt, cx);
        }
    }

    pub(crate) fn return_typed_text(
        &mut self,
        chat_id: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.merge_restored_draft(chat_id, text);
        self.push_toast(
            "The reply you typed is waiting in the chat's text box.",
            false,
        );
        cx.notify();
    }

    fn send_to_unloaded_chat(
        &mut self,
        project_id: String,
        chat_id: &str,
        page: &AcpChatPage,
        prompt: String,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.chat_selections.contains_key(chat_id) {
            let selection = self.selection_from_page(page, true);
            let Some(selection) = selection.filter(|s| s.harness_id.is_some()) else {
                let message = self.agent_missing_message(self.host_id_for_chat(chat_id));
                self.push_toast(message, true);
                return false;
            };
            self.insert_chat_selection(chat_id.to_owned(), selection);
        }
        let latest = page.turns.as_slice().first();
        if latest.is_none_or(|turn| turn.state.is_terminal()) && !self.is_chat_busy(chat_id) {
            let queued = self.queued_prompt(chat_id, prompt, plan_mode, Vec::new());
            let sent = self
                .dispatch_queued_entry(Some(project_id), chat_id.to_owned(), &queued, cx)
                .is_ok();
            if let Some(snapshot) = self.pending_sends.get(chat_id).cloned().filter(|_| sent) {
                self.last_send_errors.remove(chat_id);
                let turn = self.build_pending_send_turn(chat_id, &queued.text, &snapshot);
                self.insert_pending_send(chat_id.to_owned(), snapshot, turn);
            }
            return sent;
        }
        let queued = self.queue_prompt_with_plan(chat_id, prompt, plan_mode, cx);
        self.drain_background_queued_chat(&project_id, chat_id, cx);
        queued
    }

    pub(crate) fn keep_unsent_text(
        &mut self,
        chat_id: String,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.merge_restored_draft(chat_id, text);
        self.push_toast(
            "Your message could not be sent. It is waiting in the chat's text box.",
            true,
        );
        cx.notify();
    }
}

impl PermissionTarget {
    /// The next message that answers a question left open by an ended turn.
    pub(super) fn answer_as_message(&self, decision: &PermissionDecision) -> Option<String> {
        let (Some(asked), PermissionDecision::Answer(answers)) = (&self.left_open, decision) else {
            return None;
        };
        let replies = asked.questions.as_slice().iter().filter_map(|question| {
            let mut given = answers.as_slice().iter();
            let given = given.find(|answer| answer.question_id == question.id)?;
            let several = given.selected_options.iter().flat_map(|o| o.as_slice());
            let picked = given
                .selected_option
                .iter()
                .chain(several)
                .map(|o| o.as_str());
            let typed = given.text.iter().map(|text| text.as_str().trim());
            let given: Vec<_> = picked.chain(typed).collect();
            Some(format!(
                "{}\n{}",
                question.question.as_str(),
                given.join("\n")
            ))
        });
        Some(replies.collect::<Vec<_>>().join("\n\n"))
    }
}
