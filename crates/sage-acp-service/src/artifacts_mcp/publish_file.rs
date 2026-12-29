//! Safe workspace-file ingestion for `sage_publish_file_artifact` (Tier 3 binary blobs + text).

use std::path::{Path, PathBuf};

use sage_acp_core::ArtifactToolError;
use sage_core::artifacts::{
    ARTIFACT_MEDIA_MANIFEST_VERSION, ArtifactKind, ArtifactMediaManifest, ArtifactMediaSource,
    CreateArtifactInput, MAX_ARTIFACT_BLOB_BYTES, MAX_CONTENT_BYTES,
    MAX_WORKSPACE_TEXT_PREVIEW_BYTES, mime_for_media_ext,
};
use sage_core::files::read_file_chunk_no_follow;
use sage_core::time::now_millis;
use sage_core::widget_spec::parse_and_validate_widget;
use sage_db::artifacts::ArtifactStore;
use sage_domain::resource::ResourceRef;
use sage_workspace::Workspace;

use super::mcp::PublishFileArtifactArgs;
use super::sanitize::validate_artifact_payload;

fn map_err(e: sage_core::error::AppError) -> ArtifactToolError {
    match e {
        sage_core::error::AppError::ResourceLimit(m) => ArtifactToolError::Capacity(m),
        sage_core::error::AppError::InvalidRequest(m) => ArtifactToolError::InvalidParams(m),
        other => ArtifactToolError::Unavailable(other.to_string()),
    }
}

fn read_confined(
    project_id: &str,
    roots: &[(String, PathBuf)],
    raw: &str,
) -> Result<(String, String, Vec<u8>), ArtifactToolError> {
    let bad = |m: &str| ArtifactToolError::InvalidParams(m.into());
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.to_ascii_lowercase().starts_with("file:")
        || trimmed.starts_with(r"\\")
        || trimmed.starts_with('/')
        || trimmed.bytes().any(|b| b < 0x20)
        || (trimmed.len() >= 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':')
    {
        return Err(bad("workspace_path must be a safe workspace-relative path"));
    }
    let norm = trimmed.replace('\\', "/");
    let ((root_id, root_path), rel) = match norm.split_once(':') {
        Some((p, rest)) => (
            roots
                .iter()
                .find(|(id, _)| id == p)
                .ok_or_else(|| bad("unknown workspace root"))?,
            rest,
        ),
        None => (
            roots.first().ok_or_else(|| {
                ArtifactToolError::Unavailable("project has no workspace root".into())
            })?,
            norm.as_str(),
        ),
    };
    if rel.split('/').any(|s| s.eq_ignore_ascii_case(".git")) {
        return Err(bad("workspace_path must not target .git"));
    }
    let ws = Workspace::open(project_id, root_id, root_path).map_err(map_err)?;
    let rel = ws
        .validate_resource(
            &ResourceRef {
                root_id: root_id.clone(),
                relative_path: rel.into(),
            },
            false,
        )
        .map_err(map_err)?;
    let resolved = ws.resolve_existing_file(&rel).map_err(map_err)?;
    let (bytes, _, _) = read_file_chunk_no_follow(
        &resolved,
        0,
        MAX_ARTIFACT_BLOB_BYTES,
        MAX_ARTIFACT_BLOB_BYTES as u64,
    )
    .map_err(map_err)?;
    Ok((root_id.clone(), rel, bytes))
}

pub(super) fn build_file_artifact_input(
    store: &ArtifactStore,
    project_id: &str,
    chat_id: &str,
    turn_id: Option<String>,
    roots: &[(String, PathBuf)],
    args: PublishFileArtifactArgs,
) -> Result<CreateArtifactInput, ArtifactToolError> {
    let explicit_kind = args
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| ArtifactKind::parse(raw).map_err(map_err))
        .transpose()?;
    let (root_id, rel, bytes) = read_confined(project_id, roots, &args.workspace_path)?;
    let ext = Path::new(&rel)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let title = args
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| rel.rsplit('/').next().unwrap_or(&rel))
        .to_owned();
    let summary = args
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&rel)
        .to_owned();
    let probed = sage_images::probe_media_blob(&bytes, ext.as_deref()).ok();
    let is_binary = explicit_kind
        .map(|k| {
            matches!(
                k,
                ArtifactKind::Image | ArtifactKind::Audio | ArtifactKind::Video
            )
        })
        .unwrap_or(probed.is_some());

    let (kind, language, content) = if is_binary {
        let manifest = store
            .store_media_blob(&bytes, ext.as_deref())
            .map_err(map_err)?;
        let detected = probed.as_ref().map_or(ArtifactKind::Image, |(k, _)| *k);
        let kind = explicit_kind.unwrap_or(detected);
        if kind != detected {
            return Err(ArtifactToolError::InvalidParams(format!(
                "file magic bytes indicate '{}', not '{}'",
                detected.as_str(),
                kind.as_str()
            )));
        }
        (kind, None, manifest.to_json_string().map_err(map_err)?)
    } else {
        if bytes.len() > MAX_WORKSPACE_TEXT_PREVIEW_BYTES {
            return Err(ArtifactToolError::Capacity(
                "text workspace file exceeds 2 MiB limit".into(),
            ));
        }
        let text = std::str::from_utf8(&bytes).map_err(|_| {
            ArtifactToolError::InvalidParams(
                "file is neither binary media nor valid UTF-8 text".into(),
            )
        })?;
        let (auto_kind, language) = match ext.as_deref().unwrap_or_default() {
            "md" | "mdx" | "markdown" => (ArtifactKind::Markdown, None),
            "mmd" | "mermaid" => (ArtifactKind::Mermaid, None),
            "svg" => (ArtifactKind::Svg, None),
            "html" | "htm" => (ArtifactKind::Html, None),
            "csv" | "tsv" => (ArtifactKind::Csv, None),
            "json" if parse_and_validate_widget(text).is_ok() => (ArtifactKind::Widget, None),
            other => (
                ArtifactKind::Code,
                (!other.is_empty()).then(|| other.to_owned()),
            ),
        };
        let kind = explicit_kind.unwrap_or(auto_kind);
        let content = if text.len() <= MAX_CONTENT_BYTES {
            validate_artifact_payload(kind, text)?;
            text.to_owned()
        } else {
            ArtifactMediaManifest {
                sage_media: ARTIFACT_MEDIA_MANIFEST_VERSION,
                source: ArtifactMediaSource::Workspace,
                sha256: None,
                ext: ext.clone(),
                root_id: Some(root_id),
                relative_path: Some(rel),
                mime: ext
                    .as_deref()
                    .and_then(mime_for_media_ext)
                    .unwrap_or("text/plain")
                    .to_owned(),
                bytes: bytes.len() as u64,
                width: None,
                height: None,
                has_alpha: false,
            }
            .to_json_string()
            .map_err(map_err)?
        };
        (kind, language, content)
    };
    Ok(CreateArtifactInput {
        project_id: project_id.to_owned(),
        chat_id: chat_id.to_owned(),
        turn_id,
        id: args.artifact_id.trim().to_owned(),
        title,
        kind,
        language,
        content,
        summary,
        actionable: false,
        now_ms: now_millis(),
    })
}
