//! Capability-negotiated remote editor save/open entrypoints (`#1399`, `#1400`, `#1401`, `#1402`).

use std::sync::Arc;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument, EditorSaveResult,
    TextEncoding,
};
use sage_domain::resource::ResourceRef;
use sage_editor::DiskFileStat;
use sage_host_protocol::frame::{
    MAX_UPLOAD_FRAME_BYTES, exceeds_single_editor_frame, too_large_to_send,
};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    EditorSaveReceipt, EditorSaveTransferMode, TextRangeEdit, WorkspaceOpRequest,
    WorkspaceOpResponse,
};
use sage_repo_state::RefreshReason;

use super::BackendRuntime;

#[derive(Debug, Clone)]
pub enum EditorSaveOutcome {
    Full(EditorSaveResult),
    CompactReceipt(EditorSaveReceipt),
}

#[derive(Debug, Clone)]
pub struct RangeSaveSubmission {
    pub expected_text_fingerprint: String,
    pub expected_text_byte_len: u64,
    pub edits: Vec<TextRangeEdit>,
}

#[derive(Debug, Clone)]
pub struct EditorSaveSubmission {
    pub resource: ResourceRef,
    pub base: DocumentVersion,
    pub line_ending: String,
    pub encoding: TextEncoding,
    pub content: Arc<str>,
    pub revision: u64,
    pub as_typed: bool,
    pub rebase_overwrite: bool,
    pub range_edits: Option<RangeSaveSubmission>,
}

#[derive(Debug, Clone)]
pub enum EditorConditionalOpen {
    Unchanged {
        disk: DocumentVersion,
        base: DocumentVersion,
        line_ending: String,
        encoding: TextEncoding,
        stat: Option<DiskFileStat>,
    },
    Changed {
        document: Box<EditorDocument>,
        stat: Option<DiskFileStat>,
    },
    Deleted {
        disk: Option<DocumentVersion>,
    },
}

impl BackendRuntime {
    /// Saves an editor submission using compact receipts (`#1399`), bounded range edits (`#1400`),
    /// and chunked >8 MiB transfers (`#1401`) on capable remote peers, or direct local save.
    pub fn save_editor_submission_with_stat(
        &self,
        project_id: &str,
        submission: EditorSaveSubmission,
    ) -> AppResult<(EditorSaveOutcome, Option<DiskFileStat>)> {
        match self.host_for_project(project_id) {
            HostId::Local => {
                let resource = submission.resource.clone();
                let (saved, stat) = if submission.rebase_overwrite {
                    let saved = self.inner.engine.rebase_and_save_editor_document(
                        project_id,
                        BufferRebaseRequest {
                            resource: submission.resource,
                            expected_disk: submission.base,
                            line_ending: submission.line_ending,
                            encoding: submission.encoding,
                            content: submission.content.to_string(),
                            revision: submission.revision,
                        },
                    )?;
                    let stat = self
                        .inner
                        .engine
                        .stat_editor_file_on_disk(project_id, &resource)
                        .ok()
                        .flatten();
                    (saved, stat)
                } else {
                    let req = BufferSnapshotRequest {
                        resource: submission.resource,
                        base: submission.base,
                        line_ending: submission.line_ending,
                        encoding: submission.encoding,
                        content: submission.content.to_string(),
                        revision: submission.revision,
                    };
                    if submission.as_typed {
                        self.inner
                            .engine
                            .save_editor_text_as_typed_direct_with_stat(project_id, req)?
                    } else {
                        self.inner
                            .engine
                            .save_editor_document_direct_with_stat(project_id, req)?
                    }
                };
                self.shared_diff_cache()
                    .invalidate_resource(HostId::Local, project_id, &resource);
                Ok((EditorSaveOutcome::Full(saved), stat))
            }
            host => self
                .remote_save_submission(host, project_id, submission)
                .map(|outcome| (outcome, None)),
        }
    }

    /// Conditionally opens an editor document, avoiding body transfer/re-reads when unchanged (`#1402`).
    pub fn open_editor_document_if_changed(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        prev_stat: Option<DiskFileStat>,
        known_version: Option<&DocumentVersion>,
    ) -> AppResult<EditorConditionalOpen> {
        match self.host_for_project(project_id) {
            HostId::Local => {
                if let (Some(prev), Some(known)) = (prev_stat, known_version)
                    && !resource.is_untitled()
                    && let Ok(Some(current)) = self
                        .inner
                        .engine
                        .stat_editor_file_on_disk(project_id, resource)
                    && current == prev
                {
                    return Ok(EditorConditionalOpen::Unchanged {
                        disk: known.clone(),
                        base: known.clone(),
                        line_ending: "\n".to_owned(),
                        encoding: TextEncoding::Utf8,
                        stat: Some(current),
                    });
                }
                match self.inner.engine.open_editor_document_conditional(
                    project_id,
                    resource,
                    known_version,
                )? {
                    sage_editor::ConditionalOpen::Unchanged {
                        disk,
                        line_ending,
                        encoding,
                        stat,
                    } => Ok(EditorConditionalOpen::Unchanged {
                        base: disk.clone(),
                        disk,
                        line_ending,
                        encoding,
                        stat: Some(stat),
                    }),
                    sage_editor::ConditionalOpen::Changed { document, stat } => {
                        Ok(EditorConditionalOpen::Changed { document, stat })
                    }
                    sage_editor::ConditionalOpen::Deleted => {
                        Ok(EditorConditionalOpen::Deleted { disk: None })
                    }
                }
            }
            host => self.remote_open_editor_if_changed(host, project_id, resource, known_version),
        }
    }

