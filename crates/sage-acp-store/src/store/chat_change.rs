use rusqlite::{Transaction, params};

use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectionRevision, RuntimeEpoch, SageAgentSessionId,
        SageChatId, SageProjectId,
    },
    lifecycle::{Residency, SessionState},
};

use super::{
    MutationDisposition, StoreError,
    facts::{append_fact_payload, ensure_one, entity_revision_from_i64, next_projection_revision},
    sessions::{SessionMutation, validate_chat_revision},
    state::session_state_text,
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
        let revision = entity_revision_from_i64(stored_revision)?
            .next()
            .map_err(|_| StoreError::CounterExhausted)?;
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
                    session_state_text(state),
                    match residency {
                        Residency::Hot => "hot",
                        Residency::Cold => "cold",
                    },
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
        append_fact_payload(
            self.transaction,
            self.project.as_str(),
            self.chat.as_str(),
            session.as_str(),
            None,
            kind,
            &payload.to_string(),
            self.projection,
            self.now_millis,
        )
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
