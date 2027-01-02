//! Remote editor single-frame RPC dispatch (`#1399`, `#1400`, `#1402`).

use sage_domain::editor::{
    BufferSnapshotRequest, DocumentVersion, EditorBufferVersion, EditorConflict, EditorDocument,
    EditorSaveResult, TextEncoding,
};
use sage_domain::resource::ResourceRef;
use sage_editor::{
    ABSENT_FINGERPRINT, ConditionalOpen, DirectSaveOutcome, RangeSaveOutcome, RangeSaveRequest,
    SaveFormatOptions, TextRangeEdit as EditorTextRangeEdit,
};
use sage_host_protocol::frame::exceeds_single_editor_frame;
use sage_host_protocol::rpc::{
    EditorSaveReceipt, HostRpcError, MAX_RANGE_EDIT_PAYLOAD_BYTES, MAX_RANGE_EDITS,
    TextRangeEdit as WireTextRangeEdit, WorkspaceOpRequest, WorkspaceOpResponse,
};

use crate::local_engine::{LocalHostEngine, map_app_error};

struct SaveRangesWireInput {
    project_id: String,
    resource: ResourceRef,
    base: DocumentVersion,
    line_ending: String,
    encoding: TextEncoding,
    revision: u64,
    as_typed: bool,
    compact_receipt: bool,
    expected_text_fingerprint: String,
    expected_text_byte_len: u64,
    edits: Vec<WireTextRangeEdit>,
}

pub(super) fn absent_disk_version() -> DocumentVersion {
    DocumentVersion {
        fingerprint: ABSENT_FINGERPRINT.into(),
        byte_len: 0,
        modified_at: None,
    }
}

fn map_conditional_open_single_frame(
    outcome: ConditionalOpen,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    match outcome {
        ConditionalOpen::Unchanged {
            disk,
            line_ending,
            encoding,
            ..
        } => Ok(WorkspaceOpResponse::EditorUnchanged {
            base: disk.clone(),
            disk,
            line_ending,
            encoding,
        }),
        ConditionalOpen::Deleted => Ok(WorkspaceOpResponse::EditorDeleted {
            disk: absent_disk_version(),
        }),
        ConditionalOpen::Changed { document, .. } => {
            if exceeds_single_editor_frame(&document.buffer.content) {
                return Err(HostRpcError::CapacityExceeded {
                    message: "document exceeds single-frame limit; use chunked editor transfer"
                        .into(),
                });
            }
            Ok(WorkspaceOpResponse::EditorDocument(*document))
        }
    }
}

pub(super) fn encode_save_outcome(
    engine: &LocalHostEngine,
    client_id: &str,
    outcome: DirectSaveOutcome,
    compact_receipt: bool,
    is_rebase: bool,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    let result = outcome.result;
    let clean_untransformed = matches!(result.outcome.as_str(), "saved" | "unchanged")
        && result.document.conflict.is_none()
        && !outcome.content_transformed;
    if compact_receipt && clean_untransformed {
        return Ok(WorkspaceOpResponse::EditorSaveReceipt(
            EditorSaveReceipt::from_save_result(&result),
        ));
    }
    if exceeds_single_editor_frame(&result.document.buffer.content) {
        if result.document.conflict.is_some() || result.outcome == "conflict" {
            return Err(HostRpcError::InvalidRequest {
                message: "editor save detected a disk conflict on an oversized file; reopen via chunked transfer".into(),
            });
        }
        return engine
            .inner
            .editor_transfers
            .begin_open(client_id, result.document);
    }
    if is_rebase {
        Ok(WorkspaceOpResponse::EditorRebase(result))
    } else {
        Ok(WorkspaceOpResponse::EditorSave(result))
    }
}

fn build_range_conflict_response(
    input: SaveRangesWireInput,
    disk: DocumentVersion,
    deleted: bool,
) -> WorkspaceOpResponse {
    let conflict = if deleted {
        EditorConflict {
            kind: "deleted".into(),
            message: "This file was deleted outside Sage.".into(),
        }
    } else {
        EditorConflict {
            kind: "external-change".into(),
            message: "The file changed on disk after this buffer was opened. Reload it, keep your \
                      version, or compare the two."
                .into(),
        }
    };
    WorkspaceOpResponse::EditorSave(EditorSaveResult {
        outcome: "conflict".into(),
        document: EditorDocument {
            resource: input.resource,
            disk,
            base: input.base,
            buffer: EditorBufferVersion {
                fingerprint: input.expected_text_fingerprint,
                byte_len: input.expected_text_byte_len,
                revision: input.revision,
                content: String::new(),
            },
            line_ending: input.line_ending,
            encoding: input.encoding,
            dirty: true,
            conflict: Some(conflict),
        },
    })
}

