//! Chunked remote editor open/save transfer RPC dispatch (`#1401`).

use sage_domain::editor::{BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion};
use sage_domain::resource::ResourceRef;
use sage_editor::ConditionalOpen;
use sage_host_protocol::rpc::{
    EditorSaveTransferMode, HostRpcError, WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_workspace::validate_contract_path;

use super::editor::{absent_disk_version, encode_save_outcome};
use crate::editor_transfer::SaveTransferBeginInput;
use crate::local_engine::{LocalHostEngine, map_app_error};

pub(super) fn handle_editor_transfer_op(
    engine: &LocalHostEngine,
    client_id: &str,
    op: WorkspaceOpRequest,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    match op {
        WorkspaceOpRequest::EditorOpenTransferBegin {
            project_id,
            resource,
            known_version,
        } => handle_open_transfer_begin(engine, client_id, &project_id, &resource, known_version),
        WorkspaceOpRequest::EditorOpenTransferChunk {
            transfer_id,
            offset,
            max_bytes,
        } => engine.inner.editor_transfers.read_open_chunk(
            client_id,
            &transfer_id,
            offset,
            max_bytes,
        ),
        WorkspaceOpRequest::EditorSaveTransferBegin {
            project_id,
            resource,
            base,
            line_ending,
            encoding,
            revision,
            as_typed,
            mode,
            total_bytes,
            sha256,
        } => handle_save_transfer_begin(
            engine,
            client_id,
            SaveTransferBeginInput {
                project_id,
                resource,
                base,
                line_ending,
                encoding,
                revision,
                as_typed,
                mode,
                total_bytes,
                sha256,
            },
        ),
        WorkspaceOpRequest::EditorSaveTransferChunk {
            transfer_id,
            offset,
            bytes,
        } => engine
            .inner
            .editor_transfers
            .push_save_chunk(client_id, &transfer_id, offset, bytes),
        WorkspaceOpRequest::EditorSaveTransferCommit {
            transfer_id,
            compact_receipt,
        } => handle_save_transfer_commit(engine, client_id, &transfer_id, compact_receipt),
        WorkspaceOpRequest::EditorTransferCancel { transfer_id } => Ok(engine
            .inner
            .editor_transfers
            .cancel(client_id, &transfer_id)),
        _ => unreachable!("non-transfer op routed to handle_editor_transfer_op"),
    }
}

fn handle_open_transfer_begin(
    engine: &LocalHostEngine,
    client_id: &str,
    project_id: &str,
    resource: &ResourceRef,
    known_version: Option<DocumentVersion>,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    let outcome = engine
        .open_editor_document_conditional(project_id, resource, known_version.as_ref())
        .map_err(map_app_error)?;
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
        ConditionalOpen::Changed { document, .. } => engine
            .inner
            .editor_transfers
            .begin_open(client_id, *document),
    }
}

fn handle_save_transfer_begin(
    engine: &LocalHostEngine,
    client_id: &str,
    input: SaveTransferBeginInput,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    let _workspace = engine
        .workspace_for_root(&input.project_id, &input.resource.root_id)
        .map_err(map_app_error)?;
    validate_contract_path(&input.resource.relative_path, false).map_err(map_app_error)?;
    engine.inner.editor_transfers.begin_save(client_id, input)
}

fn handle_save_transfer_commit(
    engine: &LocalHostEngine,
    client_id: &str,
    transfer_id: &str,
    compact_receipt: bool,
) -> Result<WorkspaceOpResponse, HostRpcError> {
    let verified = engine
        .inner
        .editor_transfers
        .take_verified_save(client_id, transfer_id)?;
    match verified.mode {
        EditorSaveTransferMode::Save => {
            let outcome = engine
                .save_editor_document_checked(
                    &verified.project_id,
                    BufferSnapshotRequest {
                        resource: verified.resource,
                        base: verified.base,
                        line_ending: verified.line_ending,
                        encoding: verified.encoding,
                        content: verified.content,
                        revision: verified.revision,
                    },
                    verified.as_typed,
                )
                .map_err(map_app_error)?;
            encode_save_outcome(engine, client_id, outcome, compact_receipt, false)
        }
        EditorSaveTransferMode::SaveAs => {
            let outcome = engine
                .save_editor_text_as_checked(
                    &verified.project_id,
                    BufferRebaseRequest {
                        resource: verified.resource,
                        expected_disk: verified.base,
                        line_ending: verified.line_ending,
                        encoding: verified.encoding,
                        content: verified.content,
                        revision: verified.revision,
                    },
                    verified.as_typed,
                )
                .map_err(map_app_error)?;
            encode_save_outcome(engine, client_id, outcome, compact_receipt, false)
        }
        EditorSaveTransferMode::Rebase => {
            let outcome = engine
                .save_editor_document_checked(
                    &verified.project_id,
                    BufferSnapshotRequest {
                        resource: verified.resource,
                        base: verified.base,
                        line_ending: verified.line_ending,
                        encoding: verified.encoding,
                        content: verified.content,
                        revision: verified.revision,
                    },
                    verified.as_typed,
                )
                .map_err(map_app_error)?;
            encode_save_outcome(engine, client_id, outcome, compact_receipt, true)
        }
    }
}
