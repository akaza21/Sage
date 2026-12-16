//! Per-chat composer drafts (attachments, context chips), bounded queued prompt
//! storage, and canonical access-mode helpers.

use gpui::Context;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};

use super::{
    ComposerAttachment, ComposerContextChip, MAX_CONTEXT_CHIPS, MAX_QUEUED_CHATS,
    MAX_QUEUED_PROMPTS, QueuedPrompt, WorkbenchState,
};

pub const MAX_ATTACHMENTS: usize = 8;
pub const MAX_DRAFT_CHATS: usize = 16;
pub const DRAFT_CHAT_KEY: &str = "__draft__";

/// Canonical UI key for an ACP `SessionAccessMode`.
pub fn access_mode_to_key(mode: SessionAccessMode) -> &'static str {
    match mode {
        SessionAccessMode::ReadOnly => "readOnly",
        SessionAccessMode::Ask => "ask",
        SessionAccessMode::WorkspaceWrite => "workspaceWrite",
        SessionAccessMode::AcceptEdits => "acceptEdits",
        SessionAccessMode::Plan => "plan",
        SessionAccessMode::Auto => "auto",
        SessionAccessMode::FullAccess => "fullAccess",
    }
}

/// Fallback human-readable label for an ACP `SessionAccessMode`.
pub fn access_mode_label(mode: SessionAccessMode) -> &'static str {
    match mode {
        SessionAccessMode::ReadOnly => "Read-only",
        SessionAccessMode::Ask => "Ask each time",
        SessionAccessMode::WorkspaceWrite => "Workspace edits",
        SessionAccessMode::AcceptEdits => "Accept edits",
        SessionAccessMode::Plan => "Plan",
        SessionAccessMode::Auto => "Auto",
        SessionAccessMode::FullAccess => "Full access",
    }
}

/// Resolves the effective ACP access mode against a harness's admitted modes.
pub fn resolve_harness_access_mode(
    admitted: &[AccessModeCapability],
    requested: Option<SessionAccessMode>,
    plan_mode: bool,
) -> SessionAccessMode {
    use SessionAccessMode as M;
    let fallback = || {
        admitted
            .iter()
            .find(|m| m.fallback)
            .or_else(|| admitted.first())
            .map(|m| m.id)
    };
    let wanted = if plan_mode { Some(M::Plan) } else { requested };
    let Some(req) = wanted else {
        return fallback().unwrap_or(M::ReadOnly);
    };
    if admitted.is_empty() || admitted.iter().any(|m| m.id == req) {
        return req;
    }
    let candidates: &[M] = match req {
        M::ReadOnly => &[M::Plan, M::Ask],
        M::Plan => &[M::ReadOnly, M::Ask],
        M::Ask => &[M::ReadOnly, M::Plan],
        M::WorkspaceWrite => &[M::AcceptEdits, M::Ask, M::ReadOnly, M::Plan],
        M::AcceptEdits => &[M::Ask, M::ReadOnly, M::Plan],
        M::Auto => &[M::WorkspaceWrite, M::AcceptEdits, M::Ask, M::ReadOnly],
        M::FullAccess => &[
            M::Auto,
            M::WorkspaceWrite,
            M::AcceptEdits,
            M::Ask,
            M::ReadOnly,
        ],
    };
    candidates
        .iter()
        .copied()
        .find(|c| admitted.iter().any(|m| m.id == *c))
        .or_else(fallback)
        .unwrap_or(req)
}

/// Outcome of preserving or falling back a chat's access mode when switching harnesses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessAccessSwitchOutcome {
    pub resolved_mode: SessionAccessMode,
    pub changed: bool,
    pub notice: Option<String>,
}

/// Preserves `prev_mode` whenever `target_admitted` supports it (or has not reported modes yet).
/// When the target harness does not support `prev_mode`, resolves the cleanest supported fallback
/// and returns a calm notice explaining the change.
pub fn resolve_harness_switch_access_mode(
    prev_mode: SessionAccessMode,
    target_admitted: &[AccessModeCapability],
    target_harness_name: &str,
) -> HarnessAccessSwitchOutcome {
    let resolved_mode =
        if target_admitted.is_empty() || target_admitted.iter().any(|m| m.id == prev_mode) {
            prev_mode
        } else {
            resolve_harness_access_mode(target_admitted, Some(prev_mode), false)
        };
    let changed = resolved_mode != prev_mode;
    let notice = changed.then(|| {
        let next_label = target_admitted
            .iter()
            .find(|m| m.id == resolved_mode)
            .map_or_else(|| access_mode_label(resolved_mode), |m| m.label.as_str());
        let prev_label = access_mode_label(prev_mode);
        let harness = target_harness_name.trim();
        let by = if harness.is_empty() { "" } else { " by " };
        format!("Switched access to {next_label} ({prev_label} not supported{by}{harness})")
    });
    HarnessAccessSwitchOutcome {
        resolved_mode,
        changed,
        notice,
    }
}

