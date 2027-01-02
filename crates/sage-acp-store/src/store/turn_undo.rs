//! Undone Turns. Turns and their items are immutable, so Undo records a
//! `turnUndone` fact on the Turn instead: every reader of the visible
//! conversation leaves such a Turn out through [`visible_turn!`], and a
//! harness that cannot drop the Turn from its own thread is rewound on its
//! next launch (see [`pending_thread_rewind`]).

use rusqlite::{Connection, Transaction, params};

use sage_acp_protocol::{
    contract::{
        ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
    },
    scheduler::RuntimeOwner,
};

use super::{
    StoreError,
    facts::{SessionWrite, commit},
    rows::Rows,
    store_error::require,
};

/// SQL predicate: the Turn whose session and id are the given columns has
/// not been undone. The one definition of a visible Turn.
#[macro_export]
macro_rules! visible_turn {
    ($session:literal, $turn:literal) => {
        concat!(
            "NOT EXISTS(SELECT 1 FROM session_facts undone WHERE undone.session_id=",
            $session,
            " AND undone.turn_id=",
            $turn,
            " AND undone.kind='turnUndone')"
        )
    };
}
pub(crate) use crate::visible_turn;

pub(crate) mod fork_rebind;
pub(crate) mod intent;
pub(crate) mod recovery;

const TURN_UNDONE: &str = "turnUndone";

sage_core::text_enum! {
    pub enum UndoneThread {
        /// The harness already dropped the Turn from its own thread.
        Reverted => "reverted",
        /// The next launch resumes the thread at the reply before the Turn.
        Cut => "cut",
        /// The thread holds nothing before the Turn: the next send starts a
        /// fresh native session.
        Restart => "restart",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnUndoneCommand {
    /// The runtime that undid the Turn; until a later one runs a Turn, a
    /// rewind it leaves pending is not yet applied.
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    /// Exact visible suffix, newest first, capped at the renderer's 100 retained turns.
    /// Empty for the legacy last-turn file undo.
    pub rewind_turns: Vec<SageTurnId>,
    /// The harness dropped the Turn from its thread itself.
    pub harness_reverted: bool,
    /// Validated Claude reply UUID; absent only for a proven empty thread.
    pub cut_at: Option<String>,
    pub now_millis: i64,
}

impl TurnUndoneCommand {
    fn turns(&self) -> &[SageTurnId] {
        if self.rewind_turns.is_empty() {
            std::slice::from_ref(&self.turn_id)
        } else {
            &self.rewind_turns
        }
    }

    fn matches_latest(&self, connection: &Connection) -> Result<bool, StoreError> {
        let (project, chat, session, turn) = (
            self.owner.project_id.as_str(),
            self.owner.chat_id.as_str(),
            self.owner.session_id.as_str(),
            self.turn_id.as_str(),
        );
        if self.rewind_turns.is_empty() {
            super::session_surface::is_undoable_turn(connection, project, chat, session, turn)
        } else {
            let suffix = super::rewind::suffix_in(connection, project, chat, session, turn)?;
            Ok(suffix == self.rewind_turns)
        }
    }
}

/// An undo as recorded: what the native thread still needs, and the page
/// revision without the Turn, unless an earlier record already published it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordedUndo {
    pub thread: UndoneThread,
    pub published: Option<ProjectionRevision>,
}

/// Records that the harness undid `turn_id`, and publishes the page without
/// it. A Turn is undone once: repeating the record returns the first one's
/// thread mode and changes nothing. A Turn that is no longer the Chat's
/// latest visible one (a prompt raced the undo) is refused: the harness
/// rewound past a Turn the page still shows.
pub fn record_turn_undone(
    database: &sage_db::database::Database,
    command: &TurnUndoneCommand,
) -> Result<RecordedUndo, StoreError> {
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("turn undo storage"))?;
    let transaction = connection.transaction()?;
    let recorded = record_turn_undone_in(&transaction, command)?;
    commit(transaction)?;
    Ok(recorded)
}

