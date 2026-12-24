mod limits;
pub(crate) mod replace_record;
mod snapshot_revision;
pub(crate) mod store;

use rusqlite::{OptionalExtension, params};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_db::error::SqliteResultExt;

use crate::workbench::restore::validate_resource_for_project;
use sage_db::database::Database;
use sage_domain::{
    editor::{BufferSnapshotAck, BufferSnapshotRequest, PersistedEditorBuffer},
    resource::ResourceRef,
};

use self::{limits::preflight_dirty_recovery, snapshot_revision::settled_by_stored};

use sage_acp_store::{MAX_DIRTY_BUFFERS, MAX_TOTAL_DIRTY_BYTES};

fn stored_line_ending(line_ending: &str) -> &str {
    if line_ending == "mixed" {
        "lf"
    } else {
        line_ending
    }
}

fn write_editor_buffer(
    database: &Database,
    project_id: &str,
    request: &BufferSnapshotRequest,
    content: &str,
    buffer_fingerprint: &str,
    rebase: bool,
) -> AppResult<BufferSnapshotAck> {
    let byte_len = content.len() as i64;
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;

    let (stored, settled) = settled_by_stored(
        &transaction,
        project_id,
        request,
        buffer_fingerprint,
        rebase,
    )?;
    if let Some(ack) = settled {
        return Ok(ack);
    }
    let (other_count, other_bytes): (i64, i64) = transaction
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(buffer_byte_len), 0)
             FROM editor_buffers
             WHERE project_id = ?1
               AND NOT (root_id = ?2 AND relative_path = ?3)",
            params![
                project_id,
                request.resource.root_id,
                request.resource.relative_path
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .db()?;
    if !stored && other_count >= MAX_DIRTY_BUFFERS {
        return Err(AppError::ResourceLimit(format!(
            "project already has the {MAX_DIRTY_BUFFERS}-buffer limit"
        )));
    }
    if other_bytes + byte_len > MAX_TOTAL_DIRTY_BYTES {
        return Err(AppError::ResourceLimit(format!(
            "dirty buffers exceed the {} MiB project limit",
            MAX_TOTAL_DIRTY_BYTES / 1024 / 1024
        )));
    }
    let updated_at = now_millis();
    transaction
        .execute(
            "INSERT INTO editor_buffers (
               project_id, root_id, relative_path, base_fingerprint,
               base_byte_len, base_modified_at, line_ending, buffer_content,
               buffer_byte_len, buffer_fingerprint, revision,
               pending_temp_path, updated_at
             ) VALUES (
               ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, ?12
             )
             ON CONFLICT(project_id, root_id, relative_path) DO UPDATE SET
               base_fingerprint = excluded.base_fingerprint,
               base_byte_len = excluded.base_byte_len,
               base_modified_at = excluded.base_modified_at,
               line_ending = excluded.line_ending,
               buffer_content = excluded.buffer_content,
               buffer_byte_len = excluded.buffer_byte_len,
               buffer_fingerprint = excluded.buffer_fingerprint,
               revision = excluded.revision,
               pending_temp_path = NULL,
               updated_at = excluded.updated_at",
            params![
                project_id,
                request.resource.root_id,
                request.resource.relative_path,
                request.base.fingerprint,
                request.base.byte_len as i64,
                request.base.modified_at.map(|value| value as i64),
                stored_line_ending(&request.line_ending),
                content,
                byte_len,
                buffer_fingerprint,
                request.revision as i64,
                updated_at,
            ],
        )
        .db()?;
    set_matching_tab_dirty(
        &transaction,
        project_id,
        &request.resource,
        true,
        updated_at,
    )
    .db()?;
    transaction.commit().db()?;
    Ok(BufferSnapshotAck {
        revision: request.revision,
        persisted_at: updated_at as u64,
        dirty: true,
        applied: true,
    })
}

fn delete_buffer_in(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    resource: &ResourceRef,
    updated_at: i64,
) -> rusqlite::Result<()> {
    transaction.execute(
        "DELETE FROM editor_buffers
         WHERE project_id = ?1 AND root_id = ?2 AND relative_path = ?3",
        params![project_id, resource.root_id, resource.relative_path],
    )?;
    set_matching_tab_dirty(transaction, project_id, resource, false, updated_at)
}

fn editor_buffer_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PersistedEditorBuffer> {
    let (line_ending, content): (String, String) = (row.get(5)?, row.get(6)?);
    let is_mixed = line_ending == "lf" && content.contains("\r\n");
    Ok(PersistedEditorBuffer {
        resource: ResourceRef {
            root_id: row.get(0)?,
            relative_path: row.get(1)?,
        },
        base_fingerprint: row.get(2)?,
        base_byte_len: row.get::<_, i64>(3)? as u64,
        base_modified_at: row.get::<_, Option<i64>>(4)?.map(|value| value as u64),
        line_ending: if is_mixed {
            "mixed".into()
        } else {
            line_ending
        },
        content,
        byte_len: row.get::<_, i64>(7)? as u64,
        buffer_fingerprint: row.get(8)?,
        revision: row.get::<_, i64>(9)? as u64,
        pending_temp_path: row.get(10)?,
    })
}

fn set_matching_tab_dirty(
    transaction: &rusqlite::Transaction<'_>,
    project_id: &str,
    resource: &ResourceRef,
    dirty: bool,
    updated_at: i64,
) -> rusqlite::Result<()> {
    transaction.execute(
        "UPDATE workbench_tabs
         SET dirty = ?4, updated_at = ?5
         WHERE project_id = ?1
           AND json_extract(metadata_json, '$.resource.rootId') = ?2
           AND json_extract(metadata_json, '$.resource.relativePath') = ?3",
        params![
            project_id,
            resource.root_id,
            resource.relative_path,
            i64::from(dirty),
            updated_at
        ],
    )?;
    Ok(())
}
