use crate::filesystem::DiskDocument;
use sage_domain::{
    editor::{
        BufferSnapshotRequest, DocumentVersion, EditorBufferVersion, EditorConflict,
        EditorDocument, EditorSaveResult, PersistedEditorBuffer, TextEncoding,
    },
    resource::ResourceRef,
};

/// The base of a buffer whose File does not exist on disk. Real fingerprints
/// are hex digests, so this never matches one.
pub const ABSENT_FINGERPRINT: &str = "absent";

pub(super) fn absent_version() -> DocumentVersion {
    DocumentVersion {
        fingerprint: ABSENT_FINGERPRINT.into(),
        byte_len: 0,
        modified_at: None,
    }
}

pub(super) fn disk_version(disk: Option<&DiskDocument>) -> DocumentVersion {
    disk.map_or_else(absent_version, |disk| disk.version.clone())
}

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
        encoding: disk.encoding,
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
    let encoding = disk.as_ref().map(|disk| disk.encoding).unwrap_or_default();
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
        encoding,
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

pub(super) fn deleted_document(resource: ResourceRef) -> EditorDocument {
    EditorDocument {
        resource,
        disk: absent_version(),
        base: absent_version(),
        buffer: EditorBufferVersion {
            fingerprint: ABSENT_FINGERPRINT.into(),
            byte_len: 0,
            revision: 0,
            content: String::new(),
        },
        line_ending: "none".into(),
        encoding: TextEncoding::default(),
        dirty: false,
        conflict: Some(deleted_conflict()),
    }
}

pub(super) fn deleted_conflict() -> EditorConflict {
    EditorConflict {
        kind: "deleted".into(),
        message: "This file was deleted outside Sage.".into(),
    }
}

pub(super) fn direct_conflict(
    request: BufferSnapshotRequest,
    text_fp: String,
    disk: Option<DiskDocument>,
) -> EditorSaveResult {
    let encoding = disk
        .as_ref()
        .map(|d| d.encoding)
        .unwrap_or(request.encoding);
    let disk_ver = disk_version(disk.as_ref());
    let conflict = Some(if disk_ver.fingerprint == ABSENT_FINGERPRINT {
        deleted_conflict()
    } else {
        external_change_conflict()
    });
    let byte_len = request.content.len() as u64;
    EditorSaveResult {
        outcome: "conflict".into(),
        document: EditorDocument {
            resource: request.resource,
            disk: disk_ver,
            base: DocumentVersion {
                fingerprint: request.base.fingerprint,
                byte_len: request.base.byte_len,
                modified_at: request.base.modified_at,
            },
            buffer: EditorBufferVersion {
                fingerprint: text_fp,
                byte_len,
                revision: request.revision,
                content: request.content,
            },
            line_ending: request.line_ending,
            encoding,
            dirty: true,
            conflict,
        },
    }
}
