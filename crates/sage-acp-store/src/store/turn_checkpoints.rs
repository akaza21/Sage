//! Durable per-turn Git workspace checkpoint storage (`acp_turn_checkpoints`).

use sage_db::database::Database;

use super::StoreError;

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

pub fn record_pre_turn_checkpoint(
    _database: &Database,
    _record: &RecordPreTurnCheckpoint,
) -> Result<(), StoreError> {
    Ok(())
}

pub fn record_post_turn_checkpoint(
    _database: &Database,
    _turn_id: &str,
    _post_tree_oid: &str,
    _settled_at: i64,
) -> Result<(), StoreError> {
    Ok(())
}

pub fn load_turn_checkpoint(
    _database: &Database,
    _turn_id: &str,
) -> Result<Option<TurnCheckpointRecord>, StoreError> {
    Ok(None)
}

pub fn load_latest_settled_post_tree_oid(
    _database: &Database,
    _project_id: &str,
    _chat_id: &str,
    _from_turn_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(None)
}

pub fn prune_checkpoint_refs(
    _database: &Database,
    _deleted_refs: &[String],
) -> Result<usize, StoreError> {
    Ok(0)
}

pub fn root_has_active_turn(
    _database: &Database,
    _canonical_root_path: &str,
) -> Result<bool, StoreError> {
    Ok(false)
}
