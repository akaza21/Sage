use rusqlite::{Transaction, params};

use sage_acp_protocol::{intent::NormalizedPayload, permissions::PermissionIntent};
use sage_core::limits::LIMITS;

use super::{
    StoreError,
    facts::hex_digest,
    rows::{Rows, row},
    sessions::valid_digest,
    store_error::{at_most_one, require},
    turn_admission::turn_is_live,
};

row! {
    pub(super) struct RequestRow {
        id: String,
        project_id: String,
        chat_id: String,
        session_id: String,
        turn_id: String,
        runtime_epoch: i64,
        binding_digest: String,
        external_id: String,
        kind: String,
        payload_digest: String,
        payload_json: String,
        pub(super) state: String,
        pub(super) revision: i64,
    }
}

pub(super) fn find(
    connection: &rusqlite::Connection,
    intent: &PermissionIntent,
) -> Result<Option<RequestRow>, StoreError> {
    let matches = connection.rows(
        "SELECT id,project_id,chat_id,session_id,turn_id,runtime_epoch,binding_digest,
                external_request_id,kind,payload_digest,normalized_payload_json,state,revision
         FROM server_requests WHERE id=?1 OR (
           binding_digest=?2 AND session_id=?3 AND runtime_epoch=?4
           AND external_request_id=?5 AND kind=?6
         ) ORDER BY id LIMIT 2",
        params![
            intent.request_id.as_str(),
            intent.binding_digest,
            intent.owner.session_id.as_str(),
            intent.owner.runtime_epoch.get() as i64,
            intent.external_request_id.as_str(),
            intent.kind.as_str()
        ],
    )?;
    at_most_one(matches, "requestIdentity")
}

pub(super) fn verify(row: &RequestRow, intent: &PermissionIntent) -> Result<(), StoreError> {
    if row.id != intent.request_id.as_str()
        || row.project_id != intent.owner.project_id.as_str()
        || row.chat_id != intent.owner.chat_id.as_str()
        || row.session_id != intent.owner.session_id.as_str()
        || row.turn_id != intent.turn_id.as_str()
        || row.runtime_epoch != intent.owner.runtime_epoch.get() as i64
        || row.binding_digest != intent.binding_digest
        || row.external_id != intent.external_request_id.as_str()
        || row.kind != intent.kind.as_str()
        || row.payload_digest != intent.payload_digest
        || row.payload_json != intent.normalized_payload_json
    {
        return Err(StoreError::Conflict("requestIdentity"));
    }
    Ok(())
}

pub(super) fn verify_owner(
    transaction: &Transaction<'_>,
    intent: &PermissionIntent,
) -> Result<(), StoreError> {
    let live = turn_is_live(
        transaction,
        &intent.owner,
        intent.turn_id.as_str(),
        Some(&intent.binding_digest),
    )?;
    require(live, "requestOwner")
}

pub(super) fn validate_payload(intent: &PermissionIntent) -> Result<(), StoreError> {
    if !valid_digest(&intent.binding_digest)
        || !valid_digest(&intent.payload_digest)
        || !valid_digest(&intent.normalized_payload_digest)
        || intent.normalized_payload_json.len() > LIMITS.wire.permission_payload_bytes as usize
        || hex_digest(intent.normalized_payload_json.as_bytes()) != intent.normalized_payload_digest
    {
        return Err(StoreError::Corrupt("request payload"));
    }
    let payload = serde_json::from_str::<NormalizedPayload>(&intent.normalized_payload_json)
        .map_err(|_| StoreError::Corrupt("request payload"))?;
    if !matches!(payload, NormalizedPayload::PermissionRequest { .. })
        || !matches!(
            intent.kind.as_str(),
            "permission" | "browserPermission" | "browserDeveloperPermission"
        )
    {
        return Err(StoreError::Corrupt("request payload"));
    }
    Ok(())
}
