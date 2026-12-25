//! Bounded title state in the immutable fact ledger. Only the latest fact is
//! authoritative: at most one pending retry per chat, and three admitted tries.
//! Busy admission adds at most one initial pending fact. Each admitted try adds
//! a claim and at most one preemption fact (at most six facts for the chat).
//! Claims fail closed on errors or process exit; only foreground preemption
//! explicitly returns a claim to pending.
use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_protocol::{contract::SageTurnId, scheduler::RuntimeOwner};
use sage_db::database::Database;

use super::{StoreError, facts};

const CLAIM: &str = "chatTitleAttempt";
const LIVE_TURN_STATES: &str = "'queued','sending','running','waitingModel','waitingTool','waitingApproval','waitingUser','completed'";
// Every title marker is anchored to the first exchange. This lookup seeks
// idx_session_facts_turn rather than scanning the whole Chat fact history.
pub(super) const LATEST_SQL: &str =
    "SELECT session_id,json_extract(payload_json,'$.state'),json_extract(payload_json,'$.token'),
         COALESCE(json_extract(payload_json,'$.tries'),3) FROM session_facts
         WHERE session_id=?1 AND turn_id=?2 AND kind=?3 ORDER BY sequence DESC LIMIT 1";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClaimTiming {
    TurnStarted,
    TurnCompleted,
}

pub struct TitleAttempt {
    pub owner: RuntimeOwner,
    pub anchor: SageTurnId,
    completed_turn: SageTurnId,
    pub token: String,
    pub input: String,
    title: String,
    source: String,
    tries: u8,
    requires_completed: bool,
}

impl TitleAttempt {
    pub fn requires_completed(&self) -> bool {
        self.requires_completed
    }
}

pub enum TitleClaim {
    Pending,
    Stopped,
    Started(Box<TitleAttempt>),
}

pub fn claim_started(
    database: &Database,
    owner: RuntimeOwner,
    started_turn: SageTurnId,
    admitted: bool,
) -> Result<TitleClaim, StoreError> {
    claim_with_timing(
        database,
        owner,
        started_turn,
        admitted,
        ClaimTiming::TurnStarted,
    )
}

pub fn claim(
    database: &Database,
    owner: RuntimeOwner,
    completed_turn: SageTurnId,
    admitted: bool,
) -> Result<TitleClaim, StoreError> {
    claim_with_timing(
        database,
        owner,
        completed_turn,
        admitted,
        ClaimTiming::TurnCompleted,
    )
}