pub(super) fn undo_payload_for(
    command: &TurnUndoneCommand,
    thread: UndoneThread,
    turn: &SageTurnId,
) -> String {
    serde_json::json!({"kind":TURN_UNDONE,"entityId":turn.as_str(),
        "state":"committed","thread":thread.as_str(),
        "runtimeEpoch":command.owner.runtime_epoch.get(),"cutAt":command.cut_at})
    .to_string()
}

pub(super) fn record_turn_undone_in(
    transaction: &Transaction<'_>,
    command: &TurnUndoneCommand,
) -> Result<RecordedUndo, StoreError> {
    let (project, chat, session, turn) = (
        command.owner.project_id.as_str(),
        command.owner.chat_id.as_str(),
        command.owner.session_id.as_str(),
        command.turn_id.as_str(),
    );
    let recorded: Option<String> = transaction.maybe(
        "SELECT json_extract(f.payload_json,'$.thread')
         FROM turns t
         JOIN session_facts f ON f.session_id=t.session_id AND f.turn_id=t.id AND f.kind=?4
         WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id=?3 LIMIT 1",
        params![project, chat, turn, TURN_UNDONE],
    )?;
    if let Some(recorded) = recorded {
        return Ok(RecordedUndo {
            thread: UndoneThread::parse(&recorded)
                .ok_or(StoreError::Corrupt("turn undone thread"))?,
            published: None,
        });
    }
    let suffix_pairs = if command.rewind_turns.is_empty() {
        require(command.matches_latest(transaction)?, "undoneTurn")?;
        vec![(session.to_owned(), command.turn_id.clone())]
    } else {
        let pairs =
            super::rewind::suffix_with_sessions_in(transaction, project, chat, session, turn)?;
        require(
            pairs
                .iter()
                .map(|(_, id)| id)
                .eq(command.rewind_turns.iter()),
            "undoneTurn",
        )?;
        pairs
    };
    let mut pending = intent::pending(transaction, project, chat)?;
    if let Some(pending) = &mut pending {
        pending.command.now_millis = command.now_millis;
        require(pending.command == *command, "undoIntent")?;
        intent::release_reservation(transaction, command)?;
    }
    let thread = if command.harness_reverted {
        UndoneThread::Reverted
    } else if command.cut_at.is_some() {
        UndoneThread::Cut
    } else {
        UndoneThread::Restart
    };
    let write = SessionWrite::begin(transaction, command, command.now_millis)?;
    for (turn_session, turn_id) in &suffix_pairs {
        let turn_write = SessionWrite {
            transaction: write.transaction,
            owner: super::owner::Owner::session(project, chat, turn_session)
                .with_turn(turn_id.as_str()),
            projection: write.projection,
            now_millis: write.now_millis,
        };
        turn_write.fact(TURN_UNDONE, &undo_payload_for(command, thread, turn_id))?;
    }
    write.publish_send_neutral()?;
    if let Some(pending) = pending {
        intent::append_settled(&write, pending.sequence, "committed")?;
    }
    Ok(RecordedUndo {
        thread,
        published: Some(write.projection),
    })
}

/// A harness-initiated turn has no prompt to restore. A runtime checkpoint
/// admits only the latest turn that the current process completed.
pub fn undo_withheld(
    database: &sage_db::database::Database,
    session: &str,
    turn: &str,
    checkpoint_epoch: Option<u64>,
) -> Result<bool, StoreError> {
    let checkpoint_epoch = checkpoint_epoch
        .map(|epoch| i64::try_from(epoch).map_err(|_| StoreError::Corrupt("undo epoch")))
        .transpose()?;
    database
        .connection()
        .one(
            concat!(
                "SELECT (?3 IS NOT NULL AND (u.runtime_epoch<>?3 OR EXISTS(
                   SELECT 1 FROM turns later WHERE later.session_id=u.session_id
                   AND later.runtime_epoch=u.runtime_epoch AND later.ordinal>u.ordinal)))
                 OR NOT ",
                super::prompted_turn!("?1", "?2"),
                " FROM turns u WHERE u.session_id=?1 AND u.id=?2"
            ),
            params![session, turn, checkpoint_epoch],
        )
        .map_err(Into::into)
}

