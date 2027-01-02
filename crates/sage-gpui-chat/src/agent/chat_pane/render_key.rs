//! Scoped state signatures for `ChatPane` and `Transcript` render isolation (`#1422`).
//!
//! Pure leaf module (no `ChatPane` import) to avoid introducing module cycles while ensuring
//! peer split-pane streaming, attachments, 1s draft-save notifications, unrelated
//! `WorkbenchState` ticks, and approval-input typing never spuriously re-render an unrelated
//! `ChatPane` or settled `Transcript`.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use super::approval::shown_request;
use super::find_cache::FindMatch;
use crate::agent::{ChatSlot, resolve_slot_chat_id};
use sage_gpui_core::state::{DRAFT_CHAT_KEY, WorkbenchState};
use sage_gpui_core::theme::{
    active_conversation_width, active_ui_density, active_ui_font_size, active_ui_zoom_pct,
};

/// Computes a scoped fingerprint of `WorkbenchState` fields that affect `ChatPane` for `slot`.
/// Returns `None` when the pane is off-screen or covered by an overlay.
pub(crate) fn chat_pane_state_sig(
    state: &WorkbenchState,
    slot: ChatSlot,
    show_find: bool,
) -> Option<u64> {
    if !slot.is_on_screen(state) || state.is_covered() {
        return None;
    }
    let mut h = DefaultHasher::new();
    (state.window_mode as u8).hash(&mut h);
    state.active_host_id().hash(&mut h);
    state.sidebar_collapsed.hash(&mut h);
    state.agent_sidebar_width.to_bits().hash(&mut h);
    state.right_pane_open.hash(&mut h);
    state.right_pane_expanded.hash(&mut h);
    state.agent_right_pane_width.map(f32::to_bits).hash(&mut h);
    state.split_chats.is_some().hash(&mut h);
    state.has_pending_visible_chat_loads().hash(&mut h);

    if slot == ChatSlot::RightSubagent {
        hash_theme_and_prefs(state, &mut h);
        state.right_pane_subagents.tabs.len().hash(&mut h);
        if let sage_gpui_core::state::RightPaneLens::Subagent(active_id) = state.right_pane_lens {
            active_id.hash(&mut h);
            if let Some(active) = state.right_pane_subagents.get(active_id) {
                hash_subagent_view(active, &mut h);
            }
        }
        return Some(h.finish());
    }

    let chat_id = resolve_slot_chat_id(state, slot);
    let chat_key = chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY);
    chat_id.hash(&mut h);
    show_find.hash(&mut h);
    hash_theme_and_prefs(state, &mut h);
    hash_chat_transcript_state(state, chat_id.as_deref(), chat_key, &mut h);

    if let Some(project) = state.active_project.as_ref() {
        project.id.hash(&mut h);
        project.name.hash(&mut h);
    }
    state.is_active_project_private().hash(&mut h);
    state.bootstrap_loaded.hash(&mut h);
    state.bootstrap_error.hash(&mut h);
    if let Some(cid) = chat_id.as_deref() {
        state.shown_chat_title(cid).hash(&mut h);
        state.is_request_pinned(cid).hash(&mut h);
        state.pinned_request(cid).hash(&mut h);
        let sub_stack = state.subagent_stack_for_chat(cid);
        sub_stack.len().hash(&mut h);
        if let Some(top) = sub_stack.last() {
            hash_subagent_view(top, &mut h);
        }
    }
    if let Some(back) = state.return_thread.as_ref()
        && chat_id.as_deref() == Some(back.target_chat_id.as_str())
    {
        back.chat_id.hash(&mut h);
        back.title.hash(&mut h);
    }
    if let Some(req) = shown_request(state, chat_key) {
        req.id.as_str().hash(&mut h);
        req.revision.get().hash(&mut h);
    }
    Some(h.finish())
}

fn hash_subagent_view(view: &sage_gpui_core::state::SubagentTranscriptView, h: &mut DefaultHasher) {
    view.child_thread_id.hash(h);
    view.role_label.hash(h);
    view.loading.hash(h);
    view.error.hash(h);
    view.snapshot_rev.hash(h);
    view.sagerun_visible_turns.hash(h);
    view.sagerun_page
        .as_ref()
        .map(|p| Arc::as_ptr(p) as usize)
        .hash(h);
}

/// Plain-data snapshot of pane-local fields that affect `Transcript::render`.
pub(super) struct TranscriptLocalSig<'a> {
    pub earlier_revision: u64,
    pub newest_unloaded: bool,
    pub older_running: bool,
    pub older_has_error: bool,
    pub newer_running: bool,
    pub newer_has_error: bool,
    pub rewind_menu_turn_id: Option<&'a str>,
    pub measured_width_bits: Option<u32>,
    pub transcript_local_rev: u64,
    pub parent_exists_rev: u64,
    pub images_rev: u64,
    pub artifact_card_rev: u64,
    pub thought_overrides: &'a HashMap<String, bool>,
    pub shell_overrides: &'a HashMap<String, bool>,
    pub diff_overrides: &'a HashMap<String, bool>,
    pub tool_group_overrides: &'a HashMap<String, bool>,
    pub expanded_prompts: &'a HashSet<String>,
    pub expanded_turns: &'a HashSet<String>,
    pub collapsed_image_strips: &'a HashSet<String>,
    pub show_find: bool,
    pub find_current: Option<FindMatch>,
    pub find_query: Option<String>,
    pub has_active_selection: bool,
    pub has_pending_mark: bool,
    pub has_selection_composer: bool,
    pub touched_turns_len: usize,
}

