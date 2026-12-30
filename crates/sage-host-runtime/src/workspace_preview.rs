//! Bounded host-side workspace file preview RPC (`read_workspace_preview`).

use std::path::Path;

use sage_core::artifacts::{
    MAX_ARTIFACT_BLOB_CHUNK_BYTES, MAX_WORKSPACE_PREVIEW_BYTES, MAX_WORKSPACE_TEXT_PREVIEW_BYTES,
    mime_for_media_ext,
};
use sage_core::error::{AppError, AppResult};
use sage_core::files::read_file_chunk_no_follow;
use sage_domain::resource::ResourceRef;

use crate::local_engine::LocalHostEngine;
use crate::workspace_ops::validate_safe_svg_bytes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePreviewChunk {
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
    pub mime: String,
    pub is_text: bool,
    pub eof: bool,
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
        let cap = max_bytes.clamp(1, MAX_ARTIFACT_BLOB_CHUNK_BYTES);
        if mime == "image/svg+xml" {
            let (all, total_bytes, _) = read_file_chunk_no_follow(&path, 0, limit as usize, limit)?;
            validate_safe_svg_bytes(&all)?;
            let start = usize::try_from(offset).unwrap_or(all.len()).min(all.len());
            let end = start.saturating_add(cap).min(all.len());
            return Ok(WorkspacePreviewChunk {
                bytes: all[start..end].to_vec(),
                total_bytes,
                mime: mime.into(),
                is_text,
                eof: end >= all.len(),
            });
        }
        let (bytes, total_bytes, eof) = read_file_chunk_no_follow(&path, offset, cap, limit)?;
        Ok(WorkspacePreviewChunk {
            bytes,
            total_bytes,
            mime: mime.into(),
            is_text,
            eof,
        })
    }
}
