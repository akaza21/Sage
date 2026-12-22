//! Pure domain models, header visibility rules, Markdown TOC extraction, revision prompt
//! formatting, and safe workspace file persistence for Chat Artifacts.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::resource::ResourceRef;
use similar::TextDiff;

pub use super::header_model::{
    ArtifactFocusResolution, RightPaneTabSpec, RightPaneToolbarTooltips, build_right_pane_tabs,
    resolve_artifact_update_focus, right_pane_toolbar_tooltips,
};

/// Origin metadata linking each merged artifact back to `artifacts.db`, its transcript turn, or a
/// workspace document/media file written by the chat (`AR1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactOrigin {
    Db,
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

/// Exact single-row Claude Artifacts header height (zero empty vertical gap).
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
    Selector,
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
pub struct ArtifactComment {
    pub id: u64,
    pub side: CommentSide,
    /// `0` denotes a highlight/general note; `1..` denotes a 1-based line number.
    pub line: usize,
    pub quote: String,
    pub body: String,
}

/// Inputs used to compute the single-row Claude Artifacts header presentation state.
#[derive(Debug, Clone, Copy)]
pub struct ArtifactHeaderInput<'a> {
    pub kind: &'a str,
    pub lang: &'a str,
    pub title: &'a str,
    pub version: u32,
    pub version_count: u32,
    pub artifact_count: usize,
    pub is_dirty: bool,
    pub staged_annotations: usize,
}

/// Pure, testable layout and visibility contract for the single-row Artifact header (`A1`).
#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactHeaderModel {
    pub height_px: f32,
    /// Rendered only when `version_count >= 2` (e.g. `"v3"` paired with `⌄` and `"Version history"` tooltip).
    pub version_chip_label: Option<String>,
    pub version_tooltip: Option<&'static str>,
    /// True when `artifact_count >= 2`; shows `⌄` on the title switcher and enables the Selector menu.
    pub show_artifact_switcher: bool,
    pub switcher_tooltip: Option<String>,
    pub selector_menu_header: String,
    pub artifact_count: usize,
    pub show_diff_tab: bool,
    pub show_toc_toggle: bool,
    pub comments_count: usize,
    pub show_send_to_chat: bool,
    pub send_label: Option<String>,
}

pub(super) fn format_selector_menu_header(count: usize) -> String {
    if count == 1 {
        "1 artifact".to_owned()
    } else {
        format!("{count} artifacts")
    }
}

