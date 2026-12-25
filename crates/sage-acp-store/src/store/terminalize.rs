use std::borrow::Cow;

use rusqlite::{Transaction, params, params_from_iter, types::Value};

use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageTurnId},
    lifecycle::{DeliveryState, TurnState, TurnTerminalOutcome, TurnTerminalReason},
};
use sage_core::limits::LIMITS;

use super::{StoreError, StoredName, facts::SessionWrite, terminal_reason};

struct OpenCounts {
    turns: u64,
    items: u64,
    activities: u64,
    requests: u64,
}

impl OpenCounts {
    fn record(&self, write: &SessionWrite<'_>, kind: &str, state: &str) -> Result<(), StoreError> {
        let payload = serde_json::json!({
            "kind": kind,
            "entityId": write.owner.session,
            "state": state,
            "turns": self.turns,
            "items": self.items,
            "activities": self.activities,
            "requests": self.requests,
        });
        write.fact(kind, &payload.to_string())
    }
}

pub(crate) fn terminalize_epoch(
    write: &SessionWrite<'_>,
    epoch: RuntimeEpoch,
    turn_terminal: TurnState,
    fact_kind: &'static str,
) -> Result<(), StoreError> {
    if !matches!(
        turn_terminal,
        TurnState::Cancelled | TurnState::Interrupted | TurnState::Failed
    ) {
        return Err(StoreError::InvalidTransition("epochTerminal"));
    }
    let transaction = write.transaction;
    let scope = DescendantScope {
        session: write.owner.session,
        epoch,
        turn: None,
    };
    let turns = count(transaction, "turns", OPEN_TURNS, scope)?;
    let counts = open_counts(transaction, scope, turns)?;
    let turn_state = turn_terminal.as_str();
    transaction.execute("UPDATE turns SET state=?3,delivery_state=CASE WHEN delivery_state='writing' THEN 'possibleBytes' ELSE delivery_state END,revision=revision+1,updated_at=?4,terminal_at=?4 WHERE session_id=?1 AND runtime_epoch=?2 AND state IN ('queued','sending','running','waitingModel','waitingTool','waitingApproval','waitingUser','cancelling')",params![scope.session,epoch.get() as i64,turn_state,write.now_millis])?;
    super::workspace_settle::settle_terminal(transaction, scope.session)?;
    terminalize_descendants(transaction, scope, write.now_millis)?;
    counts.record(write, fact_kind, turn_state)
}

pub(crate) fn terminalize_recovery_epoch(
    write: &SessionWrite<'_>,
    epoch: RuntimeEpoch,
    reason: &TurnTerminalOutcome,
) -> Result<Option<(SageTurnId, TurnState)>, StoreError> {
    let transaction = write.transaction;
    let scope = DescendantScope {
        session: write.owner.session,
        epoch,
        turn: None,
    };
    let mut statement = transaction.prepare(
        "SELECT id,state,delivery_state FROM turns WHERE session_id=?1 AND runtime_epoch=?2
         AND state IN ('queued','sending','running','waitingModel','waitingTool',
                       'waitingApproval','waitingUser','cancelling') LIMIT 2",
    )?;
    let turns = statement
        .query_map(params![scope.session, epoch.get() as i64], |row| {
            row.try_into()
        })?
        .collect::<Result<Vec<(String, String, String)>, _>>()?;
    if turns.len() > 1 {
        return Err(StoreError::Corrupt("multiple live turns in runtime epoch"));
    }
    let turn = turns
        .first()
        .map(|row| {
            let terminal = recovery_turn_state(&row.1, &row.2)?;
            Ok::<(SageTurnId, TurnState, DeliveryState, &str), StoreError>((
                SageTurnId::parse(row.0.clone()).map_err(|_| StoreError::Corrupt("turn id"))?,
                terminal.0,
                terminal.1,
                row.1.as_str(),
            ))
        })
        .transpose()?;
    let counts = open_counts(transaction, scope, turns.len() as u64)?;
    if let Some((turn_id, state, delivery, live_state)) = &turn {
        transaction.execute(
            "UPDATE turns SET state=?2,delivery_state=?3,revision=revision+1,
             updated_at=?4,terminal_at=?4 WHERE id=?1",
            params![
                turn_id.as_str(),
                state.as_str(),
                delivery.as_str(),
                write.now_millis
            ],
        )?;
        let reason = match (*live_state, reason.reason) {
            ("queued", _) => Cow::Owned(terminal_reason::unsent()),
            ("cancelling", TurnTerminalReason::AppClosed) => {
                Cow::Owned(TurnTerminalReason::CancelledByUser.into())
            }
            _ => Cow::Borrowed(reason),
        };
        terminal_reason::record_recovered_in(
            transaction,
            write.owner.with_turn(turn_id.as_str()),
            epoch,
            &reason,
            write.now_millis,
        )?;
    }
    terminalize_descendants(transaction, scope, write.now_millis)?;
    super::workspace_settle::settle_terminal(transaction, scope.session)?;
    let on_turn = turn.as_ref().map(|turn| write.on_turn(turn.0.as_str()));
    counts.record(
        on_turn.as_ref().unwrap_or(write),
        "restartRecovery",
        "sessionFailed",
    )?;
    Ok(turn.map(|(id, state, ..)| (id, state)))
}

