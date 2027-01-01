//! How a scripted computer answers a repeated read: always in full.

use sage_host_protocol::json_patch::JsonPatch;
use sage_host_protocol::rpc::{ChangedRead, HostRequest, HostResponse, HostRpcError};

pub(crate) fn the_read(request: HostRequest) -> (bool, HostRequest) {
    match request {
        HostRequest::ReadChanges { read, .. } => (true, *read),
        request => (false, request),
    }
}

pub(crate) fn whole_answer(
    is_repeated: bool,
    answer: Result<HostResponse, HostRpcError>,
) -> Result<HostResponse, HostRpcError> {
    if !is_repeated {
        return answer;
    }
    let changes = JsonPatch::whole(serde_json::to_value(answer?).unwrap());
    Ok(HostResponse::ChangedSince(ChangedRead {
        version: 1,
        changes,
    }))
}