/// Resolves a durable `binding_id` (e.g. `"pi-rpc"`, `"claude-code-sdk"`) to its matching
/// `HarnessDefinition::id` in `harnesses` so sidebar, composer, model picker, and error banners
/// always agree on which harness a chat belongs to.
pub fn resolve_harness_id_for_binding(
    harnesses: &[sage_domain::harness::HarnessDefinition],
    binding_id: &str,
) -> Option<String> {
    let bid = binding_id.trim();
    if bid.is_empty() {
        return None;
    }
    if let Some(h) = harnesses.iter().find(|h| {
        h.binding_id
            .as_deref()
            .is_some_and(|hb| crate::runtime::same_binding(hb, bid))
            || h.id == bid
    }) {
        return Some(h.id.clone());
    }
    let canonical = sage_acp_service::canonical_access_binding_key(bid);
    let curated_id = sage_acp_core::known_harness_id_for_binding(canonical)?;
    harnesses
        .iter()
        .find(|h| h.id == curated_id)
        .map(|h| h.id.clone())
}

impl WorkbenchState {
    pub(super) fn selection_from_rail_binding(
        &self,
        chat_id: &str,
        read_persisted: bool,
    ) -> Option<super::ChatComposerSelection> {
        let bid = self
            .all_chat_containers()
            .flat_map(|p| p.rail_chats.iter())
            .find(|c| c.id == chat_id)?
            .last_binding_id
            .as_deref()?;
        let hid = resolve_harness_id_for_binding(&self.harnesses, bid)?;
        let model_id =
            sage_domain::harness::ModelOption::launched(self.cached_models_for_harness(&hid), None)
                .map(|m| m.id.clone());
        let access_mode = read_persisted
            .then(|| {
                self.runtime
                    .settings()
                    .chat_draft_access(chat_id)
                    .ok()
                    .flatten()
            })
            .flatten()
            .map(|c| c.mode);
        Some(super::ChatComposerSelection {
            harness_id: Some(hid),
            model_id,
            effort: None,
            access_mode,
        })
    }

    pub fn next_attachment_id(&mut self) -> String {
        let id = self.next_attach_id;
        self.next_attach_id += 1;
        format!("att-{id}")
    }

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

    pub fn effective_access_label_for(&self, chat_key: &str, plan_mode: bool) -> String {
        let mode = self.effective_access_mode_for(chat_key, plan_mode);
        self.harness_for_chat(chat_key)
            .and_then(|h| h.access_modes.iter().find(|m| m.id == mode))
            .map(|m| m.label.clone())
            .unwrap_or_else(|| access_mode_label(mode).to_owned())
    }

    pub fn attachments_for(&self, chat_key: &str) -> &[ComposerAttachment] {
        slice_for(&self.composer_attachments, chat_key)
    }

    pub fn context_chips_for(&self, chat_key: &str) -> &[ComposerContextChip] {
        slice_for(&self.composer_context_chips, chat_key)
    }

    pub fn queued_prompts_for(&self, chat_id: &str) -> &[QueuedPrompt] {
        slice_for(&self.queued_prompts, chat_id)
    }

    fn pending_image_count(&self, chat_key: &str) -> usize {
        let atts = self
            .attachments_for(chat_key)
            .iter()
            .filter(|a| a.image_bytes.is_some())
            .count();
        let chips: usize = self
            .context_chips_for(chat_key)
            .iter()
            .map(|c| c.images.len())
            .sum();
        atts.saturating_add(chips)
    }

    fn reject_draft_toast(&mut self, msg: &str, cx: &mut Context<Self>) -> bool {
        self.push_toast(msg, true);
        cx.notify();
        false
    }

    pub fn push_attachment(
        &mut self,
        chat_key: &str,
        att: ComposerAttachment,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.composer_attachments.contains_key(chat_key)
            && self.composer_attachments.len() >= MAX_DRAFT_CHATS
        {
            return self.reject_draft_toast("Too many chats have pending attachments.", cx);
        }
        if att.image_bytes.is_some() && self.pending_image_count(chat_key) >= MAX_ATTACHMENTS {
            return self.reject_draft_toast("Image limit reached (max 8 per message).", cx);
        }
        if self.attachments_for(chat_key).len() >= MAX_ATTACHMENTS {
            return self.reject_draft_toast("Attachment limit reached (max 8 per message).", cx);
        }
        self.composer_attachments
            .entry(chat_key.to_owned())
            .or_default()
            .push(att);
        cx.notify();
        true
    }

    pub fn remove_attachment(&mut self, chat_key: &str, id: &str, cx: &mut Context<Self>) {
        if retain_nonempty(&mut self.composer_attachments, chat_key, |a| a.id != id) {
            cx.notify();
        }
    }

