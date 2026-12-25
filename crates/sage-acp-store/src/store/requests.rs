use rusqlite::{Transaction, params};

use sage_acp_protocol::{
    contract::{EntityRevision, SageItemId},
    permissions::PermissionIntent,
};

use super::{
    EntityMutation, StoreError,
    facts::{SessionWrite, commit},
    terminal::{applied, duplicate},
};

pub(crate) fn receive_permission_request(
    connection: &mut rusqlite::Connection,
    intent: &PermissionIntent,
    now_millis: i64,
) -> Result<EntityMutation, StoreError> {
    let transaction = connection.transaction()?;
    let result = receive_permission_request_in(&transaction, intent, now_millis)?;
    commit(transaction)?;
    Ok(result)
}

pub(super) fn receive_permission_request_in(
    transaction: &Transaction<'_>,
    intent: &PermissionIntent,
    now_millis: i64,
) -> Result<EntityMutation, StoreError> {
    super::request_identity::validate_payload(intent)?;
    if let Some(existing) = super::request_identity::find(transaction, intent)? {
        super::request_identity::verify(&existing, intent)?;
        let (lifecycle, tool_state) = match existing.state.as_str() {
            "resolvedDeclined" => ("completed", "declined"),
            "resolvedAllowed" => ("completed", "completed"),
            "cancelled" => ("completed", "cancelled"),
            _ => ("started", "waitingForApproval"),
        };
        super::permission_item::verify_pair(transaction, intent, lifecycle, tool_state)?;
        return duplicate(transaction, intent.session_id.as_str(), existing.revision);
    }
    super::request_identity::verify_owner(transaction, intent)?;
    let payload_bytes = i64::try_from(intent.normalized_payload_json.len())
        .map_err(|_| StoreError::PayloadTooLarge)?;
    super::permission_item::ensure_request_capacity(transaction, intent, payload_bytes)?;
    let growth = super::usage::Growth::items(1, payload_bytes);
    super::usage::ensure_capacity(transaction, intent.session_id.as_str(), growth)?;
    super::permission_item::ensure_absent(transaction, intent)?;
    let write = SessionWrite::begin(transaction, intent, now_millis)?;
    let item_id = SageItemId::new();
    let ordinal: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(ordinal),-1)+1 FROM items WHERE turn_id=?1",
        [intent.turn_id.as_str()],
        |row| row.get(0),
    )?;
    if ordinal < 0 {
        return Err(StoreError::CounterExhausted);
    }
    transaction.execute(
        "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
         origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,
         payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,'primary',NULL,'permissionRequest','started',
         'waitingForApproval',?8,?9,?10,?11,0,?12,?12,NULL)",
        params![
            item_id.as_str(),
            intent.project_id.as_str(),
            intent.chat_id.as_str(),
            intent.session_id.as_str(),
            intent.turn_id.as_str(),
            intent.runtime_epoch.get() as i64,
            ordinal,
            intent.external_request_id.as_str(),
            intent.normalized_payload_json,
            payload_bytes,
            intent.normalized_payload_digest,
            now_millis
        ],
    )?;
    super::usage::record(transaction, intent.session_id.as_str(), growth)?;
    transaction.execute(
        "INSERT INTO server_requests(
           id,project_id,chat_id,session_id,turn_id,runtime_epoch,binding_digest,
           external_request_id,kind,payload_digest_version,payload_digest,state,
           normalized_payload_json,revision,created_at,updated_at,resolved_at
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,'received',?11,0,?12,?12,NULL)",
        params![
            intent.request_id.as_str(),
            intent.project_id.as_str(),
            intent.chat_id.as_str(),
            intent.session_id.as_str(),
            intent.turn_id.as_str(),
            intent.runtime_epoch.get() as i64,
            intent.binding_digest,
            intent.external_request_id.as_str(),
            intent.kind.as_str(),
            intent.payload_digest,
            intent.normalized_payload_json,
            now_millis
        ],
    )?;
    write.state_fact("permissionItem", item_id.as_str(), "waitingForApproval")?;
    write.state_fact("requestState", intent.request_id.as_str(), "received")?;
    write.publish()?;
    Ok(applied(EntityRevision::ZERO, write.projection))
}
