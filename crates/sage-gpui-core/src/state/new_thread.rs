mod carried_summary;

use gpui::Context;
use sage_acp_protocol::intent::ImageMediaType;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_host_protocol::id::HostId;
use sage_repo_state::RefreshReason;

use super::composer::SECRET_KIND;
use super::draft_ops::{
    is_reusable_empty_rail_draft, resolve_default_agent_harness, resolve_default_model_for_harness,
};
use super::pending_send::{DraftArrival, DraftSendRequest, MAX_PENDING_SENDS};
use super::repo_state_ops::empty_repo_status;
use super::{
    ChatComposerSelection, DRAFT_CHAT_KEY, NEW_THREAD_KEY, PendingSendSnapshot, SurfacePage,
    WorkbenchState,
};
use crate::state::selection_access::unsent_agent::UnsentAgent;

pub use carried_summary::CarriedLoad;
pub(super) use carried_summary::without_carried_summary;

#[derive(Default)]
pub(super) struct NewThreadDraft {
    pub(super) chosen_project: Option<Option<String>>,
    pub(super) own_project: Option<Option<Option<String>>>,
    pub(super) default_selection: Option<ChatComposerSelection>,
    pub(super) own_agent: Option<UnsentAgent>,
    pub(super) carrying: Option<CarriedLoad>,
    pub(super) wants_focus: bool,
}

#[derive(Default)]
pub(super) struct HostNewThread {
    pub(super) chosen_project: Option<Option<String>>,
    pub(super) own_project: Option<Option<Option<String>>>,
    pub(super) own_agent: Option<UnsentAgent>,
    pub(super) agents: Vec<(&'static str, UnsentAgent)>,
}

pub struct UnsentPrompt {
    pub prompt: String,
    pub plan_mode: bool,
    pub images: Vec<(ImageMediaType, Vec<u8>)>,
    pub snapshot: PendingSendSnapshot,
}

impl WorkbenchState {
    pub(super) fn take_new_thread(&mut self) -> HostNewThread {
        let agents = [DRAFT_CHAT_KEY, NEW_THREAD_KEY]
            .into_iter()
            .filter_map(|key| {
                let agent = self.unsent_agent(key);
                self.access_memory.step_downs.remove(key);
                self.access_memory.unpicked.remove(key);
                self.chat_selections.remove(key);
                Some((key, agent?))
            });
        HostNewThread {
            agents: agents.collect(),
            chosen_project: self.new_thread.chosen_project.take(),
            own_project: self.new_thread.own_project.take(),
            own_agent: self.new_thread.own_agent.take(),
        }
    }

    pub(super) fn restore_new_thread(&mut self, saved: HostNewThread) {
        self.new_thread.chosen_project = saved.chosen_project;
        self.new_thread.own_project = saved.own_project;
        self.new_thread.own_agent = saved.own_agent;
        for (key, agent) in saved.agents {
            self.restore_unsent_agent(key, agent);
        }
    }

    pub(super) fn return_agent_choice(
        &mut self,
        host_id: HostId,
        key: &'static str,
        agent: UnsentAgent,
    ) {
        if host_id == self.active_host_id() {
            if !self.chat_selections.contains_key(key) {
                self.restore_unsent_agent(key, agent);
            }
            return;
        }
        let saved = &mut self.hosts.workspaces.entry_mut(host_id).new_thread.agents;
        if saved.iter().all(|(other, _)| *other != key) {
            saved.push((key, agent));
        }
    }

    pub fn create_new_chat(&mut self, cx: &mut Context<Self>) {
        let open_folder = (self.active_project.as_ref())
            .map(|project| project.id.clone())
            .filter(|_| !self.is_active_project_private());
        match (open_folder, self.active_chat_id.clone()) {
            (Some(project_id), None) => {
                self.record_one_nav_step(|s| s.create_chat_in_project(&project_id, cx));
            }
            (Some(project_id), Some(chat_id))
                if self.is_unstarted_draft_chat(&chat_id)
                    && !self.holds_unsent_content(&chat_id)
                    && !self.belongs_to_a_thread(&project_id, &chat_id) =>
            {
                self.set_window_mode(WorkbenchWindowMode::Agent, cx);
                self.seed_chat_selection_from_page(&chat_id);
                if (self.chat_selections.get(&chat_id)).is_none_or(|sel| sel.access_mode.is_none())
                {
                    self.apply_new_chat_defaults_to_chat(&chat_id, cx);
                }
                self.request_composer_focus();
                cx.notify();
            }
            _ => self.create_projectless_new_chat(cx),
        }
    }

    pub fn is_started_thread(&self, chat: &AgentRailChat) -> bool {
        !is_reusable_empty_rail_draft(chat)
            || self.pending_send_turns.contains_key(&chat.id)
            || self.last_send_errors.contains_key(&chat.id)
    }

