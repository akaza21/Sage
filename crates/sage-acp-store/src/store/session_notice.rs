//! A session notice that no Turn owns, such as why the runtime stopped
//! before the session's first Turn. It folds into the session's bounded
//! surface row like a harness notice, for the running runtime epoch only.
//! Unlike a Turn, it does not need the session resident or free of an undo:
//! it explains why a Turn could not open, often for exactly those reasons.

use sage_acp_protocol::{
    contract::{
        ProjectionRevision, RequiredText, RuntimeEpoch, SageAgentSessionId, SageChatId,
        SageProjectId,
    },
    intent::session_event::{SessionNotice, SessionNoticeLevel, SessionScopedEvent},
};

use rusqlite::{OptionalExtension, Transaction, params};
use sage_db::database::Database;

use super::{RecoveryCandidate, StoreError, session_surface, terminalize::OPEN_TURNS};

const AGENT_ENDED: &str = "The agent sent something Sage could not read, so Sage ended the agent and any commands it left running. Your next message continues this conversation.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionNoticeCommand {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub notice: SessionNotice,
    pub now_millis: i64,
}

/// The projection revision the notice was published at, or zero when the
/// same notice was already shown.
pub fn record_session_notice(
    connection: &mut rusqlite::Connection,
    command: &SessionNoticeCommand,
) -> Result<ProjectionRevision, StoreError> {
    let transaction = connection.transaction()?;
    let owner = [
        command.project_id.as_str(),
        command.chat_id.as_str(),
        command.session_id.as_str(),
    ];
    require_running_epoch(&transaction, owner, command.runtime_epoch)?;
    let published = session_surface::notice_in(
        &transaction,
        owner,
        command.runtime_epoch.get(),
        &session_surface::SessionEventCommand {
            event: SessionScopedEvent::Notice(command.notice.clone()),
            now_millis: command.now_millis,
        },
    )?;
    transaction
        .commit()
        .map_err(|_| StoreError::CommitUnknown)?;
    Ok(published.unwrap_or(ProjectionRevision::ZERO))
}

pub fn store_session_notice(
    database: &Database,
    command: &SessionNoticeCommand,
) -> Result<ProjectionRevision, StoreError> {
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Conflict {
            resource: "sessionNotice",
        })?;
    record_session_notice(&mut connection, command)
}

pub fn clear_own_notices(database: &Database, chat: &SageChatId) -> Result<(), StoreError> {
    database
        .write_connection()
        .map_err(|_| StoreError::Conflict {
            resource: "sessionNotice",
        })?
        .execute(
            "UPDATE acp_session_surfaces
             SET revision=revision+1, surface_json=json_set(surface_json,'$.notices',
               json((SELECT json_group_array(json(value)) FROM json_each(surface_json,'$.notices')
                WHERE json_extract(value,'$.source') IS NOT NULL)))
             WHERE chat_id=?1 AND EXISTS(SELECT 1 FROM json_each(surface_json,'$.notices')
               WHERE json_extract(value,'$.source') IS NULL)",
            [chat.as_str()],
        )?;
    Ok(())
}

pub(crate) fn note_agent_ended(
    transaction: &Transaction<'_>,
    candidate: &RecoveryCandidate,
    now_millis: i64,
) -> Result<(), StoreError> {
    let turn_says_it = transaction.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND runtime_epoch=?2 AND ({OPEN_TURNS} OR (state='cancelled' AND ordinal=(SELECT MAX(ordinal) FROM turns WHERE session_id=?1))))"
        ),
        params![
            candidate.session_id.as_str(),
            candidate.runtime_epoch.get() as i64
        ],
        |row| row.get::<_, bool>(0),
    )?;
    if turn_says_it {
        return Ok(());
    }
    let text = RequiredText::new("text", AGENT_ENDED)
        .map_err(|_| StoreError::Corrupt("session notice"))?;
    session_surface::notice_in(
        transaction,
        [
            candidate.project_id.as_str(),
            candidate.chat_id.as_str(),
            candidate.session_id.as_str(),
        ],
        candidate.runtime_epoch.get(),
        &session_surface::SessionEventCommand {
            event: SessionScopedEvent::Notice(SessionNotice {
                identity: None,
                level: SessionNoticeLevel::Warning,
                diagnostic: false,
                text,
                source: None,
                usage_limit: None,
            }),
            now_millis,
        },
    )?;
    Ok(())
}

/// `runtime_epoch` is the running epoch of this chat's session.
fn require_running_epoch(
    transaction: &Transaction<'_>,
    [project, chat, session]: [&str; 3],
    runtime_epoch: RuntimeEpoch,
) -> Result<(), StoreError> {
    transaction
        .query_row(
            "SELECT 1 FROM agent_sessions s
             JOIN session_runtime_epochs e ON e.session_id=s.id AND e.state='running'
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3 AND e.runtime_epoch=?4",
            params![project, chat, session, runtime_epoch.get() as i64],
            |_| Ok(()),
        )
        .optional()?
        .ok_or(StoreError::Conflict {
            resource: "sessionEpoch",
        })
}
