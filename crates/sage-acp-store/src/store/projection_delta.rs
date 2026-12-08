use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use sage_acp_protocol::contract::{
    EntityRevision, ProjectionRevision, SageAgentSessionId, SageChatId, SageProjectId, SageRootId,
    SageTurnId,
};
use sage_core::encoded_len::encoded_len;
use serde::Serialize;

use sage_acp_core::ProjectionChangedV1;

use crate::projection::ItemProjection;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectionDeltaV1 {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub projection_revision: ProjectionRevision,
    pub turn_id: SageTurnId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_revision: Option<EntityRevision>,
    pub items: Vec<ItemProjection>,
}

use super::{
    StoreError,
    projection_decode::{ItemRow, decode_item},
};

const MAX_TRACKED_STREAMS: usize = 32;
const MAX_DELTA_ITEMS: usize = 8;
const MAX_DELTA_BYTES: usize = 256 * 1024;

#[derive(Default)]
struct StreamState {
    turn_id: String,
    activity_count: i64,
    last_updated_at: i64,
    item_revisions: HashMap<String, i64>,
}

/// Tracks the last-emitted streaming turn item revisions per active
/// `(chat_id, session_id)` so `DesktopProjectionSink` can push incremental
/// `ProjectionDeltaV1` updates without full-page re-reads.
#[derive(Default)]
pub struct ProjectionDeltaTracker {
    streams: HashMap<(String, String), StreamState>,
}

impl ProjectionDeltaTracker {
    pub fn compute_pooled(
        &mut self,
        database: &sage_db::database::Database,
        event: &ProjectionChangedV1,
    ) -> Option<ProjectionDeltaV1> {
        let connection = database.try_pooled_read_connection()?;
        self.compute(&connection, event)
    }

