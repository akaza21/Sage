use rusqlite::{OptionalExtension, Transaction, params};

use crate::projection::TurnTerminalReasonProjection;
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId},
    lifecycle::{TurnTerminalOutcome, TurnTerminalReason},
};

use super::{AdapterStoreOwner, StoreError, TurnMutationCommand, history::TurnRow};

const MESSAGE_LIMIT: u64 = 8192;

pub(super) struct TerminalReasonOwner<'a> {
    project_id: &'a str,
    chat_id: &'a str,
    session_id: &'a str,
    turn_id: &'a str,
    runtime_epoch: i64,
}

impl<'a> TerminalReasonOwner<'a> {
    pub(super) fn new(
        project: &'a SageProjectId,
        chat: &'a SageChatId,
        session: &'a SageAgentSessionId,
        turn: &'a SageTurnId,
        epoch: RuntimeEpoch,
    ) -> Self {
        Self {
            project_id: project.as_str(),
            chat_id: chat.as_str(),
            session_id: session.as_str(),
            turn_id: turn.as_str(),
            runtime_epoch: epoch.get() as i64,
        }
    }
}

impl<'a> From<&'a TurnMutationCommand> for TerminalReasonOwner<'a> {
    fn from(value: &'a TurnMutationCommand) -> Self {
        Self {
            project_id: value.project_id.as_str(),
            chat_id: value.chat_id.as_str(),
            session_id: value.session_id.as_str(),
            turn_id: value.turn_id.as_str(),
            runtime_epoch: value.runtime_epoch.get() as i64,
        }
    }
}

impl<'a> From<&'a AdapterStoreOwner> for TerminalReasonOwner<'a> {
    fn from(value: &'a AdapterStoreOwner) -> Self {
        Self {
            project_id: value.project_id.as_str(),
            chat_id: value.chat_id.as_str(),
            session_id: value.session_id.as_str(),
            turn_id: value.turn_id.as_str(),
            runtime_epoch: value.runtime_epoch.get() as i64,
        }
    }
}

fn reason_text(reason: TurnTerminalReason) -> &'static str {
    match reason {
        TurnTerminalReason::AuthRequired => "authRequired",
        TurnTerminalReason::HarnessExited => "harnessExited",
        TurnTerminalReason::ProtocolError => "protocolError",
        TurnTerminalReason::CancelledByUser => "cancelledByUser",
        TurnTerminalReason::AppClosed => "appClosed",
        TurnTerminalReason::RefusedVersion => "refusedVersion",
        TurnTerminalReason::Timeout => "timeout",
        TurnTerminalReason::UsageLimit => "usageLimit",
        TurnTerminalReason::Other => "other",
    }
}

fn parse_reason(value: &str) -> Result<TurnTerminalReason, StoreError> {
    match value {
        "authRequired" => Ok(TurnTerminalReason::AuthRequired),
        "harnessExited" => Ok(TurnTerminalReason::HarnessExited),
        "protocolError" => Ok(TurnTerminalReason::ProtocolError),
        "cancelledByUser" => Ok(TurnTerminalReason::CancelledByUser),
        "appClosed" => Ok(TurnTerminalReason::AppClosed),
        "refusedVersion" => Ok(TurnTerminalReason::RefusedVersion),
        "timeout" => Ok(TurnTerminalReason::Timeout),
        "usageLimit" => Ok(TurnTerminalReason::UsageLimit),
        "other" => Ok(TurnTerminalReason::Other),
        _ => Err(StoreError::Corrupt("turn terminal reason")),
    }
}

pub(super) fn record_in_with_reset(
    transaction: &Transaction<'_>,
    owner: TerminalReasonOwner<'_>,
    reason: TurnTerminalReason,
    message: Option<&str>,
    remediation: Option<&str>,
    resets_at_ms: Option<i64>,
    now_millis: i64,
) -> Result<bool, StoreError> {
    bounded(message, "turnTerminalReasonMessage")?;
    bounded(remediation, "turnTerminalReasonRemediation")?;
    let resets_at_ms = resets_at_ms.filter(|ts| *ts > 0);
    let changed = transaction.execute(
        "INSERT OR IGNORE INTO acp_turn_terminal_reasons
         (project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,resets_at_ms,created_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            owner.project_id,
            owner.chat_id,
            owner.session_id,
            owner.turn_id,
            owner.runtime_epoch,
            reason_text(reason),
            message,
            remediation,
            resets_at_ms,
            now_millis
        ],
    )?;
    Ok(changed == 1)
}

