//! Per-chat harness/model/effort/access selection, session seeding, read marks,
//! and persisted `AgentRailView` / `EditorSettings` helpers.

use gpui::Context;
use sage_acp_protocol::session_config::{ConfigKind, SessionConfig};
use sage_acp_store::AcpChatPage;
use sage_domain::harness::{HarnessDefinition, ModelOption};

use super::{
    ChatComposerSelection, DRAFT_CHAT_KEY, MAX_CHAT_SELECTIONS, NEW_THREAD_KEY, WorkbenchState,
    composer::{SECRET_KIND, resolve_harness_id_for_binding},
    is_unsent_key,
};

pub(super) fn model_and_effort(
    config: Option<&SessionConfig>,
    started_model: Option<String>,
) -> (Option<String>, Option<String>) {
    let current = |keys: &[&str]| {
        config?.config_options.as_slice().iter().find_map(|opt| {
            let matches = opt
                .category
                .as_ref()
                .is_some_and(|c| keys.contains(&c.as_str()))
                || keys.contains(&opt.id.as_str());
            match &opt.kind {
                ConfigKind::Select { current_value, .. } if matches => {
                    Some(current_value.as_str().to_owned())
                }
                _ => None,
            }
        })
    };
    let effort = current(&["effort", "thought_level"])
        .filter(|effort| !effort.eq_ignore_ascii_case("default"));
    (current(&["model"]).or(started_model), effort)
}