    pub fn shows_first_page(&self) -> bool {
        self.window_mode == WorkbenchWindowMode::Surface
            && self.surface_page == SurfacePage::Now
            && !self.has_threads()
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
            || self
                .thread_list()
                .rows()
                .iter()
                .any(|row| row.host_id != self.active_host_id() && row.thread.binding_id.is_some())
    }

    pub fn new_thread_project(&self) -> Option<&ProjectListItem> {
        let id = match &self.new_thread.chosen_project {
            Some(chosen) => chosen.as_deref(),
            None => self.active_project.as_ref().map(|p| p.id.as_str()),
        }?;
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn composer_notices(&self, chat_key: &str, starts_thread: bool) -> Vec<String> {
        let about_agent = if starts_thread {
            self.new_thread_target_gone()
        } else {
            self.notice_of_new_agent(chat_key)
        };
        about_agent
            .into_iter()
            .chain(self.notice_of_secret_files(chat_key))
            .collect()
    }

    fn notice_of_new_agent(&self, chat_key: &str) -> Option<String> {
        let page = &self.chat_pages.get(chat_key)?.page;
        let agent = self.harness_for_chat(chat_key)?;
        let binding = agent.binding_id.as_deref()?;
        let mut sessions = page.sessions.as_slice().iter();
        let was_here = sessions.any(|session| session.binding_id.as_str() == binding);
        (!was_here && !page.turns.as_slice().is_empty()).then(|| {
            format!(
                "{} starts a new conversation in this chat and will not know the messages before it.",
                agent.name
            )
        })
    }

    fn notice_of_secret_files(&self, chat_key: &str) -> Option<String> {
        let names: Vec<&str> = self
            .attachments_for(chat_key)
            .iter()
            .filter(|file| file.kind == SECRET_KIND)
            .map(|file| file.label.as_str())
            .collect();
        (!names.is_empty()).then(|| {
            format!(
                "{} may hold passwords or keys. The agent gets the content when you send.",
                names.join(", ")
            )
        })
    }

    pub fn new_thread_target_gone(&self) -> Option<String> {
        if let Some(host_id) = self.waiting_new_thread_host() {
            let name = self.host_display_name(&host_id);
            return Some(format!(
                "This text was meant for {name}. Go to {name} to start it there, or choose a project here."
            ));
        }
        let agent = self.chat_selections.get(NEW_THREAD_KEY);
        let agent = agent.and_then(|chosen| chosen.harness_id.as_ref());
        let chose_project = matches!(self.new_thread.chosen_project, Some(Some(_)));
        let gone = if chose_project
            && self.bootstrap_error.is_none()
            && self.new_thread_project().is_none()
        {
            Some("The project chosen for this thread is no longer in Sage. Choose where it goes.")
        } else if agent.is_some_and(|id| self.harnesses.iter().all(|agent| agent.id != *id)) {
            Some("The agent chosen for this thread is no longer in Sage. Choose another one.")
        } else {
            None
        };
        gone.map(str::to_owned)
    }

    pub fn choose_new_thread_project(&mut self, project_id: Option<&str>, cx: &mut Context<Self>) {
        if let Some(project_id) = project_id {
            self.refresh_repo_state(project_id, RefreshReason::ProjectActivated);
        }
        self.new_thread.chosen_project = Some(project_id.map(str::to_owned));
        self.new_thread.own_project = None;
        cx.notify();
    }

    pub fn new_thread_repositories(&self) -> ProjectRepositoryStatus {
        self.new_thread_project()
            .and_then(|project| {
                self.runtime
                    .repo_state_snapshot(self.active_host_id(), &project.id)
            })
            .map_or_else(empty_repo_status, |snapshot| snapshot.status.clone())
    }

    pub(super) fn resolve_new_chat_default_selection(&self) -> Option<ChatComposerSelection> {
        let defaults = self.runtime.settings().new_chat_defaults().ok();
        let configured_id = defaults.as_ref().and_then(|d| d.harness_id.as_deref());
        let harness = resolve_default_agent_harness(
            configured_id,
            &self.harnesses,
            &self.disabled_harnesses,
        )?;
        let hid = harness.id.clone();
        let cached = self.cached_models_for_harness(&hid);
        let known_owned;
        let models = if !cached.is_empty() {
            cached
        } else {
            known_owned = self
                .runtime
                .known_models_for_harness(self.active_host_id(), &hid);
            known_owned.as_slice()
        };
        let (model_id, effort) =
            resolve_default_model_for_harness(defaults.as_ref(), &hid, models, None);
        let access_mode = self.new_chat_access(&hid);
        Some(ChatComposerSelection {
            harness_id: Some(hid),
            model_id,
            effort,
            access_mode,
            access_before_plan: None,
        })
    }

    pub fn refresh_new_thread_defaults(&mut self) {
        self.new_thread.default_selection = self.resolve_new_chat_default_selection();
    }

    pub fn start_thread(
        &mut self,
        unsent: UnsentPrompt,
        open_in_agent: bool,
        cx: &mut Context<Self>,
    ) -> sage_core::error::AppResult<String> {
        self.last_send_errors.remove(NEW_THREAD_KEY);
        let refusal = if self.pending_send_turns.len() >= MAX_PENDING_SENDS {
            Some("Too many threads are starting. Wait a moment and send again.".to_owned())
        } else if self.carried_load().is_some_and(CarriedLoad::is_loading) {
            Some("The summary is still being put together. Send again in a moment.".to_owned())
        } else {
            self.new_thread_target_gone()
        };
        if let Some(message) = refusal {
            self.push_toast(message.clone(), true);
            cx.notify();
            return Err(sage_core::error::AppError::InvalidRequest(message));
        }
        let project_id = self.new_thread_project().map(|project| project.id.clone());
        let arrival = if open_in_agent || self.surface_prefs.open_new_threads_in_agent {
            DraftArrival::OpenInAgent {
                from_chat: self.active_chat_id.clone(),
            }
        } else {
            DraftArrival::StayInSurface
        };
        let continues = unsent.snapshot.chips.iter().any(|chip| chip.is_carried());
        let started = self.dispatch_unsent(unsent, project_id, arrival, cx);
        if started.is_ok() {
            self.composer_drafts.remove(NEW_THREAD_KEY);
            self.new_thread.carrying = None;
            let own_project = self.new_thread.own_project.take();
            if let Some(own_project) = own_project.filter(|_| continues) {
                self.new_thread.chosen_project = own_project;
            }
            let own = self.new_thread.own_agent.take();
            if let Some(own) = own.filter(|_| continues) {
                self.chat_selections.remove(NEW_THREAD_KEY);
                self.access_memory.step_downs.remove(NEW_THREAD_KEY);
                if !own.is_access_unpicked
                    || own.selection != self.selection_for_chat(NEW_THREAD_KEY)
                {
                    self.restore_unsent_agent(NEW_THREAD_KEY, own);
                }
            }
        }
        started
    }

    pub(super) fn dispatch_unsent(
        &mut self,
        unsent: UnsentPrompt,
        target_project_id: Option<String>,
        arrival: DraftArrival,
        cx: &mut Context<Self>,
    ) -> sage_core::error::AppResult<String> {
        let UnsentPrompt {
            prompt,
            plan_mode,
            images,
            snapshot,
        } = unsent;
        let draft_key = arrival.draft_key();
        let agent = self.shown_agent(draft_key);
        let binding_id = self
            .resolve_dispatch_binding(draft_key, agent.selection.harness_id.as_deref(), cx)
            .map_err(sage_core::error::AppError::InvalidRequest)?;
        let access_mode = self.turn_access_mode_for(draft_key, plan_mode);
        let turn = self.build_pending_send_turn(draft_key, &prompt, &snapshot);
        let client_intent_id = turn.client_intent_id.clone();
        let pending_key = match arrival {
            DraftArrival::ActiveDraft => draft_key.to_owned(),
            _ => client_intent_id.clone(),
        };
        self.insert_pending_send(pending_key.clone(), snapshot, turn);
        self.mark_sending(&pending_key, None);
        let auto_pin = self.sidebar_auto_pin;
        self.spawn_draft_chat_send(
            DraftSendRequest {
                prompt,
                images,
                binding_id,
                agent,
                access_mode,
                plan_mode,
                target_project_id,
                auto_pin,
                client_intent_id,
                pending_key: pending_key.clone(),
                arrival,
            },
            cx,
        );
        cx.notify();
        Ok(pending_key)
    }

    pub(super) fn settle_background_send(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.awaits_first_turn(chat_id) {
            self.ensure_threads([(project_id, chat_id)], cx);
        } else if !self.runtime.is_send_in_flight(chat_id) {
            self.pending_send_turns.remove(chat_id);
            self.pending_sends.remove(chat_id);
        }
        if !self.runtime.is_send_in_flight(chat_id) {
            self.drain_background_queued_chat(project_id, chat_id, cx);
        }
    }

    fn awaits_first_turn(&self, chat_id: &str) -> bool {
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
                    && !self.runtime.is_send_in_flight(chat_id)
            })
            .map(|(chat_id, _)| chat_id.clone())
            .collect();
        for chat_id in started {
            self.pending_send_turns.remove(&chat_id);
            self.pending_sends.remove(&chat_id);
        }
    }
}
