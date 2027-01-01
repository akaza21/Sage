use std::collections::{HashMap, HashSet};

use rusqlite::params;
use serde::Deserialize;

use crate::projection::{
    ActivityProjection, BrowserOperationProjection, SessionProjection, TurnProjection,
    TurnSessionActivityProjection, TurnTerminalReasonProjection, TurnUsageProjection,
};
use sage_acp_protocol::{
    contract::{BoundedVec, ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageTurnId},
    intent::RewindTargets,
    lifecycle::TurnState,
};

use super::{
    StoreError, StoredName,
    browser_operations::{self, RawStartFact},
    facts::{entity_revision_from_i64, nonnegative, parse, positive},
    item_rows::TurnRow,
    prompt_metadata::{self, PromptMetadata},
    rows::Rows,
    terminal_reason, turn_activity_facts,
};

#[derive(Default)]
struct TurnFacts {
    has_native_target: bool,
    send_intent: Option<(i64, String)>,
    activity_payloads: Vec<String>,
    browser_starts: Vec<RawStartFact>,
    browser_collapsed: Vec<String>,
    harness_started: bool,
}

#[derive(Default)]
pub(super) struct TurnUsageAndReasons {
    pub(super) usage: HashMap<String, TurnUsageProjection>,
    pub(super) terminal_reasons: HashMap<String, TurnTerminalReasonProjection>,
}

impl TurnUsageAndReasons {
    pub(super) fn load(
        connection: &rusqlite::Connection,
        project: &str,
        chat: &str,
        rows: &[TurnRow],
    ) -> Result<Self, StoreError> {
        if rows.is_empty() {
            return Ok(Self::default());
        }
        let all_triples = encode_turn_triples(rows.iter());
        let usage = load_usage_map(connection, project, chat, &all_triples)?;
        let mut terminal_rows = Vec::new();
        for row in rows {
            if TurnState::stored(&row.state)?.is_terminal() {
                terminal_rows.push(row);
            }
        }
        let terminal_reasons = if terminal_rows.is_empty() {
            HashMap::new()
        } else {
            let triples = encode_turn_triples(terminal_rows.into_iter());
            load_terminal_reason_map(connection, project, chat, &triples)?
        };
        Ok(Self {
            usage,
            terminal_reasons,
        })
    }
}

#[derive(Default)]
pub(super) struct TurnBatchMeta {
    facts: HashMap<String, TurnFacts>,
    prompts: HashMap<String, PromptMetadata>,
    checkpoints: HashSet<String>,
}

pub(super) struct ProjectedTurnMeta {
    pub(super) conversation_target: bool,
    pub(super) prompt: PromptMetadata,
    pub(super) browser_operations: Vec<BrowserOperationProjection>,
    pub(super) browser_operations_collapsed: u64,
    pub(super) session_activities: Vec<TurnSessionActivityProjection>,
    pub(super) has_file_checkpoint: bool,
}

