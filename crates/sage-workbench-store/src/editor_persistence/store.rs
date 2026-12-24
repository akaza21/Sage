use super::*;

pub trait EditorBufferStore {
    fn editor_buffer(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<PersistedEditorBuffer>>;

    fn dirty_editor_buffers(
        &self,
        project_id: &str,
        root_id: Option<&str>,
    ) -> AppResult<Vec<PersistedEditorBuffer>>;

    fn unsaved_editor_files(&self, project_id: &str) -> AppResult<Vec<ResourceRef>>;

    /// The text of every file in the folder `from` goes along to `to`.
    fn move_unsaved_editor_text(
        &self,
        project_id: &str,
        from: &ResourceRef,
        to: &ResourceRef,
    ) -> AppResult<()>;

    fn roots_with_interrupted_saves(&self) -> AppResult<Vec<(String, String)>>;

    fn drop_unsaved_editor_text_before(&self, cutoff: i64) -> AppResult<()>;

    fn persist_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        content: &str,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck>;

    fn rebase_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        content: &str,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck>;

    fn apply_clean_editor_snapshot(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
    ) -> AppResult<BufferSnapshotAck>;

    fn set_editor_pending_temp(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        temp_path: &str,
    ) -> AppResult<()>;

    fn clear_editor_pending_temp(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()>;

    fn delete_editor_buffer(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()>;
}

impl EditorBufferStore for Database {
    fn editor_buffer(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<PersistedEditorBuffer>> {
        self.connection()
            .query_row(
                "SELECT root_id, relative_path, base_fingerprint, base_byte_len,
                        base_modified_at, line_ending, buffer_content,
                        buffer_byte_len, buffer_fingerprint, revision,
                        pending_temp_path
                 FROM editor_buffers
                 WHERE project_id = ?1 AND root_id = ?2 AND relative_path = ?3",
                params![project_id, resource.root_id, resource.relative_path],
                editor_buffer_from_row,
            )
            .optional()
            .db()
    }

    fn dirty_editor_buffers(
        &self,
        project_id: &str,
        root_id: Option<&str>,
    ) -> AppResult<Vec<PersistedEditorBuffer>> {
        let connection = self.connection();
        preflight_dirty_recovery(&connection, project_id)?;
        let sql = if root_id.is_some() {
            "SELECT root_id, relative_path, base_fingerprint, base_byte_len,
                    base_modified_at, line_ending, buffer_content,
                    buffer_byte_len, buffer_fingerprint, revision,
                    pending_temp_path
             FROM editor_buffers
             WHERE project_id = ?1 AND root_id = ?2
             ORDER BY updated_at DESC
             LIMIT 17"
        } else {
            "SELECT root_id, relative_path, base_fingerprint, base_byte_len,
                    base_modified_at, line_ending, buffer_content,
                    buffer_byte_len, buffer_fingerprint, revision,
                    pending_temp_path
             FROM editor_buffers
             WHERE project_id = ?1
             ORDER BY updated_at DESC
             LIMIT 17"
        };
        let mut statement = connection.prepare(sql).db()?;
        let mapped = if let Some(root_id) = root_id {
            statement
                .query_map(params![project_id, root_id], editor_buffer_from_row)
                .db()?
        } else {
            statement
                .query_map(params![project_id], editor_buffer_from_row)
                .db()?
        };
        let buffers = mapped.collect::<Result<Vec<_>, _>>().db()?;
        if buffers.len() > MAX_DIRTY_BUFFERS as usize {
            return Err(AppError::ResourceLimit(format!(
                "project exceeds its {MAX_DIRTY_BUFFERS}-buffer recovery limit"
            )));
        }
        if buffers
            .iter()
            .any(|buffer| buffer.content.len() as u64 != buffer.byte_len)
        {
            return Err(AppError::InvalidRequest(
                "dirty-buffer byte metadata is corrupt".into(),
            ));
        }
        drop(statement);
        drop(connection);
        for buffer in &buffers {
            let connection = self.connection();
            validate_resource_for_project(&connection, project_id, &buffer.resource)?;
        }
        Ok(buffers)
    }

    fn unsaved_editor_files(&self, project_id: &str) -> AppResult<Vec<ResourceRef>> {
        let connection = self.connection();
        let mut statement = connection
            .prepare("SELECT root_id, relative_path FROM editor_buffers WHERE project_id = ?1")
            .db()?;
        let files = statement
            .query_map([project_id], |row| {
                Ok(ResourceRef {
                    root_id: row.get(0)?,
                    relative_path: row.get(1)?,
                })
            })
            .db()?;
        files.collect::<Result<_, _>>().db()
    }

    fn move_unsaved_editor_text(
        &self,
        project_id: &str,
        from: &ResourceRef,
        to: &ResourceRef,
    ) -> AppResult<()> {
        self.write_connection()?
            .execute(
                "UPDATE OR IGNORE editor_buffers
                 SET relative_path = ?4 || substr(relative_path, length(?3) + 1),
                     pending_temp_path = ?4 || substr(pending_temp_path, length(?3) + 1)
                 WHERE project_id = ?1 AND root_id = ?2
                   AND substr(relative_path, 1, length(?3) + 1) = ?3 || '/'",
                params![
                    project_id,
                    from.root_id,
                    from.relative_path,
                    to.relative_path
                ],
            )
            .db()?;
        Ok(())
    }

    fn roots_with_interrupted_saves(&self) -> AppResult<Vec<(String, String)>> {
        let connection = self.connection();
        let mut statement = connection
            .prepare(
                "SELECT DISTINCT project_id, root_id FROM editor_buffers
                 WHERE pending_temp_path IS NOT NULL",
            )
            .db()?;
        let roots = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .db()?;
        roots.collect::<Result<_, _>>().db()
    }

    fn drop_unsaved_editor_text_before(&self, cutoff: i64) -> AppResult<()> {
        self.write_connection()?
            .execute(
                "DELETE FROM editor_buffers
                 WHERE updated_at < ?1 AND pending_temp_path IS NULL
                   AND relative_path NOT LIKE 'untitled://%'",
                [cutoff],
            )
            .db()?;
        Ok(())
    }

    fn persist_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        content: &str,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck> {
        write_editor_buffer(
            self,
            project_id,
            request,
            content,
            buffer_fingerprint,
            false,
        )
    }

    fn rebase_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        content: &str,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck> {
        write_editor_buffer(self, project_id, request, content, buffer_fingerprint, true)
    }

    fn apply_clean_editor_snapshot(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
    ) -> AppResult<BufferSnapshotAck> {
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        let (stored, settled) = settled_by_stored(
            &transaction,
            project_id,
            request,
            &request.base.fingerprint,
            false,
        )?;
        if let Some(ack) = settled {
            return Ok(ack);
        }
        if stored {
            delete_buffer_in(&transaction, project_id, &request.resource, now_millis()).db()?;
        }
        let persisted_at = now_millis();
        transaction.commit().db()?;
        Ok(BufferSnapshotAck {
            revision: request.revision,
            persisted_at: persisted_at as u64,
            dirty: false,
            applied: true,
        })
    }

    fn set_editor_pending_temp(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        temp_path: &str,
    ) -> AppResult<()> {
        let updated = self
            .write_connection()?
            .execute(
                "UPDATE editor_buffers
             SET pending_temp_path = ?4, updated_at = ?5
             WHERE project_id = ?1 AND root_id = ?2 AND relative_path = ?3",
                params![
                    project_id,
                    resource.root_id,
                    resource.relative_path,
                    temp_path,
                    now_millis()
                ],
            )
            .db()?;
        if updated != 1 {
            return Err(AppError::InvalidRequest(
                "dirty buffer disappeared before save".into(),
            ));
        }
        Ok(())
    }

    fn clear_editor_pending_temp(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.write_connection()?
            .execute(
                "UPDATE editor_buffers
             SET pending_temp_path = NULL, updated_at = ?4
             WHERE project_id = ?1 AND root_id = ?2 AND relative_path = ?3",
                params![
                    project_id,
                    resource.root_id,
                    resource.relative_path,
                    now_millis()
                ],
            )
            .db()?;
        Ok(())
    }

    fn delete_editor_buffer(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        let mut connection = self.write_connection()?;
        let transaction = connection.transaction().db()?;
        delete_buffer_in(&transaction, project_id, resource, now_millis()).db()?;
        transaction.commit().db()?;
        Ok(())
    }
}
