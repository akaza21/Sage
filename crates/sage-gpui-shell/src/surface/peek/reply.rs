use gpui::{Context, Window};

use super::{Peek, PeekEvent};
use sage_gpui_chat::requests::typed_answer;

impl Peek {
    pub(super) fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.reply.read(cx).value().trim().to_owned();
        let (Some(thread), Some(shown)) = (self.thread.clone(), &self.shown) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let goes_to = self.reply_to.as_ref().unwrap_or(&shown.opens).clone();
        let request = shown.request.as_ref().filter(|(_, card)| card.takes_reply);
        let request = request.filter(|_| goes_to == shown.opens);
        if let Some((request, _)) = request {
            if self.ignores_answers(cx) {
                return;
            }
            match typed_answer(request, &text) {
                Ok((decision, follow_up)) => {
                    if !self.hold(decision, follow_up, cx) {
                        return;
                    }
                }
                Err(error) => {
                    self.reply_error = Some(error.to_string());
                    cx.notify();
                    return;
                }
            }
        } else {
            self.state.update(cx, |state, cx| {
                let project_id = state.thread_of_chat(&goes_to).map_or_else(
                    || thread.project_id.clone(),
                    |row| row.project_id_for_chat(&goes_to).to_owned(),
                );
                state.reply_to_thread(&project_id, &goes_to, text, cx);
            });
        }
        self.set_reply("", window, cx);
        self.is_typed = false;
    }

    pub(super) fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(sent) = self.shown.as_ref().and_then(|shown| shown.sent.as_ref()) else {
            return;
        };
        let request_id = sent.request_id.clone();
        let held = self
            .state
            .update(cx, |state, cx| state.undo_answer(&request_id, cx));
        if let (Some(held), Some(thread)) = (held, self.thread.clone())
            && let Some(text) = held.typed_text()
        {
            let request = Some(&held.request);
            let asked_in = self.state.read(cx).chat_to_open(&thread.thread_id, request);
            self.is_typed = false;
            self.aim_reply(&asked_in, window, cx);
            self.show_draft(window, cx);
            let text = join_texts(text, &self.reply.read(cx).value());
            self.set_reply(&text, window, cx);
            self.is_typed = true;
        }
        cx.emit(PeekEvent::Used);
    }

    fn set_reply(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reply.update(cx, |reply, cx| {
            reply.set_value(text.to_owned(), window, cx);
        });
        self.keep_draft(cx);
    }

    fn keep_draft(&mut self, cx: &mut Context<Self>) {
        self.reply_error = None;
        self.draft = self.reply.read(cx).value().to_string();
        if let Some(chat_id) = &self.reply_to {
            self.state.update(cx, |state, cx| {
                state.set_composer_draft(chat_id, self.draft.clone(), cx);
            });
        }
        cx.notify();
    }

    pub(super) fn keep_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_draft(cx);
        self.is_typed = !self.draft.trim().is_empty();
        if let Some(shown) = self.shown.as_ref().filter(|_| !self.is_typed) {
            self.aim_reply(&shown.opens.clone(), window, cx);
            self.show_draft(window, cx);
        }
    }

    pub(super) fn stop_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.reply_to, self.is_typed) = (None, false);
        self.draft.clear();
        self.reply
            .update(cx, |reply, cx| reply.set_value("", window, cx));
    }

    pub(super) fn aim_reply(&mut self, shown: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_typed || self.reply_to.as_deref() == Some(shown) {
            return;
        }
        self.stop_reply(window, cx);
        self.reply_to = Some(shown.to_owned());
        let hint = format!("Reply to {}…", self.state.read(cx).shown_chat_title(shown));
        self.reply
            .update(cx, |reply, cx| reply.set_placeholder(hint, window, cx));
        cx.notify();
    }

    pub(super) fn reply_note(&self, cx: &Context<Self>) -> Option<String> {
        let (thread, shown) = (self.thread.as_ref()?, self.shown.as_ref()?);
        let goes_to = self.reply_to.as_deref()?;
        let state = self.state.read(cx);
        state.reply_note(&thread.thread_id, &shown.opens, goes_to)
    }

    pub(super) fn show_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat_id) = self.reply_to.clone() else {
            return;
        };
        let state = self.state.read(cx);
        let draft = state.composer_drafts.get(&chat_id);
        let draft = draft.map_or("", String::as_str);
        let text = match state.restored_drafts.get(&chat_id) {
            Some(unsent) => join_texts(unsent, draft),
            None if draft != self.draft => draft.to_owned(),
            None => return,
        };
        self.state.update(cx, |state, _| {
            state.restored_drafts.remove(&chat_id);
        });
        self.set_reply(&text, window, cx);
    }
}

fn join_texts(unsent: &str, typed: &str) -> String {
    if typed.trim().is_empty() {
        unsent.to_owned()
    } else {
        format!("{unsent}\n\n{typed}")
    }
}
