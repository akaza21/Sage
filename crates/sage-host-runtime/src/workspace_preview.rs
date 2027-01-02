//! Bounded host-side workspace file preview RPC (`read_workspace_preview`, `#1419`).

use std::collections::VecDeque;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sage_core::artifacts::{
    MAX_ARTIFACT_BLOB_CHUNK_BYTES, MAX_WORKSPACE_PREVIEW_BYTES, MAX_WORKSPACE_TEXT_PREVIEW_BYTES,
    mime_for_media_ext,
};
use sage_core::error::{AppError, AppResult};
use sage_core::files::open_read_no_follow;
use sage_domain::resource::ResourceRef;

use crate::local_engine::LocalHostEngine;
use crate::workspace_ops::validate_safe_svg_bytes;

const MAX_VALIDATED_SVG_CACHE: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePreviewChunk {
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
    pub mime: String,
    pub is_text: bool,
    pub eof: bool,
    pub version_tag: Option<String>,
}

fn validated_svg_cache() -> &'static Mutex<VecDeque<(PathBuf, String)>> {
    static CACHE: OnceLock<Mutex<VecDeque<(PathBuf, String)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_VALIDATED_SVG_CACHE)))
}

fn is_svg_validated(path: &Path, version_tag: &str) -> bool {
    let cache = validated_svg_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    cache
        .iter()
        .any(|(cached_path, cached_tag)| cached_path == path && cached_tag == version_tag)
}

fn record_validated_svg(path: PathBuf, version_tag: String) {
    let mut cache = validated_svg_cache()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    cache.retain(|(cached_path, _)| cached_path != &path);
    if cache.len() >= MAX_VALIDATED_SVG_CACHE {
        cache.pop_front();
    }
    cache.push_back((path, version_tag));
}

fn preview_version_tag(total_bytes: u64, modified: Option<SystemTime>) -> String {
    let (secs, nanos) = modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
    format!("{total_bytes}:{secs}:{nanos}")
}

fn preview_mime_and_text(relative_path: &str) -> (&'static str, bool) {
    let ext = Path::new(relative_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "svg" => ("image/svg+xml", true),
        _ if mime_for_media_ext(&ext).is_some() => (
            mime_for_media_ext(&ext).unwrap_or("application/octet-stream"),
            false,
        ),
        "html" | "htm" => ("text/html", true),
        "md" | "mdx" | "markdown" => ("text/markdown", true),
        "csv" => ("text/csv", true),
        "tsv" => ("text/tab-separated-values", true),
        "json" => ("application/json", true),
        _ => ("text/plain", true),
    }
}

impl LocalHostEngine {
    pub fn read_workspace_preview(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        offset: u64,
        max_bytes: usize,
    ) -> AppResult<WorkspacePreviewChunk> {
        if max_bytes == 0 {
            return Err(AppError::InvalidRequest(
                "malformed byte range: max_bytes must be greater than zero".into(),
            ));
        }
        if resource
            .relative_path
            .to_ascii_lowercase()
            .starts_with("file:")
            || resource.relative_path.starts_with(r"\\")
        {
            return Err(AppError::InvalidRequest(
                "file:// and UNC paths are blocked".into(),
            ));
        }
        let ws = self.workspace_for_root(project_id, &resource.root_id)?;
        let relative = ws.validate_resource(resource, false)?;
        let path = ws.resolve_existing_file(&relative)?;
        let (mime, is_text) = preview_mime_and_text(&relative);
        let limit = if is_text {
            MAX_WORKSPACE_TEXT_PREVIEW_BYTES
        } else {
            MAX_WORKSPACE_PREVIEW_BYTES
        } as u64;
        let cap = max_bytes.min(MAX_ARTIFACT_BLOB_CHUNK_BYTES);

        let mut file = open_read_no_follow(&path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(AppError::InvalidRequest(
                "target path is not a regular file".into(),
            ));
        }
        let total_bytes = meta.len();
        if total_bytes > limit {
            return Err(AppError::ResourceLimit(format!(
                "file exceeds {} MiB limit",
                limit / (1024 * 1024)
            )));
        }
        if offset > total_bytes {
            return Err(AppError::InvalidRequest(
                "malformed byte range: offset exceeds file size".into(),
            ));
        }
        let version_tag = preview_version_tag(total_bytes, meta.modified().ok());

        if mime == "image/svg+xml" && (offset == 0 || !is_svg_validated(&path, &version_tag)) {
            let mut all = Vec::with_capacity(usize::try_from(total_bytes).unwrap_or(0));
            file.take(limit + 1).read_to_end(&mut all)?;
            if all.len() as u64 > limit {
                return Err(AppError::ResourceLimit("file exceeds size limit".into()));
            }
            validate_safe_svg_bytes(&all)?;
            record_validated_svg(path, version_tag.clone());
            let actual_total = all.len() as u64;
            if offset > actual_total {
                return Err(AppError::InvalidRequest(
                    "malformed byte range: offset exceeds file size".into(),
                ));
            }
            let start = usize::try_from(offset).unwrap_or(all.len());
            let end = start.saturating_add(cap).min(all.len());
            return Ok(WorkspacePreviewChunk {
                bytes: all[start..end].to_vec(),
                total_bytes: actual_total,
                mime: mime.into(),
                is_text,
                eof: end >= all.len(),
                version_tag: Some(version_tag),
            });
        }

        if offset == total_bytes {
            return Ok(WorkspacePreviewChunk {
                bytes: Vec::new(),
                total_bytes,
                mime: mime.into(),
                is_text,
                eof: true,
                version_tag: Some(version_tag),
            });
        }
        file.seek(SeekFrom::Start(offset))?;
        let to_read = (total_bytes - offset).min(cap as u64) as usize;
        let mut bytes = Vec::with_capacity(to_read);
        file.take(to_read as u64).read_to_end(&mut bytes)?;
        let eof = offset.saturating_add(bytes.len() as u64) >= total_bytes;
        Ok(WorkspacePreviewChunk {
            bytes,
            total_bytes,
            mime: mime.into(),
            is_text,
            eof,
            version_tag: Some(version_tag),
        })
    }
}
