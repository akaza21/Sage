use rusqlite::{Transaction, params};

use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectionRevision, RuntimeEpoch, SageAgentSessionId,
        SageChatId, SageProjectId, admits_projection,
    },
    lifecycle::{Residency, SessionState},
    scheduler::RuntimeOwner,
};

use super::{
    MutationDisposition, StoreError,
    facts::{
        SessionWrite, entity_revision_from_i64, next_projection_revision, next_revision,
        projection_from_i64,
    },
    owner::Owner,
    rows::Rows,
    state::StoredName,
    store_error::ensure_one,
};

/// One change to a Chat's sessions: every row it writes carries the same
/// new projection revision and time.
pub(super) struct ChatChange<'a> {
    pub(super) transaction: &'a Transaction<'a>,
    pub(super) project: &'a SageProjectId,
    pub(super) chat: &'a SageChatId,
    pub(super) projection: ProjectionRevision,
    pub(super) now_millis: i64,
}

impl<'a> ChatChange<'a> {
    pub(super) fn begin(
        transaction: &'a Transaction<'a>,
        project: &'a SageProjectId,
        chat: &'a SageChatId,
        now_millis: i64,
    ) -> Result<Self, StoreError> {
        let projection = next_projection_revision(transaction, project.as_str(), chat.as_str())?;
        Ok(Self {
            transaction,
            project,
            chat,
            projection,
            now_millis,
        })
    }

