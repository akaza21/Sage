use rusqlite::{Transaction, params};

use sage_acp_core::ActivityRole;
use sage_acp_protocol::{
    contract::{
        EntityRevision, RequiredText, RuntimeEpoch, SageActivityId, SageAgentSessionId, SageChatId,
        SageItemId, SageProjectId, SageTurnId,
    },
    intent::{ActivityProvenanceV1, ExternalId},
    lifecycle::ActivityLifecycle,
};
use sage_core::limits::LIMITS;

use super::{
    EntityMutation, StoreError,
    facts::{SessionWrite, commit, hex_digest, next_revision, turn_params},
    state::StoredName,
    store_error::require,
    terminal::{applied, duplicate as duplicate_entity},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityIngressCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub runtime_epoch: RuntimeEpoch,
    pub external_activity_id: ExternalId,
    pub activity_kind: RequiredText<128>,
    pub parent_activity_id: Option<SageActivityId>,
    pub parent_item_id: SageItemId,
    pub role: ActivityRole,
    pub lifecycle: ActivityLifecycle,
    pub depth: u8,
    pub observed_sequence: u64,
    pub provenance: ActivityProvenanceV1,
    pub provenance_digest: String,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityIngressMutation {
    pub activity_id: SageActivityId,
    pub entity: EntityMutation,
}

pub fn apply_activity_ingress(
    connection: &mut rusqlite::Connection,
    command: ActivityIngressCommand,
) -> Result<ActivityIngressMutation, StoreError> {
    let transaction = connection.transaction()?;
    let result = apply_activity_ingress_in(&transaction, command)?;
    commit(transaction)?;
    Ok(result)
}

pub(super) fn apply_activity_ingress_in(
    transaction: &Transaction<'_>,
    command: ActivityIngressCommand,
) -> Result<ActivityIngressMutation, StoreError> {
    command
        .provenance
        .validate_for_persistence()
        .map_err(|_| StoreError::Corrupt("activity provenance authority"))?;
    if command.depth > LIMITS.native_thread_projection.observed_depth as u8
        || command.observed_sequence == 0
    {
        return Err(StoreError::InvalidTransition("activityShape"));
    }
    let observed_sequence =
        i64::try_from(command.observed_sequence).map_err(|_| StoreError::CounterExhausted)?;
    let provenance = serde_json::to_string(&command.provenance)
        .map_err(|_| StoreError::Corrupt("activity provenance"))?;
    if provenance.len() > LIMITS.wire.metadata_bytes as usize
        || hex_digest(provenance.as_bytes()) != command.provenance_digest
    {
        return Err(StoreError::Corrupt("activity provenance digest"));
    }
    verify_owner(transaction, &command)?;
    if let Some(existing) = existing_activity(transaction, &command)? {
        return update_existing(transaction, command, existing, provenance);
    }
    let count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM session_activities WHERE turn_id=?1",
        [command.turn_id.as_str()],
        |r| r.get(0),
    )?;
    if count >= LIMITS.native_thread_projection.activity_groups_per_turn as i64 {
        return Err(StoreError::Capacity {
            resource: "turnActivities",
            limit: LIMITS.native_thread_projection.activity_groups_per_turn,
        });
    }
    let maximum: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(observed_sequence),0) FROM session_activities WHERE turn_id=?1",
        [command.turn_id.as_str()],
        |r| r.get(0),
    )?;
    if maximum >= observed_sequence {
        return Err(StoreError::Conflict("activitySequence"));
    }
    let write = SessionWrite::begin(transaction, &command, command.now_millis)?;
    let activity_id = SageActivityId::new();
    let terminal = command
        .lifecycle
        .is_terminal()
        .then_some(command.now_millis);
    transaction.execute(
        "INSERT INTO session_activities(id,project_id,chat_id,session_id,turn_id,runtime_epoch,
         external_activity_id,activity_kind,parent_activity_id,parent_item_id,role,lifecycle,depth,
         observed_sequence,provenance_json,revision,created_at,updated_at,terminal_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,0,?16,?16,?17)",
        params![
            activity_id.as_str(),
            command.project_id.as_str(),
            command.chat_id.as_str(),
            command.session_id.as_str(),
            command.turn_id.as_str(),
            command.runtime_epoch.get() as i64,
            command.external_activity_id.as_str(),
            command.activity_kind.as_str(),
            command
                .parent_activity_id
                .as_ref()
                .map(|value| value.as_str()),
            command.parent_item_id.as_str(),
            command.role.as_str(),
            command.lifecycle.as_str(),
            command.depth as i64,
            observed_sequence,
            provenance,
            command.now_millis,
            terminal
        ],
    )?;
    write.state_fact(
        "activityIngress",
        activity_id.as_str(),
        command.lifecycle.as_str(),
    )?;
    write.publish()?;
    Ok(ActivityIngressMutation {
        activity_id,
        entity: applied(EntityRevision::ZERO, write.projection),
    })
}

