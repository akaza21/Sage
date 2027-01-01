//! Versioned single-range and cancellable single-allocation remote media readers (`#1419`, `#1391`).
//!
//! Avoids whole-file assembly for small range previews (HTTP 206 / header probes), stops
//! issuing trailing chunk RPCs as soon as `cancel` fires, preallocates once to validated
//! `total_bytes`, and detects mid-read file mutation or silent truncation.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use sage_core::artifacts::{
    MAX_ARTIFACT_BLOB_BYTES, MAX_ARTIFACT_BLOB_CHUNK_BYTES, MAX_WORKSPACE_PREVIEW_BYTES,
};
use sage_core::error::{AppError, AppResult};
use sage_core::limits::{MEDIA_HEADER_PROBE_BYTES, validate_media_byte_range};
use sage_db::artifacts::BlobRangeChunk;
use sage_domain::resource::ResourceRef;
use sage_editor::DiskFileStat;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{
    ArtifactOpRequest, ArtifactOpResponse, HostRequest, HostResponse, WorkspaceOpRequest,
    WorkspaceOpResponse,
};
use sage_host_runtime::WorkspacePreviewChunk;

use super::BackendRuntime;

struct ChunkResponse<M> {
    bytes: Vec<u8>,
    total_bytes: u64,
    meta: M,
    eof: bool,
    version_tag: Option<String>,
}

impl BackendRuntime {
    /// Converts a local `DiskFileStat` into a deterministic cache version key (`#1391`).
    pub fn disk_stat_version(stat: &DiskFileStat) -> (u64, Option<i64>) {
        let mut h = DefaultHasher::new();
        stat.byte_len.hash(&mut h);
        stat.modified_nanos.hash(&mut h);
        stat.identity.hash(&mut h);
        (h.finish(), stat.modified_nanos.map(|ns| ns as i64))
    }

