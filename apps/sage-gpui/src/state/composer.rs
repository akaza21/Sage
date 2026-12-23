//! Per-chat composer drafts (attachments, context chips), bounded queued prompt
//! storage, and canonical access-mode helpers.

use gpui::Context;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_acp_protocol::contract::SageAgentSessionId;
use sage_domain::harness::HarnessDefinition;

use super::{
    ComposerAttachment, ComposerContextChip, MAX_QUEUED_CHATS, MAX_QUEUED_PROMPTS, QueuedPrompt,
    WorkbenchState,
};

pub const MAX_ATTACHMENTS: usize = 8;
pub const MAX_DRAFT_CHATS: usize = 16;
const MAX_PER_CHAT_DRAFTS: usize = 64;
pub const DRAFT_CHAT_KEY: &str = "__draft__";
pub const NEW_THREAD_KEY: &str = "__new_thread__";

pub fn is_unsent_key(chat_key: &str) -> bool {
    matches!(chat_key, DRAFT_CHAT_KEY | NEW_THREAD_KEY)
}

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

fn harness_access_label(harness: Option<&HarnessDefinition>, mode: SessionAccessMode) -> String {
    harness
        .and_then(|h| h.access_modes.iter().find(|m| m.id == mode))
        .map(|m| m.label.clone())
        .unwrap_or_else(|| access_mode_label(mode).to_owned())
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

/// Preserves `prev_mode` whenever `target` supports it (or has not reported modes yet), except
/// that Codex reviews its own actions in Auto, so that mode is only ever chosen for Codex itself.
/// When the target harness does not support `prev_mode`, resolves the cleanest supported fallback
/// and returns a calm notice explaining the change.
pub fn resolve_harness_switch_access_mode(
    prev_mode: SessionAccessMode,
    target: Option<&HarnessDefinition>,
) -> HarnessAccessSwitchOutcome {
    let admitted = target.map_or(&[][..], |harness| &harness.access_modes);
    let chosen_per_harness = prev_mode == SessionAccessMode::Auto
        && target.is_some_and(|harness| harness.binding_id.as_deref() == Some("codex-app-server"));
    let wanted = if chosen_per_harness {
        SessionAccessMode::WorkspaceWrite
    } else {
        prev_mode
    };
    let resolved_mode = resolve_harness_access_mode(admitted, Some(wanted), false);
    let changed = resolved_mode != prev_mode;
    let notice = changed.then(|| {
        let next_label = admitted
            .iter()
            .find(|m| m.id == resolved_mode)
            .map_or_else(|| access_mode_label(resolved_mode), |m| m.label.as_str());
        let prev_label = access_mode_label(prev_mode);
        let harness = target.map_or("", |harness| harness.name.trim());
        if admitted.iter().any(|mode| mode.id == prev_mode) {
            return format!(
                "Switched access to {next_label} (choose {prev_label} again for {harness})"
            );
        }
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
        let (project_id, chat) = self
            .all_chat_containers()
            .flat_map(|p| p.rail_chats.iter().map(|c| (p.id.as_str(), c)))
            .find(|(_, c)| c.id == chat_id)?;
        let bid = chat.last_binding_id.as_deref()?;
        let hid = resolve_harness_id_for_binding(&self.harnesses, bid)?;
        let session = if read_persisted {
            sage_acp_store::current_or_last_session(self.runtime.database(), project_id, chat_id)
        } else {
            Ok(None)
        };
        let access_mode = read_persisted
            .then(|| {
                self.persisted_access_mode_for(session.as_ref().map(Option::as_ref), bid, chat_id)
            })
            .flatten();
        let session = session.ok().flatten();
        let config = session
            .as_ref()
            .and_then(|session| SageAgentSessionId::parse(&session.session_id).ok())
            .and_then(|session| {
                sage_acp_store::restored_session_config(self.runtime.database(), &session)
                    .ok()
                    .flatten()
            });
        let (model_id, effort) = self.model_and_effort(
            Some(&hid),
            config.as_ref(),
            session.and_then(|session| session.model_id),
        );
        Some(super::ChatComposerSelection {
            harness_id: Some(hid),
            model_id,
            effort,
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

    pub(super) fn turn_access_mode_for(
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

    pub fn attachments_for(&self, chat_key: &str) -> &[ComposerAttachment] {
        slice_for(&self.composer_attachments, chat_key)
    }

    pub fn context_chips_for(&self, chat_key: &str) -> &[ComposerContextChip] {
        slice_for(&self.composer_context_chips, chat_key)
    }

    pub fn queued_prompts_for(&self, chat_id: &str) -> &[QueuedPrompt] {
        slice_for(&self.queued_prompts, chat_id)
    }

    pub(super) fn pending_image_count(&self, chat_key: &str) -> usize {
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

    pub(super) fn reject_draft_toast(&mut self, msg: &str, cx: &mut Context<Self>) -> bool {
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

    pub fn set_composer_draft(&mut self, chat_key: &str, text: String, cx: &mut Context<Self>) {
        self.save_unsent_work_soon(cx);
        if text.is_empty() {
            self.composer_drafts.remove(chat_key);
            return;
        }
        if self.composer_drafts.len() >= MAX_PER_CHAT_DRAFTS
            && !self.composer_drafts.contains_key(chat_key)
        {
            let visible = self.visible_chat_ids();
            let evict = self
                .composer_drafts
                .keys()
                .find(|key| *key != NEW_THREAD_KEY && !visible.contains(key))
                .or_else(|| self.composer_drafts.keys().next())
                .cloned();
            if let Some(evict) = evict {
                self.composer_drafts.remove(&evict);
            }
        }
        self.composer_drafts.insert(chat_key.to_owned(), text);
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
        let queued = self.queued_prompt(chat_id, text, plan_mode, images);
        let id = queued.id;
        let steers = !queued.text.trim_start().starts_with('/');
        let entry = self.queued_prompts.entry(chat_id.to_owned()).or_default();
        let is_first = entry.iter().all(|queued| queued.held);
        entry.push(queued);
        if is_first && steers {
            self.try_steer_queued_entry(chat_id, id);
        }
        cx.notify();
        true
    }

    pub(super) fn queued_prompt(
        &mut self,
        chat_id: &str,
        text: String,
        plan_mode: bool,
        images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
    ) -> QueuedPrompt {
        self.seed_chat_selection_from_page(chat_id);
        let sel = self.selection_for_chat(chat_id);
        let id = self.next_queue_id;
        self.next_queue_id += 1;
        QueuedPrompt {
            id,
            text,
            plan_mode,
            access_mode: self.turn_access_mode_for(chat_id, plan_mode),
            harness_id: sel.harness_id,
            model_id: sel.model_id,
            effort: sel.effort,
            images,
            steering: false,
            held: false,
        }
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

pub(super) fn retain_nonempty<T>(
    map: &mut std::collections::HashMap<String, Vec<T>>,
    key: &str,
    keep: impl FnMut(&mut T) -> bool,
) -> bool {
    let Some(list) = map.get_mut(key) else {
        return false;
    };
    list.retain_mut(keep);
    if list.is_empty() {
        map.remove(key);
    }
    true
}
