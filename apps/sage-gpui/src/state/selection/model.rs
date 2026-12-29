//! The model and the effort picked for a chat.

use gpui::Context;
use sage_domain::harness::ModelOption;

use super::super::{DRAFT_CHAT_KEY, WorkbenchState};
use super::select_option;
use crate::runtime::{DEFAULT_MODEL_UNKNOWN, ModelSelection, select_model_option};

impl WorkbenchState {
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