    pub fn resolve_artifact_blob_path(
        &self,
        project_id: &str,
        sha256: &str,
        ext: &str,
    ) -> AppResult<Option<PathBuf>> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(None);
        }
        self.inner.engine.resolve_artifact_blob_path(sha256, ext)
    }

    /// Reads one bounded byte range of an artifact media blob without assembling the whole file (`#1419`).
    pub fn read_artifact_blob_range(
        &self,
        project_id: &str,
        sha256: &str,
        ext: &str,
        offset: u64,
        max_bytes: usize,
    ) -> AppResult<BlobRangeChunk> {
        let _ = validate_media_byte_range(
            offset,
            max_bytes,
            MAX_ARTIFACT_BLOB_BYTES as u64,
            MAX_ARTIFACT_BLOB_BYTES,
        )?;
        let capped = max_bytes.min(MAX_ARTIFACT_BLOB_CHUNK_BYTES);
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .read_artifact_blob_range(sha256, ext, offset, capped),
            remote => match self.call_host_blocking(
                remote,
                HostRequest::ArtifactOp(ArtifactOpRequest::ReadBlob {
                    sha256: sha256.to_owned(),
                    ext: ext.to_owned(),
                    offset,
                    max_bytes: capped as u32,
                }),
            )? {
                HostResponse::ArtifactOp(ArtifactOpResponse::BlobChunk {
                    bytes,
                    total_bytes,
                    mime,
                    eof,
                    version_tag,
                }) => {
                    let _ = validate_media_byte_range(
                        offset,
                        capped,
                        total_bytes,
                        MAX_ARTIFACT_BLOB_BYTES,
                    )?;
                    Ok(BlobRangeChunk {
                        bytes,
                        offset,
                        total_bytes,
                        mime,
                        eof,
                        version_tag: version_tag.unwrap_or_else(|| sha256.to_owned()),
                    })
                }
                _ => Err(AppError::InvalidRequest("unexpected ReadBlob".into())),
            },
        }
    }

    /// Reads one bounded byte range of a workspace preview file without assembling the whole file (`#1419`).
    pub fn read_workspace_preview_range(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        offset: u64,
        max_bytes: usize,
    ) -> AppResult<WorkspacePreviewChunk> {
        let _ = validate_media_byte_range(
            offset,
            max_bytes,
            MAX_WORKSPACE_PREVIEW_BYTES as u64,
            MAX_WORKSPACE_PREVIEW_BYTES,
        )?;
        let capped = max_bytes.min(MAX_ARTIFACT_BLOB_CHUNK_BYTES);
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .read_workspace_preview(project_id, resource, offset, capped),
            remote => match self.remote_workspace_op(
                remote,
                WorkspaceOpRequest::ReadPreview {
                    project_id: project_id.to_owned(),
                    resource: resource.clone(),
                    offset,
                    max_bytes: capped as u32,
                },
            )? {
                WorkspaceOpResponse::PreviewChunk {
                    bytes,
                    total_bytes,
                    mime,
                    is_text,
                    eof,
                    version_tag,
                } => {
                    let _ = validate_media_byte_range(
                        offset,
                        capped,
                        total_bytes,
                        MAX_WORKSPACE_PREVIEW_BYTES,
                    )?;
                    Ok(WorkspacePreviewChunk {
                        bytes,
                        total_bytes,
                        mime,
                        is_text,
                        eof,
                        version_tag,
                    })
                }
                _ => Err(AppError::InvalidRequest("unexpected ReadPreview".into())),
            },
        }
    }

    /// Reads only the leading 64 KiB header slice of an artifact blob (`#1419`).
    pub fn probe_artifact_blob_header(
        &self,
        project_id: &str,
        sha256: &str,
        ext: &str,
    ) -> AppResult<BlobRangeChunk> {
        self.read_artifact_blob_range(project_id, sha256, ext, 0, MEDIA_HEADER_PROBE_BYTES)
    }

    /// Reads only the leading 64 KiB header slice of a workspace preview file (`#1419`).
    pub fn probe_workspace_preview_header(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<WorkspacePreviewChunk> {
        self.read_workspace_preview_range(project_id, resource, 0, MEDIA_HEADER_PROBE_BYTES)
    }

    pub fn read_artifact_blob_all(
        &self,
        project_id: &str,
        sha256: &str,
        ext: &str,
    ) -> AppResult<(Vec<u8>, String)> {
        let cancel = AtomicBool::new(false);
        let (bytes, mime, _) =
            self.read_artifact_blob_all_cancellable(project_id, sha256, ext, &cancel)?;
        Ok((bytes, mime))
    }

    pub fn read_artifact_blob_all_cancellable(
        &self,
        project_id: &str,
        sha256: &str,
        ext: &str,
        cancel: &AtomicBool,
    ) -> AppResult<(Vec<u8>, String, Option<String>)> {
        let (bytes, mime, version_tag) = read_chunked_cancellable(
            MAX_ARTIFACT_BLOB_BYTES,
            MAX_ARTIFACT_BLOB_CHUNK_BYTES,
            cancel,
            |offset| {
                let c = self.read_artifact_blob_range(
                    project_id,
                    sha256,
                    ext,
                    offset,
                    MAX_ARTIFACT_BLOB_CHUNK_BYTES,
                )?;
                Ok(ChunkResponse {
                    bytes: c.bytes,
                    total_bytes: c.total_bytes,
                    meta: c.mime,
                    eof: c.eof,
                    version_tag: Some(c.version_tag),
                })
            },
        )?;
        Ok((bytes, mime, version_tag))
    }

    pub fn read_workspace_preview_all(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<(Vec<u8>, String, bool)> {
        let cancel = AtomicBool::new(false);
        let (bytes, mime, is_text, _) =
            self.read_workspace_preview_all_cancellable(project_id, resource, &cancel)?;
        Ok((bytes, mime, is_text))
    }

    pub fn read_workspace_preview_all_cancellable(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        cancel: &AtomicBool,
    ) -> AppResult<(Vec<u8>, String, bool, Option<String>)> {
        let (bytes, (mime, is_text), version_tag) = read_chunked_cancellable(
            MAX_WORKSPACE_PREVIEW_BYTES,
            MAX_ARTIFACT_BLOB_CHUNK_BYTES,
            cancel,
            |offset| {
                let c = self.read_workspace_preview_range(
                    project_id,
                    resource,
                    offset,
                    MAX_ARTIFACT_BLOB_CHUNK_BYTES,
                )?;
                Ok(ChunkResponse {
                    bytes: c.bytes,
                    total_bytes: c.total_bytes,
                    meta: (c.mime, c.is_text),
                    eof: c.eof,
                    version_tag: c.version_tag,
                })
            },
        )?;
        Ok((bytes, mime, is_text, version_tag))
    }

    /// Computes a host+disk-stat cache version for workspace images so untracked/external
    /// file replacements invalidate stale cached pixels even without a git revision bump (`#1391`).
    pub fn image_disk_version_for_host(
        &self,
        host: HostId,
        project_id: &str,
        resource: &ResourceRef,
        git_revision: u64,
        editor_save_revision: u64,
    ) -> Option<(u64, Option<i64>)> {
        if host.is_local()
            && let Ok(Some(stat)) = self
                .inner
                .engine
                .stat_editor_file_on_disk(project_id, resource)
        {
            return Some(Self::disk_stat_version(&stat));
        }
        Some((git_revision, Some(editor_save_revision as i64)))
    }

    /// Reads an image file along with its local disk stat (when local) for host+version cache keys (`#1391`).
    pub fn read_image_file_with_stat_for_host(
        &self,
        host: HostId,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<(Vec<u8>, Option<DiskFileStat>)> {
        match host {
            HostId::Local => {
                let stat = self
                    .inner
                    .engine
                    .stat_editor_file_on_disk(project_id, resource)
                    .ok()
                    .flatten();
                let bytes = self.inner.engine.read_image_file(project_id, resource)?;
                Ok((bytes, stat))
            }
            remote => {
                let bytes = self.remote_read_image_file(remote, project_id, resource)?;
                Ok((bytes, None))
            }
        }
    }
}

fn read_chunked_cancellable<M: Default>(
    limit: usize,
    chunk_size: usize,
    cancel: &AtomicBool,
    mut fetch: impl FnMut(u64) -> AppResult<ChunkResponse<M>>,
) -> AppResult<(Vec<u8>, M, Option<String>)> {
    if cancel.load(Ordering::Acquire) {
        return Err(AppError::TaskInterrupted("media read cancelled".into()));
    }
    let first = fetch(0)?;
    if first.total_bytes > limit as u64 {
        return Err(AppError::ResourceLimit("payload exceeds 16 MiB".into()));
    }
    let expected_total = first.total_bytes;
    let expected_version = first.version_tag;
    let meta = first.meta;
    let mut out = Vec::with_capacity(usize::try_from(expected_total).unwrap_or(0));
    out.extend_from_slice(&first.bytes);
    if out.len() > limit {
        return Err(AppError::ResourceLimit("payload exceeds 16 MiB".into()));
    }
    let mut offset = first.bytes.len() as u64;
    let mut eof = first.eof;
    if !eof && expected_total > 0 {
        let max_chunks = (usize::try_from(expected_total).unwrap_or(limit))
            .div_ceil(chunk_size.max(1))
            .saturating_add(1);
        for _ in 1..max_chunks {
            if cancel.load(Ordering::Acquire) {
                return Err(AppError::TaskInterrupted("media read cancelled".into()));
            }
            let next = fetch(offset)?;
            if next.total_bytes != expected_total {
                return Err(AppError::InvalidRequest(
                    "remote media changed while reading preview".into(),
                ));
            }
            if expected_version.is_some()
                && next.version_tag.is_some()
                && next.version_tag != expected_version
            {
                return Err(AppError::InvalidRequest(
                    "remote media version changed while reading preview".into(),
                ));
            }
            let len = next.bytes.len() as u64;
            if out.len().saturating_add(next.bytes.len()) > limit {
                return Err(AppError::ResourceLimit("payload exceeds 16 MiB".into()));
            }
            out.extend_from_slice(&next.bytes);
            offset = offset.saturating_add(len);
            eof = next.eof;
            if eof || len == 0 {
                break;
            }
        }
    }
    if !eof || out.len() as u64 != expected_total {
        return Err(AppError::InvalidRequest(
            "remote media preview stream ended before expected size".into(),
        ));
    }
    Ok((out, meta, expected_version))
}
