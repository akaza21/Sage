use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId},
    lifecycle::SessionState,
    scheduler::RuntimeOwner,
};

use super::{
    StoreError,
    facts::{parse, positive},
    rows::Rows,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecoveryCandidate {
    pub owner: RuntimeOwner,
    pub session_state: SessionState,
}

pub(crate) fn load_recovery_candidates(
    connection: &rusqlite::Connection,
) -> Result<Vec<RecoveryCandidate>, StoreError> {
    let live_tree_limit = sage_core::limits::LIMITS.process.operational_live_trees as usize;
    let rows: Vec<(String, String, String, String, i64)> = connection.rows(
        "SELECT s.project_id, s.chat_id, s.id, s.state, e.runtime_epoch
         FROM session_runtime_epochs e
         JOIN agent_sessions s ON s.id=e.session_id
         WHERE e.state IN ('starting','running','terminating')
         ORDER BY e.started_at, s.id
         LIMIT ?1",
        [live_tree_limit as i64 + 1],
    )?;
    if rows.len() > live_tree_limit {
        return Err(StoreError::Corrupt(
            "live runtime trees exceed the bounded limit",
        ));
    }
    rows.into_iter()
        .map(|(project, chat, session, state, epoch)| {
            Ok(RecoveryCandidate {
                owner: RuntimeOwner {
                    project_id: parse(project, SageProjectId::parse, "project id")?,
                    chat_id: parse(chat, SageChatId::parse, "chat id")?,
                    session_id: parse(session, SageAgentSessionId::parse, "session id")?,
                    runtime_epoch: positive(epoch, RuntimeEpoch::new, "runtime epoch")?,
                },
                session_state: SessionState::parse(&state)
                    .ok_or(StoreError::Corrupt("session state"))?,
            })
        })
        .collect()
}
