use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use rusqlite::{Transaction, params};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::query::Query;
use sage_project::{conservative_overlap_key, persisted_path_text};
use serde_json::{Value, json};
use uuid::Uuid;

use self::roots::{MigratedResourceSpellings, canonical_migrated_path, canonical_or_recorded_root};
use super::{invalid, limits::exists};

pub(crate) mod roots;

/// The root that owns the files of a project: its id and folder.
type FirstRoots = HashMap<String, (String, PathBuf)>;

/// Version 4. The rows were admitted before the backup of this database was made.
pub(super) fn apply(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.script(include_str!("../../migrations/004_project_lifecycle.sql"))?;
    let first_roots = migrate_roots(transaction)?;
    let mut spellings = MigratedResourceSpellings::default();
    migrate_buffers(transaction, &first_roots, &mut spellings)?;
    migrate_tab_resources(transaction, &first_roots, &mut spellings)?;
    transaction.script(
        "DROP TABLE editor_buffers;
         DROP TABLE project_roots;
         ALTER TABLE project_roots_v4 RENAME TO project_roots;
         ALTER TABLE editor_buffers_v4 RENAME TO editor_buffers;
         CREATE INDEX idx_editor_buffers_project_updated
           ON editor_buffers(project_id, updated_at);
         CREATE INDEX idx_project_roots_project_ordinal
           ON project_roots(project_id, ordinal);",
    )?;
    let now = now_millis();
    transaction.run(
        "INSERT INTO project_layouts
         (project_id, active_tab_id, selected_root_id, selected_relative_path, updated_at)
         SELECT p.id,
                (SELECT id FROM workbench_tabs WHERE project_id = p.id
                 ORDER BY kind <> 'chat', position LIMIT 1),
                (SELECT id FROM project_roots WHERE project_id = p.id
                 ORDER BY ordinal LIMIT 1),
                NULL, ?1
         FROM projects p ORDER BY last_opened_at DESC",
        [now],
    )?;
    transaction.run(
        "INSERT INTO app_state(singleton, active_project_id, updated_at)
         VALUES (1, (SELECT id FROM projects ORDER BY last_opened_at DESC LIMIT 1), ?1)",
        [now],
    )?;
    transaction.run(
        "INSERT INTO schema_migrations(version, applied_at) VALUES (4, ?1)",
        [now],
    )?;
    Ok(())
}

fn migrate_roots(transaction: &Transaction<'_>) -> AppResult<FirstRoots> {
    if exists(
        transaction,
        "SELECT 1 FROM projects p
         WHERE NOT EXISTS(SELECT 1 FROM project_roots r WHERE r.project_id = p.id)",
    )? {
        return invalid("legacy project has no folder root");
    }
    let mut first_roots = HashMap::new();
    let mut seen_keys = HashSet::new();
    for (project_id, recorded, ordinal) in transaction.rows(
        "SELECT project_id, absolute_path, ordinal FROM project_roots
         ORDER BY project_id, ordinal",
        [],
        |row| <(String, String, i64)>::try_from(row),
    )? {
        let canonical = canonical_or_recorded_root(&recorded)?;
        let canonical_key = conservative_overlap_key(&canonical);
        if !seen_keys.insert((project_id.clone(), canonical_key.clone())) {
            return invalid(&format!(
                "legacy project {project_id} contains duplicate canonical roots"
            ));
        }
        let root_id = Uuid::new_v4().to_string();
        transaction.run(
            "INSERT INTO project_roots_v4
             (id, project_id, absolute_path, canonical_key, ordinal)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                root_id,
                project_id,
                persisted_path_text(&canonical)?,
                canonical_key,
                ordinal
            ],
        )?;
        first_roots
            .entry(project_id)
            .or_insert((root_id, canonical));
    }
    Ok(first_roots)
}

fn migrate_buffers(
    transaction: &Transaction<'_>,
    first_roots: &FirstRoots,
    spellings: &mut MigratedResourceSpellings,
) -> AppResult<()> {
    if exists(
        transaction,
        "SELECT 1 FROM editor_buffers WHERE octet_length(buffer_content) <> buffer_byte_len",
    )? {
        return invalid("legacy dirty-buffer byte metadata is corrupt");
    }
    for (project_id, recorded) in transaction.rows(
        "SELECT project_id, relative_path FROM editor_buffers ORDER BY rowid",
        [],
        |row| <(String, String)>::try_from(row),
    )? {
        let Some((root_id, root)) = first_roots.get(&project_id) else {
            return invalid(&format!(
                "legacy dirty buffer {recorded} has no project root"
            ));
        };
        let relative_path = canonical_migrated_path(&project_id, root_id, root, &recorded)?;
        spellings.record(root_id, &relative_path)?;
        transaction.run(
            "INSERT INTO editor_buffers_v4 (
               project_id, root_id, relative_path, base_fingerprint, base_byte_len,
               base_modified_at, line_ending, buffer_content, buffer_byte_len,
               buffer_fingerprint, revision, pending_temp_path, updated_at
             )
             SELECT project_id, ?3, ?4, base_fingerprint, base_byte_len,
                    base_modified_at, line_ending, buffer_content, buffer_byte_len,
                    buffer_fingerprint, revision, pending_temp_path, updated_at
             FROM editor_buffers WHERE project_id = ?1 AND relative_path = ?2",
            params![project_id, recorded, root_id, relative_path],
        )?;
    }
    Ok(())
}

fn migrate_tab_resources(
    transaction: &Transaction<'_>,
    first_roots: &FirstRoots,
    spellings: &mut MigratedResourceSpellings,
) -> AppResult<()> {
    let parsed = |error: serde_json::Error| AppError::InvalidRequest(error.to_string());
    for (tab_id, project_id, kind, metadata) in transaction.rows(
        "SELECT id, project_id, kind, metadata_json FROM workbench_tabs",
        [],
        |row| <(String, String, String, String)>::try_from(row),
    )? {
        let mut metadata: Value = serde_json::from_str(&metadata).map_err(parsed)?;
        let is_resource = kind == "file" || kind == "diff";
        let recorded = metadata.get("resourcePath").and_then(Value::as_str);
        let recorded = match recorded {
            Some(recorded) if is_resource => recorded.to_owned(),
            Some(_) => {
                return invalid(&format!(
                    "legacy non-resource tab {tab_id} carries a resource path"
                ));
            }
            None if is_resource => {
                return invalid(&format!("legacy {kind} tab {tab_id} has no resource path"));
            }
            None => continue,
        };
        let Some((root_id, root)) = first_roots.get(&project_id) else {
            return invalid(&format!("legacy resource tab {tab_id} has no project root"));
        };
        let relative_path = canonical_migrated_path(&project_id, root_id, root, &recorded)?;
        spellings.record(root_id, &relative_path)?;
        if let Some(object) = metadata.as_object_mut() {
            object.remove("resourcePath");
            object.insert(
                "resource".into(),
                json!({ "rootId": root_id, "relativePath": relative_path }),
            );
        }
        transaction.run(
            "UPDATE workbench_tabs SET metadata_json = ?2 WHERE id = ?1",
            params![tab_id, serde_json::to_string(&metadata).map_err(parsed)?],
        )?;
    }
    Ok(())
}
