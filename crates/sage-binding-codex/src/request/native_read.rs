use serde_json::json;

use sage_acp_protocol::contract::RequiredText;

use super::{NativeProjectRoot, OutgoingRequest, RequestError, RequestKind};

impl OutgoingRequest {
    pub(crate) fn turns_list(
        id: u64,
        thread_id: &RequiredText<512>,
        cursor: Option<&str>,
        newest_first: bool,
    ) -> Result<Self, RequestError> {
        Self::build(
            id,
            RequestKind::TurnsList,
            json!({
                "threadId": thread_id.as_str(),
                "cursor": cursor,
                "limit": super::super::child_transcript::TURN_PAGE,
                "itemsView": "full",
                "sortDirection": if newest_first { "desc" } else { "asc" }
            }),
        )
    }

    pub fn session_list(
        id: u64,
        root: &NativeProjectRoot,
        cursor: Option<&str>,
        excluded: &[String],
    ) -> Result<Self, RequestError> {
        Self::build(
            id,
            RequestKind::SessionList,
            json!({
                "cwd": root.as_str(),
                "sourceKinds": ["cli"],
                "archived": false,
                "useStateDbOnly": true,
                "excludedThreadIds": excluded,
                "cursor": cursor,
                "limit": super::super::child_transcript::SESSION_PAGE,
                "sortKey": "updated_at",
                "sortDirection": "desc"
            }),
        )
    }
}
