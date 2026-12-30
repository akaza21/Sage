use std::collections::BTreeMap;

use sage_acp_core::ActivityRole;

use crate::projection::ActivityProjection;
use sage_acp_protocol::{
    contract::{SageActivityId, SageItemId, SageTurnId},
    intent::ActivityProvenanceV1,
    lifecycle::ActivityLifecycle,
};
use sage_core::limits::LIMITS;

use super::{
    StoreError, StoredName,
    facts::{entity_revision_from_i64, parse},
    item_rows::TurnRow,
    rows::{Rows, row},
};

pub(super) fn retain_bounded_turn_prefix(
    connection: &rusqlite::Connection,
    turns: &mut Vec<TurnRow>,
    has_more: &mut bool,
) -> Result<(), StoreError> {
    if turns.is_empty() {
        return Ok(());
    }
    let counts: BTreeMap<String, i64> = connection
        .cached_rows(
            "SELECT turn_id,COUNT(*) FROM session_activities
             WHERE turn_id IN (SELECT value FROM json_each(?1)) GROUP BY turn_id",
            [turn_ids(turns.iter())],
        )?
        .into_iter()
        .collect();
    if counts
        .values()
        .any(|count| *count > LIMITS.native_thread_projection.activity_groups_per_turn as i64)
    {
        return Err(StoreError::Corrupt("activity groups per turn"));
    }
    let limit = LIMITS.native_thread_projection.activity_nodes_per_page as i64;
    let mut retained = 0;
    let fits = turns.iter().position(|turn| {
        retained += counts.get(&turn.id).copied().unwrap_or(0);
        retained > limit
    });
    if let Some(keep) = fits {
        turns.truncate(keep);
        *has_more = true;
    }
    Ok(())
}

fn turn_ids<'a>(turns: impl Iterator<Item = &'a TurnRow>) -> String {
    let ids: Vec<&str> = turns.map(|turn| turn.id.as_str()).collect();
    serde_json::json!(ids).to_string()
}

row! {
    struct ActivityRow {
        id: String,
        turn_id: String,
        parent_activity_id: Option<String>,
        parent_item_id: String,
        role: String,
        lifecycle: String,
        depth: i64,
        provenance_json: String,
        revision: i64,
    }
}

impl ActivityRow {
    fn project(self) -> Result<ActivityProjection, StoreError> {
        let provenance = serde_json::from_str::<ActivityProvenanceV1>(&self.provenance_json)
            .map_err(|_| StoreError::Corrupt("activity provenance"))?;
        provenance
            .validate_for_persistence()
            .map_err(|_| StoreError::Corrupt("activity provenance authority"))?;
        Ok(ActivityProjection {
            id: parse(self.id, SageActivityId::parse, "activity id")?,
            turn_id: parse(self.turn_id, SageTurnId::parse, "turn id")?,
            parent_activity_id: self
                .parent_activity_id
                .map(|id| parse(id, SageActivityId::parse, "parent activity"))
                .transpose()?,
            parent_item_id: parse(self.parent_item_id, SageItemId::parse, "parent item")?,
            role: ActivityRole::stored(&self.role)?,
            lifecycle: ActivityLifecycle::stored(&self.lifecycle)?,
            depth: u8::try_from(self.depth).map_err(|_| StoreError::Corrupt("activity depth"))?,
            provenance,
            revision: entity_revision_from_i64(self.revision)?,
        })
    }
}

pub(super) fn load_activities(
    connection: &rusqlite::Connection,
    turns: &[&TurnRow],
) -> Result<BTreeMap<String, Vec<ActivityProjection>>, StoreError> {
    let mut grouped = BTreeMap::<_, Vec<_>>::new();
    if turns.is_empty() {
        return Ok(grouped);
    }
    let rows: Vec<ActivityRow> = connection.cached_rows(
        "SELECT id,turn_id,parent_activity_id,parent_item_id,role,lifecycle,depth,
                provenance_json,revision FROM session_activities
         WHERE turn_id IN (SELECT value FROM json_each(?1))
         ORDER BY turn_id,observed_sequence LIMIT 129",
        [turn_ids(turns.iter().copied())],
    )?;
    if rows.len() > 128 {
        return Err(StoreError::Corrupt("activity page limit+1"));
    }
    for row in rows {
        grouped
            .entry(row.turn_id.clone())
            .or_default()
            .push(row.project()?);
    }
    Ok(grouped)
}
