use rusqlite::{OptionalExtension, Transaction, params};

use sage_acp_protocol::{
    contract::{
        ClientIntentId, EntityRevision, ProjectionRevision, RuntimeEpoch, SafeText,
        SageAgentSessionId, SageChatId, SageProjectId, admits_projection,
    },
    intent::{BindingId, ModelId},
    lifecycle::{Residency, SessionState},
    scheduler::RuntimeOwner,
};
use sage_core::limits::LIMITS;

pub const PENDING_CAPABILITIES_JSON: &str = r#"{"schemaVersion":1,"protocolVersion":"pending","newSession":false,"resumeSession":false,"loadSession":false,"closeSession":false,"prompt":false,"cancel":false,"nativeSessionFork":false,"activeTurnSteer":false,"childConversationProjection":false,"childTranscriptRead":false,"collaborationEventProjection":false,"multiRootExtensionSchemaId":null,"modelCount":0,"configCount":0}"#;

use super::{
    MutationDisposition, StoreError,
    chat_change::ChatChange,
    facts::{check_add, commit, entity_revision_from_i64, projection_from_i64},
    session_head::HeadSession,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartSessionCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub binding_id: BindingId,
    pub binding_digest: String,
    pub harness_version: Option<SafeText<128>>,
    pub model_id: Option<ModelId>,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivateSessionCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub artifact_digest: String,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseSessionCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub now_millis: i64,
}

impl CloseSessionCommand {
    pub fn is_for(&self, owner: &RuntimeOwner) -> bool {
        self.project_id == owner.project_id
            && self.chat_id == owner.chat_id
            && self.session_id == owner.session_id
            && self.runtime_epoch == owner.runtime_epoch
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

pub fn start_session(
    connection: &mut rusqlite::Connection,
    command: StartSessionCommand,
) -> Result<SessionMutation, StoreError> {
    validate_start(&command)?;
    let transaction = connection.transaction()?;
    if let Some(duplicate) = super::session_duplicates::start_duplicate(&transaction, &command)? {
        return Ok(duplicate);
    }
    let change = ChatChange::begin_on_view(
        &transaction,
        &command.project_id,
        &command.chat_id,
        command.expected_projection_revision,
        command.now_millis,
    )?;
    let (project, chat) = (command.project_id.as_str(), command.chat_id.as_str());
    let occupied: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2)",
        params![project, chat],
        |row| row.get(0),
    )?;
    if occupied {
        return Err(StoreError::Conflict {
            resource: "chatSessionHead",
        });
    }
    let ended = super::session_head::ended_head(&transaction, project, chat)?;
    let resumed = super::session_head::resumable_conversation(
        &transaction,
        project,
        chat,
        command.binding_id.as_str(),
    )?;
    let session_id = change.install_head(HeadSession {
        binding_id: command.binding_id.as_str(),
        binding_digest: &command.binding_digest,
        harness_version: command.harness_version.as_ref().map(|v| v.as_str()),
        model_id: command.model_id.as_ref().map(|v| v.as_str()),
        native: None,
        resumes_session_id: resumed.as_deref(),
    })?;
    // The Chat goes on from the session it ran last, so on the same binding
    // and model the new session takes over its confirmed config choices.
    if let Some(ended) = ended.filter(|ended| {
        ended.binding_id == command.binding_id.as_str()
            && ended.model_id.as_deref() == command.model_id.as_ref().map(|model| model.as_str())
    }) {
        crate::session_config::choices::copy(&transaction, &ended.session_id, &session_id)?;
    }
    change.record_intent(
        &session_id,
        None,
        "sessionStartIntent",
        &command.client_intent_id,
    )?;
    change.publish()?;
    let started = change.applied(
        &session_id,
        None,
        SessionState::Created,
        EntityRevision::ZERO,
    );
    commit(transaction)?;
    Ok(started)
}

