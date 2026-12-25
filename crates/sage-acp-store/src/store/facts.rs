use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sage_acp_protocol::{
    contract::{EntityRevision, ProjectionRevision},
    permissions::PermissionIntent,
};
use sage_core::limits::LIMITS;
use sha2::{Digest, Sha256};

use super::{
    ActivityIngressCommand, AdapterStoreOwner, ItemIngressCommand, RequestStateCommand, StoreError,
    TurnMutationCommand,
    snapshots::FilePairCommand,
    store_error::ensure_one,
    turn_undo::TurnUndoneCommand,
    usage::{self, Growth},
};
use crate::projection::BrowserOperationProjection;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Owner<'a> {
    pub(crate) project: &'a str,
    pub(crate) chat: &'a str,
    pub(crate) session: &'a str,
    pub(crate) turn: Option<&'a str>,
}

impl<'a> Owner<'a> {
    pub(crate) fn session(project: &'a str, chat: &'a str, session: &'a str) -> Self {
        Self {
            project,
            chat,
            session,
            turn: None,
        }
    }

    pub(crate) fn with_turn(self, turn: &'a str) -> Self {
        Self {
            turn: Some(turn),
            ..self
        }
    }
}

macro_rules! turn_owners {
    ($($command:ty),+ $(,)?) => {
        $(impl<'a> From<&'a $command> for Owner<'a> {
            fn from(command: &'a $command) -> Self {
                Self {
                    project: command.project_id.as_str(),
                    chat: command.chat_id.as_str(),
                    session: command.session_id.as_str(),
                    turn: Some(command.turn_id.as_str()),
                }
            }
        })+
    };
}

turn_owners! {
    ActivityIngressCommand,
    AdapterStoreOwner,
    BrowserOperationProjection,
    FilePairCommand,
    ItemIngressCommand,
    PermissionIntent,
    RequestStateCommand,
    TurnMutationCommand,
    TurnUndoneCommand,
}

macro_rules! turn_params {
    ($command:expr $(, $more:expr)* $(,)?) => {
        rusqlite::params![
            $command.project_id.as_str(),
            $command.chat_id.as_str(),
            $command.session_id.as_str(),
            $command.turn_id.as_str(),
            $command.runtime_epoch.get() as i64
            $(, $more)*
        ]
    };
}
pub(crate) use turn_params;

#[derive(Clone, Copy)]
pub(crate) struct SessionWrite<'a> {
    pub(crate) transaction: &'a Transaction<'a>,
    pub(crate) owner: Owner<'a>,
    pub(crate) projection: ProjectionRevision,
    pub(crate) now_millis: i64,
}

impl<'a> SessionWrite<'a> {
    pub(crate) fn begin(
        transaction: &'a Transaction<'a>,
        owner: impl Into<Owner<'a>>,
        now_millis: i64,
    ) -> Result<Self, StoreError> {
        let owner = owner.into();
        Ok(Self {
            transaction,
            owner,
            projection: next_projection_revision(transaction, owner.project, owner.chat)?,
            now_millis,
        })
    }

    pub(crate) fn on_turn(self, turn: &'a str) -> Self {
        Self {
            owner: self.owner.with_turn(turn),
            ..self
        }
    }

    pub(crate) fn state_fact(
        &self,
        kind: &str,
        entity: &str,
        state: &str,
    ) -> Result<(), StoreError> {
        let payload = serde_json::json!({"kind": kind, "entityId": entity, "state": state});
        self.fact(kind, &payload.to_string())
    }

