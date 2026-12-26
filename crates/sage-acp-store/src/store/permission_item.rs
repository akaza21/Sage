use rusqlite::{Transaction, params};

use sage_acp_protocol::permissions::PermissionIntent;
use sage_core::limits::LIMITS;

use super::{
    StoreError,
    facts::turn_params,
    rows::Rows,
    store_error::{check_add, require},
};

pub(super) fn ensure_request_capacity(
    transaction: &Transaction<'_>,
    intent: &PermissionIntent,
    bytes: i64,
) -> Result<(), StoreError> {
    let per_session: (i64, i64) = transaction.one(
        "SELECT COUNT(*),COALESCE(SUM(payload_bytes),0) FROM (
           SELECT length(CAST(normalized_payload_json AS BLOB)) AS payload_bytes
           FROM server_requests WHERE session_id=?1 LIMIT 513
         )",
        [intent.owner.session_id.as_str()],
    )?;
    let global: (i64, i64) = transaction.one(
        "SELECT COUNT(*),COALESCE(SUM(payload_bytes),0) FROM (
           SELECT length(CAST(normalized_payload_json AS BLOB)) AS payload_bytes
           FROM server_requests LIMIT 4097
         )",
        [],
    )?;
    check_add(
        per_session.0,
        1,
        LIMITS.durable.requests_per_session,
        "durableSessionRequests",
    )?;
    check_add(
        global.0,
        1,
        LIMITS.durable.requests_global,
        "durableGlobalRequests",
    )?;
    check_add(
        global.1,
        bytes,
        LIMITS.durable.request_bytes_global,
        "durableRequestBytes",
    )?;

    let live_session: i64 = transaction.one(
        "SELECT COUNT(*) FROM (
           SELECT 1 FROM server_requests
           WHERE session_id=?1 AND state NOT IN ('resolvedAllowed','resolvedDeclined','cancelled') LIMIT 33
         )",
        [intent.owner.session_id.as_str()])?;
    let live_global: i64 = transaction.one(
        "SELECT COUNT(*) FROM (
           SELECT 1 FROM server_requests
           WHERE state NOT IN ('resolvedAllowed','resolvedDeclined','cancelled') LIMIT 129
         )",
        [],
    )?;
    check_add(
        live_session,
        1,
        LIMITS.queues.server_requests_per_session,
        "liveSessionRequests",
    )?;
    check_add(
        live_global,
        1,
        LIMITS.queues.server_requests_global,
        "liveGlobalRequests",
    )
}

pub(super) fn ensure_absent(
    transaction: &Transaction<'_>,
    intent: &PermissionIntent,
) -> Result<(), StoreError> {
    let count: i64 = transaction.one(
        "SELECT COUNT(*) FROM (
           SELECT 1 FROM items WHERE session_id=?1 AND runtime_epoch=?2
             AND kind='permissionRequest' AND external_item_id=?3 LIMIT 2
         )",
        params![
            intent.owner.session_id.as_str(),
            intent.owner.runtime_epoch.get() as i64,
            intent.external_request_id.as_str()
        ],
    )?;
    require(count == 0, "permissionItemIdentity")
}

pub(super) fn verify_pair(
    connection: &rusqlite::Connection,
    intent: &PermissionIntent,
    lifecycle: &str,
    tool_state: &str,
) -> Result<(), StoreError> {
    let matches: Vec<(String, String, String, Option<String>)> = connection.rows(
        "SELECT payload_json,payload_digest,lifecycle,tool_state FROM items
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4
           AND runtime_epoch=?5 AND kind='permissionRequest' AND external_item_id=?6 LIMIT 2",
        turn_params![intent, intent.external_request_id.as_str()],
    )?;
    let [row] = matches.as_slice() else {
        return Err(StoreError::Corrupt("permission request item pair"));
    };
    if row.0 != intent.normalized_payload_json
        || row.1 != intent.normalized_payload_digest
        || row.2 != lifecycle
        || row.3.as_deref() != Some(tool_state)
    {
        return Err(StoreError::Conflict("permissionItemIdentity"));
    }
    Ok(())
}
