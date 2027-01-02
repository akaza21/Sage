//! Pure default-agent, default-model, and reusable-draft resolution helpers.

use sage_domain::harness::{HarnessDefinition, HarnessUnavailableReason, ModelOption};
use sage_domain::project::AgentRailChat;
use sage_workbench_store::NewChatDefaults;

use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};

/// True when `harness` is visible, enabled, installed/usable, and eligible as a Default Agent.
pub fn is_default_harness_eligible(
    harness: &HarnessDefinition,
    disabled_harnesses: &[String],
) -> bool {
    if harness.unavailable_reason == Some(HarnessUnavailableReason::BindingMissing)
        || harness.source == "development"
        || disabled_harnesses.iter().any(|id| id == &harness.id)
    {
        return false;
    }
    let usable = matches!(harness.install_state.as_str(), "available" | "detecting")
        || harness.version_checking;
    usable && (harness.brand.is_some() || harness.source == "custom")
}

/// Returns enabled, installed/usable harnesses sorted alphabetically by display name.
pub fn eligible_default_harnesses<'a>(
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
) -> Vec<&'a HarnessDefinition> {
    let mut items: Vec<&HarnessDefinition> = harnesses
        .iter()
        .filter(|h| is_default_harness_eligible(h, disabled_harnesses))
        .collect();
    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    items
}

/// Single canonical Default Agent resolver shared by Settings (`Harnesses`, `Chats`) and `Ctrl+N`:
/// uses `default_harness_id` when installed and enabled; otherwise falls back consistently to the
/// first eligible installed harness (never returning `None` while an installed harness exists).
pub fn resolve_default_agent_harness<'a>(
    default_harness_id: Option<&str>,
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
) -> Option<&'a HarnessDefinition> {
    let eligible = eligible_default_harnesses(harnesses, disabled_harnesses);
    if let Some(target) = default_harness_id.map(str::trim).filter(|s| !s.is_empty())
        && let Some(found) = eligible.iter().find(|h| h.id == target)
    {
        return Some(*found);
    }
    eligible.into_iter().next()
}

pub fn resolve_default_model_for_harness(
    existing: Option<&NewChatDefaults>,
    target_harness_id: &str,
    target_models: &[ModelOption],
    active_model_for_target: Option<&str>,
) -> (Option<String>, Option<String>) {
    let belongs = |mid: &str| target_models.is_empty() || target_models.iter().any(|m| m.id == mid);
    let same_harness = existing.and_then(|d| d.harness_id.as_deref()) == Some(target_harness_id);
    let model_id = existing
        .and_then(|d| d.model_id.as_deref())
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && ((same_harness && belongs(s)) || (!target_models.is_empty() && belongs(s)))
        })
        .map(str::to_owned)
        .or_else(|| {
            active_model_for_target
                .map(str::trim)
                .filter(|s| !s.is_empty() && belongs(s))
                .map(str::to_owned)
        })
        .or_else(|| ModelOption::launched(target_models, None).map(|m| m.id.clone()));

    let effort = existing
        .filter(|_| same_harness)
        .and_then(|d| d.effort.as_deref())
        .map(str::trim)
        .filter(|eff| {
            !eff.is_empty()
                && (target_models.is_empty()
                    || model_id.as_deref().is_some_and(|mid| {
                        target_models
                            .iter()
                            .find(|m| m.id == mid)
                            .is_some_and(|m| m.lists_effort(eff))
                    }))
        })
        .map(str::to_owned);
    (model_id, effort)
}

/// Pure helper identifying an untouched placeholder `"New chat"` draft that can be reused.
pub fn is_reusable_empty_rail_draft(chat: &AgentRailChat) -> bool {
    chat.finished_at.is_none()
        && chat.last_binding_id.is_none()
        && sage_domain::chat::display_chat_title(&chat.title) == "New chat"
}

impl WorkbenchState {
    pub(in crate::state) fn is_untouched_empty_draft(&self, chat_id: &str) -> bool {
        !self.chat_selections.contains_key(chat_id) && self.is_empty_draft(chat_id)
    }

    pub(in crate::state) fn is_empty_draft(&self, chat_id: &str) -> bool {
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
            .is_none_or(is_reusable_empty_rail_draft)
    }

    /// Adopts the configured Settings Default Agent (`resolve_default_agent_harness`) when
    /// the active chat is a restored/untouched empty `"New chat"` draft with no user override.
    pub(in crate::state) fn apply_default_agent_to_active_untouched_draft(&mut self) -> bool {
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
        self.selected_harness_id = sel.harness_id;
        self.selected_model_id = sel.model_id;
        self.selected_effort = sel.effort;
        self.selected_access_mode = sel.access_mode;
        true
    }
}
