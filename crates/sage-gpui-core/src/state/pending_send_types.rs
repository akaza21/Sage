//! Value types for optimistic pending sends and draft chat creation.

use std::sync::Arc;
use std::time::Instant;

use gpui::Image;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_store::AcpChatPage;

use super::super::{ComposerAttachment, DRAFT_CHAT_KEY, NEW_THREAD_KEY};
use crate::state::selection_access::unsent_agent::UnsentAgent;

pub const MAX_PENDING_SENDS: usize = 16;

/// Preview metadata for an image attached to an optimistic in-flight user turn.
#[derive(Debug, Clone)]
pub struct PendingSendImagePreview {
    pub label: String,
    pub decoded: Option<Arc<Image>>,
}

/// Optimistic in-memory user turn populated synchronously at 0ms on Enter/Send so the
/// transcript renders the user bubble + live shimmering `Thinking…` immediately before
/// SQLite/ACP session activation completes.
#[derive(Debug, Clone)]
pub struct PendingSendTurn {
    pub prompt_text: String,
    pub display_text: String,
    pub images: Vec<PendingSendImagePreview>,
    pub started_at: Instant,
    pub created_at_ms: i64,
    pub client_intent_id: String,
    pub sending: bool,
    pub baseline_turn_count: usize,
    pub baseline_latest_turn_id: Option<String>,
}

/// Returns `true` once `page` contains a newly persisted turn beyond `pending`'s baseline,
/// ignoring earlier session-start `ProjectionChanged` updates that still have 0 new turns.
pub fn pending_turn_reconciled(pending: &PendingSendTurn, page: &AcpChatPage) -> bool {
    let turns = page.turns.as_slice();
    if turns.len() > pending.baseline_turn_count {
        return true;
    }
    let newest_id = turns.first().map(|t| t.id.as_str());
    newest_id.is_some() && newest_id != pending.baseline_latest_turn_id.as_deref()
}

pub(in crate::state) fn image_previews_from_attachments(
    attachments: &[ComposerAttachment],
) -> Vec<PendingSendImagePreview> {
    attachments
        .iter()
        .filter(|att| att.image_bytes.is_some() || att.image_preview.is_some())
        .map(|att| PendingSendImagePreview {
            label: att.label.clone(),
            decoded: att.image_preview.clone(),
        })
        .collect()
}

pub(in crate::state) struct DraftSendRequest {
    pub prompt: String,
    pub images: Vec<(sage_acp_protocol::intent::ImageMediaType, Vec<u8>)>,
    pub binding_id: String,
    pub agent: UnsentAgent,
    pub access_mode: SessionAccessMode,
    pub plan_mode: bool,
    pub target_project_id: Option<String>,
    pub auto_pin: bool,
    pub client_intent_id: String,
    pub pending_key: String,
    pub arrival: DraftArrival,
}

pub(in crate::state) enum DraftArrival {
    ActiveDraft,
    StayInSurface,
    OpenInAgent { from_chat: Option<String> },
}

impl DraftArrival {
    pub(in crate::state) fn draft_key(&self) -> &'static str {
        match self {
            Self::ActiveDraft => DRAFT_CHAT_KEY,
            Self::StayInSurface | Self::OpenInAgent { .. } => NEW_THREAD_KEY,
        }
    }
}