fn open_counts(
    transaction: &Transaction<'_>,
    scope: DescendantScope<'_>,
    turns: u64,
) -> Result<OpenCounts, StoreError> {
    let items = count(transaction, "items", scope.open_items(), scope)?;
    let activities = count(transaction, "session_activities", OPEN_ACTIVITIES, scope)?;
    let requests = count(transaction, "server_requests", OPEN_REQUESTS, scope)?;
    let activities_max = LIMITS
        .durable
        .turns_per_session
        .saturating_mul(LIMITS.native_thread_projection.activity_groups_per_turn);
    if turns > LIMITS.durable.turns_per_session
        || items > LIMITS.durable.items_per_session
        || activities > activities_max
        || requests > LIMITS.queues.server_requests_per_session
    {
        return Err(StoreError::Corrupt("epoch terminalization limit+1"));
    }
    Ok(OpenCounts {
        turns,
        items,
        activities,
        requests,
    })
}

#[derive(Clone, Copy)]
struct DescendantScope<'a> {
    session: &'a str,
    epoch: RuntimeEpoch,
    turn: Option<&'a SageTurnId>,
}

impl DescendantScope<'_> {
    fn clause(&self, turn_index: u8) -> String {
        match self.turn {
            Some(_) => format!(" AND turn_id=?{turn_index}"),
            None => String::new(),
        }
    }

    fn open_items(&self) -> &'static str {
        match self.turn {
            Some(_) => OPEN_TURN_ITEMS,
            None => OPEN_ITEMS,
        }
    }

    fn values(&self, now: Option<i64>) -> Vec<Value> {
        let mut values = vec![
            Value::Text(self.session.to_owned()),
            Value::Integer(self.epoch.get() as i64),
        ];
        values.extend(now.map(Value::Integer));
        values.extend(self.turn.map(|turn| Value::Text(turn.as_str().to_owned())));
        values
    }
}

pub(super) const OPEN_TURNS: &str = "state IN ('queued','sending','running','waitingModel','waitingTool','waitingApproval','waitingUser','cancelling')";
const OPEN_ITEMS: &str = "lifecycle IN ('started','streaming')";
const OPEN_TURN_ITEMS: &str = "lifecycle IN ('started','streaming') AND kind<>'permissionRequest'";
const OPEN_ACTIVITIES: &str = "lifecycle IN ('observed','active')";
const OPEN_REQUESTS: &str = "state NOT IN ('resolvedAllowed','resolvedDeclined','cancelled')";

