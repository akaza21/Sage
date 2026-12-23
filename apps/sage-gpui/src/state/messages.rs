use gpui::Context;

use super::{MAX_TOASTS, ToastMessage, WorkbenchState};

const MAX_MESSAGES: usize = 50;

#[derive(Default)]
pub struct MessageList {
    pub messages: Vec<ToastMessage>,
    pub is_open: bool,
    pub has_unread: bool,
}

impl WorkbenchState {
    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.message_list.has_unread |= is_error && !self.message_list.is_open;
        self.add_message(message.into(), is_error, false);
    }

    fn add_message(&mut self, message: String, is_error: bool, in_progress: bool) -> u64 {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        let toast = ToastMessage {
            id,
            message,
            is_error,
            in_progress,
        };
        let messages = &mut self.message_list.messages;
        if messages.len() >= MAX_MESSAGES {
            messages.remove(0);
        }
        messages.push(toast.clone());
        if !self.message_list.is_open {
            if self.toasts.len() >= MAX_TOASTS {
                self.toasts.remove(0);
            }
            self.toasts.push(toast);
        }
        id
    }

    /// Pushes a persistent progress toast that stays visible until `finish_progress_toast` (`D4`).
    pub fn push_progress_toast(
        &mut self,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.add_message(message.into(), false, true);
        cx.notify();
        id
    }

    pub(super) fn is_in_progress(&self, toast_id: Option<u64>) -> bool {
        toast_id.is_some_and(|id| {
            let mut messages = self.message_list.messages.iter();
            messages.any(|message| message.id == id && message.in_progress)
        })
    }

    /// Completes an in-progress toast, converting it into a normal auto-dismissing toast (`D4`).
    pub fn finish_progress_toast(
        &mut self,
        id: u64,
        message: impl Into<String>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        let message = message.into();
        let was_shown = self.toasts.iter().any(|toast| toast.id == id);
        if was_shown || self.message_list.is_open && self.is_in_progress(Some(id)) {
            self.message_list.has_unread |= is_error && !self.message_list.is_open;
            let listed = self.message_list.messages.iter_mut();
            for toast in listed
                .chain(&mut self.toasts)
                .filter(|toast| toast.id == id)
            {
                toast.message.clone_from(&message);
                toast.is_error = is_error;
                toast.in_progress = false;
            }
        } else {
            self.message_list
                .messages
                .retain(|message| message.id != id);
            self.push_toast(message, is_error);
        }
        cx.notify();
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.id != id);
        cx.notify();
    }

    pub fn forget_message(&mut self, id: u64, cx: &mut Context<Self>) {
        self.message_list
            .messages
            .retain(|message| message.id != id);
        self.dismiss_toast(id, cx);
    }

    pub fn forget_all_messages(&mut self, cx: &mut Context<Self>) {
        self.message_list
            .messages
            .retain(|message| message.in_progress);
        self.show_messages(false, cx);
    }

    pub fn show_messages(&mut self, open: bool, cx: &mut Context<Self>) {
        self.message_list.is_open = open;
        if open {
            self.message_list.has_unread = false;
            self.toasts.clear();
        }
        cx.notify();
    }
}