/// The rewind a session's native thread still needs before it takes a
/// prompt: the latest Turn undone without the harness dropping it, until a
/// later runtime than the one that undid it has run a Turn. Every launch
/// applies a pending rewind, so a Turn of a later runtime proves it applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRewind {
    pub turn_id: SageTurnId,
    pub cut_at: Option<String>,
    /// `Cut` or `Restart`; never `Reverted`.
    pub thread: UndoneThread,
    /// The runtime that undid the Turn, which still holds it.
    pub runtime_epoch: u64,
}

impl ThreadRewind {
    pub fn held_by(&self, epoch: RuntimeEpoch) -> bool {
        epoch.get() <= self.runtime_epoch
    }
}

/// A visible, natively correlated Turn in a later runtime proves it applied
/// the rewind. Queued and zero-byte prompts do not clear it. Reads use the
/// Turn indexes and the fact index scoped to each Turn.
pub fn pending_thread_rewind(
    connection: &Connection,
    session: &str,
) -> Result<Option<ThreadRewind>, StoreError> {
    let row: Option<(String, String, Option<i64>, Option<String>)> = connection
        .maybe(
            concat!(
                "SELECT f.turn_id,json_extract(f.payload_json,'$.thread'),
                        json_extract(f.payload_json,'$.runtimeEpoch'), json_extract(f.payload_json,'$.cutAt')
                 FROM turns u JOIN session_facts f
                   ON f.session_id=u.session_id AND f.turn_id=u.id AND f.kind='turnUndone'
                 WHERE u.session_id=?1 AND u.ordinal>COALESCE((SELECT t.ordinal FROM turns t
                     WHERE t.session_id=?1 AND t.delivery_state='correlated' AND ",
                visible_turn!("t.session_id", "t.id"),
                " ORDER BY t.ordinal DESC LIMIT 1),-1)
                 ORDER BY f.sequence DESC LIMIT 1"
            ),
            [session])?;
    let Some((turn, thread, epoch, cut_at)) = row else {
        return Ok(None);
    };
    let thread = UndoneThread::parse(&thread).ok_or(StoreError::Corrupt("turn undone thread"))?;
    // Without the runtime that undid the Turn, no runtime can be shown not
    // to hold it: the read fails, and with it every prepare in the session.
    let epoch = epoch.ok_or(StoreError::Corrupt("undo epoch"))?;
    let runtime_epoch = u64::try_from(epoch).map_err(|_| StoreError::Corrupt("undo epoch"))?;
    let latest_epoch: i64 = connection.one(
        "SELECT COALESCE(MAX(runtime_epoch),0) FROM turns WHERE session_id=?1 AND delivery_state='correlated'",
        [session])?;
    if thread == UndoneThread::Reverted || latest_epoch > epoch {
        return Ok(None);
    }
    Ok(Some(ThreadRewind {
        turn_id: SageTurnId::parse(turn).map_err(|_| StoreError::Corrupt("undone turn id"))?,
        thread,
        cut_at,
        runtime_epoch,
    }))
}

/// The rewind the next launch of `session` applies: its own, or the one an
/// earlier session left, while no Turn has run since on the thread they share.
pub fn unapplied_thread_rewind(
    connection: &Connection,
    session: &str,
) -> Result<Option<ThreadRewind>, StoreError> {
    let mut session = session.to_owned();
    loop {
        if let Some(rewind) = pending_thread_rewind(connection, &session)? {
            return Ok(Some(rewind));
        }
        let earlier: Option<String> = connection.maybe(
            "SELECT s.resumes_session_id FROM agent_sessions s
             WHERE s.id=?1 AND s.resumes_session_id IS NOT NULL
               AND NOT EXISTS(SELECT 1 FROM turns t
                              WHERE t.session_id=s.id AND t.delivery_state='correlated')",
            [&session],
        )?;
        match earlier {
            Some(earlier) => session = earlier,
            None => return Ok(None),
        }
    }
}