    pub(super) fn remote_save_submission(
        &self,
        host_id: HostId,
        project_id: &str,
        sub: EditorSaveSubmission,
    ) -> AppResult<EditorSaveOutcome> {
        let caps = match host_id {
            HostId::Remote(iid) => self.remote_host_capabilities(iid).unwrap_or_default(),
            HostId::Local => Default::default(),
        };
        let compact_receipt = caps.compact_editor_save;

        if !sub.rebase_overwrite
            && caps.editor_range_save
            && let Some(range) = sub.range_edits.as_ref()
        {
            let range_req = WorkspaceOpRequest::EditorSaveRanges {
                project_id: project_id.to_owned(),
                resource: sub.resource.clone(),
                base: sub.base.clone(),
                line_ending: sub.line_ending.clone(),
                encoding: sub.encoding,
                revision: sub.revision,
                as_typed: sub.as_typed,
                compact_receipt,
                expected_text_fingerprint: range.expected_text_fingerprint.clone(),
                expected_text_byte_len: range.expected_text_byte_len,
                edits: range.edits.clone(),
            };
            match self.remote_workspace_op(host_id, range_req) {
                Ok(WorkspaceOpResponse::EditorSaveReceipt(receipt)) => {
                    self.after_remote_editor_save(host_id, project_id, &sub.resource);
                    return Ok(EditorSaveOutcome::CompactReceipt(receipt));
                }
                Ok(WorkspaceOpResponse::EditorSave(saved)) => {
                    self.after_remote_editor_save(host_id, project_id, &sub.resource);
                    return Ok(EditorSaveOutcome::Full(saved));
                }
                Ok(_) => {
                    return Err(AppError::InvalidRequest(
                        "unexpected EditorSaveRanges response".into(),
                    ));
                }
                Err(AppError::InvalidRequest(_)) => {}
                Err(err) => return Err(err),
            }
        }

        if exceeds_single_editor_frame(&sub.content) {
            if !caps.chunked_editor_transfer {
                return Err(AppError::ResourceLimit(too_large_to_send(
                    MAX_UPLOAD_FRAME_BYTES,
                )));
            }
            let mode = if sub.rebase_overwrite {
                EditorSaveTransferMode::Rebase
            } else {
                EditorSaveTransferMode::Save
            };
            let outcome = self.remote_save_chunked(
                host_id,
                project_id,
                &sub.resource,
                sub.base,
                sub.line_ending,
                sub.encoding,
                sub.revision,
                sub.as_typed,
                mode,
                compact_receipt,
                &sub.content,
            )?;
            self.after_remote_editor_save(host_id, project_id, &sub.resource);
            return Ok(outcome);
        }

        if sub.rebase_overwrite {
            let req = BufferRebaseRequest {
                resource: sub.resource.clone(),
                expected_disk: sub.base,
                line_ending: sub.line_ending,
                encoding: sub.encoding,
                content: sub.content.to_string(),
                revision: sub.revision,
            };
            let saved = self.remote_rebase_editor_document(host_id, project_id, req)?;
            self.shared_diff_cache()
                .invalidate_resource(host_id, project_id, &sub.resource);
            return Ok(EditorSaveOutcome::Full(saved));
        }

        let snap_req = BufferSnapshotRequest {
            resource: sub.resource.clone(),
            base: sub.base,
            line_ending: sub.line_ending,
            encoding: sub.encoding,
            content: sub.content.to_string(),
            revision: sub.revision,
        };
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::EditorSave {
                project_id: project_id.to_owned(),
                request: snap_req,
                as_typed: sub.as_typed,
                compact_receipt,
            },
        )? {
            WorkspaceOpResponse::EditorSaveReceipt(receipt) => {
                self.after_remote_editor_save(host_id, project_id, &sub.resource);
                Ok(EditorSaveOutcome::CompactReceipt(receipt))
            }
            WorkspaceOpResponse::EditorSave(saved) => {
                self.after_remote_editor_save(host_id, project_id, &sub.resource);
                Ok(EditorSaveOutcome::Full(saved))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected EditorSave response".into(),
            )),
        }
    }

    pub(super) fn remote_save_as_checked(
        &self,
        host_id: HostId,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        let resource = request.resource.clone();
        if exceeds_single_editor_frame(&request.content) {
            let caps = match host_id {
                HostId::Remote(iid) => self.remote_host_capabilities(iid).unwrap_or_default(),
                HostId::Local => Default::default(),
            };
            if !caps.chunked_editor_transfer {
                return Err(AppError::ResourceLimit(too_large_to_send(
                    MAX_UPLOAD_FRAME_BYTES,
                )));
            }
            let content = request.content;
            let outcome = self.remote_save_chunked(
                host_id,
                project_id,
                &resource,
                DocumentVersion {
                    fingerprint: String::new(),
                    byte_len: 0,
                    modified_at: None,
                },
                request.line_ending,
                request.encoding,
                request.revision,
                false,
                EditorSaveTransferMode::SaveAs,
                caps.compact_editor_save,
                &content,
            )?;
            self.after_remote_editor_save(host_id, project_id, &resource);
            return Ok(match outcome {
                EditorSaveOutcome::Full(saved) => saved,
                EditorSaveOutcome::CompactReceipt(receipt) => receipt.into_save_result(content),
            });
        }
        let saved = self.remote_save_editor_text_as(host_id, project_id, request)?;
        self.shared_diff_cache()
            .invalidate_resource(host_id, project_id, &resource);
        Ok(saved)
    }

    fn after_remote_editor_save(&self, host_id: HostId, project_id: &str, resource: &ResourceRef) {
        self.shared_diff_cache()
            .invalidate_resource(host_id, project_id, resource);
        self.refresh_repo_state(host_id, project_id, RefreshReason::WorkspaceEdit);
    }
}