fn terminalize_open_descendants(
    transaction: &Transaction<'_>,
    scope: DescendantScope<'_>,
    now: i64,
) -> Result<(), StoreError> {
    let turn_clause = scope.clause(4);
    let open_items = scope.open_items();
    transaction.execute(
        &format!(
            "UPDATE items SET lifecycle=CASE WHEN kind='permissionRequest' THEN 'failed' ELSE 'cancelled' END,tool_state=CASE WHEN kind='permissionRequest' THEN 'failed' WHEN tool_state IN ('pending','inProgress','waitingForApproval') THEN 'cancelled' ELSE tool_state END,revision=revision+1,updated_at=?3,terminal_at=?3 WHERE session_id=?1 AND runtime_epoch=?2 AND {open_items}{turn_clause}"
        ),
        params_from_iter(scope.values(Some(now))),
    )?;
    transaction.execute(
        &format!(
            "UPDATE session_activities SET lifecycle='cancelled',revision=revision+1,updated_at=?3,terminal_at=?3 WHERE session_id=?1 AND runtime_epoch=?2 AND {OPEN_ACTIVITIES}{turn_clause}"
        ),
        params_from_iter(scope.values(Some(now))),
    )?;
    Ok(())
}

pub(super) fn terminalize_turn_descendants(
    transaction: &Transaction<'_>,
    session: &SageAgentSessionId,
    epoch: RuntimeEpoch,
    turn: &SageTurnId,
    now: i64,
) -> Result<(), StoreError> {
    let scope = DescendantScope {
        session: session.as_str(),
        epoch,
        turn: Some(turn),
    };
    if count(transaction, "items", scope.open_items(), scope)? > LIMITS.wire.items_per_turn
        || count(transaction, "session_activities", OPEN_ACTIVITIES, scope)?
            > LIMITS.native_thread_projection.activity_groups_per_turn
    {
        return Err(StoreError::Corrupt("turn terminalization limit+1"));
    }
    terminalize_open_descendants(transaction, scope, now)
}

fn terminalize_descendants(
    transaction: &Transaction<'_>,
    scope: DescendantScope<'_>,
    now: i64,
) -> Result<(), StoreError> {
    terminalize_open_descendants(transaction, scope, now)?;
    for (old, next) in [
        ("received", "declinePending"),
        ("asked", "declinePending"),
        ("allowPending", "declinePending"),
        ("allowCommitted", "declinePending"),
        ("declinePending", "declineCommitted"),
        ("declineCommitted", "responseQueued"),
        ("responseQueued", "resolvedDeclined"),
    ] {
        transaction.execute("UPDATE server_requests SET state=?3,revision=revision+1,updated_at=?4,resolved_at=CASE WHEN ?3='resolvedDeclined' THEN ?4 ELSE resolved_at END WHERE session_id=?1 AND runtime_epoch=?2 AND state=?5",params![scope.session,scope.epoch.get() as i64,next,now,old])?;
    }
    Ok(())
}

pub(crate) fn recovery_turn_state(
    state: &str,
    delivery: &str,
) -> Result<(TurnState, DeliveryState), StoreError> {
    use DeliveryState::*;
    use TurnState::*;
    let delivery = DeliveryState::stored(delivery)?;
    match (state, delivery) {
        ("queued", NotWritten) => Ok((Cancelled, NotWritten)),
        ("sending", NotWritten | ZeroBytes) => Ok((Failed, delivery)),
        ("sending", Writing) => Ok((DeliveryUnknown, PossibleBytes)),
        ("sending", PossibleBytes | CompleteBytes) => Ok((DeliveryUnknown, delivery)),
        (
            "running" | "waitingModel" | "waitingTool" | "waitingApproval" | "waitingUser"
            | "cancelling",
            value,
        ) => Ok((Failed, value)),
        _ => Err(StoreError::Corrupt("invalid recovery turn state")),
    }
}

fn count(
    transaction: &Transaction<'_>,
    table: &str,
    predicate: &str,
    scope: DescendantScope<'_>,
) -> Result<u64, StoreError> {
    let turn_clause = scope.clause(3);
    let sql = format!(
        "SELECT COUNT(*) FROM {table} WHERE session_id=?1 AND runtime_epoch=?2 AND {predicate}{turn_clause}"
    );
    let value: i64 =
        transaction.query_row(&sql, params_from_iter(scope.values(None)), |row| row.get(0))?;
    u64::try_from(value).map_err(|_| StoreError::Corrupt("terminalization count"))
}
