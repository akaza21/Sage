//! Per-chat harness/model/effort/access selection, session seeding, read marks,
//! and persisted `AgentRailView` / `EditorSettings` helpers.

use gpui::Context;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::session_config::ConfigKind;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_workbench_store::{AgentRailOrdering, AgentRailOrganize, AgentRailView};

use super::{
    ChatComposerSelection, DRAFT_CHAT_KEY, LoadedChat, MAX_CHAT_SELECTIONS, SidebarGroupBy,
    SidebarSortBy, WorkbenchState,
};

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
        if chat_key != DRAFT_CHAT_KEY
            && let Some(loaded) = self.chat_pages.get(chat_key)
            && let Some(seeded) = self.selection_from_loaded_chat(loaded)
        {
            return seeded;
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
            return;
        }
        let Some(loaded) = self.chat_pages.get(chat_id) else {
            return;
        };
        if let Some(seeded) = self.selection_from_loaded_chat(loaded) {
            self.insert_chat_selection(chat_id.to_owned(), seeded);
        }
    }

    fn selection_from_loaded_chat(&self, loaded: &LoadedChat) -> Option<ChatComposerSelection> {
        let sid = loaded.page.current_session_id.as_ref()?;
        let session = loaded
            .page
            .sessions
            .as_slice()
            .iter()
            .find(|s| &s.id == sid)?;
        let bid = session.binding_id.as_str();
        let harness_id = self
            .harnesses
            .iter()
            .find(|h| {
                h.binding_id
                    .as_deref()
                    .is_some_and(|hb| crate::runtime::same_binding(hb, bid))
                    || h.id == bid
            })
            .map(|h| h.id.clone());
        let mut model_id = session.model_id.as_ref().map(|m| m.as_str().to_owned());
        let mut effort: Option<String> = None;
        if let Some(opts) = loaded
            .page
            .session_config
            .as_ref()
            .map(|c| c.config.config_options.as_slice())
            .or_else(|| {
                loaded
                    .page
                    .restored_session_config
                    .as_ref()
                    .map(|c| c.config.config_options.as_slice())
            })
        {
            for opt in opts {
                let is_effort = opt
                    .category
                    .as_ref()
                    .is_some_and(|c| matches!(c.as_str(), "effort" | "thought_level"))
                    || matches!(opt.id.as_str(), "effort" | "thought_level");
                let is_model = opt.category.as_ref().is_some_and(|c| c.as_str() == "model")
                    || opt.id.as_str() == "model";
                if let ConfigKind::Select { current_value, .. } = &opt.kind {
                    if is_effort && !current_value.as_str().eq_ignore_ascii_case("default") {
                        effort = Some(current_value.as_str().to_owned());
                    } else if is_model && model_id.is_none() {
                        model_id = Some(current_value.as_str().to_owned());
                    }
                }
            }
        }
        Some(ChatComposerSelection {
            harness_id,
            model_id,
            effort,
            access_mode: None,
        })
    }

    pub(super) fn insert_chat_selection(&mut self, chat_key: String, sel: ChatComposerSelection) {
        if !self.chat_selections.contains_key(&chat_key)
            && self.chat_selections.len() >= MAX_CHAT_SELECTIONS
            && let Some(evict) = self
                .chat_selections
                .keys()
                .find(|k| {
                    self.active_chat_id.as_deref() != Some(k.as_str())
                        && !self.visible_chat_ids().iter().any(|v| v == *k)
                })
                .cloned()
        {
            self.chat_selections.remove(&evict);
        }
        self.chat_selections.insert(chat_key, sel);
    }

    pub(super) fn is_untouched_empty_draft(&self, chat_id: &str) -> bool {
        if self.chat_selections.contains_key(chat_id) || !self.is_unstarted_draft_chat(chat_id) {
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
            let (admitted, name) = self
                .selected_harness_id
                .as_deref()
                .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
                .map(|h| (h.access_modes.as_slice(), h.name.as_str()))
                .unwrap_or((&[], ""));
            self.selected_access_mode = Some(
                super::composer::resolve_harness_switch_access_mode(prev_mode, admitted, name)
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
            let prev_mode = self.effective_access_mode_for(chat_key, false);
            let (admitted, target_name) = self
                .harnesses
                .iter()
                .find(|h| h.id == harness_id)
                .map(|h| (h.access_modes.as_slice(), h.name.as_str()))
                .unwrap_or((&[], ""));
            let outcome = super::composer::resolve_harness_switch_access_mode(
                prev_mode,
                admitted,
                target_name,
            );
            (Some(outcome.resolved_mode), outcome.notice)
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
            self.push_live_chat_access_mode(chat_key, Some(harness_id.as_str()), next_mode);
        }
        if self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key {
            self.selected_harness_id = Some(harness_id.clone());
            self.selected_model_id = cached_default;
            self.selected_effort = None;
            self.selected_access_mode = next_access;
        }
        cx.notify();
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

    fn push_live_chat_access_mode(
        &self,
        chat_key: &str,
        harness_id: Option<&str>,
        mode: SessionAccessMode,
    ) {
        if chat_key == DRAFT_CHAT_KEY {
            return;
        }
        let Some(project_id) = self
            .project_id_for_chat(chat_key)
            .or_else(|| self.active_project.as_ref().map(|p| p.id.clone()))
        else {
            return;
        };
        let binding_id = harness_id
            .and_then(|hid| {
                self.harnesses
                    .iter()
                    .find(|h| h.id == hid)
                    .and_then(|h| h.binding_id.as_deref())
            })
            .or_else(|| {
                self.harness_for_chat(chat_key)
                    .and_then(|h| h.binding_id.as_deref())
            });
        let _ = self
            .runtime
            .set_chat_access_mode(&project_id, chat_key, binding_id, mode);
    }

    pub fn select_access_mode_for_chat(
        &mut self,
        chat_key: &str,
        mode: Option<SessionAccessMode>,
        cx: &mut Context<Self>,
    ) {
        let mut sel = self.selection_for_chat(chat_key);
        let harness_id = sel.harness_id.clone();
        sel.access_mode = mode;
        if self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY) == chat_key {
            self.selected_access_mode = mode;
        }
        self.insert_chat_selection(chat_key.to_owned(), sel);
        if let Some(next_mode) = mode {
            self.push_live_chat_access_mode(chat_key, harness_id.as_deref(), next_mode);
        }
        cx.notify();
    }

    /// Marks `chat_id` as read in SQLite so switching away from a viewed chat never leaves an unread dot.
    pub fn mark_chat_read(&mut self, _project_id: &str, chat_id: &str) {
        let mark = sage_workbench_store::ChatReadMark {
            chat_id: chat_id.to_owned(),
            read_through: sage_core::time::now_millis(),
        };
        let _ = sage_workbench_store::mark_read(
            self.runtime.database(),
            self.runtime.settings(),
            &mark,
        );
        self.rail_revision = self.rail_revision.wrapping_add(1);
    }

    /// Persists sidebar grouping, sorting, and display toggles (`Settings -> Chats`) to `settings.db`.
    pub fn persist_agent_rail_view(&self) {
        let view = AgentRailView {
            organize: match self.sidebar_group_by {
                SidebarGroupBy::Project => AgentRailOrganize::Project,
                SidebarGroupBy::Status => AgentRailOrganize::Status,
                SidebarGroupBy::None => AgentRailOrganize::List,
            },
            ordering: match self.sidebar_sort_by {
                SidebarSortBy::LastUpdated => AgentRailOrdering::Recency,
                SidebarSortBy::Manual => AgentRailOrdering::Manual,
            },
            show_subtitle: self.sidebar_show_subtitle,
            show_timestamps: self.sidebar_show_timestamps,
            show_status_badges: self.sidebar_show_badges,
            auto_pin: self.sidebar_auto_pin,
        };
        let _ = self.runtime.settings().set_agent_rail_view(view);
    }

    pub fn set_show_editor_status_bar(&mut self, show: bool, cx: &mut Context<Self>) {
        self.show_editor_status_bar = show;
        let mut map = std::collections::BTreeMap::new();
        map.insert("editor.statusBar".to_owned(), serde_json::Value::Bool(show));
        if let Ok(updated) = self.runtime.settings().set_editor_settings(&map) {
            self.editor_settings = updated;
            self.editor_settings_revision = self.editor_settings_revision.wrapping_add(1);
        }
        cx.notify();
    }
}
