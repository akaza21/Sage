use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessDefinition;

use super::{DRAFT_CHAT_KEY, access_mode_label, resolve_harness_access_mode};
use crate::state::{QueuedPrompt, WorkbenchState};

fn harness_access_label(harness: Option<&HarnessDefinition>, mode: SessionAccessMode) -> String {
    harness
        .and_then(|h| h.access_modes.iter().find(|m| m.id == mode))
        .map(|m| m.label.clone())
        .unwrap_or_else(|| access_mode_label(mode).to_owned())
}

impl WorkbenchState {
    pub fn effective_access_mode(&self, plan_mode: bool) -> SessionAccessMode {
        let key = self.active_chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY);
        self.effective_access_mode_for(key, plan_mode)
    }

    pub fn effective_access_mode_for(&self, chat_key: &str, plan_mode: bool) -> SessionAccessMode {
        let sel = self.selection_for_chat(chat_key);
        let admitted = self
            .harness_for_chat(chat_key)
            .map(|h| h.access_modes.as_slice())
            .unwrap_or(&[]);
        resolve_harness_access_mode(admitted, sel.access_mode, plan_mode)
    }

    pub(in crate::state) fn turn_access_mode_for(
        &self,
        chat_key: &str,
        plan_mode: bool,
    ) -> SessionAccessMode {
        let plans = plan_mode
            && self
                .harness_for_chat(chat_key)
                .and_then(|h| h.binding_id.as_deref())
                .is_some_and(sage_acp_core::plans_in_read_only);
        if plans {
            SessionAccessMode::Plan
        } else {
            self.effective_access_mode_for(chat_key, plan_mode)
        }
    }

    pub fn codex_refuses_edits_in(&self, chat_key: &str) -> bool {
        let plan_mode = self.composer_plan_modes.get(chat_key) == Some(&true);
        let mode = self.effective_access_mode_for(chat_key, plan_mode);
        self.harness_for_chat(chat_key).is_some_and(|harness| {
            (harness.access_modes.iter())
                .any(|m| m.id == mode && m.description == sage_acp_core::CODEX_REFUSES_EDITS)
        })
    }

    pub fn effective_access_label_for(&self, chat_key: &str, plan_mode: bool) -> String {
        let mode = self.effective_access_mode_for(chat_key, plan_mode);
        harness_access_label(self.harness_for_chat(chat_key), mode)
    }

    pub fn queued_access_label(&self, chat_id: &str, queued: &QueuedPrompt) -> String {
        let chosen = queued.harness_id.as_deref();
        let harness = chosen
            .and_then(|id| self.harnesses.iter().find(|h| h.id == id))
            .or_else(|| self.harness_for_chat(chat_id));
        let mut label = harness_access_label(harness, queued.access_mode);
        if queued.plan_mode && queued.access_mode != SessionAccessMode::Plan {
            label.push_str(" · Plan");
        }
        label
    }
}
