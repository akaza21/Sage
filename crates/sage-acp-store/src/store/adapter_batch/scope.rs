use rusqlite::{OptionalExtension, Transaction, params};

use sage_acp_protocol::{
    contract::{ProjectionRevision, RuntimeEpoch},
    permissions::PermissionIntent,
};
use sage_core::limits::LIMITS;

use super::super::{
    ItemIngressCommand, StoreError,
    facts::{projection_from_i64, turn_params},
    owner::Owner,
    sessions::valid_digest,
    store_error::require,
};
use super::{AdapterInboundBatchCommand, AdapterStoreOwner};

pub(super) fn preflight(command: &AdapterInboundBatchCommand) -> Result<(), StoreError> {
    if command.events.is_empty()
        || command.events.len() > LIMITS.queues.journal_facts_per_transaction as usize
        || command.actual_bytes == 0
        || command.actual_bytes > LIMITS.queues.journal_bytes_per_transaction as usize
        || command.retained_bytes == 0
        || command.retained_bytes > LIMITS.queues.journal_bytes_per_transaction as usize
        || command.owner.owner.runtime_epoch == RuntimeEpoch::ZERO
        || !valid_digest(&command.owner.binding_digest)
    {
        return Err(StoreError::BatchShape);
    }
    Ok(())
}

pub(super) fn verify_owner(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
) -> Result<(), StoreError> {
    let valid: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns t
         JOIN agent_sessions s ON s.id=t.session_id
         JOIN session_runtime_epochs e ON e.session_id=t.session_id
           AND e.runtime_epoch=t.runtime_epoch
         WHERE t.project_id=?1 AND t.chat_id=?2 AND t.session_id=?3 AND t.id=?4
           AND t.runtime_epoch=?5 AND s.binding_digest=?6 AND s.external_session_id=?7
           AND s.state IN ('ready','active') AND s.residency='hot' AND e.state='running')",
        turn_params![
            owner,
            owner.binding_digest,
            owner.external_session_id.as_str()
        ],
        |row| row.get(0),
    )?;
    require(valid, "adapterBatchOwner")
}

pub(super) fn verify_scope<'a>(
    owner: &'a AdapterStoreOwner,
    claimed: impl Into<Owner<'a>>,
    claimed_epoch: RuntimeEpoch,
    resource: &'static str,
) -> Result<(), StoreError> {
    let same = claimed.into() == Owner::from(owner) && claimed_epoch == owner.owner.runtime_epoch;
    require(same, resource)
}

pub(super) fn verify_item_scope(
    owner: &AdapterStoreOwner,
    item: &ItemIngressCommand,
) -> Result<(), StoreError> {
    verify_scope(owner, item, item.owner.runtime_epoch, "adapterItemOwner")
}

pub(super) fn verify_permission_scope(
    owner: &AdapterStoreOwner,
    intent: &PermissionIntent,
) -> Result<(), StoreError> {
    let refusal = "adapterPermissionOwner";
    verify_scope(owner, intent, intent.owner.runtime_epoch, refusal)?;
    require(intent.binding_digest == owner.binding_digest, refusal)
}

pub(super) fn current_projection(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
) -> Result<ProjectionRevision, StoreError> {
    let value: i64 = transaction
        .query_row(
            "SELECT projection_revision FROM agent_sessions
             WHERE project_id=?1 AND chat_id=?2 AND id=?3",
            params![
                owner.owner.project_id.as_str(),
                owner.owner.chat_id.as_str(),
                owner.owner.session_id.as_str()
            ],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Conflict("adapterBatchOwner"))?;
    projection_from_i64(value)
}

pub(super) fn has_durable_user_cancel_intent(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
) -> Result<bool, StoreError> {
    transaction
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM turns
                WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND id=?4 AND runtime_epoch=?5
                  AND state='cancelling'
                  AND EXISTS(
                    SELECT 1 FROM session_facts
                    WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4
                      AND kind='turnCancelIntent'
                  )
            )",
            turn_params![owner],
            |row| row.get(0),
        )
        .map_err(Into::into)
}
