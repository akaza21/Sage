mod turn_notifications;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::Context;
use sage_host_protocol::id::HostId;

use super::{MAX_TOASTS, WorkbenchState};
use crate::runtime::ProjectWorktree;

const MAX_MESSAGES: usize = 50;

#[derive(Debug, Clone)]
pub enum MessageAction {
    Cancel(Arc<AtomicBool>),
    OpenFolder(HostId, PathBuf),
    OpenWorktree(HostId, PathBuf),
    StartThreadIn(HostId, PathBuf),
    OpenChat { project_id: String, chat_id: String },
}

#[derive(Debug, Clone)]
pub struct ToastMessage {
    pub id: u64,
    pub message: String,
    pub is_error: bool,
    pub in_progress: bool,
    pub action: Option<MessageAction>,
}

#[derive(Default)]
pub struct MessageList {
    pub messages: Vec<ToastMessage>,
    pub is_open: bool,
    first_unread: u64,
}

impl MessageList {
    pub fn has_unread(&self) -> bool {
        let mut messages = self.messages.iter();
        !self.is_open && messages.any(|message| message.is_error && message.id >= self.first_unread)
    }
}

impl WorkbenchState {
    pub fn push_toast(&mut self, message: impl Into<String>, is_error: bool) {
        let message = message.into();
        let shown = self.toasts.iter().position(|toast| {
            toast.message == message
                && toast.is_error == is_error
                && toast.action.is_none()
                && !toast.in_progress
        });
        if let Some(index) = shown {
            let earlier = self.toasts.remove(index);
            (self.message_list.messages).retain(|kept| kept.id != earlier.id);
        }
        self.add_message(message, is_error, false);
    }

    pub(crate) fn add_message(
        &mut self,
        message: String,
        is_error: bool,
        in_progress: bool,
    ) -> u64 {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        let toast = ToastMessage {
            id,
            message,
            is_error,
            in_progress,
            action: None,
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
    ) -> u64 {
        cx.notify();
        let message = message.into();
        let was_shown = self.toasts.iter().any(|toast| toast.id == id);
        if was_shown || self.message_list.is_open && self.is_in_progress(Some(id)) {
            self.change_message(id, |toast| {
                toast.message.clone_from(&message);
                toast.is_error = is_error;
                toast.in_progress = false;
                toast.action = None;
            });
            id
        } else {
            self.message_list
                .messages
                .retain(|message| message.id != id);
            self.add_message(message, is_error, false)
        }
    }

    fn change_message(&mut self, id: u64, change: impl Fn(&mut ToastMessage)) {
        let listed = self.message_list.messages.iter_mut();
        listed
            .chain(&mut self.toasts)
            .filter(|message| message.id == id)
            .for_each(change);
    }

    pub(in crate::state) fn set_message_action(&mut self, id: u64, action: MessageAction) {
        self.change_message(id, |message| message.action = Some(action.clone()));
    }

    pub(crate) fn offer_new_worktree(
        &mut self,
        host_id: HostId,
        folder: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        let words = format!("Worktree “{}” is ready.", name.to_string_lossy());
        let id = self.add_message(words, false, false);
        self.set_message_action(id, MessageAction::OpenWorktree(host_id, folder));
        cx.notify();
    }

    pub(crate) fn forget_worktree(
        &mut self,
        host_id: HostId,
        shown: &ProjectWorktree,
        folder_stays: bool,
        cx: &mut Context<Self>,
    ) {
        let spelled = |path: &Path| path.to_string_lossy().replace('\\', "/").to_lowercase();
        let deleted = format!("/{}", spelled(&shown.worktree.path));
        let mut offers = self.message_list.messages.clone();
        offers.retain(|message| match &message.action {
            Some(MessageAction::OpenWorktree(host, folder)) => {
                let typed = spelled(folder);
                *host == host_id
                    && deleted.ends_with(&format!("/{}", typed.trim_matches(['~', '/'])))
            }
            _ => false,
        });
        for offer in offers {
            self.forget_message(offer.id, cx);
        }
        if !folder_stays {
            if host_id == self.active_host_id() {
                self.schedule_rail_refresh(cx);
            }
            let projects = self.projects_on_mut(host_id).iter_mut();
            for project in projects.filter(|it| it.root_count == 1) {
                project.worktree_deleted |= shown.used_by.contains(&project.id);
            }
            self.rail_revision = self.rail_revision.wrapping_add(1);
            cx.notify();
        }
    }

    pub(in crate::state) fn show_progress(
        &mut self,
        id: u64,
        text: String,
        cx: &mut Context<Self>,
    ) {
        self.change_message(id, |message| {
            if message.action.is_some() {
                message.message.clone_from(&text);
            }
        });
        cx.notify();
    }

    pub fn run_message_action(&mut self, id: u64, action: &MessageAction, cx: &mut Context<Self>) {
        match action {
            MessageAction::Cancel(cancelled) => {
                cancelled.store(true, Ordering::Release);
                self.change_message(id, |message| {
                    message.action = None;
                    "Cancelling…".clone_into(&mut message.message);
                });
                cx.notify();
            }
            MessageAction::OpenFolder(host_id, folder)
            | MessageAction::OpenWorktree(host_id, folder) => {
                self.forget_message(id, cx);
                self.open_folder_on(*host_id, folder, false, cx);
            }
            MessageAction::StartThreadIn(host_id, folder) => {
                self.forget_message(id, cx);
                self.open_folder_on(*host_id, folder, true, cx);
            }
            MessageAction::OpenChat {
                project_id,
                chat_id,
            } => {
                self.forget_message(id, cx);
                self.open_chat_in_agent(project_id, chat_id.clone(), cx);
            }
        }
    }

    pub fn dismiss_toast(&mut self, id: u64, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.id != id);
        cx.notify();
    }

    pub fn forget_message(&mut self, id: u64, cx: &mut Context<Self>) {
        self.message_list
            .messages
            .retain(|message| message.id != id || message.in_progress);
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
        self.message_list.first_unread = self.next_toast_id;
        if open {
            self.toasts.clear();
        }
        cx.notify();
    }
}
