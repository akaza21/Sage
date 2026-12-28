//! Per-chat harness/model/effort/access selection, session seeding, read marks,
//! and persisted `AgentRailView` / `EditorSettings` helpers.

use gpui::Context;
use sage_acp_protocol::session_config::{ConfigId, ConfigKind, ConfigOption, SessionConfig};
use sage_acp_store::AcpChatPage;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_host_protocol::id::HostId;

use crate::runtime::{DEFAULT_MODEL_UNKNOWN, ModelSelection, select_model_option};

use super::selection_access::asks_when_forgotten;
use super::{
    ChatComposerSelection, DRAFT_CHAT_KEY, MAX_CHAT_SELECTIONS, NEW_THREAD_KEY, WorkbenchState,
    composer::resolve_harness_id_for_binding, is_unsent_key,
};

fn select_option<'a>(config: &'a SessionConfig, keys: &[&str]) -> Option<&'a ConfigOption> {
    let is_key = |id: &ConfigId| keys.contains(&id.as_str());
    config.config_options.as_slice().iter().find(|option| {
        matches!(option.kind, ConfigKind::Select { .. })
            && (option.category.as_ref().is_some_and(is_key) || is_key(&option.id))
    })
}

pub(super) fn model_and_effort(
    config: Option<&SessionConfig>,
    started_model: Option<String>,
) -> (Option<String>, Option<String>) {
    let current = |keys: &[&str]| match &select_option(config?, keys)?.kind {
        ConfigKind::Select { current_value, .. } => Some(current_value.as_str().to_owned()),
        _ => None,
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
            access_before_plan: None,
        }
    }

    pub(super) fn refresh_usage_of(&self, harness_id: &str) {
        if !sage_acp_core::known_harness_spec(harness_id)
            .is_some_and(|spec| spec.usage_probe_on_demand_only)
        {
            self.runtime.spawn_quota_probe_with_trigger(
                sage_acp_service::QuotaProbeTrigger::OnDemand {
                    harness_id: harness_id.to_owned(),
                },
            );
        }
    }

    pub fn harness_for_chat(&self, chat_key: &str) -> Option<&HarnessDefinition> {
        let sel = self.selection_for_chat(chat_key);
        self.harness_of_chat(chat_key, sel.harness_id.as_deref())
    }

    pub(super) fn harness_of_chat(
        &self,
        chat_key: &str,
        harness_id: Option<&str>,
    ) -> Option<&HarnessDefinition> {
        let host_id = self.host_id_for_chat(chat_key);
        let chosen =
            harness_id.and_then(|id| self.harnesses_on(host_id).iter().find(|h| h.id == id));
        chosen.or_else(|| {
            self.selected_harness()
                .filter(|_| host_id == self.active_host_id())
        })
    }

    pub(super) fn lost_agent_of_loaded_chat(&mut self, chat_id: &str) -> bool {
        self.seed_chat_selection_from_page(chat_id);
        let loaded = self.chat_pages.get(chat_id);
        let has_run = loaded.is_some_and(|it| it.page.current_or_last_session().is_some());
        let chosen = self.selection_for_chat(chat_id).harness_id;
        let host_id = self.host_id_for_chat(chat_id);
        let mut agents = self.harnesses_on(host_id).iter();
        has_run && !agents.any(|agent| Some(&agent.id) == chosen.as_ref())
    }

    pub(super) fn agent_missing_message(&self, host_id: HostId) -> String {
        let host = self.host_display_name(&host_id);
        format!(
            "The agent of this chat is not available on {host}. Open the chat to choose another one."
        )
    }

    pub(super) fn seed_chat_selection_from_page(&mut self, chat_id: &str) {
        if self.chat_selections.contains_key(chat_id) {
            let page = self.chat_pages.get(chat_id).map(|loaded| &loaded.page);
            let own = page.and_then(|page| self.selection_from_page(page, false));
            if let Some(selection) = self.chat_selections.get_mut(chat_id) {
                selection.harness_id = selection
                    .harness_id
                    .take()
                    .or(own.and_then(|it| it.harness_id));
            }
            self.adopt_reported_model(chat_id);
            self.adopt_remote_access(chat_id);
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
        let unnamed = |sel: &ChatComposerSelection| {
            (sel.model_id.as_deref()).is_none_or(|model| model == ModelOption::AGENTS_OWN)
        };
        let offers = |model: &str| {
            let live = self.chat_pages.get(chat_id)?.page.session_config.as_ref()?;
            Some(select_model_option(&live.config, Some(model), None) != ModelSelection::NotOffered)
        };
        let is_gone =
            |sel: &ChatComposerSelection| sel.model_id.as_deref().and_then(offers) == Some(false);
        let Some(selection) = self.chat_selections.get(chat_id) else {
            return;
        };
        let keeps_effort = unnamed(selection);
        if !keeps_effort && !is_gone(selection) {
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
            let kept = sel.effort.take().filter(|_| keeps_effort);
            sel.effort = kept.or(reported.effort);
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
        let session = page.current_or_last_session()?;
        let host_id = self.host_id_for_chat(page.chat_id.as_str());
        let harness_id =
            resolve_harness_id_for_binding(self.harnesses_on(host_id), session.binding_id.as_str());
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
                if host_id.is_remote() {
                    let known = self.runtime.remote_chat_access(page.chat_id.as_str())?;
                    let is_used = !page.turns.as_slice().is_empty();
                    return known.mode.or_else(|| {
                        asks_when_forgotten(session.binding_id.as_str()).filter(|_| is_used)
                    });
                }
                let meta = self.runtime.saved_chat_selection_meta(
                    host_id,
                    page.project_id.as_str(),
                    page.chat_id.as_str(),
                );
                self.persisted_access_mode_for(
                    meta.session.as_ref().map(Option::as_ref),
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
            access_before_plan: None,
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
        let host_id = self.host_id_for_chat(chat_id);
        let (binding_id, mode) = if host_id.is_remote() {
            let saved = self.runtime.remote_chat_access(chat_id)?;
            (saved.binding_id?, saved.mode?)
        } else {
            let saved = self.runtime.settings().chat_draft_access(chat_id);
            let saved = saved.ok().flatten()?;
            (saved.binding_id, saved.mode)
        };
        let harness_id = resolve_harness_id_for_binding(self.harnesses_on(host_id), &binding_id)?;
        let model_id = ModelOption::launched(self.cached_models_for_harness(&harness_id), None)
            .map(|m| m.id.clone());
        Some(ChatComposerSelection {
            harness_id: Some(harness_id),
            model_id,
            effort: None,
            access_mode: Some(mode),
            access_before_plan: None,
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
            || !self.is_remote_access_unknown(chat_key)
                && self
                    .harness_for_chat(chat_key)
                    .is_some_and(|h| !h.access_modes.is_empty());
        let (next_access, notice) = if same_harness {
            self.remember_shown_default(chat_key);
            (prev_sel.access_mode, None)
        } else if self.is_access_unpicked(chat_key, &prev_sel) {
            let mode = self.unpicked_access_of_next_agent(chat_key, &harness_id, had_mode);
            (mode, None)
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
            access_before_plan: prev_sel.access_before_plan.filter(|_| same_harness),
        };
        self.insert_chat_selection(chat_key.to_owned(), sel);
        if let Some(next_mode) = next_access {
            let before = prev_sel.access_mode;
            let agent = Some(harness_id.as_str());
            self.push_live_chat_access_mode(chat_key, agent, next_mode, before, cx);
        }
        if self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key {
            self.selected_harness_id = Some(harness_id.clone());
            self.selected_model_id = cached_default;
            self.selected_effort = None;
            self.selected_access_mode = next_access;
        }
        cx.notify();
        self.refresh_usage_of(&harness_id);
        self.request_harness_models_async(harness_id, cx);
        notice
    }

    /// The model that the agent's own choice stands for in a chat that has already started, or
    /// `None` when the chat no longer knows it.
    fn named_model(&self, chat_key: &str, model_id: String) -> Option<String> {
        let started = self.chat_pages.get(chat_key).and_then(|loaded| {
            let own = self.selection_from_page(&loaded.page, true)?;
            let agent = self.selection_for_chat(chat_key).harness_id;
            (own.harness_id == agent).then_some((&loaded.page, own.model_id))
        });
        let Some((page, current)) = started.filter(|_| model_id == ModelOption::AGENTS_OWN) else {
            return Some(model_id);
        };
        let Some(reported) = &page.session_config else {
            return current.is_none_or(|it| it == model_id).then_some(model_id);
        };
        let config = &reported.config;
        if select_model_option(config, Some(&model_id), None) == ModelSelection::DefaultUnknown {
            return None;
        }
        let default = select_option(config, &["model"]).and_then(|it| it.default_value.as_ref());
        Some(default.map_or(model_id, |default| default.as_str().to_owned()))
    }

    pub fn select_model_for_chat(
        &mut self,
        chat_key: &str,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        self.remember_shown_default(chat_key);
        let Some(model_id) = self.named_model(chat_key, model_id) else {
            self.push_toast(DEFAULT_MODEL_UNKNOWN, true);
            cx.notify();
            return;
        };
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
                    .known_models_for_harness(self.active_host_id(), hid)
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
        self.remember_shown_default(chat_key);
        let mut sel = self.selection_for_chat(chat_key);
        sel.effort = effort.clone();
        if self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key {
            self.selected_effort = effort;
        }
        self.insert_chat_selection(chat_key.to_owned(), sel);
        cx.notify();
    }
}