    pub fn push_context_chip(
        &mut self,
        chat_key: &str,
        label: String,
        payload: String,
        cx: &mut Context<Self>,
    ) -> bool {
        self.push_rich_context_chip(chat_key, label, payload, Vec::new(), Vec::new(), cx)
    }

    pub fn push_rich_context_chip(
        &mut self,
        chat_key: &str,
        label: String,
        payload: String,
        details: Vec<String>,
        mut images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.composer_context_chips.contains_key(chat_key)
            && self.composer_context_chips.len() >= MAX_DRAFT_CHATS
        {
            return self.reject_draft_toast("Too many chats have pending context chips.", cx);
        }
        images.truncate(MAX_ATTACHMENTS.saturating_sub(self.pending_image_count(chat_key)));
        if self
            .composer_context_chips
            .get(chat_key)
            .is_some_and(|l| l.len() >= MAX_CONTEXT_CHIPS)
        {
            return self.reject_draft_toast("Context chip limit reached (max 8 per message).", cx);
        }
        let id = format!("chip-{}", self.next_chip_id);
        self.next_chip_id += 1;
        self.composer_context_chips
            .entry(chat_key.to_owned())
            .or_default()
            .push(ComposerContextChip {
                id,
                label,
                payload,
                details,
                images,
                expanded: false,
            });
        cx.notify();
        true
    }

    pub fn toggle_context_chip_expanded(
        &mut self,
        chat_key: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(chip) = self
            .composer_context_chips
            .get_mut(chat_key)
            .and_then(|list| list.iter_mut().find(|c| c.id == id))
        {
            chip.expanded = !chip.expanded;
            cx.notify();
        }
    }

    pub fn remove_context_chip(&mut self, chat_key: &str, id: &str, cx: &mut Context<Self>) {
        if retain_nonempty(&mut self.composer_context_chips, chat_key, |c| c.id != id) {
            cx.notify();
        }
    }

    pub fn clear_composer_extras(&mut self, chat_key: &str, cx: &mut Context<Self>) {
        let a = self.composer_attachments.remove(chat_key).is_some();
        let c = self.composer_context_chips.remove(chat_key).is_some();
        if a || c {
            cx.notify();
        }
    }

    pub fn queue_prompt(&mut self, chat_id: &str, text: String, cx: &mut Context<Self>) -> bool {
        self.queue_prompt_with_plan(chat_id, text, false, cx)
    }

    pub fn queue_prompt_with_plan(
        &mut self,
        chat_id: &str,
        text: String,
        plan_mode: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        self.queue_prompt_with_plan_and_images(chat_id, text, plan_mode, Vec::new(), cx)
    }

    pub fn queue_prompt_with_plan_and_images(
        &mut self,
        chat_id: &str,
        text: String,
        plan_mode: bool,
        images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.queued_prompts.contains_key(chat_id)
            && self.queued_prompts.len() >= MAX_QUEUED_CHATS
        {
            return self.reject_draft_toast("Too many chats have queued messages.", cx);
        }
        if self
            .queued_prompts
            .get(chat_id)
            .is_some_and(|e| e.len() >= MAX_QUEUED_PROMPTS)
        {
            return self.reject_draft_toast("Message queue is full (max 16 per chat).", cx);
        }
        let sel = self.selection_for_chat(chat_id);
        let access_mode = self.effective_access_mode_for(chat_id, plan_mode);
        let entry = self.queued_prompts.entry(chat_id.to_owned()).or_default();
        let id = self.next_queue_id;
        self.next_queue_id += 1;
        let is_first = entry.is_empty();
        entry.push(QueuedPrompt {
            id,
            text: text.clone(),
            plan_mode,
            access_mode,
            harness_id: sel.harness_id,
            model_id: sel.model_id,
            effort: sel.effort,
            images,
            steering: false,
        });
        if is_first && !text.trim_start().starts_with('/') {
            self.try_steer_queued_entry(chat_id, id);
        }
        cx.notify();
        true
    }

    pub fn remove_queued_prompt(&mut self, chat_id: &str, queue_id: u64, cx: &mut Context<Self>) {
        if retain_nonempty(&mut self.queued_prompts, chat_id, |i| i.id != queue_id) {
            cx.notify();
        }
    }
}

fn slice_for<'a, T>(map: &'a std::collections::HashMap<String, Vec<T>>, key: &str) -> &'a [T] {
    map.get(key).map_or(&[], Vec::as_slice)
}

fn retain_nonempty<T>(
    map: &mut std::collections::HashMap<String, Vec<T>>,
    key: &str,
    keep: impl FnMut(&T) -> bool,
) -> bool {
    let Some(list) = map.get_mut(key) else {
        return false;
    };
    list.retain(keep);
    if list.is_empty() {
        map.remove(key);
    }
    true
}