/// A reason recovery can always record: blank text is dropped and longer
/// text is cut at a character boundary to the column limit.
pub(crate) fn recordable(outcome: TurnTerminalOutcome) -> TurnTerminalOutcome {
    TurnTerminalOutcome {
        reason: outcome.reason,
        message: recordable_text(outcome.message),
        remediation: recordable_text(outcome.remediation),
        resets_at_ms: outcome.resets_at_ms.filter(|ts| *ts > 0),
    }
}

fn recordable_text(value: Option<String>) -> Option<String> {
    let mut value = value.filter(|value| !value.trim().is_empty())?;
    let mut end = MESSAGE_LIMIT as usize;
    if value.len() > end {
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
    Some(value)
}

/// Why recovery cancelled a message that was still queued: the runtime that
/// would have sent it is gone, and its exit belongs to the turn before.
pub(super) fn unsent() -> TurnTerminalOutcome {
    TurnTerminalOutcome {
        reason: TurnTerminalReason::Other,
        message: Some("harness process stopped before this message was sent".to_owned()),
        remediation: None,
        resets_at_ms: None,
    }
}

/// Records why recovery ended a turn whose runtime was lost. An error the
/// harness already reported as the turn's own failure stays its message:
/// an error item without a kind, so never a retried attempt or a notice. The
/// reason keeps a bounded copy, because the item can fall outside the newest
/// page of history that a reopened chat loads.
pub(super) fn record_recovered_in(
    transaction: &Transaction<'_>,
    owner: TerminalReasonOwner<'_>,
    outcome: &TurnTerminalOutcome,
    now_millis: i64,
) -> Result<bool, StoreError> {
    let harness_error: Option<String> = transaction
        .query_row(
            "SELECT CASE WHEN json_type(payload_json,'$.payload.message')='text'
                         THEN json_extract(payload_json,'$.payload.message') END
             FROM items WHERE session_id=?1 AND runtime_epoch=?2 AND turn_id=?3
               AND kind='error'
               AND json_extract(payload_json,'$.payload.kind') IS NULL
             ORDER BY ordinal DESC LIMIT 1",
            params![owner.session_id, owner.runtime_epoch, owner.turn_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    let message = recordable_text(harness_error).or_else(|| outcome.message.clone());
    record_in_with_reset(
        transaction,
        owner,
        outcome.reason,
        message.as_deref(),
        outcome.remediation.as_deref(),
        outcome.resets_at_ms,
        now_millis,
    )
}

fn bounded(value: Option<&str>, resource: &'static str) -> Result<(), StoreError> {
    if value.is_some_and(|value| value.is_empty() || value.len() as u64 > MESSAGE_LIMIT) {
        return Err(StoreError::Capacity {
            resource,
            limit: MESSAGE_LIMIT,
        });
    }
    Ok(())
}

struct StoredTerminalReasonRow {
    kind: String,
    message: Option<String>,
    remediation: Option<String>,
    resets_at_ms: Option<i64>,
}

pub(super) fn load(
    connection: &rusqlite::Connection,
    turn: &TurnRow,
) -> Result<Option<TurnTerminalReasonProjection>, StoreError> {
    let row = connection
        .query_row(
            "SELECT kind,message,remediation,resets_at_ms FROM acp_turn_terminal_reasons
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND runtime_epoch=?5",
            params![
                turn.project_id,
                turn.chat_id,
                turn.session_id,
                turn.id,
                turn.runtime_epoch
            ],
            |row| {
                Ok(StoredTerminalReasonRow {
                    kind: row.get(0)?,
                    message: row.get(1)?,
                    remediation: row.get(2)?,
                    resets_at_ms: row.get(3)?,
                })
            },
        )
        .optional()?;
    row.map(|row| {
        Ok(TurnTerminalReasonProjection {
            kind: parse_reason(&row.kind)?,
            message: row.message,
            remediation: row.remediation,
            resets_at_ms: row.resets_at_ms,
        })
    })
    .transpose()
}

pub(super) fn signed_out(
    connection: &rusqlite::Connection,
    turn: &str,
    session: &str,
) -> Result<bool, StoreError> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM acp_turn_terminal_reasons
             WHERE session_id=?1 AND turn_id=?2 AND kind='authRequired' LIMIT 1",
            params![session, turn],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

pub(super) fn interrupted_on_close(
    connection: &rusqlite::Connection,
    turn: &str,
    session: &str,
) -> Result<bool, StoreError> {
    Ok(connection
        .query_row(
            "SELECT 1 FROM acp_turn_terminal_reasons
             WHERE session_id=?1 AND turn_id=?2 AND kind='appClosed' LIMIT 1",
            params![session, turn],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}
