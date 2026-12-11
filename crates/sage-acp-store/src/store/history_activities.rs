use std::collections::BTreeMap;

use rusqlite::params_from_iter;

use sage_acp_core::ActivityRole;

use crate::projection::ActivityProjection;
use sage_acp_protocol::{
    contract::{EntityRevision, SageActivityId, SageItemId, SageTurnId},
    intent::ActivityProvenanceV1,
};
use sage_core::limits::LIMITS;

use super::{StoreError, history::TurnRow};

pub(super) fn retain_bounded_turn_prefix(
    connection: &rusqlite::Connection,
    turns: &mut Vec<TurnRow>,
    has_more: &mut bool,
) -> Result<(), StoreError> {
    if turns.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = turns.iter().map(|value| value.id.as_str()).collect();
    let marks = vec!["?"; ids.len()].join(",");
    let sql = format!(
        "SELECT turn_id,COUNT(*) FROM session_activities
         WHERE turn_id IN ({marks}) GROUP BY turn_id LIMIT 21"
    );
    let mut statement = connection.prepare(&sql)?;
    let mut counts = BTreeMap::new();
    for row in statement.query_map(params_from_iter(ids.iter()), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })? {
        let (turn_id, count) = row?;
        if count < 0 || count > LIMITS.native_thread_projection.activity_groups_per_turn as i64 {
            return Err(StoreError::Corrupt("activity groups per turn"));
        }
        counts.insert(turn_id, count as usize);
    }
    let mut retained = 0_usize;
    let mut keep = turns.len();
    for (index, turn) in turns.iter().enumerate() {
        let next = retained
            .checked_add(counts.get(&turn.id).copied().unwrap_or(0))
            .ok_or(StoreError::Corrupt("activity page count"))?;
        if next > LIMITS.native_thread_projection.activity_nodes_per_page as usize {
            keep = index;
            *has_more = true;
            break;
        }
        retained = next;
    }
    turns.truncate(keep);
    Ok(())
}

pub(super) fn load_activities(
    connection: &rusqlite::Connection,
    turns: &[TurnRow],
) -> Result<BTreeMap<String, Vec<ActivityProjection>>, StoreError> {
    let mut grouped = BTreeMap::new();
    if turns.is_empty() {
        return Ok(grouped);
    }
    let ids: Vec<&str> = turns.iter().map(|value| value.id.as_str()).collect();
    let marks = vec!["?"; ids.len()].join(",");
    let sql = format!(
        "SELECT id,turn_id,parent_activity_id,parent_item_id,role,lifecycle,depth,
                provenance_json,revision FROM session_activities WHERE turn_id IN ({marks})
         ORDER BY turn_id,observed_sequence LIMIT 129"
    );
    let mut statement = connection.prepare(&sql)?;
    let mut seen = 0;
    for row in statement.query_map(params_from_iter(ids.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, i64>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, i64>(8)?,
        ))
    })? {
        seen += 1;
        if seen > 128 {
            return Err(StoreError::Corrupt("activity page limit+1"));
        }
        let row = row?;
        let turn = row.1.clone();
        let provenance = serde_json::from_str::<ActivityProvenanceV1>(&row.7)
            .map_err(|_| StoreError::Corrupt("activity provenance"))?;
        provenance
            .validate_for_persistence()
            .map_err(|_| StoreError::Corrupt("activity provenance authority"))?;
        grouped
            .entry(turn.clone())
            .or_insert_with(Vec::new)
            .push(ActivityProjection {
                id: SageActivityId::parse(row.0).map_err(|_| StoreError::Corrupt("activity id"))?,
                turn_id: SageTurnId::parse(turn).map_err(|_| StoreError::Corrupt("turn id"))?,
                parent_activity_id: row
                    .2
                    .map(SageActivityId::parse)
                    .transpose()
                    .map_err(|_| StoreError::Corrupt("parent activity"))?,
                parent_item_id: SageItemId::parse(row.3)
                    .map_err(|_| StoreError::Corrupt("parent item"))?,
                role: parse_role(&row.4)?,
                lifecycle: super::state::parse_activity_lifecycle(&row.5)?,
                depth: u8::try_from(row.6).map_err(|_| StoreError::Corrupt("activity depth"))?,
                provenance,
                revision: EntityRevision::new(row.8 as u64)
                    .map_err(|_| StoreError::Corrupt("activity revision"))?,
            });
    }
    Ok(grouped)
}

fn parse_role(value: &str) -> Result<ActivityRole, StoreError> {
    match value {
        "root" => Ok(ActivityRole::Root),
        "fork" => Ok(ActivityRole::Fork),
        "child" => Ok(ActivityRole::Child),
        "unknown" => Ok(ActivityRole::Unknown),
        _ => Err(StoreError::Corrupt("activity role")),
    }
}
