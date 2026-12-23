//! A session notice that no Turn owns, such as why the runtime stopped
//! before the session's first Turn. It folds into the session's bounded
//! surface row like a harness notice, for the running runtime epoch only.
//! Unlike a Turn, it does not need the session resident or free of an undo:
//! it explains why a Turn could not open, often for exactly those reasons.

use sage_acp_protocol::{
    contract::{ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    intent::session_event::{SessionNotice, SessionScopedEvent},
};

use rusqlite::{OptionalExtension, Transaction, params};
use sage_db::database::Database;

use super::{StoreError, session_surface};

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
