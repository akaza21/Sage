//! Pure domain models, header visibility rules, Markdown TOC extraction, revision prompt
//! formatting, and safe workspace file persistence for Chat Artifacts.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::{ArtifactMediaManifest, ArtifactMediaSource};
use sage_domain::resource::ResourceRef;
use similar::TextDiff;

use crate::mermaid_fence::detect_mermaid_kind;
use crate::shell_shared::chat_search_text::first_line;

pub use super::header_model::{lens_after_artifact, shown_tabs};
pub use super::markdown_blocks::{
    MAX_MARKDOWN_GUTTER_BLOCKS, MarkdownBlock, split_markdown_blocks,
};

/// Origin metadata linking each merged artifact back to `artifacts.db`, its transcript turn, or a
/// workspace document/media file written by the chat (`AR1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactOrigin {
    Db,
    /// Metadata-only `artifacts.db` summary loaded with 0 body reads (`#1386`).
    DbSummary {
        unresolved_annotations: usize,
        content_sha256: Option<String>,
    },
    Writing {
        is_patch: bool,
    },
    Transcript {
        turn_id: String,
        turn_num: usize,
    },
    WorkspaceFile {
        resource: ResourceRef,
        turn_id: String,
        turn_num: usize,
    },
}

pub fn workspace_file_has_preview(kind: &str) -> bool {
    matches!(
        kind,
        "Markdown" | "Mermaid" | "SVG" | "HTML" | "CSV" | "Code" | "Image" | "Audio" | "Video"
    )
}

pub const ARTIFACT_HEADER_HEIGHT_PX: f32 = 40.0;

pub const MAX_DIFF_DISPLAY_LINES: usize = 600;
const MAX_PATH_LEN: usize = 200;
const MAX_TOC_HEADINGS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArtifactViewMode {
    #[default]
    Preview,
    Code,
    Diff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactMenuKind {
    Versions,
    Toc,
    /// The `Copy ⌄` split control's actions menu (save, export, jump, outline, catalog).
    Export,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentSide {
    New,
    Old,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    Written,
    AlreadyExists,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownHeading {
    pub level: u8,
    pub text: String,
    pub line: usize,
}

/// Extracts bounded ATX headings (`#`..`######`) for the Markdown TOC popover, ignoring fences.
pub fn extract_markdown_headings(markdown: &str) -> Vec<MarkdownHeading> {
    let mut headings = Vec::new();
    let mut in_fence = false;
    for (idx, raw_line) in markdown.lines().enumerate() {
        let trimmed = raw_line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            let text = trimmed[hashes..].trim().trim_end_matches('#').trim();
            if !text.is_empty() {
                headings.push(MarkdownHeading {
                    level: hashes as u8,
                    text: text.to_owned(),
                    line: idx + 1,
                });
                if headings.len() >= MAX_TOC_HEADINGS {
                    break;
                }
            }
        }
    }
    headings
}

pub fn markdown_fence_for(body: &str) -> String {
    let max_run = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(max_run.max(2) + 1)
}

/// Builds a crisp, harness-agnostic revision request containing local edits.
pub fn compose_revision_prompt(
    artifact_id: Option<&str>,
    title: &str,
    kind: &str,
    version: u32,
    original: &str,
    edited: &str,
) -> Option<String> {
    if edited == original {
        return None;
    }
    let version = version.max(1);
    let mut out = if let Some(id) = artifact_id {
        format!("Revision feedback for {kind} \"{title}\" (artifact_id=\"{id}\", v{version}):\n")
    } else {
        format!("Revision feedback for {kind} \"{title}\":\n")
    };
    let raw = TextDiff::from_lines(original, edited)
        .unified_diff()
        .context_radius(2)
        .header("original", "edited")
        .to_string();
    let mut lines: Vec<&str> = raw.lines().collect();
    let truncated = lines.len() > MAX_DIFF_DISPLAY_LINES;
    lines.truncate(MAX_DIFF_DISPLAY_LINES);
    let mut diff_body = lines.join("\n");
    if truncated {
        diff_body.push_str("\n... (diff truncated)");
    }
    let fence = markdown_fence_for(&diff_body);
    out.push_str(&format!(
        "\nDirect edits (unified diff):\n{fence}diff\n{diff_body}\n{fence}\n"
    ));
    let tail = if let Some(id) = artifact_id {
        format!(
            "\nUpdate existing artifact artifact_id=\"{id}\" (currently v{version}) in place using sage_patch_artifact or sage_update_artifact. Do NOT create a new artifact."
        )
    } else {
        format!("\nPlease update the {kind} to incorporate these edits.")
    };
    out.push_str(&tail);
    Some(out)
}

/// Validates and normalizes a workspace-relative save path.
pub fn validate_relative_artifact_path(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a workspace-relative path (e.g. docs/plan.md).");
    }
    if trimmed.len() > MAX_PATH_LEN || trimmed.bytes().any(|b| b < 0x20) {
        return Err("Path is too long or contains invalid control characters.");
    }
    if trimmed.contains(':') {
        return Err("Path must not contain `:` (drive letters or alternate data streams).");
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') || Path::new(&normalized).is_absolute() {
        return Err("Path must be relative to the project root.");
    }
    if normalized.ends_with('/') {
        return Err("Path must include a file name.");
    }
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("Path must not contain empty, `.`, or `..` segments.");
        }
        if seg.eq_ignore_ascii_case(".git") {
            return Err("Saving inside `.git/` is not permitted.");
        }
    }
    Ok(normalized)
}

