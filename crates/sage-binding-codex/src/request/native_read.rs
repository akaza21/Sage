use serde_json::json;

use sage_acp_protocol::intent::ExternalId;

use crate::child_transcript::{SESSION_PAGE, TURN_PAGE};

use super::{NativeProjectRoot, OutgoingRequest, RequestError, RequestKind};

impl OutgoingRequest {
    pub(crate) fn turns_list(
        id: u64,
        thread_id: &ExternalId,
        cursor: Option<&str>,
        newest_first: bool,
    ) -> Result<Self, RequestError> {
        Self::on_thread(
            id,
            RequestKind::TurnsList,
            thread_id,
            json!({
                "cursor": cursor,
                "limit": TURN_PAGE,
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
                "limit": SESSION_PAGE,
                "sortKey": "updated_at",
                "sortDirection": "desc"
            }),
        )
    }
}
