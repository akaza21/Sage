use rusqlite::{Connection, OptionalExtension, params};
use sage_core::limits::LIMITS;

use super::{
    StoreError,
    store_error::{check_add, ensure_one},
};

/// What a write adds to the counters of its session, its Project and the whole
/// store. A released reservation is negative.
#[derive(Clone, Copy, Default)]
pub(super) struct Growth {
    pub(super) turns: i64,
    pub(super) items: i64,
    pub(super) item_bytes: i64,
    pub(super) facts: i64,
    pub(super) fact_bytes: i64,
    pub(super) workspace_bytes: i64,
}

impl Growth {
    pub(super) fn items(items: i64, item_bytes: i64) -> Self {
        Self {
            items,
            item_bytes,
            ..Self::default()
        }
    }

    pub(super) fn facts(facts: i64, fact_bytes: i64) -> Self {
        Self {
            facts,
            fact_bytes,
            ..Self::default()
        }
    }

    fn payload_bytes(self) -> i64 {
        self.item_bytes + self.fact_bytes + self.workspace_bytes
    }
}

pub(super) fn ensure_capacity(
    connection: &Connection,
    session_id: &str,
    growth: Growth,
) -> Result<(), StoreError> {
    let (session, project_turns, store): ([i64; 6], i64, [i64; 6]) = connection
        .query_row(
            "SELECT s.turn_count,s.item_count,s.item_bytes,s.fact_count,s.fact_bytes,
                    s.payload_bytes,p.turn_count,g.turn_count,g.item_count,g.item_bytes,
                    g.fact_count,g.fact_bytes,g.shared_payload_bytes
             FROM acp_session_usage s
             JOIN acp_project_usage p ON p.project_id=s.project_id
             JOIN acp_store_usage g ON g.singleton=1
             WHERE s.session_id=?1",
            [session_id],
            |row| {
                let counters = |first: usize| -> rusqlite::Result<[i64; 6]> {
                    let mut values = [0; 6];
                    for (index, value) in values.iter_mut().enumerate() {
                        *value = row.get(first + index)?;
                    }
                    Ok(values)
                };
                Ok((counters(0)?, row.get(6)?, counters(7)?))
            },
        )
        .optional()?
        .ok_or(StoreError::Corrupt("missing usage"))?;
    let limits = &LIMITS.durable;
    let payload = growth.payload_bytes();
    for (used, added, limit, resource) in [
        (
            session[0],
            growth.turns,
            limits.turns_per_session,
            "sessionTurns",
        ),
        (
            session[1],
            growth.items,
            limits.items_per_session,
            "sessionItems",
        ),
        (
            session[2],
            growth.item_bytes,
            limits.item_bytes_per_session,
            "sessionItemBytes",
        ),
        (
            session[3],
            growth.facts,
            limits.facts_per_session,
            "sessionFacts",
        ),
        (
            session[4],
            growth.fact_bytes,
            limits.fact_bytes_global,
            "sessionFactBytes",
        ),
        (
            session[5],
            payload,
            limits.shared_payload_bytes_global,
            "sessionPayload",
        ),
        (
            project_turns,
            growth.turns,
            limits.turns_per_project,
            "projectTurns",
        ),
        (store[0], growth.turns, limits.turns_global, "globalTurns"),
        (store[1], growth.items, limits.items_global, "globalItems"),
        (
            store[2],
            growth.item_bytes,
            limits.item_bytes_global,
            "globalItemBytes",
        ),
        (store[3], growth.facts, limits.facts_global, "globalFacts"),
        (
            store[4],
            growth.fact_bytes,
            limits.fact_bytes_global,
            "globalFactBytes",
        ),
        (
            store[5],
            payload,
            limits.shared_payload_bytes_global,
            "globalPayload",
        ),
    ] {
        if added != 0 {
            check_add(used, added, limit, resource)?;
        }
    }
    Ok(())
}

pub(super) fn record(
    connection: &Connection,
    session_id: &str,
    growth: Growth,
) -> Result<(), StoreError> {
    let Growth {
        turns,
        items,
        item_bytes,
        facts,
        fact_bytes,
        ..
    } = growth;
    let payload = growth.payload_bytes();
    ensure_one(
        connection.execute(
            "UPDATE acp_session_usage SET turn_count=turn_count+?2,item_count=item_count+?3,
             item_bytes=item_bytes+?4,fact_count=fact_count+?5,fact_bytes=fact_bytes+?6,
             payload_bytes=payload_bytes+?7,revision=revision+1 WHERE session_id=?1",
            params![
                session_id, turns, items, item_bytes, facts, fact_bytes, payload
            ],
        )?,
        "session usage",
    )?;
    ensure_one(
        connection.execute(
            "UPDATE acp_project_usage SET turn_count=turn_count+?2,item_count=item_count+?3,
             fact_count=fact_count+?4,payload_bytes=payload_bytes+?5,revision=revision+1
             WHERE project_id=(SELECT project_id FROM acp_session_usage WHERE session_id=?1)",
            params![session_id, turns, items, facts, payload],
        )?,
        "project usage",
    )?;
    ensure_one(
        connection.execute(
            "UPDATE acp_store_usage SET turn_count=turn_count+?1,item_count=item_count+?2,
             item_bytes=item_bytes+?3,fact_count=fact_count+?4,fact_bytes=fact_bytes+?5,
             shared_payload_bytes=shared_payload_bytes+?6,revision=revision+1 WHERE singleton=1",
            params![turns, items, item_bytes, facts, fact_bytes, payload],
        )?,
        "global usage",
    )
}