impl TurnBatchMeta {
    pub(super) fn load(
        connection: &rusqlite::Connection,
        project: &str,
        chat: &str,
        rows: &[&TurnRow],
    ) -> Result<Self, StoreError> {
        if rows.is_empty() {
            return Ok(Self::default());
        }
        let pairs_json = encode_turn_pairs(rows.iter().copied());
        let raw_facts: Vec<(String, String, String, i64, String, i64, String)> = connection
            .cached_rows(
                "SELECT f.session_id,f.turn_id,f.kind,f.sequence,f.payload_json,f.payload_bytes,f.payload_digest
                 FROM json_each(?1) t
                 JOIN session_facts f
                   ON f.turn_id IS NOT NULL
                  AND f.session_id=json_extract(t.value,'$[0]')
                  AND f.turn_id=json_extract(t.value,'$[1]')
                  AND (f.kind IN ('nativeTurnTarget','sendIntent','sessionActivity',
                                  'browserOperationsCollapsed','harnessTurnStarted')
                       OR (f.kind='browserOperation' AND NOT EXISTS (
                             SELECT 1 FROM session_facts m
                             WHERE m.session_id=f.session_id AND m.turn_id=f.turn_id
                               AND m.kind='browserOperationsCollapsed'
                               AND json_extract(m.payload_json,'$.s')=f.sequence)))
                 ORDER BY f.session_id,f.turn_id,f.sequence ASC",
                [&pairs_json],
            )?;
        let mut facts: HashMap<String, TurnFacts> = HashMap::with_capacity(rows.len());
        for (_, turn_id, kind, sequence, payload_json, payload_bytes, payload_digest) in raw_facts {
            let entry = facts.entry(turn_id).or_default();
            match kind.as_str() {
                "nativeTurnTarget" => {
                    if !entry.has_native_target
                        && serde_json::from_str::<serde_json::Value>(&payload_json)
                            .ok()
                            .and_then(|v| {
                                v.get("nativeTurnId").filter(|v| !v.is_null()).map(|_| ())
                            })
                            .is_some()
                    {
                        entry.has_native_target = true;
                    }
                }
                "sendIntent" => {
                    entry
                        .send_intent
                        .get_or_insert((payload_bytes, payload_json));
                }
                "sessionActivity" => {
                    if entry.activity_payloads.len() < turn_activity_facts::FACTS_PER_TURN_MAX {
                        entry.activity_payloads.push(payload_json);
                    }
                }
                "browserOperation" => {
                    entry.browser_starts.push(RawStartFact {
                        sequence,
                        payload_json,
                        payload_bytes,
                        payload_digest,
                    });
                }
                "browserOperationsCollapsed" => {
                    entry.browser_collapsed.push(payload_json);
                }
                "harnessTurnStarted" => {
                    entry.harness_started = true;
                }
                _ => {}
            }
        }
        let prompted: Vec<&TurnRow> = rows
            .iter()
            .copied()
            .filter(|row| !facts.get(&row.id).is_some_and(|f| f.harness_started))
            .collect();
        let prompts = if prompted.is_empty() {
            HashMap::new()
        } else {
            load_prompt_metadata_map(connection, project, chat, &prompted)?
        };
        let checkpoint_ids: Vec<String> = connection.cached_rows(
            "SELECT c.turn_id
             FROM json_each(?1) t
             JOIN acp_turn_checkpoints c
               ON c.session_id=json_extract(t.value,'$[0]')
              AND c.turn_id=json_extract(t.value,'$[1]')",
            [pairs_json],
        )?;
        Ok(Self {
            facts,
            prompts,
            checkpoints: checkpoint_ids.into_iter().collect(),
        })
    }

    pub(super) fn take_turn_meta(
        &mut self,
        connection: &rusqlite::Connection,
        row: &TurnRow,
        sessions: &[SessionProjection],
    ) -> Result<ProjectedTurnMeta, StoreError> {
        let facts = self.facts.remove(&row.id).unwrap_or_default();
        let conversation_target = resolve_conversation_target(row, &facts, sessions)?;
        let (browser_operations, browser_operations_collapsed) =
            browser_operations::decode_from_facts(
                connection,
                row,
                facts.browser_starts,
                &facts.browser_collapsed,
            )?;
        let session_activities = turn_activity_facts::fold_payloads(&facts.activity_payloads);
        let prompt = self.prompts.remove(&row.id).unwrap_or_default();
        let has_file_checkpoint = self.checkpoints.remove(&row.id);
        Ok(ProjectedTurnMeta {
            conversation_target,
            prompt,
            browser_operations,
            browser_operations_collapsed,
            session_activities,
            has_file_checkpoint,
        })
    }
}

