use rusqlite::{Connection, OptionalExtension, ToSql, Transaction, params_from_iter};

use crate::acp::store::{StoreError, next_projection_revision};
use sage_acp_protocol::contract::EntityRevision;
use sage_db::provider_usage::TurnSpendInput;

use super::{
    AdapterInboundBatchCommand, AdapterInboundEvent, AdapterStoreOwner, TurnUsageSnapshotCommand,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnSpendCommand {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_micros: Option<u64>,
    pub model_id: Option<String>,
    pub provider_id: Option<String>,
    pub now_millis: i64,
}

const SELECT: &str = "SELECT input_tokens,output_tokens,context_window,revision
     FROM acp_turn_usage_snapshots
     WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND runtime_epoch=?5";

const UPDATE: &str = "UPDATE acp_turn_usage_snapshots
     SET input_tokens=?6,output_tokens=?7,context_window=?8,updated_at=?9,revision=?10
     WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND runtime_epoch=?5";

const INSERT: &str = "INSERT INTO acp_turn_usage_snapshots
     (project_id,chat_id,session_id,turn_id,runtime_epoch,input_tokens,output_tokens,
      context_window,revision,created_at,updated_at)
     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?9)";

struct OwnerKey<'a> {
    project_id: &'a str,
    chat_id: &'a str,
    session_id: &'a str,
    turn_id: &'a str,
    runtime_epoch: i64,
}

impl OwnerKey<'_> {
    fn arguments(&self) -> [&dyn ToSql; 5] {
        [
            &self.project_id,
            &self.chat_id,
            &self.session_id,
            &self.turn_id,
            &self.runtime_epoch,
        ]
    }
}

pub(super) fn apply(
    transaction: &Transaction<'_>,
    owner: &AdapterStoreOwner,
    command: &TurnUsageSnapshotCommand,
) -> Result<bool, StoreError> {
    let input_tokens =
        i64::try_from(command.input_tokens).map_err(|_| StoreError::CounterExhausted)?;
    let output_tokens =
        i64::try_from(command.output_tokens).map_err(|_| StoreError::CounterExhausted)?;
    let runtime_epoch =
        i64::try_from(owner.runtime_epoch.get()).map_err(|_| StoreError::CounterExhausted)?;
    let key = OwnerKey {
        project_id: owner.project_id.as_str(),
        chat_id: owner.chat_id.as_str(),
        session_id: owner.session_id.as_str(),
        turn_id: owner.turn_id.as_str(),
        runtime_epoch,
    };
    let current: Option<(i64, i64, Option<i64>, i64)> = transaction
        .query_row(SELECT, params_from_iter(key.arguments()), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .optional()?;
    let context_window = command.context_window.map(i64::from);
    let revision = match current {
        Some((current_input, current_output, current_window, _))
            if current_input == input_tokens
                && current_output == output_tokens
                && current_window == context_window =>
        {
            return Ok(false);
        }
        Some((_, _, _, revision)) => Some(next_revision(revision)?),
        None => None,
    };
    let projection = next_projection_revision(
        transaction,
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
    )?;
    let mut arguments = key.arguments().to_vec();
    arguments.extend([
        &input_tokens as &dyn ToSql,
        &output_tokens,
        &context_window,
        &command.now_millis,
    ]);
    match revision {
        Some(ref revision) => {
            arguments.push(revision);
            transaction.execute(UPDATE, params_from_iter(arguments))?;
        }
        None => {
            transaction.execute(INSERT, params_from_iter(arguments))?;
        }
    }
    super::super::facts::publish_projection(
        transaction,
        owner.project_id.as_str(),
        owner.chat_id.as_str(),
        owner.session_id.as_str(),
        projection,
        command.now_millis,
    )?;
    Ok(true)
}

fn next_revision(revision: i64) -> Result<i64, StoreError> {
    let revision = EntityRevision::new(
        u64::try_from(revision).map_err(|_| StoreError::Corrupt("usage revision"))?,
    )
    .map_err(|_| StoreError::Corrupt("usage revision"))?
    .next()
    .map_err(|_| StoreError::CounterExhausted)?;
    i64::try_from(revision.get()).map_err(|_| StoreError::CounterExhausted)
}

pub(crate) fn collect_provider_turn_spends(
    connection: &Connection,
    command: &AdapterInboundBatchCommand,
) -> Vec<TurnSpendInput> {
    let has_usage = command.events().iter().any(|event| {
        matches!(
            event,
            AdapterInboundEvent::UsageSnapshot(_) | AdapterInboundEvent::TurnSpend(_)
        )
    });
    if !has_usage {
        return Vec::new();
    }
    let owner = command.owner();
    let session_meta: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT binding_id, model_id FROM agent_sessions WHERE id = ?1",
            [owner.session_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let runtime_epoch = i64::try_from(owner.runtime_epoch.get()).unwrap_or(0);
    let has_authoritative_spend = command
        .events()
        .iter()
        .any(|event| matches!(event, AdapterInboundEvent::TurnSpend(_)));
    let mut out = Vec::new();
    for event in command.events() {
        match event {
            AdapterInboundEvent::UsageSnapshot(snapshot) => {
                if has_authoritative_spend
                    || (snapshot.input_tokens == 0 && snapshot.output_tokens == 0)
                {
                    continue;
                }
                let Some((harness_id, model_id)) = session_meta.clone() else {
                    continue;
                };
                out.push(TurnSpendInput {
                    session_id: owner.session_id.as_str().to_owned(),
                    runtime_epoch,
                    turn_id: owner.turn_id.as_str().to_owned(),
                    harness_id,
                    provider_hint: None,
                    model_id,
                    input_tokens: i64::try_from(snapshot.input_tokens).unwrap_or(i64::MAX),
                    output_tokens: i64::try_from(snapshot.output_tokens).unwrap_or(i64::MAX),
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    cost_usd: 0.0,
                    recorded_at_ms: snapshot.now_millis,
                });
            }
            AdapterInboundEvent::TurnSpend(spend) => {
                let (harness_id, session_model) = session_meta.clone().unwrap_or_else(|| {
                    (
                        spend
                            .provider_id
                            .clone()
                            .unwrap_or_else(|| "acp".to_owned()),
                        None,
                    )
                });
                out.push(TurnSpendInput {
                    session_id: owner.session_id.as_str().to_owned(),
                    runtime_epoch,
                    turn_id: owner.turn_id.as_str().to_owned(),
                    harness_id,
                    provider_hint: spend.provider_id.clone(),
                    model_id: spend.model_id.clone().or(session_model),
                    input_tokens: i64::try_from(spend.input_tokens).unwrap_or(i64::MAX),
                    output_tokens: i64::try_from(spend.output_tokens).unwrap_or(i64::MAX),
                    cache_read_tokens: i64::try_from(spend.cache_read_tokens).unwrap_or(i64::MAX),
                    cache_write_tokens: i64::try_from(spend.cache_write_tokens).unwrap_or(i64::MAX),
                    cost_usd: spend
                        .cost_micros
                        .map_or(0.0, |micros| micros as f64 / 1_000_000.0),
                    recorded_at_ms: spend.now_millis,
                });
            }
            _ => {}
        }
    }
    out
}
