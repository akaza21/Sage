//! Direct 0.5-RTT application of pushed `ChatStreamDelta` events to `LoadedChat`
//! with strict precondition validation and fail-closed `LoadChatPage` fallback.

use std::sync::Arc;

use gpui::Context;
use sage_acp_protocol::contract::{EntityRevision, ProjectionRevision, SafeText};
use sage_acp_store::{AcpChatPage, ItemContent, TextRole};
use sage_host_protocol::event::{ChatStreamDelta, ChatStreamDeltaKind, MAX_STREAM_DELTA_BYTES};
use sage_host_protocol::id::HostId;

use crate::state::WorkbenchState;

const MAX_ITEM_TEXT_BYTES: usize = 262_144;

impl WorkbenchState {
    /// Applies a pushed streaming text delta directly to the mounted `LoadedChat`
    /// when all strict identity, revision, lifecycle, and byte-length checks pass.
    ///
    /// - Hidden chats or inactive hosts are ignored harmlessly (no RPCs, no redraw).
    /// - Any mismatch on a visible active-host chat fails closed into an authoritative
    ///   `LoadChatPage` reload.
    pub(super) fn apply_chat_stream_delta(
        &mut self,
        host_id: HostId,
        delta: ChatStreamDelta,
        cx: &mut Context<Self>,
    ) {
        if host_id != self.active_host_id() {
            return;
        }
        let active_matches = self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == delta.project_id);
        if !active_matches
            || !self
                .visible_chat_ids()
                .iter()
                .any(|id| id == &delta.chat_id)
        {
            return;
        }
        if self.try_apply_chat_stream_delta(&delta) {
            self.async_refresh
                .stream_delta_applied_rev
                .insert(delta.chat_id, delta.projection_revision);
            self.projection_revision = self.projection_revision.wrapping_add(1);
            cx.notify();
            return;
        }
        self.async_refresh
            .stream_delta_applied_rev
            .remove(&delta.chat_id);
        self.schedule_visible_chat_reload(delta.project_id, delta.chat_id, cx);
    }

    /// Handles `ProjectionChanged { text_delta_only: true }` for the active host.
    ///
    /// Skips the redundant `LoadChatPage` RPC when `LoadedChat` already reached
    /// `projection_revision` and no authoritative read/send is pending; otherwise
    /// falls back to the normal authoritative reload path.
    pub(super) fn apply_text_delta_projection_changed(
        &mut self,
        project_id: String,
        chat_id: String,
        projection_revision: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        self.async_refresh.threads.chat_changed(&chat_id);
        let active_matches = self
            .active_project
            .as_ref()
            .is_some_and(|p| p.id == project_id);
        if active_matches && self.visible_chat_ids().iter().any(|id| id == &chat_id) {
            if !self.can_skip_reload_for_text_delta(&chat_id, projection_revision) {
                self.async_refresh.stream_delta_applied_rev.remove(&chat_id);
                self.schedule_visible_chat_reload(project_id.clone(), chat_id.clone(), cx);
                self.ensure_delegated_subthreads_loaded(&project_id, &chat_id, cx);
                self.refresh_open_subagent_frames_for_projection(&project_id, &chat_id, cx);
            }
        } else {
            self.settle_background_send(&project_id, &chat_id, cx);
            self.refresh_open_subagent_frames_for_projection(&project_id, &chat_id, cx);
        }
        self.schedule_rail_refresh(cx);
    }

    fn can_skip_reload_for_text_delta(
        &self,
        chat_id: &str,
        projection_revision: Option<u64>,
    ) -> bool {
        let Some(target_rev) = projection_revision else {
            return false;
        };
        if self.async_refresh.remote_page_reads.contains_key(chat_id)
            || self
                .async_refresh
                .pending_chat_page_reloads
                .contains_key(chat_id)
            || self.pending_send_turns.contains_key(chat_id)
        {
            return false;
        }
        let delta_applied = self
            .async_refresh
            .stream_delta_applied_rev
            .get(chat_id)
            .is_some_and(|&applied| applied >= target_rev);
        let page_at_rev = self
            .chat_pages
            .get(chat_id)
            .is_some_and(|entry| entry.page.projection_revision.get() >= target_rev);
        delta_applied && page_at_rev
    }

    fn try_apply_chat_stream_delta(&mut self, delta: &ChatStreamDelta) -> bool {
        if delta.delta_text.is_empty()
            || delta.delta_text.len() > MAX_STREAM_DELTA_BYTES
            || delta.item_revision <= delta.base_revision
        {
            return false;
        }
        let Ok(next_item_rev) = EntityRevision::new(delta.item_revision) else {
            return false;
        };
        let Ok(next_proj_rev) = ProjectionRevision::new(delta.projection_revision) else {
            return false;
        };
        let Some(entry) = self.chat_pages.get_mut(&delta.chat_id) else {
            return false;
        };
        if entry.page.project_id.as_str() != delta.project_id.as_str()
            || entry.page.chat_id.as_str() != delta.chat_id.as_str()
            || delta.projection_revision < entry.page.projection_revision.get()
        {
            return false;
        }
        let Some((turn_idx, item_idx, next_text)) = validate_delta_target(&entry.page, delta)
        else {
            return false;
        };
        let page = Arc::make_mut(&mut entry.page);
        let item = &mut page.turns.as_mut_slice()[turn_idx].items.as_mut_slice()[item_idx];
        match (&mut item.content, delta.delta_kind) {
            (ItemContent::Text { text, .. }, ChatStreamDeltaKind::AssistantText) => {
                *text = next_text;
            }
            (ItemContent::ThoughtSummary { summary, .. }, ChatStreamDeltaKind::ThoughtSummary) => {
                *summary = next_text;
            }
            _ => return false,
        }
        item.revision = next_item_rev;
        page.projection_revision = next_proj_rev;
        entry.view = entry.cache.apply_page_shared(&entry.page);
        true
    }
}

fn validate_delta_target(
    page: &AcpChatPage,
    delta: &ChatStreamDelta,
) -> Option<(usize, usize, SafeText<MAX_ITEM_TEXT_BYTES>)> {
    let (turn_idx, turn) = page
        .turns
        .as_slice()
        .iter()
        .enumerate()
        .find(|(_, turn)| turn.id.as_str() == delta.turn_id.as_str())?;
    if turn.state.is_terminal() {
        return None;
    }
    let (item_idx, item) = turn
        .items
        .as_slice()
        .iter()
        .enumerate()
        .find(|(_, item)| item.id.as_str() == delta.item_id.as_str())?;
    if item.lifecycle.is_terminal() || item.revision.get() != delta.base_revision {
        return None;
    }
    let current_text = match (&item.content, delta.delta_kind) {
        (
            ItemContent::Text {
                role: TextRole::Assistant,
                text,
                ..
            },
            ChatStreamDeltaKind::AssistantText,
        ) => text.as_str(),
        (ItemContent::ThoughtSummary { summary, .. }, ChatStreamDeltaKind::ThoughtSummary) => {
            summary.as_str()
        }
        _ => return None,
    };
    if let Some(expected_len) = delta.base_byte_len
        && current_text.len() != expected_len as usize
    {
        return None;
    }
    let next_len = current_text.len().checked_add(delta.delta_text.len())?;
    if next_len > MAX_ITEM_TEXT_BYTES {
        return None;
    }
    let mut combined = String::with_capacity(next_len);
    combined.push_str(current_text);
    combined.push_str(&delta.delta_text);
    let safe = SafeText::<MAX_ITEM_TEXT_BYTES>::new("text", combined).ok()?;
    Some((turn_idx, item_idx, safe))
}