impl WorkbenchState {
    pub fn active_chat_key(&self) -> String {
        self.active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned())
    }

    /// Returns the effective composer selection for `chat_key`, falling back to global defaults.
    pub fn selection_for_chat(&self, chat_key: &str) -> ChatComposerSelection {
        if let Some(sel) = self.chat_selections.get(chat_key) {
            return sel.clone();
        }
        if chat_key == NEW_THREAD_KEY {
            if let Some(sel) = &self.new_thread.default_selection {
                return sel.clone();
            }
        } else if chat_key != DRAFT_CHAT_KEY {
            if let Some(loaded) = self.chat_pages.get(chat_key)
                && let Some(seeded) = self.selection_from_page(&loaded.page, false)
            {
                return seeded;
            }
            if let Some(seeded) = self.selection_from_rail_binding(chat_key, false) {
                return seeded;
            }
        }
        ChatComposerSelection {
            harness_id: self.selected_harness_id.clone(),
            model_id: self.selected_model_id.clone(),
            effort: self.selected_effort.clone(),
            access_mode: self.selected_access_mode,
        }
    }

    pub fn harness_for_chat(&self, chat_key: &str) -> Option<&HarnessDefinition> {
        let sel = self.selection_for_chat(chat_key);
        sel.harness_id
            .as_deref()
            .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
            .or_else(|| self.selected_harness())
    }

    pub(super) fn seed_chat_selection_from_page(&mut self, chat_id: &str) {
        if self.chat_selections.contains_key(chat_id) {
            self.adopt_reported_model(chat_id);
            return;
        }
        let seeded = self
            .chat_pages
            .get(chat_id)
            .and_then(|loaded| self.selection_from_page(&loaded.page, true))
            .or_else(|| self.selection_from_rail_binding(chat_id, true))
            .or_else(|| self.selection_from_saved_draft(chat_id));
        if let Some(seeded) = seeded {
            self.insert_chat_selection(chat_id.to_owned(), seeded);
        }
    }

    fn adopt_reported_model(&mut self, chat_id: &str) {
        let unnamed = |sel: &ChatComposerSelection| sel.model_id.is_none();
        if !self.chat_selections.get(chat_id).is_some_and(unnamed) {
            return;
        }
        let reported = self
            .chat_pages
            .get(chat_id)
            .and_then(|loaded| self.selection_from_page(&loaded.page, false))
            .filter(|reported| !unnamed(reported));
        if let Some(reported) = reported
            && let Some(sel) = self.chat_selections.get_mut(chat_id)
            && sel.harness_id == reported.harness_id
        {
            sel.model_id = reported.model_id;
            sel.effort = sel.effort.take().or(reported.effort);
            if self.active_chat_id.as_deref() == Some(chat_id) {
                self.selected_model_id = sel.model_id.clone();
                self.selected_effort = sel.effort.clone();
            }
        }
    }

    pub(super) fn selection_from_page(
        &self,
        page: &AcpChatPage,
        read_persisted: bool,
    ) -> Option<ChatComposerSelection> {
        let sessions = page.sessions.as_slice();
        let session = page
            .current_session_id
            .as_ref()
            .and_then(|sid| sessions.iter().find(|s| &s.id == sid))
            .or_else(|| sessions.last())?;
        let harness_id = super::composer::resolve_harness_id_for_binding(
            &self.harnesses,
            session.binding_id.as_str(),
        );
        let config = page
            .session_config
            .as_ref()
            .map(|c| &c.config)
            .or_else(|| page.restored_session_config.as_ref().map(|c| &c.config));
        let (model_id, effort) = model_and_effort(
            config,
            session.model_id.as_ref().map(|m| m.as_str().to_owned()),
        );
        let access_mode = read_persisted
            .then(|| {
                let saved = sage_acp_store::current_or_last_session(
                    self.runtime.database(),
                    page.project_id.as_str(),
                    page.chat_id.as_str(),
                );
                self.persisted_access_mode_for(
                    saved.as_ref().map(Option::as_ref),
                    session.binding_id.as_str(),
                    page.chat_id.as_str(),
                )
            })
            .flatten();
        Some(ChatComposerSelection {
            harness_id,
            model_id,
            effort,
            access_mode,
        })
    }

    fn is_open_or_unsent(&self, chat_key: &str) -> bool {
        is_unsent_key(chat_key)
            || self.active_chat_id.as_deref() == Some(chat_key)
            || self.visible_chat_ids().iter().any(|id| id == chat_key)
            || self.composer_drafts.contains_key(chat_key)
            || !self.attachments_for(chat_key).is_empty()
            || !self.context_chips_for(chat_key).is_empty()
            || !self.queued_prompts_for(chat_key).is_empty()
    }

    fn selection_from_saved_draft(&self, chat_id: &str) -> Option<ChatComposerSelection> {
        let saved = self.runtime.settings().chat_draft_access(chat_id);
        let saved = saved.ok().flatten()?;
        let harness_id = resolve_harness_id_for_binding(&self.harnesses, &saved.binding_id)?;
        let model_id = ModelOption::launched(self.cached_models_for_harness(&harness_id), None)
            .map(|m| m.id.clone());
        Some(ChatComposerSelection {
            harness_id: Some(harness_id),
            model_id,
            effort: None,
            access_mode: Some(saved.mode),
        })
    }

    pub(super) fn insert_chat_selection(&mut self, chat_key: String, sel: ChatComposerSelection) {
        if !self.chat_selections.contains_key(&chat_key)
            && self.chat_selections.len() >= MAX_CHAT_SELECTIONS
            && let Some(evict) = self
                .chat_selections
                .keys()
                .find(|key| !self.is_open_or_unsent(key))
                .cloned()
        {
            self.chat_selections.remove(&evict);
        }
        self.chat_selections.insert(chat_key, sel);
    }

    pub(super) fn is_untouched_empty_draft(&self, chat_id: &str) -> bool {
        !self.chat_selections.contains_key(chat_id) && self.is_empty_draft(chat_id)
    }

    pub(super) fn is_empty_draft(&self, chat_id: &str) -> bool {
        if !self.is_unstarted_draft_chat(chat_id) {
            return false;
        }
        if self.chat_pages.get(chat_id).is_some_and(|l| {
            l.page.current_session_id.is_some() || !l.page.sessions.as_slice().is_empty()
        }) {
            return false;
        }
        self.all_chat_containers()
            .flat_map(|p| p.rail_chats.iter())
            .find(|c| c.id == chat_id)
            .is_none_or(super::is_reusable_empty_rail_draft)
    }

    /// Adopts the configured Settings Default Agent (`resolve_default_agent_harness`) when
    /// the active chat is a restored/untouched empty `"New chat"` draft with no user override.
    pub(super) fn apply_default_agent_to_active_untouched_draft(&mut self) -> bool {
        let untouched = match self.active_chat_id.as_deref() {
            None => !self.chat_selections.contains_key(DRAFT_CHAT_KEY),
            Some(cid) => self.is_untouched_empty_draft(cid),
        };
        if !untouched {
            return false;
        }
        let Some(sel) = self.resolve_new_chat_default_selection() else {
            return false;
        };
        let harness_changed = self.selected_harness_id != sel.harness_id;
        self.selected_harness_id = sel.harness_id;
        self.selected_model_id = sel.model_id;
        self.selected_effort = sel.effort;
        if harness_changed && let Some(prev_mode) = self.selected_access_mode {
            let target = self
                .selected_harness_id
                .as_deref()
                .and_then(|id| self.harnesses.iter().find(|h| h.id == id));
            self.selected_access_mode = Some(
                super::composer::resolve_harness_switch_access_mode(prev_mode, target)
                    .resolved_mode,
            );
        }
        true
    }

    /// Mirrors the focused chat's per-chat selection back onto the top-level fields.
    pub(super) fn sync_active_selection_fields(&mut self) {
        let Some(cid) = self.active_chat_id.clone() else {
            let _ = self.apply_default_agent_to_active_untouched_draft();
            return;
        };
        self.seed_chat_selection_from_page(&cid);
        if let Some(sel) = self.chat_selections.get(&cid).cloned()
            && let Some(hid) = sel.harness_id
        {
            self.selected_harness_id = Some(hid);
            self.selected_model_id = sel.model_id;
            self.selected_effort = sel.effort;
            self.selected_access_mode = sel.access_mode;
        } else {
            let _ = self.apply_default_agent_to_active_untouched_draft();
        }
    }

    pub fn select_harness_for_chat(
        &mut self,
        chat_key: &str,
        harness_id: String,
        cx: &mut Context<Self>,
    ) {
        let _ = self.select_harness_for_chat_with_notice(chat_key, harness_id, cx);
    }

    /// Switches `chat_key` to `harness_id`, preserving its `SessionAccessMode` whenever
    /// supported and pushing a calm non-error toast if the new harness required a fallback.
    pub fn select_harness_for_chat_notifying(
        &mut self,
        chat_key: &str,
        harness_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(notice) = self.select_harness_for_chat_with_notice(chat_key, harness_id, cx) {
            self.access_memory.notice = Some(self.next_toast_id);
            self.push_toast(notice, false);
            cx.notify();
        }
    }

    pub fn composer_notices(&self, chat_key: &str, starts_thread: bool) -> Vec<String> {
        let about_agent = if starts_thread {
            self.new_thread_target_gone().map(str::to_owned)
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

    /// Canonical harness switch preserving `SessionAccessMode` whenever supported by the target
    /// harness; returns a calm fallback notice only when the mode had to step down.
    pub fn select_harness_for_chat_with_notice(
        &mut self,
        chat_key: &str,
        harness_id: String,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let prev_sel = self.selection_for_chat(chat_key);
        let same_harness = prev_sel.harness_id.as_deref() == Some(harness_id.as_str());
        if !same_harness && let Some(outdated) = self.access_memory.notice.take() {
            self.dismiss_toast(outdated, cx);
        }
        let cached_default =
            ModelOption::launched(self.cached_models_for_harness(&harness_id), None)
                .map(|m| m.id.clone());
        let had_mode = prev_sel.access_mode.is_some()
            || self
                .harness_for_chat(chat_key)
                .is_some_and(|h| !h.access_modes.is_empty());
        let (next_access, notice) = if same_harness {
            (prev_sel.access_mode, None)
        } else if had_mode {
            let (mode, notice) = self.access_for_next_agent(chat_key, &prev_sel, &harness_id);
            (Some(mode), notice)
        } else {
            (None, None)
        };
        let sel = ChatComposerSelection {
            harness_id: Some(harness_id.clone()),
            model_id: cached_default.clone(),
            effort: None,
            access_mode: next_access,
        };
        self.insert_chat_selection(chat_key.to_owned(), sel);
        if let Some(next_mode) = next_access {
            self.push_live_chat_access_mode(chat_key, Some(harness_id.as_str()), next_mode, cx);
        }
        if self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key {
            self.selected_harness_id = Some(harness_id.clone());
            self.selected_model_id = cached_default;
            self.selected_effort = None;
            self.selected_access_mode = next_access;
        }
        cx.notify();
        if !sage_acp_core::known_harness_spec(&harness_id)
            .is_some_and(|spec| spec.usage_probe_on_demand_only)
        {
            self.runtime.spawn_quota_probe_with_trigger(
                sage_acp_service::QuotaProbeTrigger::OnDemand {
                    harness_id: harness_id.clone(),
                },
            );
        }
        self.request_harness_models_async(harness_id, cx);
        notice
    }

    pub fn select_model_for_chat(
        &mut self,
        chat_key: &str,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        let mut sel = self.selection_for_chat(chat_key);
        let keep_effort = sel.effort.as_deref().filter(|eff| {
            let Some(hid) = sel.harness_id.as_deref() else {
                return false;
            };
            let cached = self.cached_models_for_harness(hid);
            if !cached.is_empty() {
                cached
                    .iter()
                    .find(|m| m.id == model_id)
                    .is_some_and(|m| m.lists_effort(eff))
            } else {
                self.runtime
                    .known_models_for_harness(hid)
                    .iter()
                    .find(|m| m.id == model_id)
                    .is_some_and(|m| m.lists_effort(eff))
            }
        });
        sel.effort = keep_effort.map(str::to_owned);
        sel.model_id = Some(model_id);
        let is_active = self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key;
        if is_active {
            self.selected_model_id = sel.model_id.clone();
            self.selected_effort = sel.effort.clone();
        }
        self.insert_chat_selection(chat_key.to_owned(), sel);
        cx.notify();
    }

    pub fn select_effort_for_chat(
        &mut self,
        chat_key: &str,
        effort: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let mut sel = self.selection_for_chat(chat_key);
        sel.effort = effort.clone();
        if self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key {
            self.selected_effort = effort;
        }
        self.insert_chat_selection(chat_key.to_owned(), sel);
        cx.notify();
    }
}