    pub(crate) fn fact(&self, kind: &str, payload: &str) -> Result<(), StoreError> {
        let session = self.owner.session;
        let payload_bytes =
            i64::try_from(payload.len()).map_err(|_| StoreError::PayloadTooLarge)?;
        if payload_bytes > LIMITS.durable.fact_bytes_each as i64 {
            return Err(StoreError::PayloadTooLarge);
        }
        let growth = Growth::facts(1, payload_bytes);
        usage::ensure_capacity(self.transaction, session, growth)?;
        let sequence: i64 = self.transaction.query_row(
            "SELECT COALESCE(MAX(sequence),0)+1 FROM session_facts WHERE session_id=?1",
            [session],
            |row| row.get(0),
        )?;
        if sequence <= 0 {
            return Err(StoreError::CounterExhausted);
        }
        self.transaction.execute(
            "INSERT INTO session_facts (project_id,chat_id,session_id,sequence,turn_id,kind,
             payload_json,payload_bytes,payload_digest,projection_revision,created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                self.owner.project,
                self.owner.chat,
                session,
                sequence,
                self.owner.turn,
                kind,
                payload,
                payload_bytes,
                hex_digest(payload.as_bytes()),
                self.projection.get() as i64,
                self.now_millis
            ],
        )?;
        usage::record(self.transaction, session, growth)
    }

    /// Publishes conversation activity: it moves the Chat's time and makes an
    /// intent built on an earlier view stale.
    pub(crate) fn publish(&self) -> Result<(), StoreError> {
        ensure_one(
            self.transaction.execute(
                "UPDATE chats SET projection_revision=?3,updated_at=?4
                 WHERE project_id=?1 AND id=?2 AND projection_revision<?3",
                params![
                    self.owner.project,
                    self.owner.chat,
                    self.projection.get() as i64,
                    self.now_millis
                ],
            )?,
            "chat projection",
        )?;
        self.publish_to_session()
    }

    /// Publishes without making an intent built on an earlier view stale.
    pub(crate) fn publish_send_neutral(&self) -> Result<(), StoreError> {
        let Owner { project, chat, .. } = self.owner;
        let intent: i64 = self.transaction.query_row(
            "SELECT intent_revision FROM chats WHERE project_id=?1 AND id=?2",
            params![project, chat],
            |row| row.get(0),
        )?;
        ensure_one(
            self.transaction.execute(
                "UPDATE chats SET projection_revision=?3
                 WHERE project_id=?1 AND id=?2 AND projection_revision<?3",
                params![project, chat, self.projection.get() as i64],
            )?,
            "chat projection",
        )?;
        self.publish_to_session()?;
        ensure_one(
            self.transaction.execute(
                "UPDATE chats SET intent_revision=?3 WHERE project_id=?1 AND id=?2",
                params![project, chat, intent],
            )?,
            "chat intent",
        )
    }

    fn publish_to_session(&self) -> Result<(), StoreError> {
        super::workspace_settle::settle_terminal(self.transaction, self.owner.session)?;
        ensure_one(
            self.transaction.execute(
                "UPDATE agent_sessions SET projection_revision=?2
                 WHERE id=?1 AND projection_revision<?2",
                params![self.owner.session, self.projection.get() as i64],
            )?,
            "session projection",
        )
    }
}

pub(crate) fn next_projection_revision(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
) -> Result<ProjectionRevision, StoreError> {
    let current: i64 = transaction
        .query_row(
            "SELECT projection_revision FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Conflict("chat"))?;
    projection_from_i64(current)?
        .next()
        .map_err(|_| StoreError::CounterExhausted)
}

pub(crate) fn entity_revision_from_i64(value: i64) -> Result<EntityRevision, StoreError> {
    EntityRevision::new(u64::try_from(value).map_err(|_| StoreError::Corrupt("entity revision"))?)
        .map_err(|_| StoreError::Corrupt("entity revision"))
}

pub(crate) fn next_revision(stored: i64) -> Result<EntityRevision, StoreError> {
    entity_revision_from_i64(stored)?
        .next()
        .map_err(|_| StoreError::CounterExhausted)
}

pub(crate) fn session_projection(
    connection: &Connection,
    session: &str,
) -> Result<ProjectionRevision, StoreError> {
    let stored = connection.query_row(
        "SELECT projection_revision FROM agent_sessions WHERE id=?1",
        [session],
        |row| row.get(0),
    )?;
    projection_from_i64(stored)
}

pub(crate) fn projection_from_i64(value: i64) -> Result<ProjectionRevision, StoreError> {
    ProjectionRevision::new(
        u64::try_from(value).map_err(|_| StoreError::Corrupt("projection revision"))?,
    )
    .map_err(|_| StoreError::Corrupt("projection revision"))
}

pub fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn commit(transaction: Transaction<'_>) -> Result<(), StoreError> {
    transaction.commit().map_err(|_| StoreError::CommitUnknown)
}
