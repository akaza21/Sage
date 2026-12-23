use serde_json::{Value, json};

use super::body::text;
use crate::state::{ChatComposerSelection, NEW_THREAD_KEY, WorkbenchState};

impl WorkbenchState {
    pub(super) fn new_thread_target(&self) -> String {
        let agent = self.chat_selections.get(NEW_THREAD_KEY);
        json!({
            "project": self.new_thread_choice().map(|id| json!({ "id": id })),
            "agent": agent.map(|chosen| json!({
                "harness": chosen.harness_id,
                "model": chosen.model_id,
                "effort": chosen.effort,
                "access": chosen.access_mode,
            })),
        })
        .to_string()
    }

    fn new_thread_choice(&self) -> Option<Option<String>> {
        let shown = || self.new_thread_project().map(|project| project.id.clone());
        let chosen = self.new_thread.chosen_project.clone();
        chosen.or_else(|| self.active_project.is_some().then(shown))
    }

    pub(in crate::state) fn keep_new_thread_project(&mut self) {
        if !self.typed_text(NEW_THREAD_KEY).trim().is_empty()
            || !self.attachments_for(NEW_THREAD_KEY).is_empty()
            || !self.context_chips_for(NEW_THREAD_KEY).is_empty()
        {
            self.new_thread.chosen_project = self.new_thread_choice();
        }
    }

    pub(super) fn restore_new_thread_target(&mut self, body: &str) {
        let Ok(saved) = serde_json::from_str::<Value>(body) else {
            return;
        };
        if let Some(project) = saved["project"].as_object() {
            self.new_thread.chosen_project = Some(project.get("id").and_then(text));
        }
        let agent = &saved["agent"];
        if agent.is_object() {
            let chosen = ChatComposerSelection {
                harness_id: text(&agent["harness"]),
                model_id: text(&agent["model"]),
                effort: text(&agent["effort"]),
                access_mode: serde_json::from_value(agent["access"].clone()).unwrap_or_default(),
            };
            self.chat_selections
                .insert(NEW_THREAD_KEY.to_owned(), chosen);
        }
    }
}
