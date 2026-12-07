use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

use super::super::{
    backup::ensure,
    fingerprint::{SchemaClass, database_fingerprint},
    invalid,
    opened::OpenedDatabase,
    opened_database,
    paths::MigrationPaths,
    platform, probe,
    step::{immediate, record_version},
};
use super::{
    apply_v6_and_v7_atomically, apply_v7, apply_v8, apply_v9, apply_v10, apply_v11, apply_v12,
    apply_v13,
    child_thread::{apply_through_v16, build_fresh_v16, upgrade_v14_through_v16},
    verify_reached, verify_v8_foreign_keys, with_foreign_keys_disabled,
};

pub(in crate::migration) fn apply_v17(connection: &mut Connection) -> AppResult<()> {
    apply_item_kind_version(connection, 17, apply_v17_steps)
}

pub(in crate::migration) fn apply_through_v17(connection: &mut Connection) -> AppResult<()> {
    apply_through_v16(connection)?;
    apply_v17(connection)
}

pub(in crate::migration) fn build_fresh_v17(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v16(connection)?;
    apply_v17(connection)
}

pub fn apply_through_v18(connection: &mut Connection) -> AppResult<()> {
    apply_through_v17(connection)?;
    apply_v18(connection)
}

pub(in crate::migration) fn build_fresh_v18(connection: &mut Connection) -> AppResult<()> {
    build_fresh_v17(connection)?;
    apply_v18(connection)
}

pub(in crate::migration) fn apply_v18(connection: &mut Connection) -> AppResult<()> {
    apply_item_kind_version(connection, 18, apply_v18_steps)
}

pub(in crate::migration) fn upgrade_current_through_v9(
    paths: &MigrationPaths,
    source_schema: SchemaClass,
) -> AppResult<OpenedDatabase> {
    let verified_backup = if matches!(
        source_schema,
        SchemaClass::CurrentV16 | SchemaClass::CurrentV17
    ) {
        super::super::v18_backup::ensure_for_v18_source(paths, source_schema)?
    } else {
        ensure(paths)?
    };
    let anchor = platform::anchor_existing_sqlite(&paths.live, true)?;
    if probe::classify_live(paths)? != source_schema {
        return invalid("current SQLite path changed before its anchored upgrade");
    }
    let mut connection = Connection::open(&paths.live).db()?;
    if database_fingerprint(&connection)? != verified_backup.source.database {
        return invalid("current source changed after original-schema backup publication");
    }
    if !source_schema.has_reached(SchemaClass::CurrentV5) || source_schema.is_v18_or_later() {
        return invalid("in-place upgrade source is not admitted");
    }
    if !source_schema.has_reached(SchemaClass::CurrentV6) {
        apply_v6_and_v7_atomically(&mut connection)?;
    } else if !source_schema.has_reached(SchemaClass::CurrentV7) {
        apply_v7(&mut connection)?;
    }
    if !source_schema.has_reached(SchemaClass::CurrentV8) {
        apply_v8(&mut connection)?;
    }
    if !source_schema.has_reached(SchemaClass::CurrentV9) {
        apply_v9(&mut connection)?;
    }
    if !source_schema.has_reached(SchemaClass::CurrentV10) {
        apply_v10(&mut connection)?;
    }
    if !source_schema.has_reached(SchemaClass::CurrentV11) {
        apply_v11(&mut connection)?;
    }
    if !source_schema.has_reached(SchemaClass::CurrentV12) {
        apply_v12(&mut connection)?;
    }
    if !source_schema.has_reached(SchemaClass::CurrentV13) {
        apply_v13(&mut connection)?;
    }
    upgrade_v14_through_v16(&mut connection, source_schema)?;
    if source_schema == SchemaClass::CurrentV16 {
        apply_v17_and_v18_atomically(&mut connection)?;
    } else {
        if !source_schema.has_reached(SchemaClass::CurrentV17) {
            apply_v17(&mut connection)?;
        }
        apply_v18(&mut connection)?;
    }
    anchor.verify_path(&paths.live)?;
    Ok(opened_database(connection, anchor))
}