/// Computes a scoped fingerprint of every `WorkbenchState` + pane-local field that affects
/// `Transcript::render`, excluding composer/approval/header-only transients.
pub(super) fn transcript_state_sig(
    local: &TranscriptLocalSig<'_>,
    state: &WorkbenchState,
    chat_id: Option<&str>,
) -> u64 {
    let chat_key = chat_id.unwrap_or(DRAFT_CHAT_KEY);
    let mut h = DefaultHasher::new();
    chat_id.hash(&mut h);
    hash_theme_and_prefs(state, &mut h);
    hash_chat_transcript_state(state, chat_id, chat_key, &mut h);

    local.earlier_revision.hash(&mut h);
    local.newest_unloaded.hash(&mut h);
    local.older_running.hash(&mut h);
    local.older_has_error.hash(&mut h);
    local.newer_running.hash(&mut h);
    local.newer_has_error.hash(&mut h);
    local.rewind_menu_turn_id.hash(&mut h);
    local.measured_width_bits.hash(&mut h);
    local.transcript_local_rev.hash(&mut h);
    local.parent_exists_rev.hash(&mut h);
    local.images_rev.hash(&mut h);
    local.artifact_card_rev.hash(&mut h);

    hash_bool_map(local.thought_overrides, &mut h);
    hash_bool_map(local.shell_overrides, &mut h);
    hash_bool_map(local.diff_overrides, &mut h);
    hash_bool_map(local.tool_group_overrides, &mut h);
    hash_str_set(local.expanded_prompts, &mut h);
    hash_str_set(local.expanded_turns, &mut h);
    hash_str_set(local.collapsed_image_strips, &mut h);

    local.show_find.hash(&mut h);
    if local.show_find {
        local.find_current.hash(&mut h);
        local.find_query.hash(&mut h);
    }
    local.has_active_selection.hash(&mut h);
    local.has_pending_mark.hash(&mut h);
    local.has_selection_composer.hash(&mut h);
    local.touched_turns_len.hash(&mut h);
    h.finish()
}

fn hash_theme_and_prefs(state: &WorkbenchState, h: &mut DefaultHasher) {
    let palette = state.palette();
    palette.is_dark.hash(h);
    palette.accent.h.to_bits().hash(h);
    let d = state.transcript_display;
    std::mem::discriminant(&d.tool_turn_display).hash(h);
    d.hide_thinking_blocks.hash(h);
    d.auto_expand_reasoning.hash(h);
    d.collapse_completed_tool_turns.hash(h);
    d.show_chat_outline.hash(h);
    active_ui_font_size().hash(h);
    active_ui_zoom_pct().hash(h);
    (active_ui_density() as u8).hash(h);
    f32::from(active_conversation_width()).to_bits().hash(h);
}

fn hash_chat_transcript_state(
    state: &WorkbenchState,
    chat_id: Option<&str>,
    chat_key: &str,
    h: &mut DefaultHasher,
) {
    if let Some(chat) = chat_id.and_then(|id| state.chat_pages.get(id)) {
        (Arc::as_ptr(&chat.page) as usize).hash(h);
        (Arc::as_ptr(&chat.view) as usize).hash(h);
        chat.page.projection_revision.get().hash(h);
    } else {
        0usize.hash(h);
    }
    state.chat_load_errors.get(chat_key).hash(h);
    if let Some(pending) = state.pending_send_turns.get(chat_key) {
        pending.client_intent_id.hash(h);
        pending.prompt_text.len().hash(h);
        pending.images.len().hash(h);
    }
    state.fork_rewind_in_flight.contains(chat_key).hash(h);
    (state.effective_access_mode_for(chat_key, false) as u8).hash(h);
    state.harnesses.len().hash(h);
    if let Some(harness) = state.harness_for_chat(chat_key) {
        harness.id.hash(h);
        harness.install_state.hash(h);
        state.harness_signed_in_at.get(&harness.id).hash(h);
    }
    state.harness_signed_in_at.len().hash(h);
    for chip in state.context_chips_for(chat_key) {
        chip.id.hash(h);
        chip.label.hash(h);
    }
    let artifact_affects_chat = match &state.last_changed_artifact {
        None => true,
        Some((_, changed_chat, _)) => chat_id == Some(changed_chat.as_str()),
    };
    if artifact_affects_chat {
        state.artifacts_revision.hash(h);
    }
    state.html_thumb_cache.stats().hash(h);
    if let Some(jump) = state.pending_scroll_to_turn.as_ref()
        && chat_id == Some(jump.chat_id.as_str())
    {
        jump.turn_id.hash(h);
    }
    if let Some(cid) = chat_id {
        let row = state.thread_of_chat(cid);
        let thread_id = row.map_or(cid, |r| r.thread.thread_id.as_str());
        state.done_chat_ids.contains(thread_id).hash(h);
        state
            .chat_status(cid)
            .map(|status| std::mem::discriminant(&status))
            .hash(h);
        if let Some(row) = row {
            row.thread.thread_id.hash(h);
            row.chat_ids.len().hash(h);
        }
    }
}

fn hash_bool_map(map: &HashMap<String, bool>, h: &mut DefaultHasher) {
    map.len().hash(h);
    let mut acc = 0u64;
    for (k, v) in map {
        let mut kh = DefaultHasher::new();
        k.hash(&mut kh);
        v.hash(&mut kh);
        acc ^= kh.finish();
    }
    acc.hash(h);
}

fn hash_str_set(set: &HashSet<String>, h: &mut DefaultHasher) {
    set.len().hash(h);
    let mut acc = 0u64;
    for k in set {
        let mut kh = DefaultHasher::new();
        k.hash(&mut kh);
        acc ^= kh.finish();
    }
    acc.hash(h);
}
