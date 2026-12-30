use sage_acp_protocol::contract::BoundedVec;
use sage_core::limits::ATTACHED_CONTEXT_LIMIT;

use super::{StoreError, rows::Rows};

#[derive(Debug, Default, PartialEq)]
pub struct PromptMetadata {
    pub attached_context: Vec<serde_json::Value>,
    pub session_action: Option<serde_json::Value>,
    pub command: Option<serde_json::Value>,
}

pub fn load_prompt_metadata(
    connection: &rusqlite::Connection,
    turn_id: &str,
) -> Result<PromptMetadata, StoreError> {
    let payload: Option<String> = connection.maybe(
        concat!(
            "SELECT CASE WHEN payload_bytes<=262144 THEN payload_json ELSE NULL END FROM items i
                 WHERE i.turn_id=?1 AND i.ordinal=0 AND i.kind='text' AND ",
            crate::prompted_turn!("i.session_id", "i.turn_id"),
            " LIMIT 1"
        ),
        [turn_id],
    )?;
    let Some(payload) = payload else {
        return Ok(PromptMetadata::default());
    };
    parse_prompt_metadata(&payload)
}

pub(super) fn parse_prompt_metadata(payload: &str) -> Result<PromptMetadata, StoreError> {
    let value: serde_json::Value =
        serde_json::from_str(payload).map_err(|_| StoreError::Corrupt("prompt context"))?;
    let field = |name: &str| value.get("payload").and_then(|payload| payload.get(name));
    let attached_context = match field("attachedContext") {
        Some(context) => serde_json::from_value::<
            BoundedVec<serde_json::Map<String, serde_json::Value>, ATTACHED_CONTEXT_LIMIT>,
        >(context.clone())
        .map_err(|_| StoreError::Corrupt("prompt context bound"))?
        .as_slice()
        .iter()
        .cloned()
        .map(serde_json::Value::Object)
        .collect(),
        None => Vec::new(),
    };
    Ok(PromptMetadata {
        attached_context,
        session_action: field("sessionAction").cloned(),
        command: field("command").cloned(),
    })
}