pub fn write_artifact_file(
    root: &Path,
    rel_path: &str,
    content: &str,
    overwrite: bool,
) -> sage_core::error::AppResult<SaveOutcome> {
    use sage_core::error::AppError;
    let rel_path = validate_relative_artifact_path(rel_path)
        .map_err(|msg| AppError::InvalidRequest(msg.to_owned()))?;
    let canon_root = root
        .canonicalize()
        .map_err(|e| AppError::InvalidRequest(format!("Resolve workspace root failed: {e}")))?;
    let resolve_safe = |p: &Path| -> sage_core::error::AppResult<std::path::PathBuf> {
        let c = p
            .canonicalize()
            .map_err(|e| AppError::InvalidRequest(format!("Resolve destination failed: {e}")))?;
        let rel = c
            .strip_prefix(&canon_root)
            .map_err(|_| AppError::InvalidRequest("Destination escapes workspace root.".into()))?;
        if rel.components().any(|seg| {
            seg.as_os_str()
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(".git"))
        }) {
            return Err(AppError::InvalidRequest(
                "Saving inside `.git/` is not permitted.".into(),
            ));
        }
        Ok(c)
    };
    let (dirs, file_name) = rel_path.rsplit_once('/').unwrap_or(("", rel_path.as_str()));
    let mut cur = canon_root.clone();
    for dir in dirs.split('/').filter(|s| !s.is_empty()) {
        cur.push(dir);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                return Err(AppError::InvalidRequest(
                    "Destination parent is not a safe workspace directory.".into(),
                ));
            }
            Ok(_) => {
                resolve_safe(&cur)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                fs::create_dir(&cur).map_err(|e| {
                    AppError::InvalidRequest(format!("Create directory failed: {e}"))
                })?;
            }
            Err(e) => {
                return Err(AppError::InvalidRequest(format!(
                    "Inspect directory failed: {e}"
                )));
            }
        }
    }
    let target = resolve_safe(&cur)?.join(file_name);
    if let Ok(m) = fs::symlink_metadata(&target) {
        if m.file_type().is_symlink() || m.is_dir() {
            return Err(AppError::InvalidRequest(
                "Refusing to overwrite symlink or directory.".into(),
            ));
        }
        resolve_safe(&target)?;
    }
    if !overwrite {
        return match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut f) => f
                .write_all(content.as_bytes())
                .map(|()| SaveOutcome::Written)
                .map_err(|e| AppError::InvalidRequest(format!("Write failed: {e}"))),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(SaveOutcome::AlreadyExists),
            Err(e) => Err(AppError::InvalidRequest(format!("Write failed: {e}"))),
        };
    }
    fs::write(&target, content.as_bytes())
        .map_err(|e| AppError::InvalidRequest(format!("Write failed: {e}")))?;
    Ok(SaveOutcome::Written)
}

pub fn workspace_resource_for_artifact(
    origin: &ArtifactOrigin,
    markdown: &str,
) -> Option<ResourceRef> {
    if let ArtifactOrigin::WorkspaceFile { resource, .. } = origin {
        return Some(resource.clone());
    }
    let manifest = ArtifactMediaManifest::parse(markdown)?;
    if manifest.source != ArtifactMediaSource::Workspace {
        return None;
    }
    Some(ResourceRef {
        root_id: manifest.root_id?,
        relative_path: manifest.relative_path?,
    })
}

pub fn is_media(kind: &str) -> bool {
    matches!(kind, "Image" | "Audio" | "Video")
}

