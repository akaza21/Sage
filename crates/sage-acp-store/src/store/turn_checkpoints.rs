//! Durable per-turn Git workspace checkpoint storage (`acp_turn_checkpoints`).

use std::path::Path;

use rusqlite::params;
use sage_db::database::Database;
use sage_project::conservative_overlap_key;

use super::{
    StoreError,
    facts::commit,
    rows::{Rows, row},
};

const CHECKPOINT_REF_PREFIX: &str = "refs/sage/checkpoints/";
const MAX_CHECKPOINT_REF_BYTES: usize = 256;

row! {
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct TurnCheckpointRecord {
        pub turn_id: String,
        pub project_id: String,
        pub chat_id: String,
        pub session_id: String,
        pub root_id: String,
        pub checkpoint_ref: String,
        pub pre_tree_oid: String,
        pub post_tree_oid: Option<String>,
        pub head_oid: Option<String>,
        pub created_at: i64,
        pub settled_at: Option<i64>,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordPreTurnCheckpoint {
    pub turn_id: String,
    pub project_id: String,
    pub chat_id: String,
    pub session_id: String,
    pub root_id: String,
    pub checkpoint_ref: String,
    pub pre_tree_oid: String,
    pub head_oid: Option<String>,
    pub created_at: i64,
}

fn valid_hex_oid(oid: &str) -> bool {
    oid.len() == 40
        && oid
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_checkpoint_ref(checkpoint_ref: &str) -> bool {
    checkpoint_ref.starts_with(CHECKPOINT_REF_PREFIX)
        && checkpoint_ref.len() > CHECKPOINT_REF_PREFIX.len()
        && checkpoint_ref.len() <= MAX_CHECKPOINT_REF_BYTES
}

pub fn record_pre_turn_checkpoint(
    database: &Database,
    record: &RecordPreTurnCheckpoint,
) -> Result<(), StoreError> {
    if !valid_hex_oid(&record.pre_tree_oid)
        || record
            .head_oid
            .as_deref()
            .is_some_and(|oid| !valid_hex_oid(oid))
        || !valid_checkpoint_ref(&record.checkpoint_ref)
    {
        return Err(StoreError::Corrupt("turn checkpoint"));
    }
    let connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("checkpoint storage"))?;
    connection.execute(
        "INSERT INTO acp_turn_checkpoints(
           turn_id,project_id,chat_id,session_id,root_id,checkpoint_ref,
           pre_tree_oid,post_tree_oid,head_oid,created_at,settled_at
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,NULL,?8,?9,NULL)
         ON CONFLICT(turn_id) DO NOTHING",
        params![
            &record.turn_id,
            &record.project_id,
            &record.chat_id,
            &record.session_id,
            &record.root_id,
            &record.checkpoint_ref,
            &record.pre_tree_oid,
            record.head_oid.as_deref(),
            record.created_at,
        ],
    )?;
    Ok(())
}

pub fn record_post_turn_checkpoint(
    database: &Database,
    turn_id: &str,
    post_tree_oid: &str,
    settled_at: i64,
) -> Result<(), StoreError> {
    if !valid_hex_oid(post_tree_oid) {
        return Err(StoreError::Corrupt("turn checkpoint post oid"));
    }
    let connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("checkpoint storage"))?;
    connection.execute(
        "UPDATE acp_turn_checkpoints SET post_tree_oid=?2,settled_at=?3 WHERE turn_id=?1",
        params![turn_id, post_tree_oid, settled_at],
    )?;
    Ok(())
}

pub fn load_turn_checkpoint(
    database: &Database,
    turn_id: &str,
) -> Result<Option<TurnCheckpointRecord>, StoreError> {
    Ok(database.read_connection().maybe(
        "SELECT turn_id,project_id,chat_id,session_id,root_id,checkpoint_ref,
                pre_tree_oid,post_tree_oid,head_oid,created_at,settled_at
         FROM acp_turn_checkpoints WHERE turn_id=?1 LIMIT 1",
        [turn_id],
    )?)
}

pub fn load_latest_settled_post_tree_oid(
    database: &Database,
    project_id: &str,
    chat_id: &str,
    from_turn_id: &str,
) -> Result<Option<String>, StoreError> {
    let connection = database.read_connection();
    let Some((from_s_ord, from_t_ord)): Option<(i64, i64)> = connection.maybe(
        "SELECT s.ordinal,t.ordinal
         FROM turns t JOIN agent_sessions s ON s.id=t.session_id
         WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id=?3 LIMIT 1",
        params![project_id, chat_id, from_turn_id],
    )?
    else {
        return Ok(None);
    };
    Ok(connection.maybe(
        concat!(
            "SELECT c.post_tree_oid
             FROM acp_turn_checkpoints c
             JOIN turns t ON t.id=c.turn_id AND t.session_id=c.session_id
             JOIN agent_sessions s ON s.id=t.session_id
             WHERE c.project_id=?1 AND c.chat_id=?2
               AND c.post_tree_oid IS NOT NULL
               AND (s.ordinal>?3 OR (s.ordinal=?3 AND t.ordinal>=?4))
               AND ",
            super::turn_undo::visible_turn!("t.session_id", "t.id"),
            " ORDER BY s.ordinal DESC,t.ordinal DESC LIMIT 1"
        ),
        params![project_id, chat_id, from_s_ord, from_t_ord],
    )?)
}

pub fn prune_checkpoint_refs(
    database: &Database,
    deleted_refs: &[String],
) -> Result<usize, StoreError> {
    if deleted_refs.is_empty() {
        return Ok(0);
    }
    let refs_json = serde_json::to_string(deleted_refs)
        .map_err(|_| StoreError::Corrupt("checkpoint prune refs"))?;
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Corrupt("checkpoint storage"))?;
    let tx = connection.transaction()?;
    let removed = tx.execute(
        "DELETE FROM acp_turn_checkpoints
         WHERE checkpoint_ref IN (SELECT value FROM json_each(?1))",
        [refs_json],
    )?;
    commit(tx)?;
    Ok(removed)
}

/// Returns `true` when any chat across any project sharing `canonical_root_path`
/// currently has a non-terminal turn in flight.
pub fn root_has_active_turn(
    database: &Database,
    canonical_root_path: &str,
) -> Result<bool, StoreError> {
    let overlap_key = conservative_overlap_key(Path::new(canonical_root_path));
    Ok(database.read_connection().one(
        "SELECT EXISTS(
           SELECT 1 FROM turns t
           JOIN project_roots r ON r.project_id=t.project_id
           WHERE (r.absolute_path=?1 OR r.canonical_key=?2)
             AND t.terminal_at IS NULL
         )",
        params![canonical_root_path, overlap_key],
    )?)
}

/// Resolves the durable `turn_id` created for `(session_id, client_intent_id)`.
pub fn turn_id_for_client_intent(
    database: &Database,
    session_id: &str,
    client_intent_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(database.read_connection().maybe(
        "SELECT id FROM turns WHERE session_id=?1 AND client_intent_id=?2 LIMIT 1",
        params![session_id, client_intent_id],
    )?)
}
