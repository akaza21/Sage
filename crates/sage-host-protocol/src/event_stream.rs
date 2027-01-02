//! Additive 0.5-RTT streaming chat text delta DTO and bounded coalescing helpers.

use serde::{Deserialize, Serialize};

/// Hard per-event byte ceiling for pushed `ChatStreamDelta` text chunks (`16 KiB`).
pub const MAX_STREAM_DELTA_BYTES: usize = 16_384;

/// Streaming item payload kind carried by `ChatStreamDelta`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatStreamDeltaKind {
    AssistantText,
    ThoughtSummary,
}

/// Pushed incremental text delta for an active, visible streaming chat item.
///
/// Uses `delta_kind` (wire: `deltaKind`) to avoid colliding with `HostEvent`'s
/// internal `#[serde(tag = "kind")]` discriminator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStreamDelta {
    pub project_id: String,
    pub chat_id: String,
    pub turn_id: String,
    pub item_id: String,
    pub delta_kind: ChatStreamDeltaKind,
    pub base_revision: u64,
    pub item_revision: u64,
    pub projection_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_byte_len: Option<u32>,
    pub delta_text: String,
}

impl ChatStreamDelta {
    /// Merges a contiguous successor delta for the same item in-place when both stay
    /// within `MAX_STREAM_DELTA_BYTES`. Returns `false` (leaving `self` untouched) on
    /// any identity, revision, byte-length, or cap mismatch.
    pub fn try_merge(&mut self, next: &Self) -> bool {
        if self.project_id != next.project_id
            || self.chat_id != next.chat_id
            || self.turn_id != next.turn_id
            || self.item_id != next.item_id
            || self.delta_kind != next.delta_kind
            || self.item_revision != next.base_revision
            || next.projection_revision < self.projection_revision
        {
            return false;
        }
        if let (Some(base_len), Some(next_base_len)) = (self.base_byte_len, next.base_byte_len) {
            let expected = (base_len as usize).saturating_add(self.delta_text.len());
            if expected != next_base_len as usize {
                return false;
            }
        }
        if self.delta_text.len().saturating_add(next.delta_text.len()) > MAX_STREAM_DELTA_BYTES {
            return false;
        }
        self.delta_text.push_str(&next.delta_text);
        self.item_revision = next.item_revision;
        self.projection_revision = next.projection_revision;
        true
    }
}