struct ExistingActivity {
    id: String,
    project_id: String,
    chat_id: String,
    turn_id: String,
    parent_activity: Option<String>,
    parent_item: String,
    role: String,
    lifecycle: String,
    depth: i64,
    sequence: i64,
    provenance: String,
    revision: i64,
}
fn existing_activity(
    transaction: &Transaction<'_>,
    command: &ActivityIngressCommand,
) -> Result<Option<ExistingActivity>, StoreError> {
    let mut statement = transaction.prepare(
        "SELECT id,project_id,chat_id,turn_id,parent_activity_id,parent_item_id,role,lifecycle,
                depth,observed_sequence,provenance_json,revision FROM session_activities
         WHERE session_id=?1 AND runtime_epoch=?2 AND activity_kind=?3
           AND external_activity_id=?4 LIMIT 2",
    )?;
    let rows = statement.query_map(
        params![
            command.session_id.as_str(),
            command.runtime_epoch.get() as i64,
            command.activity_kind.as_str(),
            command.external_activity_id.as_str()
        ],
        |r| {
            Ok(ExistingActivity {
                id: r.get(0)?,
                project_id: r.get(1)?,
                chat_id: r.get(2)?,
                turn_id: r.get(3)?,
                parent_activity: r.get(4)?,
                parent_item: r.get(5)?,
                role: r.get(6)?,
                lifecycle: r.get(7)?,
                depth: r.get(8)?,
                sequence: r.get(9)?,
                provenance: r.get(10)?,
                revision: r.get(11)?,
            })
        },
    )?;
    let mut matches = rows.collect::<Result<Vec<_>, _>>()?;
    if matches.len() > 1 {
        return Err(StoreError::Conflict("activityIdentity"));
    }
    Ok(matches.pop())
}
fn update_existing(
    transaction: &Transaction<'_>,
    command: ActivityIngressCommand,
    existing: ExistingActivity,
    provenance: String,
) -> Result<ActivityIngressMutation, StoreError> {
    if existing.project_id != command.project_id.as_str()
        || existing.chat_id != command.chat_id.as_str()
        || existing.turn_id != command.turn_id.as_str()
        || existing.parent_activity.as_deref()
            != command.parent_activity_id.as_ref().map(|v| v.as_str())
        || existing.parent_item != command.parent_item_id.as_str()
        || existing.role != command.role.as_str()
        || existing.depth != command.depth as i64
        || existing.sequence != command.observed_sequence as i64
        || existing.provenance != provenance
    {
        return Err(StoreError::Conflict("activityIdentity"));
    }
    let current = ActivityLifecycle::stored(&existing.lifecycle)?;
    if current == command.lifecycle {
        return duplicate(transaction, &command, existing);
    }
    if current.is_terminal() {
        return Err(StoreError::TerminalConflict("activity"));
    }
    if !current.can_transition_to(command.lifecycle) {
        return Err(StoreError::InvalidTransition("activity"));
    }
    let next = next_revision(existing.revision)?;
    let write = SessionWrite::begin(transaction, &command, command.now_millis)?;
    let terminal = command
        .lifecycle
        .is_terminal()
        .then_some(command.now_millis);
    transaction.execute(
        "UPDATE session_activities SET lifecycle=?2,revision=?3,updated_at=?4,terminal_at=?5
         WHERE id=?1",
        params![
            existing.id,
            command.lifecycle.as_str(),
            next.get() as i64,
            command.now_millis,
            terminal
        ],
    )?;
    let activity_id =
        SageActivityId::parse(existing.id).map_err(|_| StoreError::Corrupt("activity id"))?;
    write.state_fact(
        "activityIngress",
        activity_id.as_str(),
        command.lifecycle.as_str(),
    )?;
    write.publish()?;
    Ok(ActivityIngressMutation {
        activity_id,
        entity: applied(next, write.projection),
    })
}
fn verify_owner(
    transaction: &Transaction<'_>,
    command: &ActivityIngressCommand,
) -> Result<(), StoreError> {
    let valid: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns t JOIN items i ON i.id=?6
         JOIN agent_sessions s ON s.id=t.session_id
         JOIN session_runtime_epochs e ON e.session_id=t.session_id
           AND e.runtime_epoch=t.runtime_epoch
         WHERE t.project_id=?1 AND t.chat_id=?2 AND t.session_id=?3 AND t.id=?4
           AND t.runtime_epoch=?5 AND t.state NOT IN (
             'completed','interrupted','cancelled','failed','deliveryUnknown'
           ) AND s.state IN ('ready','active') AND e.state='running'
           AND i.project_id=t.project_id AND i.chat_id=t.chat_id
           AND i.session_id=t.session_id AND i.turn_id=t.id AND i.runtime_epoch=t.runtime_epoch)",
        turn_params![command, command.parent_item_id.as_str()],
        |row| row.get(0),
    )?;
    require(valid, "activityOwner")?;
    if let Some(parent) = &command.parent_activity_id {
        require_activity(
            transaction,
            turn_params![command, parent.as_str()],
            "parentActivity",
        )?;
    }
    Ok(())
}

pub(super) fn require_activity(
    transaction: &Transaction<'_>,
    activity: &[&dyn rusqlite::ToSql],
    resource: &'static str,
) -> Result<(), StoreError> {
    let owned: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_activities WHERE project_id=?1 AND chat_id=?2
         AND session_id=?3 AND turn_id=?4 AND runtime_epoch=?5 AND id=?6)",
        activity,
        |row| row.get(0),
    )?;
    require(owned, resource)
}

fn duplicate(
    transaction: &Transaction<'_>,
    command: &ActivityIngressCommand,
    existing: ExistingActivity,
) -> Result<ActivityIngressMutation, StoreError> {
    Ok(ActivityIngressMutation {
        activity_id: SageActivityId::parse(existing.id)
            .map_err(|_| StoreError::Corrupt("activity id"))?,
        entity: duplicate_entity(transaction, command.session_id.as_str(), existing.revision)?,
    })
}
