//! Merged per-chat Artifacts catalog (`AR1`): ONE source of truth combining `artifacts.db`,
//! transcript-extracted diagrams/plans/notes, and completed written document/media files from the
//! chat's edits (`Y2` rule), with promoted-diagram dedupe, 6 non-code groups, search, and paging.

use std::collections::HashSet;

use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::{ArtifactKind, ArtifactRecord};
use sage_domain::repository::FileChange;

use crate::state::{LoadedChat, chat_edited_files_with_turns};

use super::artifact_model::ArtifactOrigin;
use super::artifacts::{ChatArtifact, collect_artifacts};

/// Explicit per-page item limit in the Artifacts explorer (`AR1`, replaces silent 40-item cap).
pub const ARTIFACT_PAGE_SIZE: usize = 25;

/// Prefix bytes of artifact content scanned by the catalog search box.
const CONTENT_SEARCH_PREFIX_BYTES: usize = 2048;

/// Six top-level artifact groups in the explorable catalog (intentionally NO `Code` section).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtifactGroup {
    Documents,
    Diagrams,
    Plans,
    PagesHtml,
    Data,
    Images,
}

impl ArtifactGroup {
    pub const ALL: [Self; 6] = [
        Self::Documents,
        Self::Diagrams,
        Self::Plans,
        Self::PagesHtml,
        Self::Data,
        Self::Images,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Documents => "Documents",
            Self::Diagrams => "Diagrams",
            Self::Plans => "Plans",
            Self::PagesHtml => "Pages/HTML",
            Self::Data => "Data",
            Self::Images => "Images",
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Documents => "documents",
            Self::Diagrams => "diagrams",
            Self::Plans => "plans",
            Self::PagesHtml => "pages",
            Self::Data => "data",
            Self::Images => "images",
        }
    }

    pub const fn icon(self) -> AssetIcon {
        match self {
            Self::Documents => AssetIcon::FileText,
            Self::Diagrams => AssetIcon::Layers,
            Self::Plans => AssetIcon::ListChecks,
            Self::PagesHtml => AssetIcon::Globe,
            Self::Data => AssetIcon::LayoutGrid,
            Self::Images => AssetIcon::Images,
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

pub(super) fn record_to_chat_artifact(record: &ArtifactRecord) -> ChatArtifact {
    let kind = match record.summary.kind {
        ArtifactKind::Markdown => "Markdown",
        ArtifactKind::Mermaid => "Mermaid",
        ArtifactKind::Svg => "SVG",
        ArtifactKind::Html => "HTML",
        ArtifactKind::Csv => "CSV",
        ArtifactKind::Code => "Code",
        ArtifactKind::Image => "Image",
        ArtifactKind::Audio => "Audio",
        ArtifactKind::Video => "Video",
    };
    let lang = if record.summary.kind == ArtifactKind::Code {
        record
            .summary
            .language
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("text")
            .to_owned()
    } else {
        record.summary.kind.as_str().to_owned()
    };
    let summary =
        (!record.summary.summary.trim().is_empty()).then(|| record.summary.summary.clone());
    let latest = u32::try_from(record.summary.version.max(1)).unwrap_or(1);
    let version_count = u32::try_from(record.versions.len())
        .unwrap_or(latest)
        .max(latest);
    let version = u32::try_from(record.requested_version.max(1))
        .unwrap_or(latest)
        .clamp(1, version_count);
    ChatArtifact {
        id: record.summary.id.clone(),
        title: record.summary.title.clone(),
        kind,
        lang,
        markdown: record.content.clone(),
        version,
        version_count,
        summary,
        from_db: true,
        origin: ArtifactOrigin::Db,
        origin_turn: None,
    }
}

/// Shared document/media extension allowlist for workspace files written by a chat (`AR1`).
///
/// Admits ONLY document, diagram, HTML, data, and image files (including `README.md` and other
/// `.md` files). Rejects all code, config, and lock files (`.rs`, `.ts`, `.js`, `.py`, `.json`,
/// `.toml`, `.yaml`, `.lock`, etc.).
pub fn artifact_group_for_path(path: &str) -> Option<ArtifactGroup> {
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path).trim();
    let (_, raw_ext) = file_name.rsplit_once('.')?;
    match raw_ext.to_ascii_lowercase().as_str() {
        "md" | "mdx" | "markdown" | "pdf" => Some(ArtifactGroup::Documents),
        "mmd" | "mermaid" | "svg" => Some(ArtifactGroup::Diagrams),
        "html" | "htm" => Some(ArtifactGroup::PagesHtml),
        "csv" | "tsv" => Some(ArtifactGroup::Data),
        "png" | "jpg" | "jpeg" | "gif" | "webp" => Some(ArtifactGroup::Images),
        _ => None,
    }
}

/// True when `path` is a document/media file admitted to the per-chat Artifacts catalog (`AR1`).
pub fn is_artifact_document_path(path: &str) -> bool {
    artifact_group_for_path(path).is_some()
}

/// Maps an artifact's `(kind, lang)` into one of the six catalog groups (never a `Code` group).
pub fn artifact_group_for_kind(kind: &str, lang: &str) -> ArtifactGroup {
    match (kind, lang.to_ascii_lowercase().as_str()) {
        ("Plan", _) => ArtifactGroup::Plans,
        ("Diagram" | "Mermaid" | "SVG", _) | (_, "mermaid" | "mmd" | "svg") => {
            ArtifactGroup::Diagrams
        }
        ("HTML", _) | (_, "html" | "htm") => ArtifactGroup::PagesHtml,
        ("CSV", _) | (_, "csv" | "tsv") => ArtifactGroup::Data,
        ("Image", _) | (_, "image" | "png" | "jpg" | "jpeg" | "gif" | "webp") => {
            ArtifactGroup::Images
        }
        _ => ArtifactGroup::Documents,
    }
}

/// Group for any merged `ChatArtifact`.
pub(super) fn artifact_group_of(art: &ChatArtifact) -> ArtifactGroup {
    match &art.origin {
        ArtifactOrigin::WorkspaceFile { resource, .. } => {
            artifact_group_for_path(&resource.relative_path)
                .unwrap_or_else(|| artifact_group_for_kind(art.kind, &art.lang))
        }
        _ => artifact_group_for_kind(art.kind, &art.lang),
    }
}

fn kind_and_lang_for_file(path: &str, group: ArtifactGroup) -> (&'static str, String) {
    let ext = path
        .rsplit(['/', '\\'])
        .next()
        .and_then(|f| f.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let kind = match group {
        ArtifactGroup::Documents => {
            if ext == "pdf" {
                "PDF"
            } else {
                "Markdown"
            }
        }
        ArtifactGroup::Diagrams => {
            if ext == "svg" {
                "SVG"
            } else {
                "Mermaid"
            }
        }
        ArtifactGroup::PagesHtml => "HTML",
        ArtifactGroup::Data => "CSV",
        ArtifactGroup::Images => "Image",
        ArtifactGroup::Plans => "Plan",
    };
    let lang = match ext.as_str() {
        "md" | "mdx" | "markdown" => "markdown",
        "mmd" | "mermaid" => "mermaid",
        "svg" => "svg",
        "html" | "htm" => "html",
        "csv" => "csv",
        "tsv" => "tsv",
        other => other,
    };
    (kind, lang.to_owned())
}

/// Merges ALL chat artifact sources into ONE ordered list with zero silent 40-item truncation:
/// 1. Persisted `artifacts.db` records (`db`)
/// 2. Transcript-extracted diagrams, plans, and extension notes (`collect_artifacts`)
/// 3. Completed, written, non-deleted workspace document/media files (`chat_edited_files_with_turns`)
///
/// Promoted transcript diagrams (`"Open in Artifacts"`) are deduped against DB records by trimmed
/// source content while transferring the transcript `(turn_id, turn_num)` onto the DB record so
/// `"Jump to message"` stays available on promoted diagrams too.
pub(crate) fn merge_chat_artifacts(
    db: &[ChatArtifact],
    loaded: Option<&LoadedChat>,
    repo_changes: &[FileChange],
) -> Vec<ChatArtifact> {
    let transcript = loaded.map(collect_artifacts).unwrap_or_default();
    let mut out: Vec<ChatArtifact> = db.to_vec();
    let mut seen_ids: HashSet<String> = out.iter().map(|a| a.id.clone()).collect();

    // Link promoted DB diagrams back to their originating transcript turn and skip duplicates.
    let mut db_diagram_bodies: Vec<(usize, String)> = out
        .iter()
        .enumerate()
        .filter(|(_, a)| artifact_group_of(a) == ArtifactGroup::Diagrams)
        .map(|(idx, a)| (idx, a.markdown.trim().to_owned()))
        .filter(|(_, body)| !body.is_empty())
        .collect();

    for art in transcript {
        if artifact_group_of(&art) == ArtifactGroup::Diagrams {
            let trimmed = art.markdown.trim();
            if !trimmed.is_empty()
                && let Some((db_idx, _)) = db_diagram_bodies.iter().find(|(_, b)| b == trimmed)
            {
                if out[*db_idx].origin_turn.is_none() {
                    out[*db_idx].origin_turn = art.origin_turn.clone();
                }
                continue;
            }
            if !trimmed.is_empty() {
                db_diagram_bodies.push((out.len(), trimmed.to_owned()));
            }
        }
        if seen_ids.insert(art.id.clone()) {
            out.push(art);
        }
    }

    if let Some(loaded) = loaded {
        let pid = loaded.page.project_id.as_str();
        for edited in chat_edited_files_with_turns(pid, loaded, false, repo_changes) {
            if edited
                .change
                .worktree_status
                .eq_ignore_ascii_case("deleted")
            {
                continue;
            }
            let rel = edited.change.resource.relative_path.as_str();
            let Some(group) = artifact_group_for_path(rel) else {
                continue;
            };
            let id = format!("ws-file-{}:{rel}", edited.change.resource.root_id);
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let title = rel.rsplit(['/', '\\']).next().unwrap_or(rel).to_owned();
            let (kind, lang) = kind_and_lang_for_file(rel, group);
            out.push(ChatArtifact {
                id,
                title,
                kind,
                lang,
                markdown: String::new(),
                version: 1,
                version_count: 1,
                summary: Some(rel.to_owned()),
                from_db: false,
                origin: ArtifactOrigin::WorkspaceFile {
                    resource: edited.change.resource,
                    turn_id: edited.turn_id.clone(),
                    turn_num: edited.turn_num,
                },
                origin_turn: Some((edited.turn_id, edited.turn_num)),
            });
        }
    }
    out
}

/// One grouped section slice in the paged Artifacts catalog.
#[derive(Debug, Clone)]
pub(super) struct CatalogGroupSlice {
    pub(super) group: ArtifactGroup,
    pub(super) total_in_group: usize,
    pub(super) items: Vec<ChatArtifact>,
}

/// Filtered, grouped, explicitly paged snapshot of a chat's merged artifacts (`AR1`).
#[derive(Debug, Clone)]
pub(super) struct ArtifactCatalogPage {
    pub(super) total_unfiltered: usize,
    pub(super) total_matched: usize,
    pub(super) group_counts: [(ArtifactGroup, usize); 6],
    pub(super) sections: Vec<CatalogGroupSlice>,
    pub(super) remaining_count: usize,
}

fn content_prefix(markdown: &str) -> &str {
    if markdown.len() <= CONTENT_SEARCH_PREFIX_BYTES {
        return markdown;
    }
    let mut end = CONTENT_SEARCH_PREFIX_BYTES;
    while end > 0 && !markdown.is_char_boundary(end) {
        end -= 1;
    }
    &markdown[..end]
}

fn matches_query(art: &ChatArtifact, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    if art.title.to_ascii_lowercase().contains(query_lower) {
        return true;
    }
    if art
        .summary
        .as_deref()
        .is_some_and(|s| s.to_ascii_lowercase().contains(query_lower))
    {
        return true;
    }
    content_prefix(&art.markdown)
        .to_ascii_lowercase()
        .contains(query_lower)
}

/// Applies search (`title`, `summary`, and content prefix), group filter, and explicit paging.
pub(super) fn build_artifact_catalog_page(
    items: &[ChatArtifact],
    group_filter: Option<ArtifactGroup>,
    query: &str,
    page_limit: usize,
) -> ArtifactCatalogPage {
    let q = query.trim().to_ascii_lowercase();
    let limit = page_limit.max(ARTIFACT_PAGE_SIZE);
    let mut buckets: [Vec<ChatArtifact>; 6] = Default::default();
    for art in items {
        if !matches_query(art, &q) {
            continue;
        }
        let g = artifact_group_of(art);
        buckets[g.index()].push(art.clone());
    }
    let group_counts = ArtifactGroup::ALL.map(|g| (g, buckets[g.index()].len()));

    let mut total_matched = 0usize;
    let mut shown_count = 0usize;
    let mut sections = Vec::new();
    for g in ArtifactGroup::ALL {
        if group_filter.is_some_and(|want| want != g) {
            continue;
        }
        let bucket = &mut buckets[g.index()];
        if bucket.is_empty() {
            continue;
        }
        let total_in_group = bucket.len();
        total_matched += total_in_group;
        let budget = limit.saturating_sub(shown_count);
        if budget == 0 {
            continue;
        }
        let take_n = total_in_group.min(budget);
        let slice_items: Vec<ChatArtifact> = bucket.drain(..take_n).collect();
        shown_count += slice_items.len();
        sections.push(CatalogGroupSlice {
            group: g,
            total_in_group,
            items: slice_items,
        });
    }
    ArtifactCatalogPage {
        total_unfiltered: items.len(),
        total_matched,
        group_counts,
        sections,
        remaining_count: total_matched.saturating_sub(shown_count),
    }
}

/// Public summary projection for black-box contract tests (locks grouping, dedupe, search, paging).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntrySummary {
    pub id: String,
    pub title: String,
    pub group: ArtifactGroup,
    pub from_db: bool,
    pub is_workspace_file: bool,
    pub turn_num: Option<usize>,
    pub turn_id: Option<String>,
}

/// Public black-box contract entry point exercising `merge_chat_artifacts` + `build_artifact_catalog_page`.
pub fn summarize_merged_artifact_catalog(
    db_records: &[sage_core::artifacts::ArtifactRecord],
    loaded: Option<&LoadedChat>,
    repo_changes: &[FileChange],
    group_filter: Option<ArtifactGroup>,
    query: &str,
    page_limit: usize,
) -> (Vec<CatalogEntrySummary>, usize, usize) {
    let db_items: Vec<ChatArtifact> = db_records.iter().map(record_to_chat_artifact).collect();
    let merged = merge_chat_artifacts(&db_items, loaded, repo_changes);
    let page = build_artifact_catalog_page(&merged, group_filter, query, page_limit);
    let entries = page
        .sections
        .into_iter()
        .flat_map(|sec| {
            let group = sec.group;
            sec.items.into_iter().map(move |art| CatalogEntrySummary {
                id: art.id,
                title: art.title,
                group,
                from_db: art.from_db,
                is_workspace_file: matches!(art.origin, ArtifactOrigin::WorkspaceFile { .. }),
                turn_num: art.origin_turn.as_ref().map(|(_, n)| *n),
                turn_id: art.origin_turn.map(|(tid, _)| tid),
            })
        })
        .collect();
    (entries, page.total_matched, page.remaining_count)
}
