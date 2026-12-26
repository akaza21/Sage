use rusqlite::params;

use sage_acp_protocol::{
    contract::{
        ClientIntentId, ProjectionRevision, SafeText, SageAgentSessionId, SageChatId, SageProjectId,
    },
    intent::{BindingId, ModelId},
    lifecycle::{Residency, SessionState},
    scheduler::RuntimeOwner,
};

use super::{
    StoreError,
    chat_change::{ChatChange, SessionMutation, StoredSession},
    facts::{commit, owner_params},
    rows::Rows,
    session_head::{HeadSession, install_head},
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
    pub owner: RuntimeOwner,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub artifact_digest: String,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseSessionCommand {
    pub owner: RuntimeOwner,
    pub expected_projection_revision: ProjectionRevision,
    pub client_intent_id: ClientIntentId,
    pub now_millis: i64,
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
    let occupied: bool = transaction.one(
        "SELECT EXISTS(SELECT 1 FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2)",
        params![project, chat],
    )?;
    if occupied {
        return Err(StoreError::Conflict("chatSessionHead"));
    }
    let ended = super::session_head::ended_head(&transaction, project, chat)?;
    let resumed = super::session_head::resumable_conversation(
        &transaction,
        project,
        chat,
        command.binding_id.as_str(),
    )?;
    let session_id = install_start(&change, &command, resumed.as_deref())?;
    // The Chat goes on from the session it ran last, so on the same binding
    // and model the new session takes over its confirmed config choices.
    if let Some(ended) = ended.filter(|ended| {
        ended.binding_id == command.binding_id.as_str()
            && ended.model_id.as_deref() == command.model_id.as_ref().map(|model| model.as_str())
    }) {
        crate::session_config::choices::copy(&transaction, &ended.session_id, &session_id)?;
    }
    let started = finish_start(&change, &command, &session_id)?;
    commit(transaction)?;
    Ok(started)
}

pub(super) fn install_start(
    change: &ChatChange<'_>,
    start: &StartSessionCommand,
    resumes_session_id: Option<&str>,
) -> Result<SageAgentSessionId, StoreError> {
    install_head(
        change,
        HeadSession {
            binding_id: start.binding_id.as_str(),
            binding_digest: &start.binding_digest,
            harness_version: start.harness_version.as_ref().map(|v| v.as_str()),
            model_id: start.model_id.as_ref().map(|v| v.as_str()),
            native: None,
            resumes_session_id,
        },
    )
}

pub(super) fn finish_start(
    change: &ChatChange<'_>,
    start: &StartSessionCommand,
    session: &SageAgentSessionId,
) -> Result<SessionMutation, StoreError> {
    change.record_intent(session, None, "sessionStartIntent", &start.client_intent_id)?;
    change.publish()?;
    Ok(change.created(session))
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
        &command.owner.project_id,
        &command.owner.chat_id,
        command.expected_projection_revision,
        command.now_millis,
    )?;
    let stored = StoredSession::load(&transaction, &command.owner)?;
    let target = match stored.state {
        SessionState::Created => SessionState::Starting,
        SessionState::Ready => SessionState::Recovering,
        _ => return Err(StoreError::InvalidTransition("sessionActivation")),
    };
    let head:bool=transaction.one("SELECT EXISTS(SELECT 1 FROM chat_session_heads WHERE project_id=?1 AND chat_id=?2 AND session_id=?3)",params![command.owner.project_id.as_str(),command.owner.chat_id.as_str(),command.owner.session_id.as_str()])?;
    // Bounded concurrency: at most `operational_live_trees` live
    // epochs exist at once, and never two for one session.
    let (open, open_for_session): (i64, i64) = transaction.one(
        "SELECT COUNT(*), COALESCE(SUM(session_id=?1),0) FROM session_runtime_epochs
         WHERE state IN ('starting','running','terminating')",
        [command.owner.session_id.as_str()],
    )?;
    let capacity_available = open_for_session == 0
        && open < sage_core::limits::LIMITS.process.operational_live_trees as i64;
    let maximum: i64 = transaction.one(
        "SELECT COALESCE(MAX(runtime_epoch),0) FROM session_runtime_epochs WHERE session_id=?1",
        [command.owner.session_id.as_str()],
    )?;
    if !head
        || !capacity_available
        || maximum.checked_add(1) != Some(command.owner.runtime_epoch.get() as i64)
    {
        return Err(StoreError::Conflict("runtimeEpoch"));
    }
    transaction.execute("INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at,terminal_at,exit_kind) VALUES(?1,?2,?3,?4,'starting',?5,?6,NULL,NULL)",owner_params![command.owner, command.artifact_digest, command.now_millis])?;
    let revision = change.move_session(
        &command.owner.session_id,
        stored.revision,
        target,
        Residency::Hot,
    )?;
    change.record_intent(
        &command.owner.session_id,
        Some(command.owner.runtime_epoch),
        "sessionActivateIntent",
        &command.client_intent_id,
    )?;
    change.publish()?;
    let activated = change.applied(
        &command.owner.session_id,
        Some(command.owner.runtime_epoch),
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

pub(super) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