pub(super) fn dirty_fact_turns(
    connection: &rusqlite::Connection,
    candidates: &[&TurnRow],
    prev_projection: ProjectionRevision,
) -> Result<HashSet<String>, StoreError> {
    if candidates.is_empty() {
        return Ok(HashSet::new());
    }
    let pairs_json = encode_turn_pairs(candidates.iter().copied());
    let dirty: Vec<String> = connection.cached_rows(
        "SELECT DISTINCT f.turn_id
         FROM json_each(?1) t
         JOIN session_facts f
           ON f.turn_id IS NOT NULL
          AND f.session_id=json_extract(t.value,'$[0]')
          AND f.turn_id=json_extract(t.value,'$[1]')
          AND f.projection_revision>?2",
        params![pairs_json, prev_projection.get() as i64],
    )?;
    Ok(dirty.into_iter().collect())
}

fn resolve_conversation_target(
    row: &TurnRow,
    facts: &TurnFacts,
    sessions: &[SessionProjection],
) -> Result<bool, StoreError> {
    if !row.is_correlated {
        return Ok(false);
    }
    if facts.has_native_target {
        return Ok(true);
    }
    let native_only = sessions
        .iter()
        .find(|session| session.id.as_str() == row.session_id)
        .is_some_and(|session| session.capabilities.rewind.targets == RewindTargets::AnyTurn);
    if native_only {
        return Ok(false);
    }
    let Some((bytes, payload)) = &facts.send_intent else {
        return Ok(false);
    };
    if *bytes > 4096 {
        return Err(StoreError::PayloadTooLarge);
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SendIntent {
        native_prompt_digest: Option<[u8; 32]>,
    }
    let saved: SendIntent =
        serde_json::from_str(payload).map_err(|_| StoreError::Corrupt("native prompt digest"))?;
    Ok(saved.native_prompt_digest.is_some())
}

fn load_usage_map(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    triples_json: &str,
) -> Result<HashMap<String, TurnUsageProjection>, StoreError> {
    let rows: Vec<(String, i64, i64, Option<i64>)> = connection.cached_rows(
        "SELECT u.turn_id,u.input_tokens,u.output_tokens,u.context_window
         FROM json_each(?3) t
         JOIN acp_turn_usage_snapshots u
           ON u.project_id=?1 AND u.chat_id=?2
          AND u.session_id=json_extract(t.value,'$[0]')
          AND u.turn_id=json_extract(t.value,'$[1]')
          AND u.runtime_epoch=CAST(json_extract(t.value,'$[2]') AS INTEGER)",
        params![project, chat, triples_json],
    )?;
    let corrupt = || StoreError::Corrupt("turn usage");
    let mut out = HashMap::with_capacity(rows.len());
    for (turn_id, input, output, context) in rows {
        let input_tokens = nonnegative(input, "turn usage")?;
        let output_tokens = nonnegative(output, "turn usage")?;
        let context_window = context
            .map(u32::try_from)
            .transpose()
            .map_err(|_| corrupt())?;
        let total_tokens = input_tokens
            .checked_add(output_tokens)
            .ok_or_else(corrupt)?;
        out.insert(
            turn_id,
            TurnUsageProjection {
                input_tokens,
                output_tokens,
                total_tokens,
                context_window,
            },
        );
    }
    Ok(out)
}

type TerminalReasonRow = (String, String, Option<String>, Option<String>, Option<i64>);

fn load_terminal_reason_map(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    triples_json: &str,
) -> Result<HashMap<String, TurnTerminalReasonProjection>, StoreError> {
    let rows: Vec<TerminalReasonRow> = connection.cached_rows(
        "SELECT r.turn_id,r.kind,r.message,r.remediation,r.resets_at_ms
             FROM json_each(?3) t
             JOIN acp_turn_terminal_reasons r
               ON r.project_id=?1 AND r.chat_id=?2
              AND r.session_id=json_extract(t.value,'$[0]')
              AND r.turn_id=json_extract(t.value,'$[1]')
              AND r.runtime_epoch=CAST(json_extract(t.value,'$[2]') AS INTEGER)",
        params![project, chat, triples_json],
    )?;
    let mut out = HashMap::with_capacity(rows.len());
    for (turn_id, kind, message, remediation, resets_at_ms) in rows {
        out.insert(
            turn_id,
            TurnTerminalReasonProjection {
                kind: terminal_reason::stored_kind(&kind),
                message,
                remediation,
                resets_at_ms,
            },
        );
    }
    Ok(out)
}

fn load_prompt_metadata_map(
    connection: &rusqlite::Connection,
    project: &str,
    chat: &str,
    rows: &[&TurnRow],
) -> Result<HashMap<String, PromptMetadata>, StoreError> {
    let pairs_json = encode_turn_pairs(rows.iter().copied());
    let loaded: Vec<(String, Option<String>)> = connection.cached_rows(
        "SELECT i.turn_id,
                CASE WHEN i.payload_bytes<=262144 THEN i.payload_json ELSE NULL END
         FROM json_each(?3) t
         JOIN items i
           ON i.project_id=?1 AND i.chat_id=?2
          AND i.session_id=json_extract(t.value,'$[0]')
          AND i.turn_id=json_extract(t.value,'$[1]')
          AND i.ordinal=0 AND i.kind='text'",
        params![project, chat, pairs_json],
    )?;
    let mut out = HashMap::with_capacity(loaded.len());
    for (turn_id, payload) in loaded {
        if let Some(payload) = payload {
            out.entry(turn_id)
                .or_insert(prompt_metadata::parse_prompt_metadata(&payload)?);
        }
    }
    Ok(out)
}

fn encode_turn_pairs<'a>(rows: impl Iterator<Item = &'a TurnRow>) -> String {
    let pairs: Vec<(&str, &str)> = rows
        .map(|row| (row.session_id.as_str(), row.id.as_str()))
        .collect();
    serde_json::json!(pairs).to_string()
}

