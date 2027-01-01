use std::ops::RangeInclusive;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::error::SqliteResultExt;

use super::{
    fingerprint::classify_connection, invalid, legacy, project_migration, tool_result_fold,
};

mod item_kind;

pub(super) const LATEST_VERSION: u32 = FIRST_CHANGE + CHANGES.len() as u32 - 1;
const FIRST_CHANGE: u32 = 5;
const LAST_REBUILD: u32 = 18;

macro_rules! migration {
    ($name:literal) => {
        include_str!(concat!("../../migrations/", $name, ".sql"))
    };
}

const PROJECTS_WITHOUT_LIFECYCLE: [&str; 3] = [
    migration!("001_initial"),
    migration!("002_diff_tabs"),
    migration!("003_editor_buffers"),
];

enum Change {
    Sql(&'static str),
    /// Tables other tables point to are renamed without rewriting those tables.
    RenamingReferencedTables(&'static str),
    Rows(fn(&Transaction<'_>) -> AppResult<()>),
}

use Change::{RenamingReferencedTables, Rows, Sql};

const CHANGES: [Change; 43] = [
    Rows(legacy::convert),
    Sql(migration!("006_resource_trash_intents")),
    Sql(migration!("007_acp_activation_abort")),
    Sql(migration!("008_permission_decisions")),
    Sql(migration!("009_cancelled_permissions")),
    Sql(migration!("010_acp_file_change_snapshots")),
    Rows(add_turn_usage),
    Sql(migration!("012_browser_tabs")),
    Sql(migration!("013_chat_queued_prompts")),
    Sql(migration!("014_chat_image_artifacts")),
    Sql(migration!("015_acp_child_thread_bindings")),
    Sql(migration!("016_acp_child_thread_transcripts")),
    Rows(item_kind::add_compaction_notice),
    Rows(item_kind::add_image),
    Sql(migration!("019_turn_workspace_changes")),
    Sql(migration!("020_chat_title_provenance")),
    Sql(migration!("021_acp_session_scope")),
    Sql(migration!("022_turn_notifications")),
    Sql(migration!("023_session_config_choices")),
    Sql(migration!("024_session_resume_link")),
    Sql(migration!("025_chat_title_source")),
    Sql(migration!("026_session_facts_turn_index")),
    Sql(migration!("027_browser_operation_terminal_index")),
    Sql(migration!("028_turn_undo_intent_indexes")),
    Sql(migration!("029_imported_session_history")),
    Sql(migration!("030_session_capabilities")),
    Sql(migration!("031_acp_child_thread_states")),
    Sql(migration!("032_private_chat_projects")),
    Sql(migration!("033_sign_in_evidence_indexes")),
    Sql(migration!("034_acp_agent_file_writes")),
    Sql(migration!("035_catalog_capabilities")),
    Sql(migration!("036_turn_usage_limit_reset")),
    RenamingReferencedTables(migration!("037_delegation_and_limits")),
    Sql(migration!("038_item_updated_index")),
    Sql(migration!("039_turn_app_closed_reason")),
    Sql(migration!("040_chat_project_move_guard")),
    Sql(migration!("041_fork_rebind_identity_guard")),
    RenamingReferencedTables(migration!("042_delegation_delivery")),
    Sql(migration!("043_acp_child_thread_incremental")),
    Sql(migration!("044_thread_summary_paging")),
    RenamingReferencedTables(migration!("045_capacity_admission_limits")),
    Sql(migration!("046_native_session_import")),
    Sql(migration!("047_turn_checkpoints")),
];

fn add_turn_usage(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction
        .execute_batch(migration!("011_turn_usage_snapshots"))
        .db()?;
    tool_result_fold::apply(transaction)
}

/// Brings an admitted database to `target`, one verified transaction at a time.
pub(super) fn upgrade(connection: &mut Connection, target: u32) -> AppResult<()> {
    let mut version = classify_connection(connection)?.version();
    while version < target {
        let next = match version {
            5 => 7,
            16 => 18,
            version => version + 1,
        }
        .min(target);
        if next < FIRST_CHANGE {
            apply_early_version(connection, next)?;
        } else {
            apply_versions(connection, version + 1..=next)?;
            if classify_connection(connection)?.version() != next {
                return invalid("database did not reach the expected schema version");
            }
        }
        version = next;
    }
    Ok(())
}

/// Takes an empty database through the same versions, to compare a real one with.
pub(super) fn replay(connection: &mut Connection, versions: RangeInclusive<u32>) -> AppResult<()> {
    for version in versions {
        if version < FIRST_CHANGE {
            apply_early_version(connection, version)?;
            continue;
        }
        connection.pragma_update(None, "foreign_keys", false).db()?;
        let transaction = connection.transaction().db()?;
        apply_change(&transaction, version)?;
        transaction.commit().db()?;
    }
    Ok(())
}

fn apply_early_version(connection: &mut Connection, version: u32) -> AppResult<()> {
    match PROJECTS_WITHOUT_LIFECYCLE.get(version as usize - 1) {
        Some(sql) => connection.execute_batch(sql).db(),
        None => {
            let transaction = connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .db()?;
            project_migration::apply(&transaction)?;
            verify_foreign_keys(&transaction)?;
            transaction.commit().db()
        }
    }
}

fn apply_versions(connection: &mut Connection, versions: RangeInclusive<u32>) -> AppResult<()> {
    let last = *versions.end();
    let apply = |connection: &mut Connection| {
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .db()?;
        for version in versions {
            apply_change(&transaction, version)?;
        }
        fail_if_injected("checks", last)?;
        if last <= LAST_REBUILD {
            verify_foreign_keys(&transaction)?;
        }
        transaction.commit().db()
    };
    if matches!(last, 6..=12 | 17 | 18) {
        with_foreign_keys_disabled(connection, apply)
    } else {
        apply(connection)
    }
}

fn apply_change(transaction: &Transaction<'_>, version: u32) -> AppResult<()> {
    match &CHANGES[(version - FIRST_CHANGE) as usize] {
        Sql(sql) => transaction.execute_batch(sql).db()?,
        RenamingReferencedTables(sql) => {
            let set = |on: bool| transaction.pragma_update(None, "legacy_alter_table", on);
            set(true).db()?;
            let renamed = transaction.execute_batch(sql).db();
            let _ = set(false);
            renamed?;
        }
        Rows(change) => change(transaction)?,
    }
    fail_if_injected("schema", version)?;
    transaction
        .execute(
            "INSERT INTO schema_migrations(version,applied_at) VALUES (?1,?2)",
            rusqlite::params![version, now_millis()],
        )
        .db()?;
    transaction
        .pragma_update(None, "user_version", version)
        .db()
}

fn with_foreign_keys_disabled(
    connection: &mut Connection,
    migration: impl FnOnce(&mut Connection) -> AppResult<()>,
) -> AppResult<()> {
    let foreign_keys: bool = connection
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .db()?;
    if !foreign_keys {
        return migration(connection);
    }
    connection.pragma_update(None, "foreign_keys", false).db()?;
    let result = migration(connection);
    connection.pragma_update(None, "foreign_keys", true).db()?;
    result
}

pub(super) fn verify_foreign_keys(connection: &Connection) -> AppResult<()> {
    let broken = connection
        .query_row("PRAGMA foreign_key_check", [], |_| Ok(()))
        .optional()
        .db()?;
    if broken.is_some() {
        return invalid("SQLite foreign_key_check failed");
    }
    Ok(())
}

#[cfg_attr(
    not(any(test, feature = "test-support")),
    expect(unused_variables, reason = "only tests inject failures")
)]
fn fail_if_injected(step: &str, version: u32) -> AppResult<()> {
    #[cfg(any(test, feature = "test-support"))]
    super::test_failpoint::hit(&format!("v{version}-{step}"))?;
    Ok(())
}