fn claim_with_timing(
    database: &Database,
    owner: RuntimeOwner,
    turn_id: SageTurnId,
    admitted: bool,
    timing: ClaimTiming,
) -> Result<TitleClaim, StoreError> {
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("title storage"))?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row: Option<(String, String)> = transaction
        .query_row(
            "SELECT title,title_source FROM chats c WHERE project_id=?1 AND id=?2
         AND title_source IN ('default','prompt')
         AND EXISTS(SELECT 1 FROM chat_tabs WHERE project_id=c.project_id AND chat_id=c.id)",
            params![owner.project_id.as_str(), owner.chat_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((title, source)) = row else {
        return Ok(TitleClaim::Stopped);
    };
    let first_sql = match timing {
        ClaimTiming::TurnStarted => format!(
            "SELECT t.id FROM turns t WHERE t.project_id=?1 AND t.chat_id=?2
          AND t.state IN ({LIVE_TURN_STATES}) AND {} AND {}
          ORDER BY t.created_at,t.ordinal,t.id LIMIT 1",
            super::turn_undo::visible_turn!("t.session_id", "t.id"),
            super::prompted_turn!("t.session_id", "t.id"),
        ),
        ClaimTiming::TurnCompleted => concat!(
            "SELECT t.id FROM turns t WHERE t.project_id=?1 AND t.chat_id=?2
          AND t.state='completed' AND ",
            super::prompted_turn!("t.session_id", "t.id"),
            " ORDER BY t.created_at,t.ordinal,t.id LIMIT 1"
        )
        .to_owned(),
    };
    let first: Option<String> = transaction
        .query_row(
            &first_sql,
            params![owner.project_id.as_str(), owner.chat_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    let Some(first) = first else {
        return Ok(TitleClaim::Stopped);
    };
    let previous = latest(&transaction, &owner, &first)?;
    if timing == ClaimTiming::TurnStarted && turn_id.as_str() != first {
        let retryable = previous.as_ref().is_some_and(|previous| {
            previous.session == owner.session_id.as_str() && previous.pending && previous.tries < 3
        });
        return Ok(if retryable {
            TitleClaim::Pending
        } else {
            TitleClaim::Stopped
        });
    }
    let tries = match &previous {
        Some(previous) => {
            if previous.session != owner.session_id.as_str()
                || !previous.pending
                || previous.tries >= 3
            {
                return Ok(TitleClaim::Stopped);
            }
            // Repeated busy completions do not append facts or spend tries.
            if !admitted {
                return Ok(TitleClaim::Pending);
            }
            previous.tries
        }
        None => 0,
    };
    if previous.is_none() && turn_id.as_str() != first {
        return Ok(TitleClaim::Stopped);
    }
    let anchor = SageTurnId::parse(first).map_err(|_| StoreError::Corrupt("title anchor"))?;
    let attempt = TitleAttempt {
        owner,
        completed_turn: turn_id,
        anchor,
        token: uuid::Uuid::new_v4().to_string(),
        input: String::new(),
        title,
        source,
        tries: tries + u8::from(admitted),
        requires_completed: timing == ClaimTiming::TurnCompleted,
    };
    if !anchor_valid(&transaction, &attempt)? {
        return Ok(TitleClaim::Stopped);
    }
    // SQLite clips the first user prompt before it crosses the native boundary.
    // Auto-titles summarize only the user's first message, never assistant replies/refusals.
    let user: Option<String> = transaction
        .query_row(
            "SELECT substr(json_extract(payload_json,'$.payload.text'),1,2048) FROM items
             WHERE turn_id=?1 AND session_id=?2 AND origin='primary' AND kind='text'
             AND lifecycle='completed' AND ordinal=0 ORDER BY ordinal ASC LIMIT 1",
            params![attempt.anchor.as_str(), attempt.owner.session_id.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(user) = user else {
        return Ok(TitleClaim::Stopped);
    };
    if user.trim().is_empty() {
        return Ok(TitleClaim::Stopped);
    }
    let mut attempt = attempt;
    let pictures: u32 = transaction.query_row(
        "SELECT count(*) FROM items WHERE turn_id=?1 AND session_id=?2 AND origin='primary'
         AND kind='image' AND json_extract(payload_json,'$.payload.source')='user'",
        params![attempt.anchor.as_str(), attempt.owner.session_id.as_str()],
        |row| row.get(0),
    )?;
    let attached = if pictures == 0 {
        String::new()
    } else {
        format!(" It came with {pictures} attached picture(s), left out here.")
    };
    attempt.input = format!(
        "Name the chat that starts with the message below. Do not answer it.{attached}\n\nUser:\n{}",
        prefix(&user, 2000)
    );
    append_state(
        &transaction,
        &attempt,
        if admitted { "claimed" } else { "pending" },
    )?;
    transaction.commit()?;
    Ok(if admitted {
        TitleClaim::Started(Box::new(attempt))
    } else {
        TitleClaim::Pending
    })
}

struct AttemptState {
    session: String,
    pending: bool,
    token: String,
    tries: u8,
}

fn latest(
    connection: &Connection,
    owner: &RuntimeOwner,
    anchor: &str,
) -> Result<Option<AttemptState>, StoreError> {
    Ok(connection
        .query_row(
            LATEST_SQL,
            params![owner.session_id.as_str(), anchor, CLAIM],
            |row| {
                Ok(AttemptState {
                    session: row.get(0)?,
                    pending: row.get::<_, String>(1)? == "pending",
                    token: row.get(2)?,
                    tries: row.get(3)?,
                })
            },
        )
        .optional()?)
}

fn append_state(
    transaction: &rusqlite::Transaction<'_>,
    attempt: &TitleAttempt,
    state: &str,
) -> Result<(), StoreError> {
    let payload =
        serde_json::json!({"state":state,"token":attempt.token,"tries":attempt.tries}).to_string();
    // Claiming is invisible metadata and does not invalidate a racing send.
    let current: i64 = transaction.query_row(
        "SELECT projection_revision FROM chats WHERE id=?1",
        [attempt.owner.chat_id.as_str()],
        |row| row.get(0),
    )?;
    let revision = facts::projection_from_i64(current)?;
    facts::append_fact_payload(
        transaction,
        attempt.owner.project_id.as_str(),
        attempt.owner.chat_id.as_str(),
        attempt.owner.session_id.as_str(),
        Some(attempt.anchor.as_str()),
        CLAIM,
        &payload,
        revision,
        sage_core::time::now_millis(),
    )?;
    Ok(())
}

pub fn preempt(database: &Database, attempt: &TitleAttempt) -> Result<bool, StoreError> {
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("title storage"))?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let pending = attempt.tries < 3 && valid_in(&transaction, attempt)?;
    if pending {
        append_state(&transaction, attempt, "pending")?;
    }
    transaction.commit()?;
    Ok(pending)
}

/// A following turn may finish while cancellation is still cleaning up.
/// Its durable completion is the retry signal; no waiting intent is retained.
pub fn next_completion(
    database: &Database,
    attempt: &TitleAttempt,
) -> Result<Option<SageTurnId>, StoreError> {
    let sql = if attempt.requires_completed {
        "SELECT id FROM turns WHERE session_id=?1 AND runtime_epoch=?2 AND state='completed'
         AND ordinal > (SELECT ordinal FROM turns WHERE id=?3)
         ORDER BY ordinal DESC LIMIT 1"
    } else {
        "SELECT id FROM turns WHERE session_id=?1 AND runtime_epoch=?2 AND state='completed'
         AND ordinal >= (SELECT ordinal FROM turns WHERE id=?3)
         ORDER BY ordinal DESC LIMIT 1"
    };
    let next: Option<String> = database
        .connection()
        .query_row(
            sql,
            params![
                attempt.owner.session_id.as_str(),
                attempt.owner.runtime_epoch.get() as i64,
                attempt.completed_turn.as_str()
            ],
            |row| row.get(0),
        )
        .optional()?;
    next.map(|id| SageTurnId::parse(id).map_err(|_| StoreError::Corrupt("title retry turn")))
        .transpose()
}

pub(crate) fn prefix(text: &str, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

// Runtime ownership belongs to the running epoch. The first exchange belongs
// to the session history and remains eligible after a park and reactivation.
fn anchor_valid(connection: &Connection, attempt: &TitleAttempt) -> Result<bool, StoreError> {
    let state_predicate = if attempt.requires_completed {
        "t.state='completed'".to_owned()
    } else {
        format!("t.state IN ({LIVE_TURN_STATES})")
    };
    let sql = format!(
        "SELECT EXISTS(SELECT 1 FROM chats c
         JOIN chat_session_heads h ON h.project_id=c.project_id AND h.chat_id=c.id
         JOIN agent_sessions s ON s.id=h.session_id
         JOIN session_runtime_epochs e ON e.session_id=s.id
         JOIN turns t ON t.session_id=s.id
         WHERE c.project_id=?1 AND c.id=?2 AND s.id=?3 AND e.runtime_epoch=?4
         AND s.state IN ('ready','active') AND e.state='running'
         AND t.id=?5 AND {state_predicate} AND {} AND c.title=?6 AND c.title_source=?7
         AND EXISTS(SELECT 1 FROM chat_tabs WHERE project_id=c.project_id AND chat_id=c.id))",
        super::turn_undo::visible_turn!("t.session_id", "t.id")
    );
    Ok(connection.query_row(
        &sql,
        params![
            attempt.owner.project_id.as_str(),
            attempt.owner.chat_id.as_str(),
            attempt.owner.session_id.as_str(),
            attempt.owner.runtime_epoch.get() as i64,
            attempt.anchor.as_str(),
            attempt.title,
            attempt.source
        ],
        |row| row.get(0),
    )?)
}

pub fn valid(database: &Database, attempt: &TitleAttempt) -> Result<bool, StoreError> {
    valid_in(&database.connection(), attempt)
}

fn valid_in(connection: &Connection, attempt: &TitleAttempt) -> Result<bool, StoreError> {
    Ok(anchor_valid(connection, attempt)?
        && latest(connection, &attempt.owner, attempt.anchor.as_str())?.is_some_and(|state| {
            state.session == attempt.owner.session_id.as_str()
                && !state.pending
                && state.token == attempt.token
        }))
}

pub fn apply(
    database: &Database,
    attempt: &TitleAttempt,
    raw: &str,
) -> Result<Option<sage_acp_protocol::contract::ProjectionRevision>, StoreError> {
    let Some(title) = sage_acp_core::generated_title(raw) else {
        return Ok(None);
    };
    apply_existing(database, attempt, &title)
}

pub fn apply_existing(
    database: &Database,
    attempt: &TitleAttempt,
    raw: &str,
) -> Result<Option<sage_acp_protocol::contract::ProjectionRevision>, StoreError> {
    let Some(title) = sage_acp_core::harness_title(raw) else {
        return Ok(None);
    };
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("title storage"))?;
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if !valid_in(&transaction, attempt)? {
        return Ok(None);
    }
    let now = sage_core::time::now_millis();
    crate::chat_title::apply_harness_title_in(
        &transaction,
        attempt.owner.project_id.as_str(),
        attempt.owner.chat_id.as_str(),
        sage_acp_core::chat_display_title(&title),
        now,
    )?;
    let revision = facts::next_projection_revision(
        &transaction,
        attempt.owner.project_id.as_str(),
        attempt.owner.chat_id.as_str(),
    )?;
    facts::publish_send_neutral_projection(
        &transaction,
        attempt.owner.project_id.as_str(),
        attempt.owner.chat_id.as_str(),
        attempt.owner.session_id.as_str(),
        revision,
        now,
    )?;
    transaction.commit()?;
    Ok(Some(revision))
}
