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
///
/// When `requested` is `None`, selects the harness's native fallback default.
/// When `requested` is `Some(mode)` (or `plan_mode` is enabled), never silently
/// widens a restrictive choice into a broader mode such as `Auto` or `FullAccess`.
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
    if admitted.is_empty() {
        return wanted.unwrap_or(M::ReadOnly);
    }
    let Some(req) = wanted else {
        return fallback().unwrap_or(M::ReadOnly);
    };
    if admitted.iter().any(|m| m.id == req) {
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

impl WorkbenchState {
    pub fn effective_access_mode(&self, plan_mode: bool) -> SessionAccessMode {
        let admitted = self
            .selected_harness()
            .map(|h| h.access_modes.as_slice())
            .unwrap_or(&[]);
        resolve_harness_access_mode(admitted, self.selected_access_mode, plan_mode)
    }

    pub fn effective_access_label(&self) -> String {
        let mode = self.effective_access_mode(false);
        self.selected_harness()
            .and_then(|h| h.access_modes.iter().find(|m| m.id == mode))
            .map(|m| m.label.clone())
            .unwrap_or_else(|| access_mode_label(mode).to_owned())
    }
    pub fn attachments_for(&self, chat_key: &str) -> &[ComposerAttachment] {
        self.composer_attachments
            .get(chat_key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn context_chips_for(&self, chat_key: &str) -> &[ComposerContextChip] {
        self.composer_context_chips
            .get(chat_key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn queued_prompts_for(&self, chat_id: &str) -> &[QueuedPrompt] {
        self.queued_prompts
            .get(chat_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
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
            self.push_toast("Too many chats have pending attachments.", true);
            cx.notify();
            return false;
        }
        let list = self
            .composer_attachments
            .entry(chat_key.to_owned())
            .or_default();
        if list.len() >= MAX_ATTACHMENTS {
            self.push_toast("Attachment limit reached (max 8 per message).", true);
            cx.notify();
            return false;
        }
        list.push(att);
        cx.notify();
        true
    }

    pub fn remove_attachment(&mut self, chat_key: &str, id: &str, cx: &mut Context<Self>) {
        if let Some(list) = self.composer_attachments.get_mut(chat_key) {
            list.retain(|a| a.id != id);
            if list.is_empty() {
                self.composer_attachments.remove(chat_key);
            }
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
        if !self.composer_context_chips.contains_key(chat_key)
            && self.composer_context_chips.len() >= MAX_DRAFT_CHATS
        {
            self.push_toast("Too many chats have pending context chips.", true);
            cx.notify();
            return false;
        }
        let list = self
            .composer_context_chips
            .entry(chat_key.to_owned())
            .or_default();
        if list.len() >= MAX_CONTEXT_CHIPS {
            self.push_toast("Context chip limit reached (max 8 per message).", true);
            cx.notify();
            return false;
        }
        let id = format!("chip-{}", self.next_chip_id);
        self.next_chip_id += 1;
        list.push(ComposerContextChip { id, label, payload });
        cx.notify();
        true
    }

    pub fn remove_context_chip(&mut self, chat_key: &str, id: &str, cx: &mut Context<Self>) {
        if let Some(list) = self.composer_context_chips.get_mut(chat_key) {
            list.retain(|c| c.id != id);
            if list.is_empty() {
                self.composer_context_chips.remove(chat_key);
            }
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
        if !self.queued_prompts.contains_key(chat_id)
            && self.queued_prompts.len() >= MAX_QUEUED_CHATS
        {
            self.push_toast("Too many chats have queued messages.", true);
            cx.notify();
            return false;
        }
        let entry = self.queued_prompts.entry(chat_id.to_owned()).or_default();
        if entry.len() >= MAX_QUEUED_PROMPTS {
            self.push_toast("Message queue is full (max 16 per chat).", true);
            cx.notify();
            return false;
        }
        let id = self.next_queue_id;
        self.next_queue_id += 1;
        entry.push(QueuedPrompt { id, text });
        cx.notify();
        true
    }

    pub fn remove_queued_prompt(&mut self, chat_id: &str, queue_id: u64, cx: &mut Context<Self>) {
        if let Some(list) = self.queued_prompts.get_mut(chat_id) {
            list.retain(|item| item.id != queue_id);
            if list.is_empty() {
                self.queued_prompts.remove(chat_id);
            }
            cx.notify();
        }
    }
}