pub fn activate_session(
    connection: &mut rusqlite::Connection,
    command: ActivateSessionCommand,
) -> Result<SessionMutation, StoreError> {
    if !valid_digest(&command.artifact_digest) {
        return Err(StoreError::Corrupt("artifact digest"));
    }
    let transaction = connection.transaction()?;
    if let Some(value) = super::session_duplicates::activation_duplicate(&transaction, &command)? {
        return Ok(value);
    }
    let change = ChatChange::begin_on_view(
        &transaction,
        &command.project_id,
        &command.chat_id,
        command.expected_projection_revision,
        command.now_millis,
    )?;
    let (state,revision):(String,i64)=transaction.query_row("SELECT state,revision FROM agent_sessions WHERE project_id=?1 AND chat_id=?2 AND id=?3",params![command.project_id.as_str(),command.chat_id.as_str(),command.session_id.as_str()],|row|Ok((row.get(0)?,row.get(1)?))).optional()?.ok_or(StoreError::Conflict{resource:"session"})?;
    let target = match state.as_str() {
        "created" => SessionState::Starting,
        "ready" => SessionState::Recovering,
        _ => {
            return Err(StoreError::InvalidTransition {
                resource: "sessionActivation",
            });
        }
    };
    let head:bool=transaction.query_row("SELECT EXISTS(SELECT 1 FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2 AND session_id=?3)",params![command.project_id.as_str(),command.chat_id.as_str(),command.session_id.as_str()],|row|row.get(0))?;
    // Bounded concurrency: at most `operational_live_trees` live
    // epochs exist at once, and never two for one session.
    let (open, open_for_session): (i64, i64) = transaction.query_row(
        "SELECT COUNT(*), COALESCE(SUM(session_id=?1),0) FROM session_runtime_epochs
         WHERE state IN ('starting','running','terminating')",
        [command.session_id.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let capacity_available = open_for_session == 0
        && open < sage_core::limits::LIMITS.process.operational_live_trees as i64;
    let maximum: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(runtime_epoch),0) FROM session_runtime_epochs WHERE session_id=?1",
        [command.session_id.as_str()],
        |row| row.get(0),
    )?;
    if !head
        || !capacity_available
        || maximum.checked_add(1) != Some(command.runtime_epoch.get() as i64)
    {
        return Err(StoreError::Conflict {
            resource: "runtimeEpoch",
        });
    }
    transaction.execute("INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at,exit_kind) VALUES(?1,?2,?3,?4,'starting',?5,?6,NULL,NULL)",params![command.project_id.as_str(),command.chat_id.as_str(),command.session_id.as_str(),command.runtime_epoch.get() as i64,command.artifact_digest,command.now_millis])?;
    let revision = change.move_session(&command.session_id, revision, target, Residency::Hot)?;
    change.record_intent(
        &command.session_id,
        Some(command.runtime_epoch),
        "sessionActivateIntent",
        &command.client_intent_id,
    )?;
    change.publish()?;
    let activated = change.applied(
        &command.session_id,
        Some(command.runtime_epoch),
        target,
        revision,
    );
    commit(transaction)?;
    Ok(activated)
}

pub(super) fn validate_start(command: &StartSessionCommand) -> Result<(), StoreError> {
    if !valid_digest(&command.binding_digest) {
        return Err(StoreError::Corrupt("session binding"));
    }
    Ok(())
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
        .query_row(
            "SELECT intent_revision,projection_revision FROM chats WHERE project_id=?1 AND id=?2",
            params![project.as_str(), chat.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(StoreError::Conflict { resource: "chat" })?;
    if !admits_projection(
        projection_from_i64(intent)?,
        projection_from_i64(current)?,
        expected,
    ) {
        return Err(StoreError::Conflict {
            resource: "projectionRevision",
        });
    }
    Ok(())
}

pub(super) fn ensure_session_capacity(
    transaction: &Transaction<'_>,
    project: &SageProjectId,
    chat: &SageChatId,
) -> Result<(), StoreError> {
    let chat_count: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM agent_sessions WHERE chat_id=?1",
        [chat.as_str()],
        |r| r.get(0),
    )?;
    let project_count: i64 = transaction.query_row(
        "SELECT session_count FROM acp_project_usage WHERE project_id=?1",
        [project.as_str()],
        |r| r.get(0),
    )?;
    let global: i64 = transaction.query_row(
        "SELECT session_count FROM acp_store_usage WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    check_add(
        chat_count,
        1,
        LIMITS.durable.sessions_per_chat,
        "chatSessions",
    )?;
    check_add(
        project_count,
        1,
        LIMITS.durable.sessions_per_project,
        "projectSessions",
    )?;
    check_add(global, 1, LIMITS.durable.sessions_global, "globalSessions")
}

pub(super) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