/// Maps an artifact kind/language to an embedded Lucide icon for headers and inline chat cards.
pub fn artifact_kind_icon(kind: &str, lang: &str) -> AssetIcon {
    let (k, l) = (
        kind.trim().to_ascii_lowercase(),
        lang.trim().to_ascii_lowercase(),
    );
    match (k.as_str(), l.as_str()) {
        ("mermaid" | "svg" | "diagram", _) | (_, "mermaid" | "svg") => AssetIcon::Layers,
        ("plan", _) => AssetIcon::ListChecks,
        ("html" | "htm", _) | (_, "html" | "htm") => AssetIcon::Globe,
        ("csv" | "tsv" | "widget", _) | (_, "csv" | "tsv" | "widget") => AssetIcon::LayoutGrid,
        ("code" | "source", _) | (_, "code") => AssetIcon::Terminal,
        ("audio", _) | (_, "audio" | "mp3" | "wav" | "ogg" | "flac") => AssetIcon::Volume2,
        ("image" | "img" | "video", _)
        | (
            _,
            "image" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "video" | "mp4" | "webm" | "mov",
        ) => AssetIcon::Images,
        _ => AssetIcon::FileText,
    }
}

fn clean_title(raw: &str) -> Option<String> {
    let s = raw.trim().trim_matches(|c| "\"'`[]()".contains(c));
    let out: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(64)
        .collect();
    (!out.is_empty()).then_some(out)
}

pub(crate) fn plan_title(plan: &str) -> (String, bool) {
    plan.lines()
        .find(|l| l.starts_with('#'))
        .map(first_line)
        .filter(|t| !t.is_empty())
        .map_or_else(|| ("Plan".to_owned(), false), |t| (t, true))
}

pub(crate) fn mermaid_artifact_title(src: &str, heading: Option<&str>) -> (String, bool) {
    let mut subgraph = None;
    let prefixes = [
        "title:",
        "title ",
        "acctitle:",
        "pie title ",
        "pie showdata title ",
    ];
    for line in src.lines().map(str::trim) {
        let low = line.to_ascii_lowercase();
        if let Some(t) = prefixes.iter().find_map(|p| {
            low.starts_with(p)
                .then(|| clean_title(&line[p.len()..]))
                .flatten()
        }) {
            return (t, true);
        }
        if subgraph.is_none() && low.starts_with("subgraph ") {
            let rest = line[9..].trim();
            subgraph = clean_title(rest.split_once('[').map_or(rest, |(_, b)| b));
        }
    }
    if let Some(t) = heading.and_then(clean_title) {
        return (t, true);
    }
    if let Some(t) = subgraph {
        return (t, false);
    }
    let fallback = match detect_mermaid_kind(src) {
        Some(k @ ("Sequence" | "Class" | "State" | "ER")) => format!("{k} diagram"),
        Some(other) => other.to_owned(),
        None => "Mermaid Diagram".to_owned(),
    };
    (fallback, false)
}

pub(crate) fn svg_artifact_title(src: &str, heading: Option<&str>) -> (String, bool) {
    let lower = src.to_ascii_lowercase();
    let tag = lower.find("<title").and_then(|s| {
        let open = lower[s..].find('>')?;
        let end = lower[s + open + 1..].find("</title>")?;
        clean_title(&src[s + open + 1..s + open + 1 + end])
    });
    tag.or_else(|| heading.and_then(clean_title))
        .map_or_else(|| ("SVG Diagram".to_owned(), false), |t| (t, true))
}

pub fn suggest_artifact_path_for(title: &str, lang: &str) -> String {
    let ext = match lang {
        "mermaid" => "mmd",
        "svg" => "svg",
        "html" => "html",
        "csv" => "csv",
        "widget" => "json",
        _ => "md",
    };
    let clean = sage_acp_core::artifact_slug(title, 36);
    let stem = if clean.is_empty() { "artifact" } else { &clean };
    format!("docs/{stem}.{ext}")
}

pub fn hash_artifact_sha256_hex(sha256: &str) -> Option<u64> {
    u64::from_str_radix(sha256.get(..16)?, 16).ok()
}

pub fn hash_artifact_text(text: &str) -> u64 {
    let hex = sage_workbench_store::content_sha256_hex(text.as_bytes());
    hash_artifact_sha256_hex(&hex).unwrap_or(0)
}

pub fn artifact_voice_target_id(chat_id: &str, artifact_id: &str, place_key: &str) -> String {
    format!(
        "artifact-{chat_id}-{artifact_id}-{:016x}",
        hash_artifact_text(place_key)
    )
}
