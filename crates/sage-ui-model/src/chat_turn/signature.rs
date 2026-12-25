use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

use sage_acp_store::{ItemContent, TurnProjection};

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
