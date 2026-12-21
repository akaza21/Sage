use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::{Hash as _, Hasher as _};

use sage_acp_protocol::contract::{SafeText, SageItemId};
use sage_acp_store::{ItemContent, ItemProjection, ProjectionDeltaV1, TurnProjection};

const MAX_TURN_ITEMS: usize = 256;
const MAX_APPEND_TEXT_BYTES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaMismatch {
    OwnerMismatch,
    TurnNotFound,
    AppendTargetMissing,
    RevisionRegression,
    FieldMismatch,
    OffsetMismatch,
    AppendTooLarge,
    InvalidText,
    ItemLimitExceeded,
}

impl fmt::Display for DeltaMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OwnerMismatch => "delta owner does not match chat page",
            Self::TurnNotFound => "delta turn not found in chat page",
            Self::AppendTargetMissing => "delta append target item not found",
            Self::RevisionRegression => "delta revision regressed",
            Self::FieldMismatch => "delta append field does not match item content",
            Self::OffsetMismatch => "delta append offset does not match current text",
            Self::AppendTooLarge => "delta append exceeds 256 KiB limit",
            Self::InvalidText => "delta append produced invalid text",
            Self::ItemLimitExceeded => "delta exceeds bounded turn item limit",
        })
    }
}

impl std::error::Error for DeltaMismatch {}

pub(super) fn turn_items_signature(turn: &TurnProjection) -> u64 {
    let mut h = DefaultHasher::new();
    std::mem::discriminant(&turn.state).hash(&mut h);
    turn.items.as_slice().len().hash(&mut h);
    turn.activities.as_slice().len().hash(&mut h);
    turn.session_activities.len().hash(&mut h);
    turn.browser_operations.as_slice().len().hash(&mut h);
    turn.browser_operations_collapsed.hash(&mut h);
    for item in turn.items.as_slice() {
        item.id.as_str().hash(&mut h);
        item.ordinal.hash(&mut h);
        item.revision.get().hash(&mut h);
        item.updated_at.hash(&mut h);
        std::mem::discriminant(&item.lifecycle).hash(&mut h);
        item.tool_state
            .map(|s| std::mem::discriminant(&s))
            .hash(&mut h);
        std::mem::discriminant(&item.content).hash(&mut h);
        match &item.content {
            ItemContent::Text { text, .. } | ItemContent::UserPrompt { text } => {
                text.as_str().len().hash(&mut h)
            }
            ItemContent::ThoughtSummary {
                summary,
                duration_ms,
                estimated_tokens,
            } => {
                summary.as_str().len().hash(&mut h);
                duration_ms.hash(&mut h);
                estimated_tokens.hash(&mut h);
            }
            ItemContent::Plan { entries, markdown } => {
                entries.as_slice().len().hash(&mut h);
                markdown.as_ref().map(|m| m.as_str().len()).hash(&mut h);
            }
            _ => {}
        }
    }
    h.finish()
}

pub(super) fn apply_delta_items(
    existing_items: &[ItemProjection],
    delta: &ProjectionDeltaV1,
) -> Result<Vec<ItemProjection>, DeltaMismatch> {
    let mut next_items = existing_items.to_vec();
    let mut index_by_id: HashMap<SageItemId, usize> = next_items
        .iter()
        .enumerate()
        .map(|(idx, item)| (item.id.clone(), idx))
        .collect();
    let mut needs_sort = false;

    for incoming in &delta.items {
        if let Some(&idx) = index_by_id.get(&incoming.id) {
            let existing = &next_items[idx];
            if incoming.revision < existing.revision {
                return Err(DeltaMismatch::RevisionRegression);
            }
            if existing.ordinal != incoming.ordinal {
                needs_sort = true;
            }
            next_items[idx] = incoming.clone();
        } else {
            if next_items.len() >= MAX_TURN_ITEMS {
                return Err(DeltaMismatch::ItemLimitExceeded);
            }
            if let Some(prev) = next_items.last()
                && (prev.ordinal, prev.id.as_str()) > (incoming.ordinal, incoming.id.as_str())
            {
                needs_sort = true;
            }
            index_by_id.insert(incoming.id.clone(), next_items.len());
            next_items.push(incoming.clone());
        }
    }

    for append in &delta.item_appends {
        let Some(&idx) = index_by_id.get(&append.item_id) else {
            return Err(DeltaMismatch::AppendTargetMissing);
        };
        let existing = &mut next_items[idx];
        if append.revision < existing.revision {
            return Err(DeltaMismatch::RevisionRegression);
        }
        if append.revision == existing.revision {
            continue;
        }
        let target_text = match (append.field, &mut existing.content) {
            ("text", ItemContent::Text { text, .. }) => text,
            ("summary", ItemContent::ThoughtSummary { summary, .. }) => summary,
            _ => return Err(DeltaMismatch::FieldMismatch),
        };
        let current = target_text.as_str();
        if current.encode_utf16().count() != append.offset {
            return Err(DeltaMismatch::OffsetMismatch);
        }
        if current.len().saturating_add(append.append_text.len()) > MAX_APPEND_TEXT_BYTES {
            return Err(DeltaMismatch::AppendTooLarge);
        }
        let mut combined = String::with_capacity(current.len() + append.append_text.len());
        combined.push_str(current);
        combined.push_str(&append.append_text);
        *target_text =
            SafeText::new(append.field, combined).map_err(|_| DeltaMismatch::InvalidText)?;
        existing.revision = append.revision;
        existing.updated_at = append.updated_at;
    }

    if needs_sort {
        next_items.sort_by(|a, b| {
            a.ordinal
                .cmp(&b.ordinal)
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
    }
    Ok(next_items)
}
