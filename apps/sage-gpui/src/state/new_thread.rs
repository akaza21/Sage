use gpui::Context;
use sage_acp_protocol::intent::ImageMediaType;
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_repo_state::RefreshReason;

use super::draft_ops::is_reusable_empty_rail_draft;
use super::pending_send::{DraftArrival, MAX_PENDING_SENDS};
use super::repo_state_ops::empty_repo_status;
use super::{ChatComposerSelection, NEW_THREAD_KEY, PendingSendSnapshot, WorkbenchState};

#[derive(Default)]
pub(super) struct NewThreadDraft {
    chosen_project: Option<Option<String>>,
    pub(super) default_selection: Option<ChatComposerSelection>,
}

pub struct UnsentPrompt {
    pub prompt: String,
    pub plan_mode: bool,
    pub images: Vec<(ImageMediaType, Vec<u8>)>,
    pub snapshot: PendingSendSnapshot,
}

impl WorkbenchState {
    pub(crate) fn is_started_thread(&self, chat: &AgentRailChat) -> bool {
        !is_reusable_empty_rail_draft(chat) || self.pending_send_turns.contains_key(&chat.id)
    }

    pub fn has_threads(&self) -> bool {
        !self.bootstrap_loaded
            || self.bootstrap_error.is_some()
            || !self.pending_send_turns.is_empty()
            || self.all_chat_containers().any(|project| {
                !project.rail_archived.is_empty()
                    || project
                        .rail_chats
                        .iter()
                        .any(|chat| self.is_started_thread(chat))
            })
    }

    pub fn new_thread_project(&self) -> Option<&ProjectListItem> {
        let id = match &self.new_thread.chosen_project {
            Some(chosen) => chosen.as_deref(),
            None => self.active_project.as_ref().map(|p| p.id.as_str()),
        }?;
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn choose_new_thread_project(&mut self, project_id: Option<&str>, cx: &mut Context<Self>) {
        if let Some(project_id) = project_id {
            self.refresh_repo_state(project_id, RefreshReason::ProjectActivated);
        }
        self.new_thread.chosen_project = Some(project_id.map(str::to_owned));
        cx.notify();
    }

    pub(crate) fn new_thread_repositories(&self) -> ProjectRepositoryStatus {
        self.new_thread_project()
            .and_then(|project| self.runtime.repo_state().snapshot(&project.id))
            .map_or_else(empty_repo_status, |snapshot| snapshot.status.clone())
    }

    pub(crate) fn refresh_new_thread_defaults(&mut self) {
        self.new_thread.default_selection = self.resolve_new_chat_default_selection();
    }

    pub fn start_thread(
        &mut self,
        unsent: UnsentPrompt,
        open_in_agent: bool,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        self.last_send_errors.remove(NEW_THREAD_KEY);
        if self.pending_send_turns.len() >= MAX_PENDING_SENDS {
            let message = "Too many threads are starting. Wait a moment and send again.".to_owned();
            self.push_toast(message.clone(), true);
            cx.notify();
            return Err(message);
        }
        let project_id = self.new_thread_project().map(|project| project.id.clone());
        let arrival = if open_in_agent {
            DraftArrival::OpenInAgent {
                from_chat: self.active_chat_id.clone(),
            }
        } else {
            DraftArrival::StayInSurface
        };
        self.dispatch_unsent(unsent, project_id, arrival, cx)
    }

    pub(super) fn awaits_first_turn(&self, chat_id: &str) -> bool {
        self.pending_send_turns
            .get(chat_id)
            .is_some_and(|pending| pending.baseline_turn_count == 0)
            && self
                .thread_summary(chat_id)
                .is_none_or(|summary| summary.rail.is_none())
    }

    pub(super) fn forget_started_sends(&mut self) {
        let shown = self.visible_chat_ids();
        let started: Vec<String> = self
            .pending_send_turns
            .iter()
            .filter(|(chat_id, pending)| {
                pending.baseline_turn_count == 0
                    && !shown.contains(chat_id)
                    && !self.awaits_first_turn(chat_id)
            })
            .map(|(chat_id, _)| chat_id.clone())
            .collect();
        for chat_id in started {
            self.pending_send_turns.remove(&chat_id);
            self.pending_sends.remove(&chat_id);
        }
    }
}