pub(in crate::migration) fn apply_v17_and_v18_atomically(
    connection: &mut Connection,
) -> AppResult<()> {
    apply_item_kind_version(connection, 18, |connection| {
        apply_v17_steps(connection)?;
        record_version(connection, 17)?;
        apply_v18_steps(connection)
    })
}

fn apply_item_kind_version(
    connection: &mut Connection,
    version: u32,
    steps: fn(&Connection) -> AppResult<()>,
) -> AppResult<()> {
    with_foreign_keys_disabled(connection, |connection| {
        immediate(connection, |transaction| {
            steps(transaction)?;
            #[cfg(any(test, feature = "test-support"))]
            if version == 18 {
                super::super::test_failpoint::hit("v17-to-v18-after-schema")?;
            }
            record_version(transaction, version)?;
            #[cfg(any(test, feature = "test-support"))]
            if version == 18 {
                super::super::test_failpoint::hit("v17-to-v18-after-markers")?;
            }
            verify_v8_foreign_keys(transaction)
        })
    })?;
    verify_reached(connection, version)
}

pub(in crate::migration) fn apply_v17_steps(connection: &Connection) -> AppResult<()> {
    rebuild_items(
        connection,
        "CREATE TABLE items (",
        "items_v17",
        "'text', 'thoughtSummary', 'plan', 'toolCall', 'toolUpdateResult',",
        "'text', 'thoughtSummary', 'plan', 'compactionNotice', 'toolCall', 'toolUpdateResult',",
    )
}

pub(in crate::migration) fn apply_v18_steps(connection: &Connection) -> AppResult<()> {
    rebuild_items(
        connection,
        "CREATE TABLE \"items\" (",
        "items_v18",
        "'text', 'thoughtSummary', 'plan', 'compactionNotice', 'toolCall', 'toolUpdateResult',",
        "'text', 'thoughtSummary', 'plan', 'compactionNotice', 'image', 'toolCall', 'toolUpdateResult',",
    )
}

fn rebuild_items(
    connection: &Connection,
    original_prefix: &str,
    replacement_table: &str,
    old_kind: &str,
    new_kind: &str,
) -> AppResult<()> {
    let original: String = connection
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name='items'",
            [],
            |row| row.get(0),
        )
        .db()?;
    if original.matches(old_kind).count() != 1 || !original.starts_with(original_prefix) {
        return invalid("item table source is not the exact admitted shape");
    }
    let replacement = original
        .replacen(
            original_prefix,
            &format!("CREATE TABLE {replacement_table} ("),
            1,
        )
        .replacen(old_kind, new_kind, 1);
    let schema_objects = connection
        .prepare("SELECT name, sql FROM sqlite_schema WHERE tbl_name='items' AND type IN ('index','trigger') AND sql IS NOT NULL ORDER BY type,name").db()?
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).db()?
        .collect::<Result<Vec<_>, _>>().db()?;
    let names = schema_objects
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>();
    if names
        != [
            "idx_items_owner",
            "ux_items_external_epoch_kind",
            "deny_item_delete",
            "deny_item_invalid_transition",
            "deny_terminal_item_mutation",
            "deny_tool_invalid_transition",
            "release_deleted_item_usage",
        ]
    {
        return invalid("item indexes or triggers are incomplete");
    }
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))
        .db()?;
    connection.execute_batch(&replacement).db()?;
    connection.execute_batch(&format!(
        "INSERT INTO {replacement_table} SELECT * FROM items; DROP TABLE items; ALTER TABLE {replacement_table} RENAME TO items;"
    )).db()?;
    for (_, sql) in schema_objects {
        connection.execute_batch(&sql).db()?;
    }
    let copied: i64 = connection
        .query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))
        .db()?;
    if copied != count {
        return invalid("item rebuild changed its row count");
    }
    Ok(())
}
