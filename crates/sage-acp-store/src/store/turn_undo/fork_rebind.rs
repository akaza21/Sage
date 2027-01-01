//! Atomic fork-and-rebind conversation rewind across continuation session chains.

use rusqlite::params;
use sage_acp_protocol::{
    contract::{ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageTurnId},
    intent::ExternalId,
    scheduler::RuntimeOwner,
};
use sage_db::database::Database;

use super::{TURN_UNDONE, UndoneThread};
use crate::store::{
    StoreError,
    chat_change::ChatChange,
    facts::{SessionWrite, commit, parse, positive},
    owner::Owner,
    rewind,
    rows::{Rows, row},
    session_head::{HeadSession, NativeThread, install_head},
    store_error::require,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkRewindCommand {
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    pub rewind_turns: Vec<SageTurnId>,
    /// Newly forked truncated external session ID, or `None` for a clean `T0` restart.
    pub new_external_session_id: Option<ExternalId>,
    pub now_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedForkRewind {
    pub new_session_id: SageAgentSessionId,
    pub thread: UndoneThread,
    pub published: Option<ProjectionRevision>,
}

row! {
    struct HeadRow {
        binding_id: String,
        binding_digest: String,
        harness_version: Option<String>,
        model_id: Option<String>,
        external_session_id: Option<String>,
        capabilities_json: String,
        state: String,
        revision: i64,
        resumes_session_id: Option<String>,
    }
}

/// Reads a turn's durable `nativeTurnTarget` id within a chat (e.g. original
/// Claude UUID for imported sessions), regardless of which session in the
/// continuation chain owns the turn.
pub fn load_native_turn_id(
    database: &Database,
    project: &str,
    chat: &str,
    turn: &str,
) -> Result<Option<String>, StoreError> {
    rewind::native_turn_id_in(&database.read_connection(), project, chat, turn)
}

/// Atomically marks the validated visible suffix across the continuation chain
/// undone (`reverted`), closes the previous head session (ending any open
/// runtime epoch), installs the new cold head (either linked via
/// `resumes_session_id` to the newly forked external session, or a fresh cold
/// `created` head for a `T0` restart), copies confirmed config choices, and
/// publishes the new chat projection revision.
pub fn record_fork_rewind(
    database: &Database,
    command: &ForkRewindCommand,
) -> Result<RecordedForkRewind, StoreError> {
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("fork rewind storage"))?;
    let tx = connection.transaction()?;
    let project = command.owner.project_id.as_str();
    let chat = command.owner.chat_id.as_str();
    let old_head = &command.owner.session_id;
    let turn = command.turn_id.as_str();

    if let Some((existing_head, thread_raw)) = tx.maybe::<(String, String)>(
        "SELECT h.session_id,json_extract(f.payload_json,'$.thread')
         FROM chat_session_heads h
         JOIN session_facts f ON f.session_id=h.session_id AND f.kind='sessionForkRewound'
         WHERE h.project_id=?1 AND h.chat_id=?2
           AND json_extract(f.payload_json,'$.replacesSessionId')=?3
           AND json_extract(f.payload_json,'$.turnId')=?4
         LIMIT 1",
        params![project, chat, old_head.as_str(), turn],
    )? {
        return Ok(RecordedForkRewind {
            new_session_id: parse(existing_head, SageAgentSessionId::parse, "fork rewind head")?,
            thread: UndoneThread::parse(&thread_raw)
                .ok_or(StoreError::Corrupt("fork rewind thread"))?,
            published: None,
        });
    }

    require(!command.rewind_turns.is_empty(), "forkRewindTurns")?;
    super::intent::ensure_settled_in(&tx, project, chat)?;

    let suffix = rewind::suffix_with_sessions_in(&tx, project, chat, old_head.as_str(), turn)?;
    require(
        suffix
            .iter()
            .map(|(_, id)| id)
            .eq(command.rewind_turns.iter()),
        "forkRewindTurns",
    )?;

    let head: HeadRow = tx
        .maybe(
            "SELECT s.binding_id,s.binding_digest,s.harness_version,s.model_id,
                    s.external_session_id,s.capabilities_json,s.state,s.revision,
                    s.resumes_session_id
             FROM agent_sessions s
             JOIN chat_session_heads h ON h.session_id=s.id
             WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3",
            params![project, chat, old_head.as_str()],
        )?
        .ok_or(StoreError::Conflict("forkRewindHead"))?;
    require(
        matches!(head.state.as_str(), "ready" | "active" | "created"),
        "forkRewindState",
    )?;

    let change = ChatChange::begin_for(&tx, &command.owner, command.now_millis)?;
    let epoch_val = command.owner.runtime_epoch.get();
    for (turn_session, turn_id) in &suffix {
        let payload = serde_json::json!({
            "kind": TURN_UNDONE,
            "entityId": turn_id.as_str(),
            "state": "committed",
            "thread": UndoneThread::Reverted.as_str(),
            "runtimeEpoch": epoch_val,
            "cutAt": serde_json::Value::Null,
        })
        .to_string();
        let turn_write = SessionWrite {
            transaction: change.transaction,
            owner: Owner::session(project, chat, turn_session).with_turn(turn_id.as_str()),
            projection: change.projection,
            now_millis: change.now_millis,
        };
        turn_write.fact(TURN_UNDONE, &payload)?;
    }

    if let Some((open_epoch, open_state)) = tx.maybe::<(i64, String)>(
        "SELECT runtime_epoch,state FROM session_runtime_epochs
         WHERE session_id=?1 AND state IN ('starting','running','terminating')
         LIMIT 1",
        [old_head.as_str()],
    )? {
        require(
            matches!(open_state.as_str(), "running" | "terminating"),
            "forkRewindEpoch",
        )?;
        let epoch = positive(open_epoch, RuntimeEpoch::new, "fork rewind epoch")?;
        change.end_epoch(old_head, epoch, "exited", "forkRewind")?;
    }

    change.close_idle(old_head, head.revision)?;

    let (thread, native, resumes_target) = match &command.new_external_session_id {
        Some(new_ext) => {
            let resumes = if head.external_session_id.is_some() {
                Some(old_head.as_str())
            } else {
                head.resumes_session_id.as_deref()
            };
            (
                UndoneThread::Reverted,
                Some(NativeThread {
                    external_session_id: new_ext.as_str(),
                    capabilities_json: &head.capabilities_json,
                }),
                resumes,
            )
        }
        None => (UndoneThread::Restart, None, None),
    };

    let new_session_id = install_head(
        &change,
        HeadSession {
            binding_id: &head.binding_id,
            binding_digest: &head.binding_digest,
            harness_version: head.harness_version.as_deref(),
            model_id: head.model_id.as_deref(),
            native,
            resumes_session_id: resumes_target,
        },
    )?;

    crate::session_config::choices::copy(&tx, old_head, &new_session_id)?;

    let fact_payload = serde_json::json!({
        "replacesSessionId": old_head.as_str(),
        "turnId": turn,
        "thread": thread.as_str(),
        "restarted": command.new_external_session_id.is_none(),
    });
    change.record(
        &new_session_id,
        "sessionForkRewound",
        "committed",
        fact_payload,
    )?;
    change.publish()?;
    let published = change.projection;
    commit(tx)?;

    Ok(RecordedForkRewind {
        new_session_id,
        thread,
        published: Some(published),
    })
}