    pub(super) fn write(&self, session: &'a SageAgentSessionId) -> SessionWrite<'a> {
        SessionWrite {
            transaction: self.transaction,
            owner: Owner::session(self.project.as_str(), self.chat.as_str(), session.as_str()),
            projection: self.projection,
            now_millis: self.now_millis,
        }
    }

    pub(super) fn begin_for(
        transaction: &'a Transaction<'a>,
        owner: &'a RuntimeOwner,
        now_millis: i64,
    ) -> Result<Self, StoreError> {
        Self::begin(transaction, &owner.project_id, &owner.chat_id, now_millis)
    }

    /// Begins a change the user asked for on the `expected` view of the Chat.
    pub(super) fn begin_on_view(
        transaction: &'a Transaction<'a>,
        project: &'a SageProjectId,
        chat: &'a SageChatId,
        expected: ProjectionRevision,
        now_millis: i64,
    ) -> Result<Self, StoreError> {
        validate_chat_revision(transaction, project, chat, expected)?;
        Self::begin(transaction, project, chat, now_millis)
    }

    pub(super) fn end_epoch(
        &self,
        session: &SageAgentSessionId,
        epoch: RuntimeEpoch,
        state: &str,
        exit_kind: &str,
    ) -> Result<(), StoreError> {
        ensure_one(
            self.transaction.execute(
                "UPDATE session_runtime_epochs SET state=?3,terminal_at=?4,exit_kind=?5
                 WHERE session_id=?1 AND runtime_epoch=?2",
                params![
                    session.as_str(),
                    epoch.get() as i64,
                    state,
                    self.now_millis,
                    exit_kind
                ],
            )?,
            "runtime epoch",
        )
    }

    pub(super) fn move_session(
        &self,
        session: &SageAgentSessionId,
        stored_revision: i64,
        state: SessionState,
        residency: Residency,
    ) -> Result<EntityRevision, StoreError> {
        let revision = next_revision(stored_revision)?;
        let ended = matches!(
            state,
            SessionState::Closed | SessionState::Failed | SessionState::Incompatible
        );
        ensure_one(
            self.transaction.execute(
                "UPDATE agent_sessions SET state=?2,residency=?3,revision=?4,
                 projection_revision=?5,updated_at=?6,terminal_at=?7 WHERE id=?1",
                params![
                    session.as_str(),
                    state.as_str(),
                    residency.as_str(),
                    revision.get() as i64,
                    self.projection.get() as i64,
                    self.now_millis,
                    ended.then_some(self.now_millis)
                ],
            )?,
            "session",
        )?;
        Ok(revision)
    }

    pub(super) fn remove_head(&self, session: &SageAgentSessionId) -> Result<(), StoreError> {
        self.transaction.execute(
            "DELETE FROM chat_session_heads WHERE session_id=?1",
            [session.as_str()],
        )?;
        Ok(())
    }

    /// Closes a session that runs nothing. It passes through `closing`,
    /// the only state `closed` can follow.
    pub(super) fn close_idle(
        &self,
        session: &SageAgentSessionId,
        stored_revision: i64,
    ) -> Result<(), StoreError> {
        self.remove_head(session)?;
        self.transaction.execute(
            "UPDATE agent_sessions SET state='closing' WHERE id=?1",
            [session.as_str()],
        )?;
        self.move_session(
            session,
            stored_revision,
            SessionState::Closed,
            Residency::Cold,
        )?;
        self.record(session, "sessionTerminal", "closed", serde_json::json!({}))
    }

    /// Records a fact about `session`; `payload` holds what it says beyond
    /// its kind, session and state.
    pub(super) fn record(
        &self,
        session: &SageAgentSessionId,
        kind: &str,
        state: &str,
        mut payload: serde_json::Value,
    ) -> Result<(), StoreError> {
        payload["kind"] = kind.into();
        payload["entityId"] = session.as_str().into();
        payload["state"] = state.into();
        self.write(session).fact(kind, &payload.to_string())
    }

    pub(super) fn record_intent(
        &self,
        session: &SageAgentSessionId,
        epoch: Option<RuntimeEpoch>,
        kind: &str,
        intent: &ClientIntentId,
    ) -> Result<(), StoreError> {
        let payload = serde_json::json!({
            "clientIntentId": intent.as_str(),
            "runtimeEpoch": epoch.map(RuntimeEpoch::get),
        });
        self.record(session, kind, "committed", payload)
    }

    /// Publishes the change as conversation activity, which moves the Chat's
    /// time in the sidebar.
    pub(super) fn publish(&self) -> Result<(), StoreError> {
        self.publish_quietly()?;
        ensure_one(
            self.transaction.execute(
                "UPDATE chats SET updated_at=?2 WHERE id=?1",
                params![self.chat.as_str(), self.now_millis],
            )?,
            "chat",
        )
    }

    /// Publishes housekeeping such as parking or closing, so an idle Chat
    /// keeps its time in the sidebar.
    pub(super) fn publish_quietly(&self) -> Result<(), StoreError> {
        ensure_one(
            self.transaction.execute(
                "UPDATE chats SET projection_revision=?3 WHERE project_id=?1 AND id=?2",
                params![
                    self.project.as_str(),
                    self.chat.as_str(),
                    self.projection.get() as i64
                ],
            )?,
            "chat",
        )
    }

    pub(super) fn created(&self, session: &SageAgentSessionId) -> SessionMutation {
        self.applied(session, None, SessionState::Created, EntityRevision::ZERO)
    }

    pub(super) fn applied(
        &self,
        session: &SageAgentSessionId,
        epoch: Option<RuntimeEpoch>,
        state: SessionState,
        revision: EntityRevision,
    ) -> SessionMutation {
        SessionMutation {
            session_id: session.clone(),
            runtime_epoch: epoch,
            state,
            revision,
            projection_revision: self.projection,
            disposition: MutationDisposition::Applied,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMutation {
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: Option<RuntimeEpoch>,
    pub state: SessionState,
    pub revision: EntityRevision,
    pub projection_revision: ProjectionRevision,
    pub disposition: MutationDisposition,
}

impl SessionMutation {
    /// The stored session, returned when the command was already applied.
    pub(super) fn duplicate(
        session_id: SageAgentSessionId,
        runtime_epoch: Option<RuntimeEpoch>,
        state: SessionState,
        revision: i64,
        projection_revision: i64,
    ) -> Result<Self, StoreError> {
        Ok(Self {
            session_id,
            runtime_epoch,
            state,
            revision: entity_revision_from_i64(revision)?,
            projection_revision: projection_from_i64(projection_revision)?,
            disposition: MutationDisposition::Duplicate,
        })
    }
}

/// Admits an intent built on the `expected` view of the chat. The view stays
/// current across session-neutral changes (notices, titles, activity rows)
/// but not across the latest send-relevant one, and may not be ahead.
pub(super) fn validate_chat_revision(
    transaction: &Transaction<'_>,
    project: &SageProjectId,
    chat: &SageChatId,
    expected: ProjectionRevision,
) -> Result<(), StoreError> {
    let (intent, current): (i64, i64) = transaction
        .maybe(
            "SELECT intent_revision,projection_revision FROM chats WHERE project_id=?1 AND id=?2",
            params![project.as_str(), chat.as_str()],
        )?
        .ok_or(StoreError::Conflict("chat"))?;
    if !admits_projection(
        projection_from_i64(intent)?,
        projection_from_i64(current)?,
        expected,
    ) {
        return Err(StoreError::Conflict("projectionRevision"));
    }
    Ok(())
}

/// The runtime epoch an already recorded `kind` of intent asked for.
pub(super) fn committed_epoch(
    transaction: &Transaction<'_>,
    owner: &RuntimeOwner,
    kind: &str,
    intent: &ClientIntentId,
) -> Result<Option<i64>, StoreError> {
    Ok(transaction.maybe(
        "SELECT json_extract(payload_json,'$.runtimeEpoch') FROM session_facts
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND kind=?4
           AND json_extract(payload_json,'$.clientIntentId')=?5 LIMIT 1",
        params![
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            kind,
            intent.as_str()
        ],
    )?)
}

pub(super) struct StoredSession {
    pub(super) state: SessionState,
    pub(super) revision: i64,
    projection_revision: i64,
}

impl StoredSession {
    pub(super) fn load(
        transaction: &Transaction<'_>,
        owner: &RuntimeOwner,
    ) -> Result<Self, StoreError> {
        let (state, revision, projection_revision): (String, i64, i64) = transaction
            .maybe(
                "SELECT state,revision,projection_revision FROM agent_sessions
                 WHERE project_id=?1 AND chat_id=?2 AND id=?3",
                params![
                    owner.project_id.as_str(),
                    owner.chat_id.as_str(),
                    owner.session_id.as_str()
                ],
            )?
            .ok_or(StoreError::Conflict("session"))?;
        Ok(Self {
            state: SessionState::stored(&state)?,
            revision,
            projection_revision,
        })
    }

    pub(super) fn duplicate(self, owner: &RuntimeOwner) -> Result<SessionMutation, StoreError> {
        SessionMutation::duplicate(
            owner.session_id.clone(),
            Some(owner.runtime_epoch),
            self.state,
            self.revision,
            self.projection_revision,
        )
    }
}