/// Computes the exact header visibility contract (`A1`):
/// - Single compact `40px` row (zero fixed empty list gap).
/// - Version chip renders ONLY when `version_count >= 2` as `v<N> ⌄` with `"Version history"` tooltip.
/// - Title switcher shows `⌄` ONLY when `artifact_count >= 2` with `"Switch artifact · <N> in this chat"` tooltip;
///   no bare artifact-count number pill sits next to the version chip.
/// - `Diff` tab shown only when edited or `version_count > 1`.
/// - `Send to Chat` completely hidden when `staged_annotations == 0 && !is_dirty`.
pub fn build_artifact_header_model(input: &ArtifactHeaderInput<'_>) -> ArtifactHeaderModel {
    let version = input.version.max(1);
    let version_count = input.version_count.max(version);
    let show_send_to_chat = input.staged_annotations > 0 || input.is_dirty;
    let send_label = show_send_to_chat.then(|| {
        if input.staged_annotations > 0 {
            format!("Send to Chat ({})", input.staged_annotations)
        } else {
            "Send to Chat".to_owned()
        }
    });
    let show_toc_toggle = matches!(input.lang, "markdown" | "md")
        || matches!(input.kind, "Doc" | "Plan" | "Note" | "Markdown");
    let show_version_chip = version_count >= 2;
    let show_artifact_switcher = input.artifact_count >= 2;
    let selector_menu_header = format_selector_menu_header(input.artifact_count);
    ArtifactHeaderModel {
        height_px: ARTIFACT_HEADER_HEIGHT_PX,
        version_chip_label: show_version_chip.then(|| format!("v{version}")),
        version_tooltip: show_version_chip.then_some("Version history"),
        show_artifact_switcher,
        switcher_tooltip: show_artifact_switcher
            .then(|| format!("Switch artifact · {} in this chat", input.artifact_count)),
        selector_menu_header,
        artifact_count: input.artifact_count,
        show_diff_tab: input.is_dirty || version_count > 1,
        show_toc_toggle,
        comments_count: input.staged_annotations,
        show_send_to_chat,
        send_label,
    }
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

fn markdown_fence_for(body: &str) -> String {
    let max_run = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(max_run.max(2) + 1)
}

/// Builds a crisp, harness-agnostic revision request containing edits and/or inline review notes.
pub fn compose_revision_prompt(
    title: &str,
    kind: &str,
    original: &str,
    edited: &str,
    comments: &[ArtifactComment],
) -> Option<String> {
    let has_edits = edited != original;
    if !has_edits && comments.is_empty() {
        return None;
    }
    let mut out = format!("Revision feedback for {kind} \"{title}\":\n");
    if has_edits {
        let raw_udiff = TextDiff::from_lines(original, edited)
            .unified_diff()
            .context_radius(2)
            .header("original", "edited")
            .to_string();
        let mut lines: Vec<&str> = raw_udiff.lines().collect();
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
    }
    if !comments.is_empty() {
        out.push_str("\nInline review notes:\n");
        for (idx, c) in comments.iter().enumerate() {
            let n = idx + 1;
            let q = c.quote.replace('`', "'");
            let snippet = if q.is_empty() {
                String::new()
            } else {
                format!("`{q}` — ")
            };
            if c.line == 0 {
                let tag = if q.is_empty() {
                    "[General]"
                } else {
                    "[Selection]"
                };
                out.push_str(&format!("{n}. {tag} {snippet}{}\n", c.body));
                continue;
            }
            let tag = if c.side == CommentSide::Old {
                format!("[Removed L{}]", c.line)
            } else {
                format!("[L{}]", c.line)
            };
            out.push_str(&format!("{n}. {tag} {snippet}{}\n", c.body));
        }
    }
    out.push_str("\nPlease update the artifact to incorporate this feedback.");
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
) -> Result<SaveOutcome, String> {
    let rel_path = validate_relative_artifact_path(rel_path)?;
    let canon_root = root
        .canonicalize()
        .map_err(|e| format!("Resolve workspace root failed: {e}"))?;
    let resolve_safe = |p: &Path| -> Result<std::path::PathBuf, String> {
        let c = p
            .canonicalize()
            .map_err(|e| format!("Resolve destination failed: {e}"))?;
        let rel = c
            .strip_prefix(&canon_root)
            .map_err(|_| "Destination escapes workspace root.".to_owned())?;
        if rel.components().any(|seg| {
            seg.as_os_str()
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(".git"))
        }) {
            return Err("Saving inside `.git/` is not permitted.".into());
        }
        Ok(c)
    };
    let (dirs, file_name) = rel_path.rsplit_once('/').unwrap_or(("", rel_path.as_str()));
    let mut cur = canon_root.clone();
    for dir in dirs.split('/').filter(|s| !s.is_empty()) {
        cur.push(dir);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                return Err("Destination parent is not a safe workspace directory.".into());
            }
            Ok(_) => {
                resolve_safe(&cur)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                fs::create_dir(&cur).map_err(|e| format!("Create directory failed: {e}"))?;
            }
            Err(e) => return Err(format!("Inspect directory failed: {e}")),
        }
    }
    let target = resolve_safe(&cur)?.join(file_name);
    if let Ok(m) = fs::symlink_metadata(&target) {
        if m.file_type().is_symlink() || m.is_dir() {
            return Err("Refusing to overwrite symlink or directory.".into());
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
                .map_err(|e| format!("Write failed: {e}")),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(SaveOutcome::AlreadyExists),
            Err(e) => Err(format!("Write failed: {e}")),
        };
    }
    fs::write(&target, content.as_bytes()).map_err(|e| format!("Write failed: {e}"))?;
    Ok(SaveOutcome::Written)
}

/// Maps an artifact kind/language to an embedded Lucide icon for headers and inline chat cards.
pub fn artifact_kind_icon(kind: &str, lang: &str) -> AssetIcon {
    match (
        kind.trim().to_ascii_lowercase().as_str(),
        lang.trim().to_ascii_lowercase().as_str(),
    ) {
        ("mermaid" | "svg" | "diagram", _) | (_, "mermaid" | "svg") => AssetIcon::Layers,
        ("plan", _) => AssetIcon::ListChecks,
        ("html" | "htm", _) | (_, "html" | "htm") => AssetIcon::Globe,
        ("csv" | "tsv" | "widget", _) | (_, "csv" | "tsv" | "widget") => AssetIcon::LayoutGrid,
        ("code" | "source", _) | (_, "code") => AssetIcon::Terminal,
        ("image" | "img" | "video", _)
        | (
            _,
            "image" | "png" | "jpg" | "jpeg" | "webp" | "gif" | "video" | "mp4" | "webm" | "mov",
        ) => AssetIcon::Images,
        ("audio", _) | (_, "audio" | "mp3" | "wav" | "ogg" | "flac") => AssetIcon::Volume2,
        _ => AssetIcon::FileText,
    }
}

pub(crate) fn suggest_artifact_path_for(title: &str, lang: &str) -> String {
    let ext = match lang {
        "mermaid" => "mmd",
        "svg" => "svg",
        "html" => "html",
        "csv" => "csv",
        "widget" => "json",
        _ => "md",
    };
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 36 {
            break;
        }
    }
    let clean = slug.trim_matches('-');
    let stem = if clean.is_empty() { "artifact" } else { clean };
    format!("docs/{stem}.{ext}")
}

pub(crate) fn comment_badge_label(
    side: CommentSide,
    line: usize,
    has_quote: bool,
    composer: bool,
) -> String {
    if line == 0 {
        match (composer, has_quote) {
            (true, true) => "Selection comment".into(),
            (true, false) => "Comment".into(),
            (false, true) => "Quote".into(),
            (false, false) => "Note".into(),
        }
    } else if side == CommentSide::Old {
        if composer {
            format!("Removed L{line}")
        } else {
            format!("-L{line}")
        }
    } else if composer {
        format!("Line L{line}")
    } else {
        format!("L{line}")
    }
}

pub fn hash_artifact_text(text: &str) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}
