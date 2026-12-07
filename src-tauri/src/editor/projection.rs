use super::DiskDocument;
use super::absent::{ABSENT_FINGERPRINT, deleted_conflict, disk_version};
use sage_domain::{
    editor::{
        DocumentVersion, EditorBufferVersion, EditorConflict, EditorDocument, EditorSaveResult,
    },
    resource::ResourceRef,
};
use sage_workbench_store::editor_persistence::PersistedEditorBuffer;

pub(super) fn clean_document(resource: ResourceRef, disk: DiskDocument) -> EditorDocument {
    EditorDocument {
        resource,
        base: disk.version.clone(),
        buffer: EditorBufferVersion {
            fingerprint: disk.version.fingerprint.clone(),
            byte_len: disk.canonical_content.len() as u64,
            revision: 0,
            content: disk.canonical_content,
        },
        line_ending: disk.line_ending,
        dirty: false,
        conflict: None,
        disk: disk.version,
    }
}

pub(super) fn buffered_document(
    resource: ResourceRef,
    disk: Option<DiskDocument>,
    buffer: PersistedEditorBuffer,
) -> EditorDocument {
    let disk = disk_version(disk.as_ref());
    let conflict = (disk.fingerprint != buffer.base_fingerprint).then(|| {
        if disk.fingerprint == ABSENT_FINGERPRINT {
            deleted_conflict()
        } else {
            external_change_conflict()
        }
    });
    EditorDocument {
        resource,
        disk,
        base: DocumentVersion {
            fingerprint: buffer.base_fingerprint,
            byte_len: buffer.base_byte_len,
            modified_at: buffer.base_modified_at,
        },
        buffer: EditorBufferVersion {
            fingerprint: buffer.buffer_fingerprint,
            byte_len: buffer.byte_len,
            revision: buffer.revision,
            content: buffer.content,
        },
        line_ending: buffer.line_ending,
        dirty: true,
        conflict,
    }
}

pub(super) fn external_change_conflict() -> EditorConflict {
    EditorConflict {
        kind: "external-change".into(),
        message: "The file changed on disk after this buffer was opened. Reload it, keep your \
                  version, or compare the two."
            .into(),
    }
}

pub(super) fn conflict_result(
    resource: ResourceRef,
    disk: Option<DiskDocument>,
    buffer: PersistedEditorBuffer,
) -> EditorSaveResult {
    EditorSaveResult {
        outcome: "conflict".into(),
        document: buffered_document(resource, disk, buffer),
    }
}