fn encode_turn_triples<'a>(rows: impl Iterator<Item = &'a TurnRow>) -> String {
    let triples: Vec<(&str, &str, i64)> = rows
        .map(|row| (row.session_id.as_str(), row.id.as_str(), row.runtime_epoch))
        .collect();
    serde_json::json!(triples).to_string()
}

pub(super) fn project_turn(
    connection: &rusqlite::Connection,
    row: &TurnRow,
    sessions: &[SessionProjection],
    activities: Vec<ActivityProjection>,
    batch_meta: &mut TurnBatchMeta,
    usage_and_reasons: &mut TurnUsageAndReasons,
) -> Result<TurnProjection, StoreError> {
    let state = TurnState::stored(&row.state)?;
    let meta = batch_meta.take_turn_meta(connection, row, sessions)?;
    Ok(TurnProjection {
        conversation_target: meta.conversation_target,
        attached_context: meta.prompt.attached_context,
        session_action: meta.prompt.session_action,
        command: meta.prompt.command,
        access_mode: None,
        id: parse(row.id.clone(), SageTurnId::parse, "turn id")?,
        session_id: parse(
            row.session_id.clone(),
            SageAgentSessionId::parse,
            "session id",
        )?,
        runtime_epoch: positive(row.runtime_epoch, RuntimeEpoch::new, "runtime epoch")?,
        ordinal: nonnegative(row.ordinal, "turn ordinal")?,
        state,
        revision: entity_revision_from_i64(row.revision)?,
        created_at: row.created_at,
        updated_at: row.updated_at,
        terminal_at: row.terminal_at,
        usage: usage_and_reasons.usage.remove(&row.id),
        terminal_reason: state
            .is_terminal()
            .then(|| usage_and_reasons.terminal_reasons.remove(&row.id))
            .flatten(),
        items: BoundedVec::default(),
        activities: BoundedVec::new("turnActivities", activities)
            .map_err(|_| StoreError::Corrupt("activity page bound"))?,
        browser_operations: BoundedVec::new("browserOperations", meta.browser_operations)
            .map_err(|_| StoreError::Corrupt("browser operations bound"))?,
        browser_operations_collapsed: meta.browser_operations_collapsed,
        session_activities: meta.session_activities,
        has_file_checkpoint: meta.has_file_checkpoint,
    })
}