pub(super) fn handle_editor_workspace_op(
    engine: &LocalHostEngine,
    client_id: &str,
    op: WorkspaceOpRequest,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    match op {
        WorkspaceOpRequest::EditorOpen {
            project_id,
            resource,
            known_version,
        } => handle_editor_open_wire(engine, &project_id, &resource, known_version),
        WorkspaceOpRequest::EditorSave {
            project_id,
            request,
            as_typed,
            compact_receipt,
        } => handle_editor_save_wire(
            engine,
            client_id,
            &project_id,
            request,
            as_typed,
            compact_receipt,
        ),
        WorkspaceOpRequest::EditorSaveRanges {
            project_id,
            resource,
            base,
            line_ending,
            encoding,
            revision,
            as_typed,
            compact_receipt,
            expected_text_fingerprint,
            expected_text_byte_len,
            edits,
        } => handle_editor_save_ranges_wire(
            engine,
            client_id,
            SaveRangesWireInput {
                project_id,
                resource,
                base,
                line_ending,
                encoding,
                revision,
                as_typed,
                compact_receipt,
                expected_text_fingerprint,
                expected_text_byte_len,
                edits,
            },
        ),
        WorkspaceOpRequest::EditorSaveAs {
            project_id,
            request,
        } => {
            let resource = request.resource.clone();
            let saved = engine
                .save_editor_text_as(&project_id, request)
                .map_err(map_app_error)?;
            engine
                .inner
                .editor_open_cache
                .invalidate_resource(&project_id, &resource);
            if exceeds_single_editor_frame(&saved.document.buffer.content) {
                return engine
                    .inner
                    .editor_transfers
                    .begin_open(client_id, saved.document);
            }
            Ok(WorkspaceOpResponse::EditorSave(saved))
        }
        WorkspaceOpRequest::EditorFileOnDisk {
            project_id,
            resource,
        } => {
            let ver = engine
                .editor_file_on_disk(&project_id, &resource)
                .map_err(map_app_error)?;
            Ok(WorkspaceOpResponse::DocumentVersion(ver))
        }
        WorkspaceOpRequest::EditorRebase {
            project_id,
            request,
        } => {
            let resource = request.resource.clone();
            let saved = engine
                .rebase_and_save_editor_document(&project_id, request)
                .map_err(map_app_error)?;
            engine
                .inner
                .editor_open_cache
                .invalidate_resource(&project_id, &resource);
            if exceeds_single_editor_frame(&saved.document.buffer.content) {
                return engine
                    .inner
                    .editor_transfers
                    .begin_open(client_id, saved.document);
            }
            Ok(WorkspaceOpResponse::EditorRebase(saved))
        }
        WorkspaceOpRequest::EditorDiscard {
            project_id,
            resource,
        } => {
            engine
                .discard_unsaved_text(&project_id, &resource)
                .map_err(map_app_error)?;
            engine
                .inner
                .editor_open_cache
                .invalidate_resource(&project_id, &resource);
            Ok(WorkspaceOpResponse::Ack)
        }
        _ => unreachable!("non-editor workspace op routed to handle_editor_workspace_op"),
    }
}

fn handle_editor_open_wire(
    engine: &LocalHostEngine,
    project_id: &str,
    resource: &ResourceRef,
    known_version: Option<DocumentVersion>,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    if known_version.is_some() {
        let outcome = engine
            .open_editor_document_conditional(project_id, resource, known_version.as_ref())
            .map_err(map_app_error)?;
        return map_conditional_open_single_frame(outcome);
    }
    let doc = engine
        .open_editor_document(project_id, resource)
        .map_err(map_app_error)?;
    if exceeds_single_editor_frame(&doc.buffer.content) {
        return Err(HostRpcError::CapacityExceeded {
            message: "document exceeds single-frame limit; use chunked editor transfer".into(),
        });
    }
    Ok(WorkspaceOpResponse::EditorDocument(doc))
}

fn handle_editor_save_wire(
    engine: &LocalHostEngine,
    client_id: &str,
    project_id: &str,
    request: BufferSnapshotRequest,
    as_typed: bool,
    compact_receipt: bool,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    let outcome = engine
        .save_editor_document_checked(project_id, request, as_typed)
        .map_err(map_app_error)?;
    encode_save_outcome(engine, client_id, outcome, compact_receipt, false)
}

fn handle_editor_save_ranges_wire(
    engine: &LocalHostEngine,
    client_id: &str,
    input: SaveRangesWireInput,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    let payload_bytes: usize = input.edits.iter().map(|edit| edit.text.len()).sum();
    if input.edits.len() > MAX_RANGE_EDITS || payload_bytes > MAX_RANGE_EDIT_PAYLOAD_BYTES {
        return Err(HostRpcError::Unsupported {
            message: "range save fallback: edit payload exceeds bounded range limits".into(),
        });
    }
    let edits = input
        .edits
        .iter()
        .map(|edit| EditorTextRangeEdit {
            start: edit.start,
            end: edit.end,
            text: edit.text.clone(),
        })
        .collect();
    let req = RangeSaveRequest {
        resource: input.resource.clone(),
        base: input.base.clone(),
        line_ending: input.line_ending.clone(),
        encoding: input.encoding,
        revision: input.revision,
        format: SaveFormatOptions::default(),
        expected_text_fingerprint: input.expected_text_fingerprint.clone(),
        expected_text_byte_len: input.expected_text_byte_len,
        edits,
    };
    let outcome = engine
        .save_editor_ranges_checked(&input.project_id, req, input.as_typed)
        .map_err(map_app_error)?;
    match outcome {
        RangeSaveOutcome::Saved(saved) => {
            encode_save_outcome(engine, client_id, *saved, input.compact_receipt, false)
        }
        RangeSaveOutcome::BaseConflict { disk, deleted } => {
            Ok(build_range_conflict_response(input, disk, deleted))
        }
        RangeSaveOutcome::Fallback(reason) => Err(HostRpcError::Unsupported {
            message: format!("range save fallback: {reason:?}"),
        }),
    }
}