    pub fn compute(
        &mut self,
        connection: &Connection,
        event: &ProjectionChangedV1,
    ) -> Option<ProjectionDeltaV1> {
        let key = (
            event.chat_id.as_str().to_owned(),
            event.session_id.as_str().to_owned(),
        );
        let active_turn: Option<(String, i64)> = connection
            .prepare_cached(
                "SELECT id, revision FROM turns
                 WHERE project_id=?1 AND chat_id=?2 AND session_id=?3
                   AND state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown')
                 ORDER BY ordinal DESC, id DESC LIMIT 1",
            )
            .ok()?
            .query_row(
                params![
                    event.project_id.as_str(),
                    event.chat_id.as_str(),
                    event.session_id.as_str(),
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((turn_id_str, turn_rev_raw)) = active_turn else {
            self.streams.remove(&key);
            return None;
        };
        let activity_count: i64 = connection
            .prepare_cached("SELECT COUNT(*) FROM session_activities WHERE turn_id=?1")
            .ok()
            .and_then(|mut stmt| stmt.query_row([&turn_id_str], |row| row.get(0)).ok())
            .unwrap_or(0);
        let previous_same_turn = self
            .streams
            .get(&key)
            .filter(|prev| prev.turn_id == turn_id_str && prev.activity_count == activity_count)
            .map(|prev| prev.last_updated_at);
        let current_items = load_item_revisions(
            connection,
            event.project_id.as_str(),
            event.chat_id.as_str(),
            event.session_id.as_str(),
            &turn_id_str,
            previous_same_turn,
        )
        .ok()?;
        let max_updated = current_items
            .iter()
            .map(|(_, _, _, updated_at)| *updated_at)
            .max()
            .unwrap_or(previous_same_turn.unwrap_or(0));

        if previous_same_turn.is_none() {
            let mut next_revisions = HashMap::with_capacity(current_items.len());
            for (id, rev, _, _) in &current_items {
                next_revisions.insert(id.clone(), *rev);
            }
            if self.streams.len() >= MAX_TRACKED_STREAMS && !self.streams.contains_key(&key) {
                self.streams.clear();
            }
            self.streams.insert(
                key,
                StreamState {
                    turn_id: turn_id_str,
                    activity_count,
                    last_updated_at: max_updated,
                    item_revisions: next_revisions,
                },
            );
            return None;
        }

        let state = self.streams.get_mut(&key).expect("same_turn implies Some");
        state.last_updated_at = state.last_updated_at.max(max_updated);
        let mut changed_ids = Vec::new();
        let mut ineligible_or_overflow = false;
        for (id, rev, kind, _) in &current_items {
            if state.item_revisions.get(id).copied() == Some(*rev) {
                continue;
            }
            state.item_revisions.insert(id.clone(), *rev);
            if ineligible_or_overflow {
                continue;
            }
            if !is_delta_eligible_kind(kind) || changed_ids.len() >= MAX_DELTA_ITEMS {
                ineligible_or_overflow = true;
                continue;
            }
            changed_ids.push(id.clone());
        }
        if ineligible_or_overflow || changed_ids.is_empty() {
            if changed_ids.is_empty() {
                self.streams.remove(&key);
            }
            return None;
        }

        let project_roots = load_project_roots(connection, event.project_id.as_str()).ok()?;
        let mut items = Vec::with_capacity(changed_ids.len());
        for id in &changed_ids {
            let item = load_single_item(connection, id, &project_roots).ok()?;
            items.push(item);
        }
        if encoded_len(&items).ok()? > MAX_DELTA_BYTES {
            return None;
        }
        let turn_id = SageTurnId::parse(turn_id_str).ok()?;
        let turn_revision = u64::try_from(turn_rev_raw)
            .ok()
            .and_then(|v| EntityRevision::new(v).ok());
        Some(ProjectionDeltaV1 {
            project_id: event.project_id.clone(),
            chat_id: event.chat_id.clone(),
            session_id: event.session_id.clone(),
            projection_revision: event.projection_revision,
            turn_id,
            turn_revision,
            items,
        })
    }
}

fn is_delta_eligible_kind(kind: &str) -> bool {
    matches!(
        kind,
        "text"
            | "userPrompt"
            | "thoughtSummary"
            | "plan"
            | "toolCall"
            | "extensionMessage"
            | "error"
            | "unsupported"
    )
}

fn load_item_revisions(
    connection: &Connection,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: &str,
    since_updated_at: Option<i64>,
) -> Result<Vec<(String, i64, String, i64)>, StoreError> {
    let mut result = Vec::new();
    if let Some(since) = since_updated_at {
        let mut statement = connection.prepare_cached(
            "SELECT id, revision, kind, updated_at FROM items
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4
               AND origin='primary' AND updated_at>=?5
             ORDER BY ordinal ASC, id ASC",
        )?;
        let rows = statement.query_map(
            params![project_id, chat_id, session_id, turn_id, since],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        for row in rows {
            result.push(row?);
        }
    } else {
        let mut statement = connection.prepare_cached(
            "SELECT id, revision, kind, updated_at FROM items
             WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND origin='primary'
             ORDER BY ordinal ASC, id ASC",
        )?;
        let rows = statement
            .query_map(params![project_id, chat_id, session_id, turn_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?;
        for row in rows {
            result.push(row?);
        }
    }
    Ok(result)
}

fn load_project_roots(
    connection: &Connection,
    project_id: &str,
) -> Result<Vec<SageRootId>, StoreError> {
    let mut statement = connection
        .prepare_cached("SELECT id FROM project_roots WHERE project_id=?1 ORDER BY id ASC")?;
    let rows = statement.query_map([project_id], |row| row.get::<_, String>(0))?;
    let mut roots = Vec::new();
    for row in rows {
        if let Ok(root) = SageRootId::parse(row?) {
            roots.push(root);
        }
    }
    Ok(roots)
}

fn load_single_item(
    connection: &Connection,
    item_id: &str,
    project_roots: &[SageRootId],
) -> Result<ItemProjection, StoreError> {
    let mut statement = connection.prepare_cached(
        "SELECT id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,activity_id,
                kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,
                payload_digest,revision,created_at,updated_at,terminal_at
         FROM items WHERE id=?1",
    )?;
    let row = statement.query_row([item_id], |row| {
        Ok(ItemRow {
            id: row.get(0)?,
            project_id: row.get(1)?,
            chat_id: row.get(2)?,
            session_id: row.get(3)?,
            turn_id: row.get(4)?,
            runtime_epoch: row.get(5)?,
            ordinal: row.get(6)?,
            origin: row.get(7)?,
            activity_id: row.get(8)?,
            kind: row.get(9)?,
            lifecycle: row.get(10)?,
            tool_state: row.get(11)?,
            external_item_id: row.get(12)?,
            payload_json: row.get(13)?,
            payload_bytes: row.get(14)?,
            payload_digest: row.get(15)?,
            revision: row.get(16)?,
            created_at: row.get(17)?,
            updated_at: row.get(18)?,
            terminal_at: row.get(19)?,
        })
    })?;
    decode_item(row, None, project_roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_protocol::contract::{
        ProjectionRevision, SageAgentSessionId, SageChatId, SageProjectId,
    };

    #[test]
    fn delta_tracker_emits_changed_item_updates_and_falls_back_on_terminal() {
        let db = crate::test_database::open_database(std::path::Path::new(":memory:")).unwrap();
        let conn = db.connection();
        conn.execute_batch(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('p','P',1,1,1);
             INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('c','p',0,'C',1,1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
               VALUES('s','p','c',0,'b','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','ext','{}','active','hot',0,0,1,1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
               VALUES('p','c','s',1,'running','dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd',1);
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at)
               VALUES('t','p','c','s',1,0,'ci','running','correlated',0,1,1);",
        )
        .unwrap();
        let make_event = |rev: u64| ProjectionChangedV1 {
            project_id: SageProjectId::parse("p").unwrap(),
            chat_id: SageChatId::parse("c").unwrap(),
            session_id: SageAgentSessionId::parse("s").unwrap(),
            projection_revision: ProjectionRevision::new(rev).unwrap(),
            child_projection_epoch: 0,
        };
        let mut tracker = ProjectionDeltaTracker::default();
        // First notice on a new turn seeds the baseline and falls back to full page load.
        assert!(tracker.compute(&conn, &make_event(1)).is_none());

        // Inserting a streaming text item emits a 1-item delta.
        let p1 = r#"{"kind":"text","payload":{"text":"Hello"}}"#;
        let d1 = crate::store::hex_digest(p1.as_bytes());
        conn.execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
             VALUES('i1','p','c','s','t',1,0,'primary','text','streaming',NULL,'e1',?1,?2,?3,0,1,1,NULL)",
            params![p1, p1.len() as i64, d1],
        )
        .unwrap();
        let delta1 = tracker
            .compute(&conn, &make_event(2))
            .expect("expected delta");
        assert_eq!(delta1.turn_id.as_str(), "t");
        assert_eq!(delta1.items.len(), 1);
        assert_eq!(delta1.items[0].id.as_str(), "i1");

        // Updating the item emits only the updated item.
        let p2 = r#"{"kind":"text","payload":{"text":"Hello world"}}"#;
        let d2 = crate::store::hex_digest(p2.as_bytes());
        conn.execute(
            "UPDATE items SET payload_json=?1,payload_bytes=?2,payload_digest=?3,revision=1,updated_at=2 WHERE id='i1'",
            params![p2, p2.len() as i64, d2],
        )
        .unwrap();
        let delta2 = tracker
            .compute(&conn, &make_event(3))
            .expect("expected delta");
        assert_eq!(delta2.items.len(), 1);
        assert_eq!(delta2.items[0].revision.get(), 1);

        // Terminal turn falls back to full page load (returns None).
        conn.execute(
            "UPDATE turns SET state='completed',terminal_at=3 WHERE id='t'",
            [],
        )
        .unwrap();
        assert!(tracker.compute(&conn, &make_event(4)).is_none());
    }

    #[test]
    fn delta_tracker_incremental_scan_handles_multi_item_and_same_ms_updates() {
        let db = crate::test_database::open_database(std::path::Path::new(":memory:")).unwrap();
        let conn = db.connection();
        conn.execute_batch(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at) VALUES('p','P',1,1,1);
             INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at) VALUES('c','p',0,'C',1,1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,external_session_id,capabilities_json,state,residency,legacy,revision,projection_revision,created_at,updated_at)
               VALUES('s','p','c',0,'b','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','ext','{}','active','hot',0,0,1,1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
               VALUES('p','c','s',1,'running','dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd',1);
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,revision,created_at,updated_at)
               VALUES('t','p','c','s',1,0,'ci','running','correlated',0,1,1);",
        )
        .unwrap();
        let make_event = |rev: u64| ProjectionChangedV1 {
            project_id: SageProjectId::parse("p").unwrap(),
            chat_id: SageChatId::parse("c").unwrap(),
            session_id: SageAgentSessionId::parse("s").unwrap(),
            projection_revision: ProjectionRevision::new(rev).unwrap(),
            child_projection_epoch: 0,
        };
        let p_old = r#"{"kind":"text","payload":{"text":"old"}}"#;
        let d_old = crate::store::hex_digest(p_old.as_bytes());
        conn.execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
             VALUES('i0','p','c','s','t',1,0,'primary','text','completed',NULL,'e0',?1,?2,?3,0,1,1,1)",
            params![p_old, p_old.len() as i64, d_old],
        )
        .unwrap();
        let mut tracker = ProjectionDeltaTracker::default();
        assert!(tracker.compute(&conn, &make_event(1)).is_none());

        let p1 = r#"{"kind":"text","payload":{"text":"live"}}"#;
        let d1 = crate::store::hex_digest(p1.as_bytes());
        conn.execute(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
             VALUES('i1','p','c','s','t',1,1,'primary','text','streaming',NULL,'e1',?1,?2,?3,0,5,5,NULL)",
            params![p1, p1.len() as i64, d1],
        )
        .unwrap();
        let delta1 = tracker
            .compute(&conn, &make_event(2))
            .expect("new item delta");
        assert_eq!(delta1.items.len(), 1);
        assert_eq!(delta1.items[0].id.as_str(), "i1");

        let p2 = r#"{"kind":"text","payload":{"text":"live more"}}"#;
        let d2 = crate::store::hex_digest(p2.as_bytes());
        conn.execute(
            "UPDATE items SET payload_json=?1,payload_bytes=?2,payload_digest=?3,revision=1,updated_at=5 WHERE id='i1'",
            params![p2, p2.len() as i64, d2],
        )
        .unwrap();
        let delta2 = tracker
            .compute(&conn, &make_event(3))
            .expect("same-ms update delta");
        assert_eq!(delta2.items.len(), 1);
        assert_eq!(delta2.items[0].id.as_str(), "i1");
        assert_eq!(delta2.items[0].revision.get(), 1);
    }
}
